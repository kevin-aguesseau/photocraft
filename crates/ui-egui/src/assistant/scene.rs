//! What goes to the image model and what comes back: the pixels behind a turn's [`Scene`].

use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use photocraft_assistant::{Area, Finished, Scene, Stage};
use photocraft_doc::{Document, LayerId};
use photocraft_engine::generative_cmds::pixels::{self, Joined, Prepared, Reference};
use photocraft_geom::Rect;
use photocraft_raster::Surface;
use serde_json::json;

/// Ready `scene` of `doc`. The reference matches what comes back with what is around it.
pub(super) fn stage(doc: &Document, scene: &Scene) -> Result<(Stage, Reference), String> {
    let e = |e: photocraft_engine::EngineError| e.to_string();
    let larger;
    let (doc, old) = match scene.area {
        Area::Larger { width, height, keep } => {
            let old;
            (larger, old) = enlarged(doc, width, height, keep)?;
            (&larger, Some(old))
        }
        _ => (doc, None),
    };
    let canvas = doc.bounds();
    let coverage: Option<Cow<Surface>> = match scene.area {
        Area::Selection => Some(Cow::Borrowed(doc.selection.as_ref().ok_or("nothing is selected")?)),
        Area::MaskOf(id) => {
            let mask = doc.layer(LayerId(id)).and_then(|l| l.mask.as_ref()).ok_or("that layer has no mask any more")?;
            Some(Cow::Borrowed(&mask.surface))
        }
        Area::Around(id) => Some(Cow::Owned(super::marked::around(doc, LayerId(id))?)),
        Area::Marked => Some(Cow::Owned(super::marked::area(doc, &scene.marks))),
        Area::Larger { .. } => Some(Cow::Owned(pixels::uncovered(doc, canvas, old.unwrap_or(canvas)).map_err(e)?)),
        Area::Whole => None,
    };
    let area = match &coverage {
        Some(c) => pixels::context_area(pixels::covered(c, canvas).ok_or("nothing inside the image is selected")?, canvas),
        None => canvas,
    };
    let size = pixels::request_size(area, scene.budget).ok_or("this image is too long and narrow for the image model")?;
    // Seen without what will lie over the result.
    let shown = scene.over.map_or(Cow::Borrowed(doc), |id| Cow::Owned(pixels::beneath(doc, LayerId(id), scene.without)));
    // Duotone documents show through their inks.
    let shown = photocraft_engine::mode_cmds::display_document(&shown).map_or(shown, Cow::Owned);
    let prepared = pixels::prepare(&pixels::Scene { doc: &shown, area, coverage: coverage.as_deref(), hidden: scene.hidden, size }).map_err(e)?;
    let Prepared { image, mask, reference } = prepared;
    let reach = scene.reach / 100.0 * coverage.as_ref().and_then(|c| pixels::covered(c, canvas)).map_or(0.0, |r| f64::from(r.width().max(r.height())));
    let layer_mask = coverage.as_deref().map(|c| pixels::layer_mask(c, area, reach.clamp(0.0, MOST_REACH) as f32)).transpose().map_err(e)?;
    let sent = [f64::from(area.x0), f64::from(area.y0), f64::from(area.width()), f64::from(area.height())];
    let markup = (!scene.marks.is_empty()).then(|| super::picture::png(size.0, size.1, super::marked::lines(&scene.marks, sent, size))).transpose()?;
    let stage = Stage {
        markup: markup.map(|m| STANDARD.encode(m)),
        image: STANDARD.encode(image),
        mask: mask.map(|m| STANDARD.encode(m)),
        size,
        area: [i64::from(area.x0), i64::from(area.y0), i64::from(area.width()), i64::from(area.height())],
        layer_mask: layer_mask.map(|m| STANDARD.encode(m)),
    };
    Ok((stage, reference))
}

/// Farthest a result reaches past what changed, in pixels.
const MOST_REACH: f64 = 60.0;

/// `doc` with a canvas of `width`×`height`, the new part transparent, and where the old canvas lies in it.
fn enlarged(doc: &Document, width: f64, height: f64, keep: &str) -> Result<(Document, Rect), String> {
    let mut session = photocraft_engine::Session::new();
    session.add_document(doc.clone(), None);
    let grow = json!({"width": width, "height": height, "anchor": keep, "extensionColor": "transparent"});
    let done = session.execute("image.canvasSize", grow).map_err(|e| e.to_string())?;
    let at = |i: usize| done["offset"][i].as_i64().and_then(|v| i32::try_from(v).ok()).unwrap_or(0);
    let old = doc.bounds();
    let larger = session.active().ok_or("the canvas couldn't grow")?.doc.as_ref().clone();
    Ok((larger, Rect::from_xywh(at(0), at(1), old.width(), old.height())))
}

pub(super) fn finish(picture: &str, reference: &Reference, joins: bool) -> Result<Finished, String> {
    let bytes = STANDARD.decode(picture).map_err(|_| "the picture came back damaged")?;
    let (png, joined) = pixels::finish(&bytes, reference, joins).map_err(|e| e.to_string())?;
    Ok(Finished { picture: STANDARD.encode(png), strayed: joined == Joined::TooDifferent })
}
