//! From the coarse mask a model gives for something named ("the red car") to a full-resolution region.
//!
//! The model answers on a small square grid, so one cell covers many pixels of a photo. Where the
//! grid is undecided the coverage is fitted to the photo's own colours with a guided filter (K. He,
//! J. Sun and X. Tang, "Guided Image Filtering", ECCV 2010), so the edge lands on the object's edge.

use photocraft_geom::Rect;
use photocraft_raster::{Cancelled, Interrupt};

use super::{Region, Sampler, trim_region};
use crate::matting::guided_filter_color;

/// Pixels along a tile's side.
const TILE: i32 = 512;
/// The guided filter's window, in grid cells each way: the grid's edge is rarely further off.
const WINDOW: f32 = 1.5;
/// The widest window in pixels: what a tile reads around itself stays bounded on huge photos.
const MAX_WINDOW: f32 = 96.0;
/// The guided filter's regulariser (variance of colours in `0..=1`): lower follows fainter edges.
const EPS: f32 = 2e-4;
/// Coverage this close to none or all is none or all: the filter leaves a faint haze otherwise.
const HAZE: f32 = 0.08;
/// How much steeper the first pass's edge is made for the second.
const FIRM: f32 = 4.0;

/// The region of `logits`, `side`² cells stretched over `area` (above 0 is inside), with its edge
/// fitted to the picture. `None` when nothing is inside.
pub fn region(sampler: &dyn Sampler, area: Rect, logits: &[f32], side: usize, ctl: &Interrupt) -> Result<Option<Region>, Cancelled> {
    let (w, h) = (area.width() as usize, area.height() as usize);
    if w == 0 || h == 0 || side == 0 || logits.len() != side * side || !logits.iter().any(|l| *l > 0.0) {
        return Ok(None);
    }
    let (sx, sy) = (side as f32 / w as f32, side as f32 / h as f32);
    let window = (WINDOW / sx.min(sy)).clamp(2.0, MAX_WINDOW).ceil() as i32;
    // How sure the grid is at the pixel (x, y) of `area`.
    let coarse = |x: i32, y: i32| -> f32 {
        let at = |v: i32, s: f32| {
            let v = ((v as f32 + 0.5) * s - 0.5).clamp(0.0, (side - 1) as f32);
            (v as usize, (v as usize + 1).min(side - 1), v.fract())
        };
        let ((x0, x1, tx), (y0, y1, ty)) = (at(x, sx), at(y, sy));
        let row = |y: usize| logits[y * side + x0] * (1.0 - tx) + logits[y * side + x1] * tx;
        1.0 / (1.0 + (-(row(y0) * (1.0 - ty) + row(y1) * ty)).exp())
    };
    let tile = |x0: i32, y0: i32| -> Result<(Rect, Vec<u8>), Cancelled> {
        ctl.check()?;
        let core = Rect::new(x0, y0, (x0 + TILE).min(w as i32), (y0 + TILE).min(h as i32));
        // Each pass reads two windows out.
        let halo = core.inflate(3 * window).intersect(&Rect::new(0, 0, w as i32, h as i32));
        let soft: Vec<f32> = (halo.y0..halo.y1).flat_map(|y| (halo.x0..halo.x1).map(move |x| (x, y))).map(|(x, y)| coarse(x, y)).collect();
        let sure = |inside: bool| soft.iter().all(|v| if inside { *v > 1.0 - HAZE } else { *v < HAZE });
        let cells = (core.width() * core.height()) as usize;
        if sure(true) || sure(false) {
            return Ok((core, vec![if sure(true) { 255 } else { 0 }; cells]));
        }
        let guide = sampler.rgb(halo.translate(area.x0, area.y0));
        // The first pass finds the edge and leaves a haze around it; the second, from a firmer
        // mask and over a smaller window, keeps only what the colours bear out (hair, fur).
        let near = guided_filter_color(&guide, &soft, window as usize, EPS);
        let firm: Vec<f32> = near.iter().map(|v| ((v - 0.5) * FIRM + 0.5).clamp(0.0, 1.0)).collect();
        let fine = guided_filter_color(&guide, &firm, window as usize / 2, EPS);
        let mut out = Vec::with_capacity(cells);
        for y in core.y0..core.y1 {
            for x in core.x0..core.x1 {
                let v = fine[(y - halo.y0) as usize * guide.w + (x - halo.x0) as usize];
                out.push((((v - HAZE) / (1.0 - 2.0 * HAZE)).clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        Ok((core, out))
    };
    let starts: Vec<(i32, i32)> = (0..h as i32).step_by(TILE as usize).flat_map(|y| (0..w as i32).step_by(TILE as usize).map(move |x| (x, y))).collect();
    #[cfg(not(target_arch = "wasm32"))]
    let tiles: Vec<_> = {
        use rayon::prelude::*;
        starts.par_iter().map(|(x, y)| tile(*x, *y)).collect::<Result<_, _>>()?
    };
    #[cfg(target_arch = "wasm32")]
    let tiles: Vec<_> = starts.iter().map(|(x, y)| tile(*x, *y)).collect::<Result<_, _>>()?;
    let mut mask = vec![0u8; w * h];
    for (core, px) in tiles {
        for (y, row) in (core.y0 as usize..).zip(px.chunks_exact(core.width() as usize)) {
            let at = y * w + core.x0 as usize;
            mask[at..at + row.len()].copy_from_slice(row);
        }
    }
    Ok(trim_region(Region { bbox: area, mask }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::{ImageSampler, RgbImage};

    /// A grid cell covers 40 pixels here and the grid's edge is half a cell off the object's. The
    /// region's edge is the object's, and what the grid is sure of stays sure across tiles.
    #[test]
    fn the_edge_moves_from_the_grid_to_the_object() {
        let img = RgbImage::from_fn(1280, 640, |x, _| if x < 620 { [0.8, 0.2, 0.1] } else { [0.3, 0.5, 0.7] });
        let logits: Vec<f32> = (0..32 * 32).map(|i| if i % 32 < 16 { 6.0 } else { -6.0 }).collect();
        let smp = ImageSampler { img: &img, origin: (100, 50) };
        let r = region(&smp, Rect::new(100, 50, 1380, 690), &logits, 32, &Interrupt::NONE).unwrap().unwrap();
        for y in [60, 300, 560, 680] {
            assert!(r.at(150, y) > 0.99 && r.at(700, y) > 0.9, "inside at {y}");
            assert!(r.at(740, y) < 0.1 && r.at(1300, y) < 0.01, "outside at {y}");
        }
        assert!(region(&smp, Rect::new(100, 50, 1380, 690), &[-1.0; 4], 2, &Interrupt::NONE).unwrap().is_none());
    }
}
