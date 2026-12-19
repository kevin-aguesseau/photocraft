//! The pictures a turn sends: small ones of the document, and ones to take something from.

use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use egui::ColorImage;
use photocraft_assistant::{Mark, Picture, View};
use photocraft_codecs::{ChannelLayout, Format, Image};
use photocraft_compose::thumbnail;
use photocraft_doc::{Document, Layer, LayerContent, LayerId};
use photocraft_raster::{Rgba8Image, Surface};

const QUALITY: u8 = 82;
/// The checkerboard behind transparent areas, so a cut-out looks like one.
const CHECK: usize = 12;
const CHECKS: [u8; 2] = [255, 214];
/// How much of a selected pixel's own colour shows through the tint.
const TINT: f32 = 0.5;

/// Longest side of a picture to take something from.
const REFERENCE: u32 = 1536;
/// Longest side a document is rendered at to cut one of its layers out.
const CUT_FROM: u32 = 4096;

/// `view` of `doc` as a JPEG no larger than `max_side`.
pub(super) fn render(doc: &Document, view: View, max_side: u32) -> Result<Picture, String> {
    let doc = match view {
        View::Layer(id) => Cow::Owned(alone(doc, LayerId(id))?),
        View::Image | View::Selection => Cow::Borrowed(doc),
    };
    // Duotone documents show through their inks.
    let doc = photocraft_engine::mode_cmds::display_document(&doc).map_or(doc, Cow::Owned);
    let image = thumbnail(&doc, max_side);
    let width = image.width.max(1) as usize;
    let mut rgb = on_checks(&image.pixels, width);
    if view == View::Selection {
        let selection = doc.selection.as_ref().ok_or("nothing is selected")?;
        tint(&mut rgb, width, selection, [doc.size.width, doc.size.height]);
    }
    jpeg(image.width, image.height, &rgb)
}

/// `doc` with `marks` drawn over it, as a JPEG no larger than `max_side`.
pub(super) fn marked(doc: &Document, marks: &[Mark], max_side: u32) -> Result<Picture, String> {
    let shown = photocraft_engine::mode_cmds::display_document(doc).map_or(Cow::Borrowed(doc), Cow::Owned);
    let image = thumbnail(&shown, max_side);
    let mut rgb = on_checks(&image.pixels, image.width.max(1) as usize);
    let canvas = [0.0, 0.0, f64::from(doc.size.width), f64::from(doc.size.height)];
    for (pixel, line) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(super::marked::lines(marks, canvas, (image.width, image.height)).as_chunks::<4>().0) {
        let a = u32::from(line[3]);
        for (c, l) in pixel.iter_mut().zip(line) {
            *c = ((u32::from(*l) * a + u32::from(*c) * (255 - a)) / 255) as u8;
        }
    }
    jpeg(image.width, image.height, &rgb)
}

fn jpeg(width: u32, height: u32, rgb: &[u8]) -> Result<Picture, String> {
    let jpeg = photocraft_codecs::web::encode_jpeg_rgb8(width, height, rgb, QUALITY, false, false, None, None, None, None)
        .map_err(|e| format!("the preview couldn't be made: {e}"))?;
    Ok(Picture { data: STANDARD.encode(jpeg), mime: "image/jpeg" })
}

/// One layer cut out on its own, to take something from.
pub(super) fn reference(doc: &Document, layer: LayerId) -> Result<Picture, String> {
    encoded(&pixels(doc, Some(layer))?)
}

/// `doc`, or one of its layers without the empty part around it, no larger than a reference.
pub(super) fn pixels(doc: &Document, layer: Option<LayerId>) -> Result<Rgba8Image, String> {
    let render = |doc: &Document, side: u32| {
        let shown = photocraft_engine::mode_cmds::display_document(doc);
        thumbnail(shown.as_ref().unwrap_or(doc), side)
    };
    let Some(id) = layer else { return Ok(render(doc, REFERENCE)) };
    let doc = alone(doc, id)?;
    let small = render(&doc, REFERENCE);
    let part = filled(&small).ok_or("that layer is empty")?;
    // A small layer on a large canvas is worth rendering larger.
    let more = f64::from(REFERENCE) / f64::from(part[2].max(part[3]).max(1));
    let side = (f64::from(small.width.max(small.height)) * more).min(f64::from(CUT_FROM)) as u32;
    let large = render(&doc, side);
    let [x, y, w, h] = filled(&large).ok_or("that layer is empty")?;
    let stride = large.width as usize * 4;
    let rows = large.pixels.chunks_exact(stride.max(4)).skip(y as usize).take(h as usize);
    Ok(Rgba8Image { width: w, height: h, pixels: rows.flat_map(|row| row.iter().skip(x as usize * 4).take(w as usize * 4)).copied().collect() })
}

/// Left, top, width and height of what isn't transparent.
fn filled(image: &Rgba8Image) -> Option<[u32; 4]> {
    let width = image.width.max(1) as usize;
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, _) in image.pixels.as_chunks::<4>().0.iter().enumerate().filter(|(_, p)| p[3] > 0) {
        let (x, y) = (i % width, i / width);
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
    }
    (x1 > 0).then(|| [x0, y0, x1 - x0, y1 - y0].map(|v| v as u32))
}

/// As it is sent: a JPEG, or a PNG when some of it is transparent.
pub(super) fn encoded(image: &Rgba8Image) -> Result<Picture, String> {
    let pixels = image.pixels.as_chunks::<4>().0;
    if pixels.iter().all(|p| p[3] == 255) {
        let rgb: Vec<u8> = pixels.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        return jpeg(image.width, image.height, &rgb);
    }
    Ok(Picture { data: STANDARD.encode(png(image.width, image.height, image.pixels.clone())?), mime: "image/png" })
}

pub(super) fn png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>, String> {
    let image = Image::from_u8(width, height, ChannelLayout::Rgba, rgba).map_err(|e| e.to_string())?;
    photocraft_codecs::encode(&image, Format::Png, &Default::default()).map_err(|e| e.to_string())
}

/// `image` no larger than `side`, for the panel.
pub(super) fn shrunk(image: &Rgba8Image, side: u32) -> ColorImage {
    let (w, h) = (image.width.max(1), image.height.max(1));
    let by = (f64::from(w.max(h)) / f64::from(side)).max(1.0);
    let size = [w, h].map(|v| ((f64::from(v) / by).round() as usize).max(1));
    let pixels = image.pixels.as_chunks::<4>().0;
    let mut out = Vec::with_capacity(size[0] * size[1] * 4);
    for y in 0..size[1] {
        for x in 0..size[0] {
            let span = |i: usize, of: u32| (i as f64 * by) as usize..(((i + 1) as f64 * by) as usize).min(of as usize).max((i as f64 * by) as usize + 1);
            let (mut sum, mut count) = ([0u32; 4], 0);
            for p in span(y, h).flat_map(|py| span(x, w).map(move |px| py * w as usize + px)).filter_map(|i| pixels.get(i)) {
                let a = u32::from(p[3]);
                sum = [sum[0] + u32::from(p[0]) * a, sum[1] + u32::from(p[1]) * a, sum[2] + u32::from(p[2]) * a, sum[3] + a];
                count += 1;
            }
            let a = sum[3].max(1);
            out.extend([sum[0] / a, sum[1] / a, sum[2] / a, sum[3] / count.max(1)].map(|v| v as u8));
        }
    }
    ColorImage::from_rgba_unmultiplied(size, &out)
}

/// `doc` with only layer `id`, what it holds and the groups around it showing.
pub(super) fn alone(doc: &Document, id: LayerId) -> Result<Document, String> {
    let mut doc = doc.clone();
    if show_only(&mut doc.layers, id) { Ok(doc) } else { Err(format!("there is no layer {}", id.0)) }
}

fn show_only(layers: &mut [Layer], id: LayerId) -> bool {
    let mut found = false;
    for layer in layers {
        let here = layer.id == id
            || match &mut layer.content {
                LayerContent::Group(group) => show_only(&mut group.children, id),
                _ => false,
            };
        layer.visible = here;
        // Clipped to a layer that is hidden now, it would not show.
        layer.clipped &= !here;
        found |= here;
    }
    found
}

fn on_checks(rgba: &[u8], width: usize) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .flat_map(|(i, p)| {
            let back = CHECKS[(i % width / CHECK + i / width / CHECK) % 2];
            let a = u32::from(p[3]);
            [p[0], p[1], p[2]].map(|c| ((u32::from(c) * a + u32::from(back) * (255 - a)) / 255) as u8)
        })
        .collect()
}

/// Tint what is selected red, by how much it is selected.
fn tint(rgb: &mut [u8], width: usize, selection: &Surface, [w, h]: [u32; 2]) {
    let height = (rgb.len() / 3 / width).max(1);
    for (i, p) in rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
        let at = |n: usize, of: usize, full: u32| ((n as f64 + 0.5) / of as f64 * f64::from(full)) as i32;
        let selected = selection.sample_channel(at(i % width, width, w), at(i / width, height, h), 0) * (1.0 - TINT);
        for (c, red) in p.iter_mut().zip([255.0, 0.0, 0.0]) {
            *c = (f32::from(*c) * (1.0 - selected) + red * selected).round() as u8;
        }
    }
}
