//! A generative layer's own commands. The layer shows one
//! of its variations: `layer.generative.selectVariation` shows another. Like a smart object it is
//! its own kind of layer (#17243): a transform moves every variation (`transform_cmds`), painting
//! its pixels is refused until Layer › Rasterize › Layer makes it a plain pixel layer
//! ([`PAINT_REFUSAL`]), and a PSD keeps the prompt and the variations (`photocraft_io`).
//!
//! `layer.generative.place` makes one from finished pictures and `layer.generative.addVariation`
//! adds to it. Neither reaches a model: whoever has the pictures made ([`pixels`] readies what is
//! sent and what comes back) hands them over.

pub mod pixels;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use photocraft_doc::{Generative, Layer, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::{EngineError, Result, Session};

/// Shows another variation of a generative layer.
pub const SELECT_VARIATION: &str = "layer.generative.selectVariation";

/// Makes a generative layer from finished pictures.
pub const PLACE: &str = "layer.generative.place";

/// Adds finished pictures to a generative layer.
pub const ADD_VARIATION: &str = "layer.generative.addVariation";

/// Most variations one layer keeps: each is a picture of its own in memory and in the file.
pub const MAX_VARIATIONS: usize = 12;

/// The refusal of a pixel edit (a brush stroke, a fill) on a generative layer: as on a smart
/// object, its pixels are only painted once it is rasterized.
pub const PAINT_REFUSAL: &str =
    "this generative layer must be rasterized before its pixels can be edited (Layer › Rasterize › Layer); its other variations will no longer be available";

/// The generative layer `p` names (`layer`: an id, or a name or other selector as every layer
/// command takes it), or the active layer when `p` names none; `None` when that layer is not a
/// generative layer. A `layer` that names no layer is an error, never the active layer.
fn generative_target(s: &Session, p: &Value) -> Result<Option<LayerId>> {
    let Some(st) = s.active() else { return Ok(None) };
    let id = match crate::commands::explicit_layer(s, p)? {
        Some(id) => id,
        None => match st.active_layer {
            Some(id) => id,
            None => return Ok(None),
        },
    };
    Ok(st.doc.layer(id).is_some_and(|l| l.generative.is_some()).then_some(id))
}

impl Session {
    /// The active layer when it is a generative layer, for the Properties panel's variations.
    pub fn generative_layer(&self) -> Option<LayerId> {
        generative_target(self, &Value::Null).ok().flatten()
    }
}

/// Showing another variation replaces the layer's pixels, so a pixel lock or Lock All on the
/// layer or a group around it refuses it, as it refuses painting.
fn check_unlocked(s: &Session, layer: LayerId) -> Result<()> {
    let st = s.active().ok_or(EngineError::NoDocument)?;
    super::enabled::check_pixels_unlocked(&st.doc, layer)
}

fn select_enabled(s: &Session) -> std::result::Result<(), String> {
    let layer = s.generative_layer().ok_or_else(|| "the active layer is not a generative layer".to_string())?;
    check_unlocked(s, layer).map_err(|e| e.to_string())
}

fn select_variation(s: &mut Session, p: &Value) -> Result<Value> {
    let bad = |msg: String| EngineError::BadParams { cmd: SELECT_VARIATION.into(), msg };
    let layer = generative_target(s, p)?.ok_or_else(|| bad("select a generative layer first".into()))?;
    let index = p.get("index").and_then(Value::as_u64).ok_or_else(|| bad("`index` must be a variation number from 0".into()))?;
    let index = usize::try_from(index).unwrap_or(usize::MAX);
    let count = s.active().and_then(|st| st.doc.layer(layer)).and_then(|l| l.generative.as_ref()).map_or(0, |g| g.variations.len());
    if index >= count {
        return Err(bad(format!("this generative layer has {count} variations")));
    }
    check_unlocked(s, layer)?;
    let gone = || EngineError::Other("the generative layer is gone".into());
    s.edit("Generative Variation", |doc, _| {
        let l = doc.layer_mut(layer).ok_or(EngineError::NoLayer(layer))?;
        let g = Arc::make_mut(l.generative.as_mut().ok_or_else(gone)?);
        g.selected = index;
        // The variations are kept transformed with the layer, so the copy needs no placing.
        let shown = g.variations.get(index).cloned().ok_or_else(gone)?;
        *l.surface_mut().ok_or_else(|| EngineError::Other("the generative layer has no pixels".into()))? = shown;
        Ok(())
    })?;
    Ok(json!({"layer": layer.0, "index": index}))
}

fn base64(v: &Value, what: &str, cmd: &str) -> Result<Vec<u8>> {
    v.as_str().and_then(photocraft_paint::tile::b64_decode).ok_or_else(|| EngineError::BadParams { cmd: cmd.into(), msg: format!("{what} must be base64") })
}

/// The pictures `p` hands over, placed over its `area` in the document's own mode.
fn pictures(s: &Session, p: &Value, cmd: &str) -> Result<(Vec<Surface>, Rect)> {
    let bad = |msg: String| EngineError::BadParams { cmd: cmd.into(), msg };
    let doc = &s.active().ok_or(EngineError::NoDocument)?.doc;
    let side = |i: usize| p["area"][i].as_i64().and_then(|v| i32::try_from(v).ok());
    let area = match (side(0), side(1), side(2), side(3)) {
        (Some(x), Some(y), Some(w), Some(h)) if w > 0 && h > 0 => Rect::new(x, y, x.saturating_add(w), y.saturating_add(h)),
        _ => return Err(bad("`area` must be [x, y, width, height] in whole pixels".into())),
    };
    // Scaled to the area, a picture costs the area's pixels, however small it came.
    if !doc.bounds().contains_rect(&area) {
        return Err(bad("`area` must lie inside the canvas".into()));
    }
    let list = p["images"].as_array().filter(|l| !l.is_empty() && l.len() <= MAX_VARIATIONS);
    let list = list.ok_or_else(|| bad(format!("`images` must hold 1 to {MAX_VARIATIONS} pictures")))?;
    let made = list.iter().map(|i| pixels::variation(doc, &base64(i, "each picture", cmd)?, area)).collect::<Result<Vec<_>>>()?;
    Ok((made, area))
}

fn place_enabled(s: &Session) -> std::result::Result<(), String> {
    let st = s.active().ok_or("no document open")?;
    crate::new_layer::mode_refusal(st.doc.mode).map_or(Ok(()), |why| Err(why.into()))
}

fn place(s: &mut Session, p: &Value) -> Result<Value> {
    place_enabled(s).map_err(EngineError::Other)?;
    let (variations, area) = pictures(s, p, PLACE)?;
    let mask = p.get("mask").filter(|m| !m.is_null()).map(|m| pixels::mask(&base64(m, "`mask`", PLACE)?, area)).transpose()?;
    let prompt = p["prompt"].as_str().unwrap_or_default().to_string();
    let name = p["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("AI Fill").to_string();
    let anchor = crate::commands::explicit_layer(s, p)?.or(s.active().and_then(|st| st.active_layer));
    let id = s.edit("AI Fill", |doc, active| {
        let mut layer = Layer::raster(name, doc.pixel_format());
        let shown = variations.first().cloned().ok_or_else(|| EngineError::Other("there is no picture to place".into()))?;
        *layer.surface_mut().ok_or_else(|| EngineError::Other("the new layer has no pixels".into()))? = shown;
        layer.mask = mask;
        layer.generative = Some(Arc::new(Generative::new(prompt, variations)));
        let id = crate::layer_place::insert_new(doc, anchor, layer, crate::layer_place::Place::Above);
        *active = Some(id);
        Ok(id)
    })?;
    Ok(json!({"layer": id.0}))
}

fn add_variation(s: &mut Session, p: &Value) -> Result<Value> {
    let bad = |msg: String| EngineError::BadParams { cmd: ADD_VARIATION.into(), msg };
    let layer = generative_target(s, p)?.ok_or_else(|| bad("select a generative layer first".into()))?;
    check_unlocked(s, layer)?;
    let has = s.active().and_then(|st| st.doc.layer(layer)).and_then(|l| l.generative.as_ref()).map_or(0, |g| g.variations.len());
    let (made, _) = pictures(s, p, ADD_VARIATION)?;
    if has.saturating_add(made.len()) > MAX_VARIATIONS {
        return Err(bad(format!("a generative layer keeps {MAX_VARIATIONS} variations at most, and this one has {has}")));
    }
    let count = has + made.len();
    s.edit("Generative Variation", |doc, _| {
        let gone = || EngineError::Other("the generative layer is gone".into());
        let l = doc.layer_mut(layer).ok_or(EngineError::NoLayer(layer))?;
        let shown = made.first().cloned().ok_or_else(gone)?;
        let g = Arc::make_mut(l.generative.as_mut().ok_or_else(gone)?);
        g.selected = g.variations.len();
        g.variations.extend(made);
        *l.surface_mut().ok_or_else(gone)? = shown;
        Ok(())
    })?;
    Ok(json!({"layer": layer.0, "index": has, "variations": count}))
}

/// The generative layer's commands.
pub fn specs() -> Vec<CommandSpec> {
    // The two that take pictures stay out of the journal: a recorded action would carry megabytes
    // that belong to one document.
    let spec = |id, label, params, enabled, run| CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal: id == SELECT_VARIATION };
    vec![
        spec(
            SELECT_VARIATION,
            "Generative Variation",
            r#"{"index":uint,"layer":id?} makes the active generative layer (or `layer`) show variation `index` (0 = the first)."#,
            select_enabled,
            select_variation,
        ),
        spec(
            PLACE,
            "Place Generated Picture",
            r#"{"images":["<base64>",…],"area":[x,y,width,height],"mask":"<base64>"?,"prompt":"…"?,"name":"…"?,"layer":id?} → {layer}. Makes a generative layer from finished PNG, JPEG or WebP pictures (sRGB), each a variation scaled to `area` (document pixels, inside the canvas), above `layer` (the active layer when absent). `mask`: a grey picture over the same area, white where the layer shows; everything past the area is hidden then."#,
            place_enabled,
            place,
        ),
        spec(
            ADD_VARIATION,
            "Add Generative Variation",
            r#"{"images":["<base64>",…],"area":[x,y,width,height],"layer":id?} → {layer, index, variations}. Adds finished pictures, as `layer.generative.place` takes them, to the active generative layer (or `layer`) and shows the first of them."#,
            select_enabled,
            add_variation,
        ),
    ]
}
