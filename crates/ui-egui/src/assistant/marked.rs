//! The pixels of what the person drew: the lines as the models see them, and the part of the image
//! they are about.

use photocraft_algo::selection::{expand, feather, polygon};
use photocraft_assistant::Mark;
use photocraft_color::PixelFormat;
use photocraft_doc::{Document, LayerId};
use photocraft_geom::Rect;
use photocraft_raster::Surface;

use super::{picture, sketch};

/// Longest side of the grid areas are worked out on; they are soft, so no more is needed.
const GRID: u32 = 1024;
/// How far past a loop the change may reach, as a share of the loop's size.
const AROUND_LOOP: f64 = 0.15;
/// The same for a line or an arrow: what it points at lies beside it.
const AROUND_LINE: f64 = 0.3;
/// The same for a layer blended in, whose shadow needs room.
const AROUND_LAYER: f64 = 0.25;
/// The least room, as a share of the image's longer side.
const LEAST: f64 = 0.02;
/// How much of the room is the soft edge.
const SOFT: f32 = 0.4;

/// How much of each pixel of a `w`×`h` picture a line of radius `r` through `points` covers.
fn line(points: &[[f64; 2]], r: f64, (w, h): (u32, u32), mut cover: impl FnMut(usize, f64)) {
    let ends = |i: usize| points.get(i + 1).or(points.get(i));
    for (i, a) in points.iter().enumerate().take(points.len().saturating_sub(1).max(1)) {
        let Some(b) = ends(i) else { continue };
        let span = |k: usize, of: u32| {
            let low = (a[k].min(b[k]) - r - 1.0).max(0.0) as usize;
            low..((a[k].max(b[k]) + r + 2.0).max(0.0) as usize).min(of as usize)
        };
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length = (dx * dx + dy * dy).max(f64::EPSILON);
        for y in span(1, h) {
            for x in span(0, w) {
                let (px, py) = (x as f64 + 0.5 - a[0], y as f64 + 0.5 - a[1]);
                let t = ((px * dx + py * dy) / length).clamp(0.0, 1.0);
                let away = (px - t * dx).hypot(py - t * dy);
                if away < r + 0.5 {
                    cover(y * w as usize + x, (r + 0.5 - away).min(1.0));
                }
            }
        }
    }
}

/// `points` from document pixels to a picture of `size` that shows `area` (left, top, width, height).
fn onto(points: &[[f64; 2]], area: [f64; 4], size: (u32, u32)) -> Vec<[f64; 2]> {
    let (sx, sy) = (f64::from(size.0) / area[2].max(1.0), f64::from(size.1) / area[3].max(1.0));
    points.iter().map(|p| [(p[0] - area[0]) * sx, (p[1] - area[1]) * sy]).collect()
}

/// The lines over `area`, as RGBA pixels of `size`, transparent elsewhere.
pub(super) fn lines(marks: &[Mark], area: [f64; 4], size: (u32, u32)) -> Vec<u8> {
    let mut out = vec![0u8; size.0 as usize * size.1 as usize * 4];
    // Wide enough to be seen at the size it is sent.
    let r = sketch::width(f64::from(size.0.max(size.1))).max(3.0) / 2.0;
    for mark in marks {
        let [red, green, blue] = mark.ink.rgb();
        let pixels = out.as_chunks_mut::<4>().0;
        line(&onto(&mark.points, area, size), r, size, |i, cover| {
            if let Some(p) = pixels.get_mut(i) {
                let a = ((cover * 255.0) as u8).max(p[3]);
                *p = [red, green, blue, a];
            }
        });
    }
    out
}

fn grid(doc: &Document) -> (u32, u32) {
    photocraft_compose::thumbnail_size(doc, GRID)
}

/// `mask` carried outward by `reach` with a soft edge, all in grid cells.
fn grown(mask: &[f32], (w, h): (u32, u32), reach: f32) -> Vec<f32> {
    let (w, h) = (w as usize, h as usize);
    let soft = feather(&expand(mask, w, h, reach * (1.0 - SOFT)), w, h, reach * SOFT / 2.0);
    mask.iter().zip(&soft).map(|(a, b)| a.max(*b)).collect()
}

/// What `marks` go around or touch, with room.
pub(super) fn area(doc: &Document, marks: &[Mark]) -> Surface {
    let size = grid(doc);
    let canvas = [0.0, 0.0, f64::from(doc.size.width), f64::from(doc.size.height)];
    let mut all = vec![0.0f32; size.0 as usize * size.1 as usize];
    for mark in marks {
        let points = onto(&mark.points, canvas, size);
        let Some([_, _, w, h]) = (Mark { ink: mark.ink, points: points.clone() }).bounds() else { continue };
        let share = if mark.is_loop() { AROUND_LOOP } else { AROUND_LINE };
        let mut one = if mark.is_loop() {
            let outline: Vec<(f32, f32)> = points.iter().map(|p| (p[0] as f32, p[1] as f32)).collect();
            polygon(&outline, Rect::from_xywh(0, 0, size.0, size.1), true)
        } else {
            vec![0.0; all.len()]
        };
        line(&points, 1.0, size, |i, cover| {
            if let Some(v) = one.get_mut(i) {
                *v = v.max(cover as f32);
            }
        });
        let reach = (w.max(h) * share).max(LEAST * f64::from(size.0.max(size.1)));
        for (v, g) in all.iter_mut().zip(grown(&one, size, reach as f32)) {
            *v = v.max(g);
        }
    }
    spread(&all, size, doc)
}

/// What layer `id` covers, with room for its shadow.
pub(super) fn around(doc: &Document, id: LayerId) -> Result<Surface, String> {
    let shown = photocraft_compose::thumbnail(&picture::alone(doc, id)?, GRID);
    let size = (shown.width, shown.height);
    let mask: Vec<f32> = shown.pixels.as_chunks::<4>().0.iter().map(|p| f32::from(p[3]) / 255.0).collect();
    let width = size.0.max(1) as usize;
    let covered = mask.iter().enumerate().filter(|(_, v)| **v > 0.0).map(|(i, _)| [i % width, i / width]);
    let (low, high) = covered.fold(([usize::MAX; 2], [0; 2]), |(l, h), p| ([l[0].min(p[0]), l[1].min(p[1])], [h[0].max(p[0] + 1), h[1].max(p[1] + 1)]));
    if high[0] == 0 {
        return Err("that layer is empty".into());
    }
    let side = (high[0] - low[0]).max(high[1] - low[1]) as f64;
    let reach = (side * AROUND_LAYER).max(LEAST * f64::from(size.0.max(size.1)));
    Ok(spread(&grown(&mask, size, reach as f32), size, doc))
}

/// `mask` from the grid to the size of `doc`.
fn spread(mask: &[f32], (w, h): (u32, u32), doc: &Document) -> Surface {
    let mut out = Surface::with_default(PixelFormat::GRAY8, &[0.0]);
    let (dw, dh) = (doc.size.width, doc.size.height);
    let at = |x: usize, y: usize| mask.get(y * w as usize + x).copied().unwrap_or(0.0);
    // The two cells a pixel lies between, and how far along.
    let between = |i: u32, of: u32, cells: u32| {
        let v = ((f64::from(i) + 0.5) * f64::from(cells) / f64::from(of.max(1)) - 0.5).clamp(0.0, f64::from(cells.saturating_sub(1)));
        (v as usize, (v as usize + 1).min(cells.saturating_sub(1) as usize), v.fract() as f32)
    };
    let columns: Vec<_> = (0..dw).map(|x| between(x, dw, w)).collect();
    const BAND: u32 = 256;
    for top in (0..dh).step_by(BAND as usize) {
        let rows = top..(top + BAND).min(dh);
        let band = Rect::from_xywh(0, top as i32, dw, rows.end - rows.start);
        let mut values = Vec::with_capacity(dw as usize * BAND as usize);
        for y in rows {
            let (y0, y1, ty) = between(y, dh, h);
            values.extend(columns.iter().map(|&(x0, x1, tx)| {
                let row = |y: usize| at(x0, y) * (1.0 - tx) + at(x1, y) * tx;
                row(y0) * (1.0 - ty) + row(y1) * ty
            }));
        }
        if values.iter().any(|v| *v > 0.0) {
            out.write_region(band, &values);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_assistant::Ink;

    fn doc(w: u32, h: u32) -> Document {
        let mut s = photocraft_engine::Session::new();
        s.execute("file.new", serde_json::json!({"width": w, "height": h})).unwrap();
        s.active().unwrap().doc.as_ref().clone()
    }

    #[test]
    fn a_loop_opens_what_it_goes_around_and_an_arrow_what_lies_along_it() {
        let doc = doc(3000, 2000);
        let round = (0..=40).map(|i| (f64::from(i) * 0.157).sin_cos()).map(|(s, c)| [800.0 + 300.0 * c, 900.0 + 300.0 * s]).collect();
        let arrow = vec![[2000.0, 400.0], [2600.0, 400.0]];
        let area = area(&doc, &[Mark { ink: Ink::Red, points: round }, Mark { ink: Ink::Blue, points: arrow }]);
        let open = |x: i32, y: i32| area.sample_channel(x, y, 0);
        for (x, y) in [(800, 900), (1095, 900), (2300, 400), (2300, 450)] {
            assert!(open(x, y) > 0.95, "{x},{y}: {}", open(x, y));
        }
        for (x, y) in [(1400, 900), (2300, 1000), (10, 10), (2990, 1990)] {
            assert!(open(x, y) < 0.01, "{x},{y}: {}", open(x, y));
        }
    }

    #[test]
    fn lines_land_where_they_were_drawn_and_the_rest_stays_clear() {
        let mark = Mark { ink: Ink::Green, points: vec![[150.0, 100.0], [250.0, 100.0]] };
        let px = lines(&[mark, Mark { ink: Ink::Red, points: vec![[-50.0, -50.0]] }], [100.0, 0.0, 200.0, 200.0], (400, 400));
        let at = |x: usize, y: usize| &px[(y * 400 + x) * 4..][..4];
        assert_eq!(at(200, 200)[..3], Ink::Green.rgb());
        assert_eq!((at(200, 200)[3], at(200, 230)[3], at(50, 200)[3]), (255, 0, 0));
    }
}
