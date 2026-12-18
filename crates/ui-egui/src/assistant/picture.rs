//! The small pictures of the document a turn sends.

use std::borrow::Cow;

use base64::Engine as _;
use photocraft_assistant::{Picture, View};
use photocraft_compose::thumbnail;
use photocraft_doc::{Document, Layer, LayerContent, LayerId};
use photocraft_raster::Surface;

const QUALITY: u8 = 82;
/// The checkerboard behind transparent areas, so a cut-out looks like one.
const CHECK: usize = 12;
const CHECKS: [u8; 2] = [255, 214];
/// How much of a selected pixel's own colour shows through the tint.
const TINT: f32 = 0.5;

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
    let jpeg = photocraft_codecs::web::encode_jpeg_rgb8(image.width, image.height, &rgb, QUALITY, false, false, None, None, None, None)
        .map_err(|e| format!("the preview couldn't be made: {e}"))?;
    Ok(Picture { data: base64::engine::general_purpose::STANDARD.encode(jpeg), mime: "image/jpeg" })
}

/// `doc` with only layer `id`, what it holds and the groups around it showing.
fn alone(doc: &Document, id: LayerId) -> Result<Document, String> {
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
