//! Photo work on layers of its own: evening out skin, lighting a thing from one side, and finding the
//! letters on a sign. Each reads the picture as it looks up to the active layer and leaves every
//! other layer alone, so its result can be faded, hidden or deleted.

use photocraft_algo::faces::{self, Face};
use photocraft_algo::lamp::{Lamp, shine};
use photocraft_algo::segment::{Region, Sampler, letters};
use photocraft_algo::selection::mask_from_surface;
use photocraft_algo::skin::{Clean, WORK, clean};
use photocraft_color::{BlendMode, ColorMode};
use photocraft_doc::{Document, Layer, LayerContent, LayerId, LayerMask};
use photocraft_geom::Rect;
use photocraft_raster::{Surface, from_rgba_into};
use photocraft_text::match_words::{Words, match_words};
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::generative_cmds::pixels::beneath;
use crate::jobs::JobCtx;
use crate::layer_place::{Place, insert_new};
use crate::named_cmds::{find_skin, find_subject};
use crate::smartselect_cmds::{apply, mode, with_doc_sampler};
use crate::{EngineError, Result, Session};

pub const SKIN: &str = "layer.newSkinCleanUp";
pub const LIGHT: &str = "layer.newLightLayer";
pub const LETTERS: &str = "select.letters";

/// Rows written at a time.
const BAND: i32 = 256;

// ---------------------------------------------------------------- Shared

fn bad(cmd: &str, msg: &str) -> EngineError {
    EngineError::BadParams { cmd: cmd.into(), msg: msg.into() }
}

/// A number in `lo..=hi`, or `default` when `key` is absent.
fn number(cmd: &str, p: &Value, key: &str, (lo, hi): (f64, f64), default: f64) -> Result<f32> {
    match p.get(key) {
        None | Some(Value::Null) => Ok(default as f32),
        Some(v) => v.as_f64().filter(|v| (lo..=hi).contains(v)).map(|v| v as f32).ok_or_else(|| bad(cmd, &format!("`{key}` is a number from {lo} to {hi}"))),
    }
}

/// The modes whose middle grey and colours these layers are made for.
fn layer_enabled(s: &Session) -> std::result::Result<(), String> {
    match s.active().ok_or("no document open")?.doc.mode {
        ColorMode::Rgb | ColorMode::Grayscale => Ok(()),
        _ => Err("this works on RGB and grayscale images; convert the image first".into()),
    }
}

/// The document as it looks up to the layer a new one goes above, and that layer.
fn seen(s: &Session, p: &Value) -> Result<(Document, Option<LayerId>)> {
    let st = s.active().ok_or(EngineError::NoDocument)?;
    let anchor = crate::commands::explicit_layer(s, p)?.or(st.active_layer);
    let doc = match anchor {
        Some(id) => beneath(&st.doc, id, false),
        None => (*st.doc).clone(),
    };
    Ok((doc, anchor))
}

/// The selection as coverage of the whole canvas.
fn selected(doc: &Document) -> Option<Region> {
    let area = doc.bounds();
    let coverage = mask_from_surface(Some(doc.selection.as_ref()?), area);
    Some(Region { bbox: area, mask: coverage.iter().map(|v| (v * 255.0).round() as u8).collect() })
}

/// Mean coverage of `region` over `step` × `step` squares of `area`.
fn shrink(region: &Region, area: Rect, step: usize) -> Vec<f32> {
    let (w, h) = ((area.width() as usize).div_ceil(step), (area.height() as usize).div_ceil(step));
    let mean = |cx: usize, cy: usize| {
        let (x0, y0) = (area.x0 + (cx * step) as i32, area.y0 + (cy * step) as i32);
        let (x1, y1) = ((x0 + step as i32).min(area.x1), (y0 + step as i32).min(area.y1));
        let sum: f32 = (y0..y1).flat_map(|y| (x0..x1).map(move |x| (x, y))).map(|(x, y)| region.at(x, y)).sum();
        sum / ((x1 - x0) * (y1 - y0)).max(1) as f32
    };
    (0..w * h).map(|i| mean(i % w, i / w)).collect()
}

/// A small picture laid over `area`, `step` pixels to each of its own.
struct Over<'a> {
    px: &'a [[f32; 3]],
    w: usize,
    area: Rect,
    step: usize,
}

impl Over<'_> {
    fn at(&self, x: i32, y: i32) -> [f32; 3] {
        let last = [self.w - 1, self.px.len() / self.w - 1];
        let cell = |v: i32, last: usize| {
            let v = ((v as f32 + 0.5) / self.step as f32 - 0.5).clamp(0.0, last as f32);
            (v as usize, (v as usize + 1).min(last), v.fract())
        };
        let ((x0, x1, tx), (y0, y1, ty)) = (cell(x - self.area.x0, last[0]), cell(y - self.area.y0, last[1]));
        let get = |x: usize, y: usize| self.px[y * self.w + x];
        let (a, b, c, d) = (get(x0, y0), get(x1, y0), get(x0, y1), get(x1, y1));
        [0, 1, 2].map(|k| (a[k] * (1.0 - tx) + b[k] * tx) * (1.0 - ty) + (c[k] * (1.0 - tx) + d[k] * tx) * ty)
    }
}

/// Fill `area` of a new layer's pixels, a band at a time. `paint` gets a band and its pixels, clear.
fn paint(doc: &Document, area: Rect, ctx: &JobCtx, (lo, hi): (f32, f32), mut paint: impl FnMut(Rect, &mut [[f32; 4]])) -> Result<Surface> {
    let format = doc.pixel_format();
    let mut surface = Surface::new(format);
    let n = surface.channels();
    let mut y = area.y0;
    while y < area.y1 {
        if ctx.cancelled() {
            return Err(EngineError::Cancelled);
        }
        ctx.progress(lo + (hi - lo) * (y - area.y0) as f32 / area.height() as f32, "Painting the layer");
        let band = Rect::new(area.x0, y, area.x1, (y + BAND).min(area.y1));
        let mut px = vec![[0.0f32; 4]; band.width() as usize * band.height() as usize];
        paint(band, &mut px);
        let mut data = vec![0.0f32; px.len() * n];
        for (p, out) in px.iter().zip(data.chunks_exact_mut(n)) {
            from_rgba_into(&format, *p, out);
        }
        surface.write_region(band, &data);
        y = band.y1;
    }
    surface.prune();
    Ok(surface)
}

/// The faces in `area`, in document pixels.
fn faces_in(smp: &dyn Sampler, area: Rect) -> Vec<Face> {
    let step = (area.width().max(area.height()) as usize).div_ceil(faces::MAX_SIDE).max(1);
    let img = smp.rgb_scaled(area, step);
    let px: Vec<[f32; 4]> = img.px.iter().map(|[r, g, b]| [*r, *g, *b, 1.0]).collect();
    let (x0, y0, s) = (area.x0 as f32, area.y0 as f32, step as f32);
    let place = |f: Face| Face {
        rect: [f.rect[0] * s + x0, f.rect[1] * s + y0, f.rect[2] * s, f.rect[3] * s],
        landmarks: f.landmarks.map(|[x, y]| [x * s + x0, y * s + y0]),
        ..f
    };
    faces::detect(&px, img.w, img.h, 0.5).unwrap_or_default().into_iter().map(place).collect()
}

// ---------------------------------------------------------------- Skin

/// Most pixels a patch of skin is worked on at.
const PATCH: f32 = 6.0e6;
/// Faces worked on at their own size; the skin of any others is done with the nearest.
const FACES: usize = 12;

/// Skin belonging to one face, and how wide that face is.
struct Patch {
    area: Rect,
    skin: Region,
    face: f32,
}

/// `skin` split between the faces in it: each pixel goes with the face nearest for its size.
fn patches(skin: Region, mut found: Vec<Face>) -> Vec<Patch> {
    let near = |f: &Face| {
        let [x, y, w, h] = f.rect;
        let (cx, cy) = (x + w / 2.0, y + h / 2.0);
        [(0.0, 0.0), (-0.2, 0.1), (0.2, 0.1), (0.0, -0.3)].iter().any(|(u, v)| skin.at((cx + u * w) as i32, (cy + v * h) as i32) > 0.5)
    };
    found.retain(near);
    found.sort_by(|a, b| b.rect[2].total_cmp(&a.rect[2]));
    found.truncate(FACES);
    if found.len() < 2 {
        // A hand or a back: as wide as a face would be about that much skin.
        let covered = skin.mask.iter().filter(|v| **v > 127).count() as f32;
        let face = found.first().map_or(0.7 * covered.sqrt(), |f| f.rect[2]);
        return vec![Patch { area: skin.bbox, skin, face }];
    }
    let w = skin.bbox.width() as usize;
    let owner = |x: i32, y: i32| {
        let far = |f: &Face| (x as f32 - f.rect[0] - f.rect[2] / 2.0).hypot(y as f32 - f.rect[1] - f.rect[3] / 2.0) / f.rect[2].max(1.0);
        found.iter().enumerate().min_by(|a, b| far(a.1).total_cmp(&far(b.1))).map_or(0, |(i, _)| i)
    };
    let mut masks = vec![vec![0u8; skin.mask.len()]; found.len()];
    for (i, v) in skin.mask.iter().enumerate().filter(|(_, v)| **v > 0) {
        masks[owner(skin.bbox.x0 + (i % w) as i32, skin.bbox.y0 + (i / w) as i32)][i] = *v;
    }
    let trimmed = masks.into_iter().map(|mask| photocraft_algo::segment::trim_region(Region { bbox: skin.bbox, mask }));
    trimmed.zip(&found).filter_map(|(skin, f)| skin.map(|skin| Patch { area: skin.bbox, skin, face: f.rect[2] })).collect()
}

fn new_skin(s: &mut Session, p: &Value) -> Result<Value> {
    let how = Clean { amount: number(SKIN, p, "amount", (0.0, 100.0), 60.0)? / 100.0, blemishes: p.get("blemishes").and_then(Value::as_bool).unwrap_or(true) };
    let name = p["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Skin Clean-Up").to_string();
    let finder = s.finder();
    if finder.is_none() && s.active().is_some_and(|d| d.doc.selection.is_none()) {
        return Err(EngineError::Other("finding skin needs the SAM 3 model, which isn't on this computer; select the skin first".into()));
    }
    let (doc, anchor) = seen(s, p)?;
    crate::jobs::run(
        s,
        "Skin Clean-Up",
        true,
        move |ctx| {
            with_doc_sampler(&doc, None, true, |smp, doc| {
                let within = selected(doc);
                let skin = match &finder {
                    Some(f) => find_skin(&**f, smp, doc.bounds(), ctx, (0.0, 0.6))?,
                    None => within.clone(),
                };
                let Some(mut skin) = skin else { return Ok(None) };
                if let Some(sel) = within.filter(|_| finder.is_some()) {
                    let (bbox, w) = (skin.bbox, skin.bbox.width() as usize);
                    for (i, v) in skin.mask.iter_mut().enumerate().filter(|(_, v)| **v > 0) {
                        *v = (f32::from(*v) * sel.at(bbox.x0 + (i % w) as i32, bbox.y0 + (i / w) as i32)).round() as u8;
                    }
                }
                let Some(skin) = photocraft_algo::segment::trim_region(skin) else { return Ok(None) };
                let area = skin.bbox;
                let mask = LayerMask { surface: photocraft_algo::matting::region_surface(&skin), ..LayerMask::hide_all() };
                let faces = faces_in(smp, doc.bounds());
                let patches = patches(skin, faces);
                let mut done = Vec::new();
                for (i, patch) in patches.iter().enumerate() {
                    let pixels = patch.area.width() as f32 * patch.area.height() as f32;
                    let step = ((patch.face / WORK).floor() as usize).max((pixels / PATCH).sqrt().ceil() as usize).max(1);
                    let img = smp.rgb_scaled(patch.area, step);
                    let cover = shrink(&patch.skin, patch.area, step);
                    let at = |i: usize| 0.6 + 0.25 * i as f32 / patches.len() as f32;
                    let change = ctx.stage(at(i), at(i + 1), "Evening out the skin", |ctl| clean(&img, &cover, patch.face / step as f32, how, ctl));
                    done.push((img.w, step, change.map_err(|_| EngineError::Cancelled)?));
                }
                let surface = paint(doc, area, ctx, (0.85, 1.0), |band, px| {
                    px.copy_from_slice(&smp.rgba(band));
                    for (patch, (w, step, change)) in patches.iter().zip(&done) {
                        let change = Over { px: change, w: *w, area: patch.area, step: *step };
                        let part = band.intersect(&patch.area);
                        for y in part.y0..part.y1 {
                            for x in part.x0..part.x1 {
                                if patch.skin.at(x, y) > 0.0 {
                                    let i = (y - band.y0) as usize * band.width() as usize + (x - band.x0) as usize;
                                    let c = change.at(x, y);
                                    for k in 0..3 {
                                        px[i][k] = (px[i][k] + c[k]).max(0.0);
                                    }
                                }
                            }
                        }
                    }
                })?;
                Ok(Some((surface, mask, area, patches.len())))
            })
        },
        move |s, made| {
            let Some((surface, mask, area, patches)) = made else { return Ok(json!({"found": false})) };
            let id = s.edit("Skin Clean-Up", |doc, active| {
                let mut layer = Layer::raster(name, doc.pixel_format());
                layer.content = LayerContent::Raster(surface);
                layer.mask = Some(mask);
                let id = insert_new(doc, anchor, layer, Place::Above);
                *active = Some(id);
                Ok(id)
            })?;
            Ok(json!({"found": true, "layer": id.0, "bounds": bounds(area), "people": patches}))
        },
    )
}

fn bounds(r: Rect) -> [i32; 4] {
    [r.x0, r.y0, r.width() as i32, r.height() as i32]
}

// ---------------------------------------------------------------- Light

/// The longest side the light is worked out at: it has no finer detail.
const LIGHT_SIDE: usize = 720;

fn new_light(s: &mut Session, p: &Value) -> Result<Value> {
    let lamp = Lamp {
        angle: number(LIGHT, p, "angle", (-360.0, 360.0), 135.0)?,
        elevation: number(LIGHT, p, "elevation", (-60.0, 90.0), 30.0)?,
        strength: number(LIGHT, p, "strength", (0.0, 100.0), 60.0)? / 100.0,
        warmth: number(LIGHT, p, "warmth", (-100.0, 100.0), 0.0)? / 100.0,
        dim: number(LIGHT, p, "dim", (0.0, 100.0), 0.0)? / 100.0,
    };
    let name = p["name"].as_str().filter(|n| !n.trim().is_empty()).unwrap_or("Light").to_string();
    let finder = s.finder().filter(|_| p.get("subject").and_then(Value::as_bool).unwrap_or(true));
    let (doc, anchor) = seen(s, p)?;
    crate::jobs::run(
        s,
        "New Light",
        true,
        move |ctx| {
            with_doc_sampler(&doc, None, true, |smp, doc| {
                let area = doc.bounds();
                let thing = match (selected(doc), &finder) {
                    (Some(sel), _) => Some(sel),
                    (None, Some(f)) => find_subject(&**f, smp, area, ctx, (0.0, 0.7))?,
                    (None, None) => None,
                };
                let step = (area.width().max(area.height()) as usize).div_ceil(LIGHT_SIDE).max(1);
                let (w, h) = ((area.width() as usize).div_ceil(step), (area.height() as usize).div_ceil(step));
                let cover = thing.as_ref().map_or_else(|| vec![1.0; w * h], |t| shrink(t, area, step));
                let to = |v: f32, from: i32| (v - from as f32) / step as f32;
                let small = |f: Face| Face {
                    rect: [to(f.rect[0], area.x0), to(f.rect[1], area.y0), f.rect[2] / step as f32, f.rect[3] / step as f32],
                    landmarks: f.landmarks.map(|[x, y]| [to(x, area.x0), to(y, area.y0)]),
                    ..f
                };
                let faces: Vec<Face> = faces_in(smp, area).into_iter().map(small).collect();
                let light = shine(&cover, w, h, &faces, lamp);
                // Without a subject or a face the light only falls off across the picture.
                let whole = if faces.is_empty() { 0.0 } else { 1.0 };
                let lay = |on: &[[f32; 3]], off: &[[f32; 3]], span| {
                    let (on, off) = (Over { px: on, w, area, step }, Over { px: off, w, area, step });
                    paint(doc, area, ctx, span, |band, px| {
                        for (i, p) in px.iter_mut().enumerate() {
                            let (x, y) = (band.x0 + (i % band.width() as usize) as i32, band.y0 + (i / band.width() as usize) as i32);
                            let share = thing.as_ref().map_or(whole, |t| t.at(x, y));
                            let (a, b) = (on.at(x, y), off.at(x, y));
                            let [r, g, b] = [0, 1, 2].map(|k| a[k] * share + b[k] * (1.0 - share));
                            *p = [r, g, b, 1.0];
                        }
                    })
                };
                let bright = lay(&light.thing.light, &light.around.light, (0.7, 0.85))?;
                let dark = lay(&light.thing.shade, &light.around.shade, (0.85, 1.0))?;
                Ok((dark, bright, thing.map(|t| t.bbox), faces.len()))
            })
        },
        move |s, (dark, bright, thing, faces)| {
            let id = s.edit("New Light", |doc, active| {
                let layer = |name: &str, blend, surface| {
                    let mut l = Layer::raster(name, doc.pixel_format());
                    l.content = LayerContent::Raster(surface);
                    l.blend = blend;
                    l
                };
                let mut group = Layer::group(name, vec![layer("Shade", BlendMode::Multiply, dark), layer("Light", BlendMode::SoftLight, bright)]);
                if let LayerContent::Group(g) = &mut group.content {
                    g.expanded = false;
                }
                let id = insert_new(doc, anchor, group, Place::Above);
                *active = Some(id);
                Ok(id)
            })?;
            Ok(json!({"layer": id.0, "subject": thing.map(bounds), "faces": faces}))
        },
    )
}

// ---------------------------------------------------------------- Letters

/// The most a row of letters is looked at, in pixels of height.
const ROW_HEIGHT: f32 = 96.0;

/// How to set `text` so it covers the letters, for `type.create` before it is turned by their angle.
fn typeset(found: &letters::Letters, text: &str, points: f32, ctl: &photocraft_raster::Interrupt) -> Result<Option<Value>> {
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    // The widest row says the most, where each row's words are known.
    let wide = |r: &[f32; 4]| r[2] - r[0];
    let (row, words) = if lines.len() == found.rows.len() {
        let widest = found.rows.iter().enumerate().max_by(|a, b| wide(a.1).total_cmp(&wide(b.1))).map_or(0, |(i, _)| i);
        (widest, lines.get(widest).copied().unwrap_or_default().to_string())
    } else if found.rows.len() == 1 {
        (0, lines.join(" "))
    } else {
        return Ok(None);
    };
    let Some((ink, width, height, scale)) = found.level(row, ROW_HEIGHT) else { return Ok(None) };
    let mut engine = photocraft_text::engine_like_shared();
    let words = match_words(&mut engine, &Words { ink: &ink, width, height }, &words, 5, ctl);
    let best = match words {
        Ok(found) => found,
        Err(photocraft_text::match_font::MatchFontError::Cancelled) => return Err(EngineError::Cancelled),
        Err(e) => return Err(EngineError::Other(e.to_string())),
    };
    let Some((m, at)) = best.first().zip(found.rows.get(row)) else { return Ok(None) };
    // From one row to the next: the rows' middles, which dots and tails move less than their edges.
    let middle = |r: &[f32; 4]| (r[1] + r[3]) / 2.0;
    let pitch = match (found.rows.first(), found.rows.last()) {
        (Some(a), Some(b)) if found.rows.len() > 1 => Some((middle(b) - middle(a)) / (found.rows.len() - 1) as f32),
        _ => None,
    };
    let baseline = at[1] + m.origin[1] * scale - pitch.unwrap_or(0.0) * row as f32;
    let variations: serde_json::Map<String, Value> = m.variations.iter().map(|v| (v.axis.clone(), json!(v.value))).collect();
    let mut set = json!({"font": m.family, "fontStyle": m.style, "size": m.size * scale * points, "tracking": m.tracking});
    if !variations.is_empty() {
        set["variations"] = Value::Object(variations);
    }
    if let Some(pitch) = pitch {
        set["leading"] = json!(pitch * points);
    }
    let [x, y] = found.center;
    let alternatives: Vec<String> = best.iter().skip(1).map(|m| format!("{} {}", m.family, m.style)).collect();
    Ok(Some(json!({"style": set, "left": x - found.size[0] / 2.0, "middle": x, "right": x + found.size[0] / 2.0, "baseline": y + baseline,
        "match": ((1.0 - m.score) * 100.0).max(0.0).round(), "alternatives": alternatives})))
}

fn select_letters(s: &mut Session, p: &Value) -> Result<Value> {
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let (doc, layer) = (d.doc.clone(), d.active_layer);
    let side = |i: usize| p["box"][i].as_f64().filter(|v| v.is_finite());
    let (Some(x), Some(y), Some(w), Some(h)) = (side(0), side(1), side(2), side(3)) else {
        return Err(bad(LETTERS, "`box` is [x, y, width, height]"));
    };
    let area = Rect::new(x.floor() as i32, y.floor() as i32, (x + w).ceil() as i32, (y + h).ceil() as i32).intersect(&doc.bounds());
    if area.is_empty() {
        return Err(bad(LETTERS, "`box` is outside the image"));
    }
    let all_layers = p.get("sampleAllLayers").and_then(Value::as_bool).unwrap_or(true);
    let m = mode(p, "replace");
    let text = p.get("text").and_then(Value::as_str).filter(|t| !t.trim().is_empty()).map(str::to_string);
    // Font sizes are in points of the document's resolution.
    let points = 72.0 / doc.resolution_dpi;
    crate::jobs::run(
        s,
        "Select Letters",
        true,
        move |ctx| {
            let found = with_doc_sampler(&doc, layer, all_layers, |smp, _| ctx.stage(0.0, 0.2, "Finding the letters", |ctl| letters::find(smp, area, ctl)))
                .map_err(|_| EngineError::Cancelled)?;
            let set = match (&found, &text) {
                (Some(f), Some(text)) => ctx.stage(0.2, 1.0, "Matching the font", |ctl| typeset(f, text, points, ctl))?,
                _ => None,
            };
            Ok((found, set))
        },
        move |s, (found, set)| {
            let mut out = apply(s, "Select Letters", found.as_ref().map(|f| &f.region), m)?;
            out["found"] = json!(found.is_some());
            if let Some(f) = found {
                let hex = |c: [f32; 3]| c.iter().fold(String::from("#"), |s, v| s + &format!("{:02x}", (v.clamp(0.0, 1.0) * 255.0).round() as u8));
                out["color"] = json!(hex(f.color));
                out["behind"] = json!(hex(f.behind));
                out["angle"] = json!(f.angle);
                out["center"] = json!(f.center);
                out["size"] = json!(f.size);
                out["lines"] = json!(f.rows.len());
                out["type"] = json!(set);
            }
            Ok(out)
        },
    )
}

pub fn specs() -> Vec<CommandSpec> {
    let spec = |id, label, params, enabled, run| CommandSpec { id, label, menu: &[], shortcut: None, params, enabled, run, journal: true };
    vec![
        spec(
            SKIN,
            "New Skin Clean-Up Layer",
            r##"{"amount":0..100=60,"blemishes":bool=true,"name":str="Skin Clean-Up","layer":id?} → {found, layer, bounds, people} (a layer above the active one with blotches evened out and blemishes filled on the skin that shows there; texture, moles, eyes, brows, mouths and beards stay; with a selection only the skin inside it; finds skin with the SAM 3 model on this computer and without it cleans the selection)"##,
            layer_enabled,
            new_skin,
        ),
        spec(
            LIGHT,
            "New Light Layer",
            r##"{"angle":-360..360=135,"elevation":-60..90=30,"strength":0..100=60,"warmth":-100..100=0,"dim":0..100=0,"subject":bool=true,"name":str="Light","layer":id?} → {layer, subject, faces} (a group with a layer of light and one of shade that light the selection or the subject from one side as if it were round; angle in degrees counter-clockwise from the right so 180 is the left and 90 above; elevation is how far in front of the picture the light is and below 0 it comes from behind; dim darkens what is around the subject; subject false lights the picture as a whole)"##,
            layer_enabled,
            new_light,
        ),
        spec(
            LETTERS,
            "Select Letters",
            r##"{"box":[x,y,w,h],"text":str?,"mode":"replace|add|subtract|intersect"="replace","sampleAllLayers":bool=true} → {selected, changed, found, bounds, color, behind, angle, center, size, lines, type:{style, left, middle, right, baseline, match, alternatives}} (selects the letters printed or painted inside the box; behind is the colour behind them; angle in degrees clockwise; center and size are of the box around them turned by angle; with text saying what the letters read type tells how type.create sets that text to cover them before it is turned about center)"##,
            |s| s.active().map(|_| ()).ok_or_else(|| "no document open".into()),
            select_letters,
        ),
    ]
}

#[cfg(test)]
mod tests;
