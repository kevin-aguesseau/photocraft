//! The pixels of a generated picture: the area sent around a selection, the picture and mask sent,
//! and the result matched to the picture around it.
//!
//! Adapted from texjer's work in storytold/photocraft#10903: the placeholder over what is
//! replaced, and the colour matching. Pixels travel as 8-bit sRGB PNGs and come back into the
//! document's mode, depth and profile.

use craft_cms::{Builtin, Intent, Transform};
use photocraft_codecs::{self as codecs, ChannelLayout, Format, Image, SampleType as CodecSample};
use photocraft_color::{ColorMode, PixelFormat, SampleType};
use photocraft_doc::{Document, Layer, LayerContent, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;

use crate::{EngineError, Result};

/// Largest picture taken in, per side and in all.
const RESULT_SIDE: u32 = 8192;
const RESULT_PIXELS: u64 = 40_000_000;

/// What image models accept: sides in steps, the longest side, the fewest pixels, the longest shape.
const STEP: u32 = 16;
const LONGEST: u32 = 3840;
const FEWEST: u32 = 655_360;
const LONGEST_SHAPE: f64 = 2.9;

const RGBA8: PixelFormat = PixelFormat::new(ColorMode::Rgb, SampleType::U8, true);

fn other(e: impl std::fmt::Display) -> EngineError {
    EngineError::Other(e.to_string())
}

/// The area sent for a change within `selected`: the selection with some of the picture around it,
/// no longer or narrower than a model accepts where the canvas allows.
pub fn context_area(selected: Rect, canvas: Rect) -> Rect {
    let side = selected.width().max(selected.height());
    // The selection's own size on each side, so a pattern running through it can be read. Past
    // that size half is enough, and leaves the selection more of the pixels that come back.
    let margin = side.clamp(64, (side / 2).max(768)) as i32;
    let grown = |by_x: i32, by_y: i32| {
        Rect::new(selected.x0.saturating_sub(by_x), selected.y0.saturating_sub(by_y), selected.x1.saturating_add(by_x), selected.y1.saturating_add(by_y))
            .intersect(&canvas)
    };
    let r = grown(margin, margin);
    let short = (f64::from(r.width().max(r.height())) / LONGEST_SHAPE).ceil() as u32;
    let more = |have: u32| margin.saturating_add(short.saturating_sub(have) as i32);
    grown(more(r.width()), more(r.height()))
}

/// The part of `canvas` that `coverage` covers at all.
pub fn covered(coverage: &Surface, canvas: Rect) -> Option<Rect> {
    let (mut x0, mut x1, mut y0, mut y1) = (i32::MAX, i32::MIN, i32::MAX, i32::MIN);
    for y in canvas.y0..canvas.y1 {
        let row = coverage.read_region(Rect::new(canvas.x0, y, canvas.x1, y + 1));
        let some = |v: &f32| *v > 0.0;
        if let (Some(a), Some(b)) = (row.iter().position(some), row.iter().rposition(some)) {
            (x0, x1) = (x0.min(canvas.x0 + a as i32), x1.max(canvas.x0 + b as i32 + 1));
            (y0, y1) = (y0.min(y), y + 1);
        }
    }
    (x0 < x1).then(|| Rect::new(x0, y0, x1, y1))
}

/// The size to ask for: `area`'s shape at its own size, within what a model accepts and at most
/// about `budget` pixels. `None` when the area is too long and narrow.
pub fn request_size(area: Rect, budget: u32) -> Option<(u32, u32)> {
    let (w, h) = (f64::from(area.width()), f64::from(area.height()));
    if w < 1.0 || h < 1.0 || (w / h).max(h / w) > LONGEST_SHAPE + 0.05 {
        return None;
    }
    let pixels = (w * h).clamp(f64::from(FEWEST) * 1.05, f64::from(budget.max(FEWEST)) * 1.05);
    let scale = (pixels / (w * h)).sqrt().min(f64::from(LONGEST) / w.max(h));
    let side = |v: f64| ((v * scale / f64::from(STEP)).round() as u32 * STEP).clamp(STEP, LONGEST);
    Some((side(w), side(h)))
}

/// `doc` without what lies over the place above layer `under`: what a layer put there would be
/// painted over. With `and_it`, `under` itself is left out too.
pub fn beneath(doc: &Document, under: LayerId, and_it: bool) -> Document {
    fn hide(layers: &mut [Layer], under: LayerId, and_it: bool) -> bool {
        let Some(at) = layers.iter_mut().position(|l| {
            l.id == under
                || match &mut l.content {
                    LayerContent::Group(g) => hide(&mut g.children, under, and_it),
                    _ => false,
                }
        }) else {
            return false;
        };
        for l in layers.iter_mut().skip(at + 1) {
            l.visible = false;
        }
        if and_it && let Some(l) = layers.get_mut(at).filter(|l| l.id == under) {
            l.visible = false;
        }
        true
    }
    let mut doc = doc.clone();
    hide(&mut doc.layers, under, and_it);
    doc
}

/// The visible image over `area`, in 8-bit sRGB.
fn srgb_composite(doc: &Document, area: Rect) -> Result<Surface> {
    let mut surface = Surface::new(RGBA8);
    let mut data = Vec::new();
    photocraft_compose::render_bands(doc, area, 0, |band| -> Result<()> {
        data.clear();
        data.resize(band.px.len() * 4, 0.0);
        for (p, out) in band.px.iter().zip(data.as_chunks_mut::<4>().0.iter_mut()) {
            photocraft_raster::from_rgba_into(&RGBA8, *p, out);
        }
        surface.write_region(band.rect, &data);
        Ok(())
    })?;
    let t = Transform::new(&crate::color_cmds::composite_profile(doc), Builtin::Srgb.profile(), Intent::RelativeColorimetric, true).map_err(other)?;
    Ok(crate::color_cmds::convert_surface(&surface, ColorMode::Rgb, RGBA8, &t))
}

/// How much of each pixel outside `old` nothing covers yet, over `area`: what a larger canvas added.
pub fn uncovered(doc: &Document, area: Rect, old: Rect) -> Result<Surface> {
    let mut out = Surface::with_default(PixelFormat::GRAY8, &[0.0]);
    photocraft_compose::render_bands(doc, area, 0, |band| -> Result<()> {
        let w = band.rect.width().max(1) as usize;
        let open: Vec<f32> = band
            .px
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let (x, y) = (band.rect.x0 + (i % w) as i32, band.rect.y0 + (i / w) as i32);
                if x >= old.x0 && x < old.x1 && y >= old.y0 && y < old.y1 { 0.0 } else { 1.0 - p[3].clamp(0.0, 1.0) }
            })
            .collect();
        out.write_region(band.rect, &open);
        Ok(())
    })?;
    Ok(out)
}

/// sRGB pixels into the document's mode, depth and profile.
fn to_document(doc: &Document, s: &Surface) -> Result<Surface> {
    let fmt = PixelFormat::new(doc.mode, doc.depth, true);
    let t = Transform::new(Builtin::Srgb.profile(), &crate::color_cmds::document_profile(doc), Intent::RelativeColorimetric, true).map_err(other)?;
    let converted = crate::color_cmds::convert_surface(s, ColorMode::Rgb, fmt, &t);
    Ok(if converted.format() == fmt { converted } else { converted.convert(fmt) })
}

/// `area` of `s` scaled to `w`×`h`, at the origin.
fn scaled(s: &Surface, area: Rect, w: u32, h: u32) -> Surface {
    let whole = Rect::from_xywh(0, 0, area.width(), area.height());
    let mut local = Surface::new(s.format());
    local.write_region(whole, &s.read_region(area));
    if (w, h) == (area.width(), area.height()) {
        return local;
    }
    let sx = f64::from(w) / f64::from(area.width());
    let sy = f64::from(h) / f64::from(area.height());
    // Its edges repeat outward: fading there would show as a rim around the result.
    photocraft_algo::resample::resize_surface_in_canvas(&local, sx, sy, photocraft_algo::resample::Resample::Bicubic, whole)
}

fn png(px: Vec<u8>, w: u32, h: u32, layout: ChannelLayout) -> Result<Vec<u8>> {
    let img = Image::from_u8(w, h, layout, px).map_err(other)?;
    codecs::encode(&img, Format::Png, &Default::default()).map_err(other)
}

/// The least a brightness drift may be spread over, in pixels.
const ENOUGH: f64 = 16.0;
/// Largest mean difference (0..1) around the selection still treated as colour drift.
const MAX_DRIFT: f64 = 0.25;
/// Mean difference past which a pixel outside the selection counts as changed by the model, not
/// just relit.
const CHANGED: f32 = 0.25;
/// Difference in fine detail past which a pixel outside the selection counts as changed.
const DETAIL: f32 = 0.03;
/// Levels in the fitted tone curves.
const BINS: usize = 32;
/// Grey that transparent parts of the image are shown on when sent.
const HOLE: f32 = 128.0;
/// How bright the placeholder over the selection is, as a share of the colours around it. Dimmed,
/// it reads as a gap to fill, not as bright surroundings carrying on.
const PLACEHOLDER: f32 = 0.35;

/// What to have painted.
pub struct Scene<'a> {
    /// The document to show ([`beneath`] leaves out what will lie over the result).
    pub doc: &'a Document,
    pub area: Rect,
    /// What may change, in document coordinates; the whole area when `None`.
    pub coverage: Option<&'a Surface>,
    /// Keep what `coverage` covers from the model, so it can't paint it back.
    pub hidden: bool,
    pub size: (u32, u32),
}

/// What is sent, both PNGs of the scene's size, and what the result is matched with.
pub struct Prepared {
    pub image: Vec<u8>,
    /// Transparent where the picture may change.
    pub mask: Option<Vec<u8>>,
    pub reference: Reference,
}

/// What a result is matched against: the area as it was (RGB, 0..1) and how much of each pixel may
/// change, both at the size sent.
#[derive(Clone)]
pub struct Reference {
    original: Vec<f32>,
    coverage: Vec<f32>,
    w: u32,
    h: u32,
}

/// The picture and mask to send for `scene`.
pub fn prepare(scene: &Scene) -> Result<Prepared> {
    let Scene { doc, area, coverage, hidden, size: (w, h) } = *scene;
    let r = Rect::from_xywh(0, 0, w, h);
    let rgba = scaled(&srgb_composite(doc, area)?, area, w, h).to_interleaved(r);
    let covered: Vec<f32> = match coverage {
        Some(c) => scaled(c, area, w, h).read_region(r).into_iter().map(|v| if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }).collect(),
        None => vec![1.0; (w as usize).saturating_mul(h as usize)],
    };
    let mut original = Vec::with_capacity(covered.len() * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = f32::from(px[3]) / 255.0;
        // Transparent areas read as mid grey, not black.
        for &c in &px[..3] {
            original.push((f32::from(c) * a + HOLE * (1.0 - a)) / 255.0);
        }
    }
    if original.len() != covered.len() * 3 {
        return Err(other("the area around the selection couldn't be read"));
    }
    // Any pixel touched, even faintly along a soft edge, is replaced whole: none of what is being
    // replaced is sent. The mask keeps the soft edge.
    let fill = (hidden && coverage.is_some()).then(|| {
        let touched: Vec<f32> = covered.iter().map(|&m| if m > 0.0 { 1.0 } else { 0.0 }).collect();
        surroundings_fill(&original, &touched, w as usize, h as usize)
    });
    let byte = |v: f32| (v * 255.0).round().clamp(0.0, 255.0) as u8;
    let (mut image, mut mask) = (Vec::with_capacity(rgba.len()), Vec::with_capacity(rgba.len()));
    for (i, (&m, was)) in covered.iter().zip(original.as_chunks::<3>().0).enumerate() {
        let shown = match &fill {
            Some(f) if m > 0.0 => [0, 1, 2].map(|c| f[i * 3 + c] * PLACEHOLDER),
            _ => *was,
        };
        image.extend(shown.map(byte));
        image.push(255);
        mask.extend([byte(m), byte(m), byte(m), byte(1.0 - m)]);
    }
    Ok(Prepared {
        image: png(image, w, h, ChannelLayout::Rgba)?,
        mask: coverage.map(|_| png(mask, w, h, ChannelLayout::Rgba)).transpose()?,
        reference: Reference { original, coverage: covered, w, h },
    })
}

/// The mask for the new layer over `area`, as a grey PNG: `coverage` carried `reach` pixels outward
/// with a soft edge, so the join falls where the picture and the result agree.
pub fn layer_mask(coverage: &Surface, area: Rect, reach: f32) -> Result<Vec<u8>> {
    let (w, h) = (area.width() as usize, area.height() as usize);
    let mut m: Vec<f32> = coverage.read_region(area).into_iter().map(|v| v.clamp(0.0, 1.0)).collect();
    if reach >= 1.0 {
        let soft = photocraft_algo::selection::feather(&photocraft_algo::selection::expand(&m, w, h, reach), w, h, reach / 3.0);
        if soft.len() == m.len() {
            m = m.iter().zip(soft).map(|(a, b)| a.max(b)).collect();
        }
    }
    png(m.iter().map(|v| (v * 255.0).round() as u8).collect(), area.width(), area.height(), ChannelLayout::Gray)
}

/// Colours for the selected area taken from around it (RGB, 0..1, `w`×`h`), by push-pull: the
/// unselected pixels are averaged down a pyramid of halving sizes until every cell has some, then
/// the averages are brought back up with bilinear interpolation, each level keeping its own known
/// pixels. The result keeps the edge colours and turns smooth toward the middle, with no rings
/// or steps a model could read as shapes.
fn surroundings_fill(original: &[f32], coverage: &[f32], w: usize, h: usize) -> Vec<f32> {
    // Each level: (width, height, weight 0..1, colour).
    let mut levels: Vec<(usize, usize, Vec<f32>, Vec<f32>)> = vec![(w, h, coverage.iter().map(|c| 1.0 - c).collect(), original.to_vec())];
    while let Some((lw, lh, lwt, lc)) = levels.last()
        && (*lw > 1 || *lh > 1)
    {
        let (nw, nh) = (lw.div_ceil(2), lh.div_ceil(2));
        let (mut wt, mut col) = (vec![0.0f32; nw * nh], vec![0.0f32; nw * nh * 3]);
        for y in 0..nh {
            for x in 0..nw {
                let (mut sum, mut acc) = (0.0f32, [0.0f32; 3]);
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (sx, sy) = (2 * x + dx, 2 * y + dy);
                    if sx < *lw && sy < *lh {
                        let i = sy * lw + sx;
                        sum += lwt[i];
                        for c in 0..3 {
                            acc[c] += lwt[i] * lc[i * 3 + c];
                        }
                    }
                }
                let i = y * nw + x;
                if sum > 0.0 {
                    for c in 0..3 {
                        col[i * 3 + c] = acc[c] / sum;
                    }
                }
                wt[i] = sum.min(1.0);
            }
        }
        levels.push((nw, nh, wt, col));
    }
    // Bring the averages back up: unknown parts of each level take the level above, interpolated.
    for l in (0..levels.len() - 1).rev() {
        let (cw, ch, _, coarse) = levels[l + 1].clone();
        let (lw, lh, wt, col) = &mut levels[l];
        for y in 0..*lh {
            let fy = ((y as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (ch - 1) as f32);
            let (y0, ty) = (fy.floor() as usize, fy.fract());
            let y1 = (y0 + 1).min(ch - 1);
            for x in 0..*lw {
                let fx = ((x as f32 + 0.5) / 2.0 - 0.5).clamp(0.0, (cw - 1) as f32);
                let (x0, tx) = (fx.floor() as usize, fx.fract());
                let x1 = (x0 + 1).min(cw - 1);
                let i = y * *lw + x;
                for c in 0..3 {
                    let at = |xx: usize, yy: usize| coarse[(yy * cw + xx) * 3 + c];
                    let up = (at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx) * (1.0 - ty) + (at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx) * ty;
                    col[i * 3 + c] = wt[i] * col[i * 3 + c] + (1.0 - wt[i]) * up;
                }
            }
        }
    }
    levels.swap_remove(0).3
}

/// Box blur of a `w`×`h` plane with radius `r`, edges clamped.
fn box_blur(v: &mut [f32], w: usize, h: usize, r: usize) {
    let pass = |line: &mut [f32], tmp: &mut Vec<f32>| {
        let n = line.len();
        tmp.clear();
        tmp.extend_from_slice(line);
        let mut sum: f32 = (0..=r.min(n - 1)).map(|i| tmp[i]).sum();
        let mut count = r.min(n - 1) + 1;
        for i in 0..n {
            line[i] = sum / count as f32;
            if i + r + 1 < n {
                sum += tmp[i + r + 1];
                count += 1;
            }
            if i >= r {
                sum -= tmp[i - r];
                count -= 1;
            }
        }
    };
    let mut tmp = Vec::new();
    let mut col = vec![0.0; h];
    for row in v.chunks_mut(w) {
        pass(row, &mut tmp);
    }
    for x in 0..w {
        for y in 0..h {
            col[y] = v[y * w + x];
        }
        pass(&mut col, &mut tmp);
        for y in 0..h {
            v[y * w + x] = col[y];
        }
    }
}

/// Brightness of an RGBA or RGB pixel (0..1), Rec. 709 weights.
fn luma(p: &[f32]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// A tone curve taking brightness `from` to brightness `to`, fitted over the pixels with weight
/// `wt`: the mean change at each of [`BINS`] levels, so a model that lifts the shadows and leaves
/// the highlights is undone level by level. Levels without enough samples take their neighbours'
/// change; the curve never turns downward.
fn fit_curve(from: &[f32], to: &[f32], wt: &[f32]) -> [f32; BINS] {
    let (mut n, mut d) = ([0.0f64; BINS], [0.0f64; BINS]);
    for (i, &o) in wt.iter().enumerate() {
        let x = from[i].clamp(0.0, 1.0);
        let b = ((x * BINS as f32) as usize).min(BINS - 1);
        n[b] += f64::from(o);
        d[b] += f64::from(o) * f64::from(to[i] - x);
    }
    let known: Vec<usize> = (0..BINS).filter(|&b| n[b] >= 32.0).collect();
    let at = |k: usize| (d[k] / n[k]) as f32;
    let mut curve = [0.0f32; BINS];
    for (b, v) in curve.iter_mut().enumerate() {
        *v = match (known.iter().rev().find(|&&k| k <= b), known.iter().find(|&&k| k >= b)) {
            (Some(&lo), Some(&hi)) if lo != hi => at(lo) + (at(hi) - at(lo)) * (b - lo) as f32 / (hi - lo) as f32,
            (Some(&k), _) | (None, Some(&k)) => at(k),
            (None, None) => 0.0,
        };
    }
    // Rising: each level's output at least the one below it.
    for b in 1..BINS {
        curve[b] = curve[b].max(curve[b - 1] - 1.0 / BINS as f32);
    }
    curve
}

/// `v` through a curve from [`fit_curve`] (the change at each level's centre, interpolated).
fn apply_curve(curve: &[f32; BINS], v: f32) -> f32 {
    let t = (v.clamp(0.0, 1.0) * BINS as f32 - 0.5).clamp(0.0, (BINS - 1) as f32);
    let (b, f) = (t as usize, t.fract());
    v + curve[b] + (curve[(b + 1).min(BINS - 1)] - curve[b]) * f
}

/// An RGBA pixel's brightness moved along `curve`, its hue and saturation kept: scaled while
/// bright enough to scale, shifted near black.
fn tone(curve: &[f32; BINS], p: &mut [f32]) {
    let y = luma(p);
    let target = apply_curve(curve, y);
    for v in &mut p[..3] {
        *v = if y > 0.05 { *v * (target / y) } else { *v + (target - y) };
    }
}

/// Whether a result's colours were matched to the picture around it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Joined {
    Matched,
    /// Too little of the area is meant to stay as it was to tell.
    NothingToMatch,
    /// What should have stayed differs by more than colour drift explains (reframed, restyled),
    /// so the result was left as it came.
    TooDifferent,
}

/// How much each pixel should have stayed as it was. A soft edge is open to change too: a shadow
/// painted there is not drift. Only when nothing else is left does its faint part count.
fn kept(coverage: &[f32]) -> Vec<f32> {
    let clear: Vec<f32> = coverage.iter().map(|&c| if c > 0.0 { 0.0 } else { 1.0 }).collect();
    if clear.iter().map(|&o| f64::from(o)).sum::<f64>() >= ENOUGH { clear } else { coverage.iter().map(|c| 1.0 - c.clamp(0.0, 1.0)).collect() }
}

/// The mean difference (0..1) between `px` (RGBA at the reference size) and the original outside
/// the selection, weighted by how far outside each pixel is; `None` when too little is outside.
fn outside_drift(px: &[f32], r: &Reference) -> Option<f64> {
    let n = (r.w as usize).saturating_mul(r.h as usize);
    if px.len() != n * 4 || r.original.len() != n * 3 || r.coverage.len() != n {
        return None;
    }
    let kept = kept(&r.coverage);
    let outside = |i: usize| f64::from(kept[i]);
    let weight: f64 = (0..n).map(outside).sum();
    if weight < ENOUGH {
        return None;
    }
    let diff: f64 = (0..n).map(|i| outside(i) * (0..3).map(|c| f64::from((px[i * 4 + c] - r.original[i * 3 + c]).abs())).sum::<f64>()).sum();
    Some(diff / (weight * 3.0))
}

/// Take out the colour drift a model adds when it redraws the whole image, so the fill meets the
/// photo around it without a seam. Everything outside the selection should have come back
/// unchanged; comparing it with the original measures the drift. First a tone curve on brightness
/// (models relight: shadows lifted, highlights kept), hue untouched, fitted again without the pixels the model
/// actually changed (an object it moved), then
/// what is left at the edge carried smoothly inward by push-pull. `px` is RGBA (0..1) at the reference size. Says whether it ran.
fn match_surroundings(px: &mut [f32], r: &Reference) -> Joined {
    let (w, h) = (r.w as usize, r.h as usize);
    let mut outside = kept(&r.coverage);
    let Some(drift) = outside_drift(px, r) else { return Joined::NothingToMatch };
    // A result that doesn't resemble the original around the selection (reframed, restyled) is
    // left alone rather than forced onto it.
    if drift > MAX_DRIFT {
        return Joined::TooDifferent;
    }
    let target: Vec<f32> = r.original.as_chunks::<3>().0.iter().map(|p| luma(p)).collect();
    let fit = |px: &[f32], wt: &[f32]| fit_curve(&px.as_chunks::<4>().0.iter().map(|p| luma(p)).collect::<Vec<_>>(), &target, wt);
    // What the model changed rather than relit: different detail (an edge moved, an object
    // redrawn), or a different colour by far more than relighting explains.
    let first = fit(px, &outside);
    let detail = |mut v: Vec<f32>| {
        let mut smooth = v.clone();
        box_blur(&mut smooth, w, h, 2);
        box_blur(&mut smooth, w, h, 2);
        v.iter_mut().zip(&smooth).for_each(|(a, b)| *a -= b);
        v
    };
    let (got, want) = (detail(px.as_chunks::<4>().0.iter().map(|p| luma(p)).collect()), detail(target.clone()));
    let mut differs: Vec<f32> = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).collect();
    box_blur(&mut differs, w, h, 4);
    for (i, p) in px.as_chunks::<4>().0.iter().enumerate() {
        let mut q = *p;
        tone(&first, &mut q);
        let far = (0..3).map(|c| (q[c] - r.original[i * 3 + c]).abs()).sum::<f32>() / 3.0 > CHANGED;
        if outside[i] > 0.0 && (far || differs[i] > DETAIL) {
            outside[i] = 0.0;
        }
    }
    let curve = if outside.iter().map(|&o| f64::from(o)).sum::<f64>() >= ENOUGH { fit(px, &outside) } else { first };
    for p in px.as_chunks_mut::<4>().0 {
        tone(&curve, p);
    }
    // What the curve leaves, known only where the result kept the original, spread over the rest.
    let residual: Vec<f32> = (0..w * h).flat_map(|i| [0, 1, 2].map(|c| if outside[i] > 0.0 { r.original[i * 3 + c] - px[i * 4 + c] } else { 0.0 })).collect();
    let unknown: Vec<f32> = outside.iter().map(|o| 1.0 - o).collect();
    let spread = surroundings_fill(&residual, &unknown, w, h);
    for i in 0..w * h {
        for c in 0..3 {
            let v = &mut px[i * 4 + c];
            if r.coverage[i] > 0.0 {
                *v += spread[i * 3 + c];
            }
            *v = v.clamp(0.0, 1.0);
        }
    }
    Joined::Matched
}

/// A picture that came back, at the size sent and matched to what is around it when `matching`, as PNG.
pub fn finish(bytes: &[u8], reference: &Reference, matching: bool) -> Result<(Vec<u8>, Joined)> {
    let (got, full) = decode(bytes)?;
    let (w, h) = (reference.w, reference.h);
    let shape = |w: u32, h: u32| (f64::from(w.max(1)) / f64::from(h.max(1))).ln();
    // More than a model's rounding of its sides.
    if (shape(full.width(), full.height()) - shape(w, h)).abs() > 0.02 {
        return Err(other(format!(
            "the picture came back {}×{}, another shape than the {w}×{h} asked for, so it wouldn't line up",
            full.width(),
            full.height()
        )));
    }
    let r = Rect::from_xywh(0, 0, w, h);
    let mut px = scaled(&got, full, w, h).read_region(r);
    let joined = if matching { match_surroundings(&mut px, reference) } else { Joined::NothingToMatch };
    Ok((png(px.iter().map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8).collect(), w, h, ChannelLayout::Rgba)?, joined))
}

/// A picture over `area`, in the document's mode, depth and profile.
pub(super) fn variation(doc: &Document, bytes: &[u8], area: Rect) -> Result<Surface> {
    let (got, full) = decode(bytes)?;
    let fitted = scaled(&got, full, area.width(), area.height());
    let mut placed = Surface::new(fitted.format());
    placed.write_region(area, &fitted.read_region(Rect::from_xywh(0, 0, area.width(), area.height())));
    to_document(doc, &placed)
}

/// A grey picture over `area` as a layer mask that hides the rest.
pub(super) fn mask(bytes: &[u8], area: Rect) -> Result<photocraft_doc::LayerMask> {
    let (got, full) = decode(bytes)?;
    let fitted = scaled(&got, full, area.width(), area.height());
    let grey: Vec<f32> = fitted.read_region(Rect::from_xywh(0, 0, area.width(), area.height())).as_chunks::<4>().0.iter().map(|p| p[0]).collect();
    let mut mask = photocraft_doc::LayerMask::hide_all();
    mask.surface.write_region(area, &grey);
    Ok(mask)
}

/// A PNG, JPEG or WebP as 8-bit sRGB, with its size.
fn decode(bytes: &[u8]) -> Result<(Surface, Rect)> {
    let unreadable = "that isn't a picture PhotoCraft can read";
    let opts = codecs::DecodeOptions {
        limits: codecs::Limits { max_width: RESULT_SIDE, max_height: RESULT_SIDE, max_pixels: RESULT_PIXELS, max_alloc: 512 * 1024 * 1024 },
        keep_orientation: false,
    };
    let format = codecs::detect(bytes).filter(|f| matches!(f, Format::Png | Format::Jpeg | Format::WebP)).ok_or_else(|| other(unreadable))?;
    let img = codecs::decode_as_with(format, bytes, &opts).map_err(|e| other(format!("{unreadable} ({e})")))?.convert(ChannelLayout::Rgba, CodecSample::U8);
    let r = Rect::from_xywh(0, 0, img.width(), img.height());
    if r.is_empty() {
        return Err(other(unreadable));
    }
    let mut s = Surface::new(RGBA8);
    s.write_interleaved(r, img.data());
    Ok((s, r))
}
