//! Skin clean-up: evens out blotches and heals blemishes while the pores stay.
//!
//! The picture is split by size of detail. Anything finer than a pore is left alone. Between a pore
//! and a feature of the face the tone is drawn towards an edge-keeping average (K. He, J. Sun and
//! X. Tang, "Guided Image Filtering", ECCV 2010), and compact dark or red spots are filled from the
//! skin around them. Only the change is computed, on a picture about [`WORK`] pixels to a face, so
//! a photo's own texture comes through at any size.

use photocraft_raster::{Cancelled, Interrupt};

use crate::matting::{gaussian_blur, guided_filter_color};
use crate::poisson::solve_membrane;
use crate::segment::{RgbImage, components};

/// Pixels across a face in the picture [`clean`] works on.
pub const WORK: f32 = 360.0;

/// How much to clean.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Clean {
    /// `0..=1`: how far blotches go towards even skin.
    pub amount: f32,
    /// Fill blemishes too.
    pub blemishes: bool,
}

/// Detail finer than this share of a face's width is texture.
const PORE: f32 = 0.003;
/// Blotches are up to about this share.
const BLOTCH: f32 = 0.045;
/// The contrast of an edge the evening out keeps (samples in `0..=1`).
const EDGE: f32 = 0.06;
/// A blemish's width, as a share of the face's.
const SPOT: std::ops::RangeInclusive<f32> = 0.008..=0.08;
/// Darker than its surroundings by more than this, without being redder, is a mole: it stays.
const MOLE: f32 = 0.16;
/// The least a blemish stands out.
const FAINT: f32 = 0.018;

/// What to add to each pixel of `img` to clean it, given how much each is skin (`0..=1`). `face` is
/// the face's width in pixels. Nothing changes where `skin` is none.
pub fn clean(img: &RgbImage, skin: &[f32], face: f32, how: Clean, ctl: &Interrupt) -> Result<Vec<[f32; 3]>, Cancelled> {
    let (w, h) = (img.w, img.h);
    if skin.len() != w * h || w == 0 || h == 0 || !skin.iter().any(|s| *s > 0.5) {
        return Ok(vec![[0.0; 3]; img.px.len()]);
    }
    ctl.check()?;
    let soft = blur_within(img, skin, (PORE * face).max(0.7));
    let mut even = soft.clone();
    if how.blemishes {
        for spot in spots(&soft, skin, face) {
            ctl.check()?;
            fill(&mut even, &spot);
        }
    }
    ctl.check()?;
    let radius = (BLOTCH * face).round().max(2.0) as usize;
    let amount = how.amount.clamp(0.0, 1.0);
    let mut out = vec![[0.0f32; 3]; w * h];
    for c in 0..3 {
        let plane: Vec<f32> = even.px.iter().map(|p| p[c]).collect();
        let base = guided_filter_color(&even, &plane, radius, EDGE * EDGE);
        ctl.check()?;
        for (i, o) in out.iter_mut().enumerate() {
            if skin[i] > 0.0 {
                o[c] = plane[i] + (base[i] - plane[i]) * amount - soft.px[i][c];
            }
        }
    }
    Ok(out)
}

/// `img` blurred by `sigma`, skin with skin only: hair, lips and background don't bleed in.
fn blur_within(img: &RgbImage, skin: &[f32], sigma: f32) -> RgbImage {
    let (w, h) = (img.w, img.h);
    let weight = gaussian_blur(skin, w, h, sigma);
    let mut out = img.clone();
    for c in 0..3 {
        let part: Vec<f32> = img.px.iter().zip(skin).map(|(p, s)| p[c] * s).collect();
        for (o, (v, n)) in out.px.iter_mut().zip(gaussian_blur(&part, w, h, sigma).iter().zip(&weight)) {
            if *n > 1e-3 {
                o[c] = v / n;
            }
        }
    }
    out
}

/// A blemish: the box around it and which of the box's pixels it covers.
struct Spot {
    at: [usize; 2],
    w: usize,
    h: usize,
    inside: Vec<bool>,
}

fn lightness(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

fn redness(p: [f32; 3]) -> f32 {
    p[0] - (p[1] + p[2]) / 2.0
}

/// The compact marks that are darker or redder than the skin around them.
fn spots(soft: &RgbImage, skin: &[f32], face: f32) -> Vec<Spot> {
    let (w, h) = (soft.w, soft.h);
    let around = blur_within(soft, skin, BLOTCH * face);
    let dark: Vec<f32> = soft.px.iter().zip(&around.px).map(|(p, a)| lightness(*a) - lightness(*p)).collect();
    let red: Vec<f32> = soft.px.iter().zip(&around.px).map(|(p, a)| redness(*p) - redness(*a)).collect();
    // Near the skin's edge the surroundings are lopsided.
    let sure = gaussian_blur(skin, w, h, (0.012 * face).max(1.0));
    let stands_out = |i: usize| if sure[i] > 0.97 { dark[i].max(red[i]) } else { 0.0 };
    let mut usual: Vec<f32> = (0..w * h).filter(|i| sure[*i] > 0.97).map(|i| stands_out(i).abs()).collect();
    if usual.is_empty() {
        return Vec::new();
    }
    let middle = usual.len() / 2;
    let typical = *usual.select_nth_unstable_by(middle, f32::total_cmp).1;
    let least = (3.0 * typical).max(FAINT);
    let mask: Vec<bool> = (0..w * h).map(|i| stands_out(i) > least).collect();
    let (labels, sizes) = components(&mask, w, h);
    // Box, darkest and reddest of each.
    let mut seen = vec![(w, h, 0usize, 0usize, 0.0f32, 0.0f32); sizes.len()];
    for (i, l) in labels.iter().enumerate().filter(|(_, l)| **l != 0) {
        let (x, y) = (i % w, i / w);
        let s = &mut seen[*l as usize];
        *s = (s.0.min(x), s.1.min(y), s.2.max(x + 1), s.3.max(y + 1), s.4.max(dark[i]), s.5.max(red[i]));
    }
    let grow = (0.011 * face).round().max(1.0) as usize;
    let mut out = Vec::new();
    for (l, (x0, y0, x1, y1, darkest, reddest)) in seen.into_iter().enumerate().skip(1) {
        let (sw, sh) = (x1 - x0, y1 - y0);
        let (long, short) = (sw.max(sh) as f32, sw.min(sh) as f32);
        // Lines are wrinkles, folds and shadows.
        let compact = long <= 2.2 * short && sizes[l] as f32 >= 0.45 * (sw * sh) as f32;
        let mole = darkest > MOLE && reddest < darkest * 0.5;
        if !compact || mole || !SPOT.contains(&(long / face)) {
            continue;
        }
        let at = [x0.saturating_sub(grow + 1), y0.saturating_sub(grow + 1)];
        let (bw, bh) = ((x1 + grow + 1).min(w) - at[0], (y1 + grow + 1).min(h) - at[1]);
        let near = |x: usize, y: usize| {
            let (cx, cy) = (at[0] + x, at[1] + y);
            (cy.saturating_sub(grow)..(cy + grow + 1).min(h))
                .any(|yy| (cx.saturating_sub(grow)..(cx + grow + 1).min(w)).any(|xx| labels[yy * w + xx] == l as u32))
        };
        // A ring of untouched skin is left around it to fill from.
        let inside = (0..bw * bh).map(|i| (i % bw, i / bw)).map(|(x, y)| x > 0 && y > 0 && x + 1 < bw && y + 1 < bh && near(x, y)).collect();
        out.push(Spot { at, w: bw, h: bh, inside });
    }
    out
}

/// Replace what `spot` covers by a smooth continuation of its surroundings.
fn fill(img: &mut RgbImage, spot: &Spot) {
    let index = |i: usize| (spot.at[1] + i / spot.w) * img.w + spot.at[0] + i % spot.w;
    for c in 0..3 {
        let mut v: Vec<f32> = (0..spot.w * spot.h).map(|i| img.px[index(i)][c]).collect();
        solve_membrane(spot.w, spot.h, &spot.inside, &mut v);
        for (i, v) in v.into_iter().enumerate().filter(|(i, _)| spot.inside[*i]) {
            img.px[index(i)][c] = v;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIDE: usize = 300;

    /// Skin with pores, a red blemish, a dark mole, and a dark band (hair) down the right that isn't skin.
    fn face() -> (RgbImage, Vec<f32>) {
        let disc = |x: usize, y: usize, cx: f32, cy: f32, r: f32| ((x as f32 - cx).hypot(y as f32 - cy) < r) as u8 as f32;
        let img = RgbImage::from_fn(SIDE, SIDE, |x, y| {
            if x >= 260 {
                return [0.1, 0.07, 0.05];
            }
            let pore = if (x + y) % 2 == 0 { 0.012 } else { -0.012 };
            let blotch = 0.02 * (x as f32 / 9.0).sin() * (y as f32 / 9.0).cos();
            let (spot, mole) = (disc(x, y, 80.0, 90.0, 5.0), disc(x, y, 180.0, 200.0, 5.0));
            let v = pore + blotch - 0.35 * mole;
            [0.8 + v, 0.6 + v - 0.14 * spot, 0.5 + v - 0.12 * spot]
        });
        (img, (0..SIDE * SIDE).map(|i| if i % SIDE < 260 { 1.0 } else { 0.0 }).collect())
    }

    #[test]
    fn blemishes_go_and_pores_moles_and_hair_stay() {
        let (img, skin) = face();
        let change = clean(&img, &skin, SIDE as f32, Clean { amount: 0.7, blemishes: true }, &Interrupt::NONE).unwrap();
        let after = |x: usize, y: usize| [0, 1, 2].map(|c| img.at(x, y)[c] + change[y * SIDE + x][c]);
        let green = |p: [f32; 3]| p[1];
        assert!(green(after(80, 90)) > green(img.at(80, 90)) + 0.1, "the blemish is filled");
        assert!(lightness(after(180, 200)) < lightness(after(150, 200)) - 0.2, "the mole is still there");
        let pore = |at: &dyn Fn(usize, usize) -> [f32; 3]| (green(at(40, 200)) - green(at(41, 200))).abs();
        assert!(pore(&after) > 0.8 * pore(&|x, y| img.at(x, y)), "pores keep their contrast");
        assert_eq!(change[150 * SIDE + 280], [0.0; 3], "hair isn't touched");
        let spread = |at: &dyn Fn(usize, usize) -> [f32; 3]| {
            let v: Vec<f32> = (110..160).step_by(2).flat_map(|y| (110..160).step_by(2).map(move |x| (x, y))).map(|(x, y)| green(at(x, y))).collect();
            v.iter().copied().fold(0.0, f32::max) - v.iter().copied().fold(1.0, f32::min)
        };
        assert!(spread(&after) < 0.75 * spread(&|x, y| img.at(x, y)), "blotches are evener");
    }
}
