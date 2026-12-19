//! Finds the letters in a box of a photo: what stands out from the sign, label or page behind it.
//!
//! What is behind is taken as a plane of colour, so one side of a sign may be in shade. The distance
//! from it splits in two (N. Otsu, "A Threshold Selection Method from Gray-Level Histograms", 1979)
//! and what is too large, too small or runs out of the box is left out. Their slant is the one at
//! which the letters fall into the tightest rows.

use photocraft_geom::Rect;
use photocraft_raster::{Cancelled, Interrupt};

use super::{Region, RgbImage, Sampler, components, trim_region};

/// The letters in a box.
#[derive(Clone, Debug, PartialEq)]
pub struct Letters {
    pub region: Region,
    pub color: [f32; 3],
    /// What is behind them.
    pub behind: [f32; 3],
    /// Degrees, clockwise.
    pub angle: f32,
    /// The middle of the box around them that is turned by `angle`, its width along the lines and height.
    pub center: [f32; 2],
    pub size: [f32; 2],
    /// The box of each row, from the top down, level and from `center`.
    pub rows: Vec<[f32; 4]>,
}

/// Most pixels looked at; a larger box is looked at smaller.
const MAX_PIXELS: usize = 4 << 20;
/// The least letters differ from what is behind them.
const CONTRAST: f32 = 0.1;
/// Points the slant is measured with.
const POINTS: usize = 6000;
const STEEPEST: f32 = 30.0;

/// The letters inside `area`, or `None` when nothing there looks like any.
pub fn find(smp: &dyn Sampler, area: Rect, ctl: &Interrupt) -> Result<Option<Letters>, Cancelled> {
    let pixels = area.width() as usize * area.height() as usize;
    if area.width() < 8 || area.height() < 8 {
        return Ok(None);
    }
    let step = ((pixels as f32 / MAX_PIXELS as f32).sqrt().ceil() as usize).max(1);
    let img = smp.rgb_scaled(area, step);
    ctl.check()?;
    let (w, h) = (img.w, img.h);
    let ground = commonest(&img);
    let mut back: Vec<bool> = img.px.iter().map(|p| (0..3).map(|c| (p[c] - ground[c]).powi(2)).sum::<f32>() < 0.1 * 0.1).collect();
    let mut off = vec![0.0f32; w * h];
    let mut plane = [[0.0f32; 3]; 3];
    let mut cut = 0.0;
    for _ in 0..6 {
        ctl.check()?;
        plane = fit(&img, &back);
        for (i, o) in off.iter_mut().enumerate() {
            let b = on(&plane, (i % w) as f32, (i / w) as f32);
            *o = (0..3).map(|c| (img.px[i][c] - b[c]).powi(2)).sum::<f32>().sqrt();
        }
        let Some(t) = split(&off) else { return Ok(None) };
        cut = t;
        back = off.iter().map(|o| *o < cut * 0.6).collect();
        if back.iter().filter(|b| **b).count() < w * h / 10 {
            return Ok(None);
        }
    }
    let ink: Vec<bool> = off.iter().map(|o| *o > cut).collect();
    let (labels, sizes) = components(&ink, w, h);
    let mut edge = vec![false; sizes.len()];
    for i in (0..w * h).filter(|i| i % w == 0 || i % w == w - 1 || i / w == 0 || i / w == h - 1) {
        edge[labels[i] as usize] = true;
    }
    let largest = (1..sizes.len()).filter(|l| !edge[*l]).map(|l| sizes[l]).max().unwrap_or(0);
    let keep: Vec<bool> = (0..sizes.len()).map(|l| l > 0 && !edge[l] && sizes[l] >= 4 && sizes[l] * 120 >= largest).collect();
    let letter = |i: usize| keep[labels[i] as usize];
    let points: Vec<[f32; 2]> = (0..w * h).filter(|i| letter(*i)).map(|i| [(i % w) as f32 + 0.5, (i / w) as f32 + 0.5]).collect();
    if points.len() < 12 {
        return Ok(None);
    }
    // The fullest half is ink alone, without the softness of its edge.
    let mut full: Vec<usize> = (0..w * h).filter(|i| letter(*i)).collect();
    full.sort_unstable_by(|a, b| off[*b].total_cmp(&off[*a]));
    full.truncate(full.len().div_ceil(2));
    let color = [0, 1, 2].map(|c| {
        let mut v: Vec<f32> = full.iter().map(|i| img.px[*i][c]).collect();
        let middle = v.len() / 2;
        *v.select_nth_unstable_by(middle, f32::total_cmp).1
    });
    let strong = full.iter().map(|i| off[*i]).sum::<f32>() / full.len() as f32;
    if strong < CONTRAST {
        return Ok(None);
    }
    ctl.check()?;
    let angle = slant(&points);
    let (sin, cos) = angle.to_radians().sin_cos();
    let turned: Vec<[f32; 2]> = points.iter().map(|[x, y]| [x * cos + y * sin, y * cos - x * sin]).collect();
    let (lo, hi) = turned
        .iter()
        .fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), p| ([lo[0].min(p[0] - 0.5), lo[1].min(p[1] - 0.5)], [hi[0].max(p[0] + 0.5), hi[1].max(p[1] + 0.5)]));
    let mid = [(lo[0] + hi[0]) / 2.0, (lo[1] + hi[1]) / 2.0];
    let s = step as f32;
    let rows =
        rows(&turned, lo[1], hi[1]).into_iter().map(|[x0, y0, x1, y1]| [(x0 - mid[0]) * s, (y0 - mid[1]) * s, (x1 - mid[0]) * s, (y1 - mid[1]) * s]).collect();
    // Coverage, with the soft edge the letters have in the photo.
    let near = |x: usize, y: usize| (y.saturating_sub(1)..(y + 2).min(h)).any(|yy| (x.saturating_sub(1)..(x + 2).min(w)).any(|xx| letter(yy * w + xx)));
    let cover: Vec<u8> = (0..w * h).map(|i| if near(i % w, i / w) { ((off[i] / strong).clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 }).collect();
    let (aw, ah) = (area.width() as usize, area.height() as usize);
    let mask = if step == 1 { cover } else { (0..aw * ah).map(|i| cover[(i / aw / step) * w + i % aw / step]).collect() };
    let Some(region) = trim_region(Region { bbox: area, mask }) else { return Ok(None) };
    Ok(Some(Letters {
        region,
        color,
        behind: on(&plane, mid[0], mid[1]).map(|v| v.clamp(0.0, 1.0)),
        angle,
        center: [area.x0 as f32 + (mid[0] * cos - mid[1] * sin) * s, area.y0 as f32 + (mid[0] * sin + mid[1] * cos) * s],
        size: [(hi[0] - lo[0]) * s, (hi[1] - lo[1]) * s],
        rows,
    }))
}

/// The plane through the colours of the pixels in `back`: at the corner, and its slope each way.
fn fit(img: &RgbImage, back: &[bool]) -> [[f32; 3]; 3] {
    let mut m = [[0.0f64; 3]; 3];
    let mut v = [[0.0f64; 3]; 3];
    for (i, p) in img.px.iter().enumerate().filter(|(i, _)| back[*i]) {
        let k = [1.0, (i % img.w) as f64 / img.w as f64, (i / img.w) as f64 / img.h as f64];
        for a in 0..3 {
            for b in 0..3 {
                m[a][b] += k[a] * k[b];
            }
            for c in 0..3 {
                v[a][c] += k[a] * f64::from(p[c]);
            }
        }
    }
    // A little weight keeps a one-sided sample solvable.
    let weight = m[0][0].max(1.0);
    m[1][1] += weight * 1e-6;
    m[2][2] += weight * 1e-6;
    let det3 = |m: &[[f64; 3]; 3]| {
        m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
    };
    let det = det3(&m);
    let mut out = [[0.0f32; 3]; 3];
    if det.abs() < 1e-12 {
        return out;
    }
    for (a, row) in out.iter_mut().enumerate() {
        for (c, o) in row.iter_mut().enumerate() {
            let mut swapped = m;
            for (r, line) in swapped.iter_mut().enumerate() {
                line[a] = v[r][c];
            }
            *o = (det3(&swapped) / det) as f32;
        }
    }
    let (w, h) = (img.w as f32, img.h as f32);
    [out[0], out[1].map(|s| s / w), out[2].map(|s| s / h)]
}

fn on(plane: &[[f32; 3]; 3], x: f32, y: f32) -> [f32; 3] {
    [0, 1, 2].map(|c| plane[0][c] + plane[1][c] * x + plane[2][c] * y)
}

/// Where `off` splits in two, when its two parts are well apart.
fn split(off: &[f32]) -> Option<f32> {
    let top = off.iter().copied().fold(0.0, f32::max);
    if top < CONTRAST {
        return None;
    }
    let mut bins = [0u64; 256];
    for o in off {
        bins[(o / top * 255.0) as usize] += 1;
    }
    let all: f64 = bins.iter().enumerate().map(|(i, n)| i as f64 * *n as f64).sum();
    let (mut n0, mut s0, mut best) = (0u64, 0.0f64, (0.0f64, 0usize, 0.0, 0.0));
    for (t, n) in bins.iter().enumerate() {
        n0 += n;
        s0 += t as f64 * *n as f64;
        let n1 = off.len() as u64 - n0;
        if n0 == 0 || n1 == 0 {
            continue;
        }
        let (m0, m1) = (s0 / n0 as f64, (all - s0) / n1 as f64);
        let apart = n0 as f64 * n1 as f64 * (m1 - m0).powi(2);
        if apart > best.0 {
            best = (apart, t, m0, m1);
        }
    }
    let (_, _, low, high) = best;
    // Halfway, so a soft edge is split in its middle.
    (high > 2.0 * low).then_some(((low + high) / 2.0 / 255.0) as f32 * top)
}

/// The angle, degrees clockwise, at which `points` fall into the tightest rows.
fn slant(points: &[[f32; 2]]) -> f32 {
    let some: Vec<[f32; 2]> = points.iter().step_by(points.len().div_ceil(POINTS)).copied().collect();
    let (x0, x1) = some.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[0]), b.max(p[0])));
    let (y0, y1) = some.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p[1]), b.max(p[1])));
    let reach = (x1 - x0).hypot(y1 - y0).max(1.0);
    // A row is wider than the pixels are apart, or level rows of pixels would count as tight.
    let count = (reach / 1.5).clamp(16.0, 400.0) as usize;
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    let tight = |angle: f32| {
        let (sin, cos) = angle.to_radians().sin_cos();
        let mut rows = vec![0.0f32; count + 1];
        for [x, y] in &some {
            let at = ((((y - cy) * cos - (x - cx) * sin) / reach + 0.5) * (count - 1) as f32).clamp(0.0, (count - 1) as f32);
            rows[at as usize] += 1.0 - at.fract();
            rows[at as usize + 1] += at.fract();
        }
        rows.iter().map(|r| r * r).sum::<f32>()
    };
    let best = |angles: &mut dyn Iterator<Item = f32>| angles.map(|a| (tight(a), a)).fold((0.0, 0.0), |b, t| if t.0 > b.0 { t } else { b });
    let rough = best(&mut (-(STEEPEST as i32)..=STEEPEST as i32).map(|a| a as f32));
    let fine = best(&mut (-10..=10).map(|a| rough.1 + a as f32 / 10.0));
    // Most writing is level; a hair tighter isn't a slant.
    if fine.1.abs() < 0.4 || fine.0 < 1.04 * tight(0.0) { 0.0 } else { fine.1 }
}

/// The box of each row of letters in `points`, turned level, from the top down. Dots and accents
/// go with the letters they are nearest to.
fn rows(points: &[[f32; 2]], top: f32, bottom: f32) -> Vec<[f32; 4]> {
    let height = (bottom - top).max(1.0);
    // No finer than the points lie, or the space between them would be gaps.
    let bins = ((height / 2.0) as usize).clamp(1, 200);
    let bin = |y: f32| (((y - top) / height * bins as f32) as usize).min(bins - 1);
    let mut used = vec![false; bins];
    for p in points {
        used[bin(p[1])] = true;
    }
    let (mut runs, mut at): (Vec<[usize; 2]>, usize) = (Vec::new(), 0);
    for run in used.chunk_by(|a, b| a == b) {
        if run[0] {
            runs.push([at, at + run.len()]);
        }
        at += run.len();
    }
    let tallest = runs.iter().map(|r| r[1] - r[0]).max().unwrap_or(0);
    while runs.len() > 1
        && let Some(i) = runs.iter().position(|r| (r[1] - r[0]) * 2 < tallest)
    {
        let gap = |a: usize, b: usize| runs.get(a).zip(runs.get(b)).map_or(usize::MAX, |(a, b)| b[0].saturating_sub(a[1]));
        let above = if i == 0 { usize::MAX } else { gap(i - 1, i) };
        let first = if above < gap(i, i + 1) { i - 1 } else { i };
        let next = runs.remove(first + 1);
        runs[first][1] = next[1];
    }
    let mut out = vec![[f32::MAX, f32::MAX, f32::MIN, f32::MIN]; runs.len()];
    for [x, y] in points {
        if let Some(b) = runs.iter().position(|r| (r[0]..r[1]).contains(&bin(*y))).and_then(|i| out.get_mut(i)) {
            *b = [b[0].min(x - 0.5), b[1].min(y - 0.5), b[2].max(x + 0.5), b[3].max(y + 0.5)];
        }
    }
    out.retain(|b| b[0] < b[2]);
    out
}

/// The commonest colour in the picture: what letters are on, however much of something else the
/// box takes in.
fn commonest(img: &RgbImage) -> [f32; 3] {
    const LEVELS: usize = 12;
    let level = |v: f32| ((v.clamp(0.0, 1.0) * LEVELS as f32) as usize).min(LEVELS - 1);
    let mut bins = vec![0u32; LEVELS.pow(3)];
    let index = |c: [usize; 3]| (c[0] * LEVELS + c[1]) * LEVELS + c[2];
    for p in &img.px {
        bins[index(p.map(level))] += 1;
    }
    // With its neighbours, so a colour on the line between two bins isn't split.
    let around = |i: usize| -> u32 {
        let c = [i / LEVELS / LEVELS, i / LEVELS % LEVELS, i % LEVELS];
        let near = |v: usize| v.saturating_sub(1)..=(v + 1).min(LEVELS - 1);
        near(c[0]).flat_map(|r| near(c[1]).flat_map(move |g| near(c[2]).map(move |b| [r, g, b]))).map(|c| bins[index(c)]).sum()
    };
    let best = (0..bins.len()).max_by_key(|i| (around(*i), bins[*i])).unwrap_or(0);
    // The mean of the colours counted: a bin's own middle can be well off a flat colour near its side.
    let middle = [best / LEVELS / LEVELS, best / LEVELS % LEVELS, best % LEVELS];
    let (mut sum, mut n) = ([0.0f64; 3], 0.0f64);
    for p in img.px.iter().filter(|p| (0..3).all(|c| level(p[c]).abs_diff(middle[c]) <= 1)) {
        n += 1.0;
        for (s, v) in sum.iter_mut().zip(p) {
            *s += f64::from(*v);
        }
    }
    sum.map(|s| (s / n.max(1.0)) as f32)
}

impl Letters {
    /// The letters of `row` turned level, as coverage `height` pixels high at most: the coverage, its
    /// width and height, and how many document pixels one of its own is.
    pub fn level(&self, row: usize, height: f32) -> Option<(Vec<f32>, usize, usize, f32)> {
        let [x0, y0, x1, y1] = *self.rows.get(row)?;
        let scale = ((y1 - y0) / height).max(1.0);
        let (w, h) = (((x1 - x0) / scale).ceil().max(1.0) as usize, ((y1 - y0) / scale).ceil().max(1.0) as usize);
        let (sin, cos) = self.angle.to_radians().sin_cos();
        let cover = |u: f32, v: f32| {
            let (x, y) = (self.center[0] + u * cos - v * sin - 0.5, self.center[1] + u * sin + v * cos - 0.5);
            let (ix, iy, tx, ty) = (x.floor() as i32, y.floor() as i32, x - x.floor(), y - y.floor());
            let at = |x, y| self.region.at(x, y);
            (at(ix, iy) * (1.0 - tx) + at(ix + 1, iy) * tx) * (1.0 - ty) + (at(ix, iy + 1) * (1.0 - tx) + at(ix + 1, iy + 1) * tx) * ty
        };
        // As many looks at each pixel as it covers.
        let n = (scale.ceil() as usize).clamp(1, 4);
        let part = |i: usize, k: usize| (i as f32 + (k as f32 + 0.5) / n as f32) * scale;
        let px = |x: usize, y: usize| {
            let sum: f32 = (0..n * n).map(|k| cover(x0 + part(x, k % n), y0 + part(y, k / n))).sum();
            sum / (n * n) as f32
        };
        Some(((0..w * h).map(|i| px(i % w, i / w)).collect(), w, h, scale))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::segment::ImageSampler;

    /// Upright strokes on a baseline turned by `angle` degrees, on a sign that darkens to the right,
    /// with the dark frame of the sign running out of the box.
    fn sign(angle: f32) -> RgbImage {
        let (sin, cos) = angle.to_radians().sin_cos();
        RgbImage::from_fn(400, 160, |x, y| {
            let (dx, dy) = (x as f32 - 200.0, y as f32 - 80.0);
            let (u, v) = (dx * cos + dy * sin, dy * cos - dx * sin);
            let letter = u.abs() < 100.0 && v.abs() < 20.0 && (u + 100.0) % 25.0 < 10.0;
            // The wall past the sign is in the box too.
            let frame = y < 5 || x < 30;
            if letter {
                [0.8, 0.1, 0.1]
            } else if frame {
                [0.1, 0.1, 0.1]
            } else {
                let shade = 0.9 - 0.3 * x as f32 / 400.0;
                [shade, shade, shade * 0.9]
            }
        })
    }

    #[test]
    fn letters_are_found_with_their_colour_size_and_slant() {
        for angle in [0.0, 12.0, -7.0] {
            let img = sign(angle);
            let smp = ImageSampler { img: &img, origin: (30, 40) };
            let l = find(&smp, Rect::new(30, 40, 430, 200), &Interrupt::NONE).unwrap().expect("letters");
            assert!((l.angle - angle).abs() < 1.0, "{angle}: {}", l.angle);
            assert!((l.center[0] - 222.0).abs() < 10.0 && (l.center[1] - 120.0).abs() < 4.0, "{:?}", l.center);
            assert!((l.size[1] - 40.0).abs() < 6.0 && (l.size[0] - 185.0).abs() < 12.0, "{:?}", l.size);
            assert!(l.color[0] > 0.7 && l.color[1] < 0.2, "{:?}", l.color);
            assert_eq!(l.rows.len(), 1);
            let (level, w, h, _) = l.level(0, 30.0).unwrap();
            assert!((h as f32 / w as f32 - 40.0 / 185.0).abs() < 0.04);
            // Turned level, a stroke is ink from top to bottom and the gap after it is clear.
            let column = |x: f32| (h / 6..h * 5 / 6).map(|y| level[y * w + (x / 185.0 * w as f32) as usize]).sum::<f32>() / (h * 2 / 3) as f32;
            assert!(column(5.0) > 0.7 && column(17.0) < 0.2, "{} {}", column(5.0), column(17.0));
            assert!(l.region.at(230, 42) == 0.0, "the frame isn't a letter");
        }
    }

    /// Whatever its shade, and wherever that falls between the levels the commonest colour is counted in.
    #[test]
    fn letters_are_found_on_a_perfectly_flat_sign() {
        for shade in (0..=40).map(|i| i as f32 / 40.0) {
            let ink = if shade > 0.5 { shade - 0.4 } else { shade + 0.4 };
            let img = RgbImage::from_fn(200, 80, |x, y| if (20..60).contains(&y) && (30..170).contains(&x) && x % 20 < 8 { [ink; 3] } else { [shade; 3] });
            let smp = ImageSampler { img: &img, origin: (0, 0) };
            let l = find(&smp, Rect::new(0, 0, 200, 80), &Interrupt::NONE).unwrap().unwrap_or_else(|| panic!("letters on {shade}"));
            assert!((l.behind[0] - shade).abs() < 0.05 && (l.color[0] - ink).abs() < 0.05, "{shade}: {:?} on {:?}", l.color, l.behind);
        }
    }

    #[test]
    fn a_plain_wall_has_no_letters() {
        let img = RgbImage::from_fn(200, 100, |x, y| [0.5 + 0.02 * ((x * 7 + y * 13) % 5) as f32 / 5.0, 0.5, 0.5]);
        let smp = ImageSampler { img: &img, origin: (0, 0) };
        assert_eq!(find(&smp, Rect::new(0, 0, 200, 100), &Interrupt::NONE).unwrap(), None);
    }
}
