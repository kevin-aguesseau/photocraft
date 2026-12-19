//! A lamp for a photo: the light and shade a light from one side would add to what stands in it.
//!
//! The shape of things is guessed, not measured. A thing is round: its outline, blurred at several
//! sizes, gives a height whose slopes face the way its surface does. A face is an ellipsoid with a
//! nose. The result isn't a relit picture but two to lay over it, so its own light and detail stay
//! beneath: the light for Soft Light, where middle grey changes nothing, and the shade for Multiply,
//! where white does.

use crate::faces::Face;
use crate::matting::gaussian_blur;

/// Where the light comes from and what it is like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lamp {
    /// Degrees, counter-clockwise from the right: 90 is above.
    pub angle: f32,
    /// Degrees in front of the picture: 90 is from the camera, below 0 from behind.
    pub elevation: f32,
    /// `0..=1`.
    pub strength: f32,
    /// `-1..=1`: cool to warm.
    pub warmth: f32,
    /// `0..=1`: how far what is around the lit thing goes dark.
    pub dim: f32,
}

/// Light to lay over a picture in Soft Light, and shade in Multiply.
pub struct Tones {
    pub light: Vec<[f32; 3]>,
    pub shade: Vec<[f32; 3]>,
}

/// The light on a thing and on what is around it.
pub struct Light {
    pub thing: Tones,
    pub around: Tones,
}

/// How far light reaches past the edge where a surface turns away from it.
const WRAP: f32 = 0.4;
/// How much the deepest shade takes away.
const DARKEST: f32 = 0.6;
/// A face's half width and height, as shares of its detected box's.
const HEAD: [f32; 2] = [0.62, 0.66];

/// Light a thing that covers `cover` (`w` × `h`, `0..=1`) with `faces` in it, in the same pixels.
pub fn shine(cover: &[f32], w: usize, h: usize, faces: &[Face], lamp: Lamp) -> Light {
    let n = w * h;
    let none = || Tones { light: vec![[0.5; 3]; n], shade: vec![[1.0; 3]; n] };
    let mut light = Light { thing: none(), around: none() };
    if n == 0 || cover.len() != n {
        return light;
    }
    let (sin, cos) = lamp.angle.to_radians().sin_cos();
    let (up, out) = (lamp.elevation.to_radians().sin(), lamp.elevation.to_radians().cos());
    let dir = [cos * out, -sin * out, up];
    let slopes = slopes(cover, w, h);
    let lit = |n: [f32; 3]| ((n[0] * dir[0] + n[1] * dir[1] + n[2] * dir[2] + WRAP) / (1.0 + WRAP)).clamp(0.0, 1.0);
    // What faces the camera keeps about the light it had.
    let usual = 0.75 * lit([0.0, 0.0, 1.0]) + 0.1;
    let (strength, warmth) = (lamp.strength.clamp(0.0, 1.0), lamp.warmth.clamp(-1.0, 1.0));
    // Light leans to its own colour, shade a little to the opposite.
    let (fades, keeps) = if warmth >= 0.0 { (2, 0) } else { (0, 2) };
    let tone = |e: f32| -> ([f32; 3], [f32; 3]) {
        let e = strength * (1.8 * e).tanh();
        let (up, down) = (e.max(0.0), (-e).max(0.0));
        let (mut light, mut shade) = ([0.5 + 0.5 * up; 3], [1.0 - DARKEST * down; 3]);
        light[fades] -= 0.62 * up * warmth.abs();
        light[1] -= 0.3 * up * warmth.abs();
        shade[keeps] -= 0.08 * down * warmth.abs();
        (light, shade)
    };
    let half = (w as f32).hypot(h as f32) / 2.0;
    for i in 0..n {
        let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
        // Nearer the lamp is brighter.
        let along = ((x - w as f32 / 2.0) * dir[0] + (y - h as f32 / 2.0) * dir[1]) / half;
        let mut normal = unit([slopes[i][0], slopes[i][1], 1.0]);
        for f in faces {
            if let Some((face, share)) = on_face(f, x, y) {
                normal = unit([0, 1, 2].map(|k| normal[k] * (1.0 - share) + face[k] * share));
            }
        }
        (light.thing.light[i], light.thing.shade[i]) = tone(lit(normal) - usual + 0.2 * along);
        (light.around.light[i], light.around.shade[i]) = tone(0.45 * along - 1.2 * lamp.dim.clamp(0.0, 1.0));
    }
    light
}

fn unit(v: [f32; 3]) -> [f32; 3] {
    let m = v.iter().map(|c| c * c).sum::<f32>().sqrt().max(1e-6);
    v.map(|c| c / m)
}

/// Which way the surface of something round with this outline leans, x right and y down.
fn slopes(cover: &[f32], w: usize, h: usize) -> Vec<[f32; 2]> {
    let area: f32 = cover.iter().sum();
    let size = area.sqrt().max(4.0);
    let mut out = vec![[0.0f32; 2]; w * h];
    // Each size bends the surface about as much near an edge that size away.
    for (share, bend) in [(0.04, 0.5), (0.1, 0.9), (0.25, 1.3)] {
        let sigma = (share * size).clamp(1.0, w.max(h) as f32 / 4.0);
        let height = gaussian_blur(cover, w, h, sigma);
        for (i, o) in out.iter_mut().enumerate() {
            let (x, y) = (i % w, i / w);
            let at = |x: usize, y: usize| height[y * w + x];
            let dx = at((x + 1).min(w - 1), y) - at(x.saturating_sub(1), y);
            let dy = at(x, (y + 1).min(h - 1)) - at(x, y.saturating_sub(1));
            // A straight edge's blur is this steep at the edge, whatever its size.
            let steep = sigma * 2.5066 / 2.0 * bend * 1.6;
            *o = [o[0] - dx * steep, o[1] - dy * steep];
        }
    }
    out
}

/// The way the face `f` faces at (`x`, `y`), and how much that point is the face.
fn on_face(f: &Face, x: f32, y: f32) -> Option<([f32; 3], f32)> {
    let [right, left, nose, mouth_r, mouth_l] = f.landmarks;
    let mid = |a: [f32; 2], b: [f32; 2]| [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let (eyes, mouth) = (mid(right, left), mid(mouth_r, mouth_l));
    // The face's own axes: across, and down from the eyes to the mouth.
    let (dx, dy) = (mouth[0] - eyes[0], mouth[1] - eyes[1]);
    let tall = dx.hypot(dy).max(1.0);
    let down = [dx / tall, dy / tall];
    let across = [down[1], -down[0]];
    let centre = [f.rect[0] + f.rect[2] / 2.0, f.rect[1] + f.rect[3] / 2.0];
    let (px, py) = (x - centre[0], y - centre[1]);
    let u = (px * across[0] + py * across[1]) / (HEAD[0] * f.rect[2]).max(1.0);
    let v = (px * down[0] + py * down[1]) / (HEAD[1] * f.rect[3]).max(1.0);
    let far = u.hypot(v);
    if far >= 1.0 {
        return None;
    }
    let share = {
        let t = ((1.0 - far) / 0.35).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    // The nose: a ridge from between the eyes, highest at its tip.
    let (qx, qy) = (x - eyes[0], y - eyes[1]);
    let tip = ((nose[0] - eyes[0]) * down[0] + (nose[1] - eyes[1]) * down[1]).max(0.2 * tall);
    let t = (qx * down[0] + qy * down[1]) / tip;
    let ridge = t * ((nose[0] - eyes[0]) * across[0] + (nose[1] - eyes[1]) * across[1]);
    let wide = 0.19 * tall * (0.7 + 0.5 * t.clamp(0.0, 1.0));
    let side = (qx * across[0] + qy * across[1] - ridge) / wide;
    let length = if t < 0.0 {
        0.0
    } else if t <= 1.0 {
        t * t * (3.0 - 2.0 * t)
    } else {
        (1.0 - (t - 1.0) / 0.25).max(0.0)
    };
    let lean = 0.65 * length * side * (-side * side).exp() * 2.0;
    let z = (1.0 - far * far).sqrt();
    let local = [u + lean, v];
    Some((unit([local[0] * across[0] + local[1] * down[0], local[0] * across[1] + local[1] * down[1], z]), share))
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 160;

    fn disc() -> Vec<f32> {
        (0..W * W).map(|i| if ((i % W) as f32 - 80.0).hypot((i / W) as f32 - 80.0) < 50.0 { 1.0 } else { 0.0 }).collect()
    }

    fn lamp(angle: f32, elevation: f32) -> Lamp {
        Lamp { angle, elevation, strength: 0.7, warmth: 0.0, dim: 0.0 }
    }

    /// Light less shade at (`x`, `y`).
    fn lit(t: &Tones, x: usize, y: usize) -> f32 {
        t.light[y * W + x][1] - 0.5 - (1.0 - t.shade[y * W + x][1])
    }

    #[test]
    fn the_side_towards_the_lamp_is_lit_and_the_other_in_shade() {
        let left = shine(&disc(), W, W, &[], lamp(180.0, 30.0));
        assert!(lit(&left.thing, 38, 80) > 0.1 && lit(&left.thing, 122, 80) < -0.1);
        let above = shine(&disc(), W, W, &[], lamp(90.0, 30.0));
        assert!(lit(&above.thing, 80, 38) > 0.1 && lit(&above.thing, 80, 122) < -0.1);
        // From behind only the edge catches it.
        let behind = shine(&disc(), W, W, &[], lamp(180.0, -30.0));
        assert!(lit(&behind.thing, 33, 80) > lit(&behind.thing, 80, 80) + 0.1);
        let none = shine(&disc(), W, W, &[], Lamp { strength: 0.0, ..lamp(180.0, 30.0) });
        assert!((0..W * W).all(|i| lit(&none.thing, i % W, i / W) == 0.0 && lit(&none.around, i % W, i / W) == 0.0), "no light, no change");
    }

    #[test]
    fn warm_light_is_warm_and_the_surroundings_can_go_dark() {
        let l = shine(&disc(), W, W, &[], Lamp { warmth: 1.0, dim: 0.8, ..lamp(180.0, 30.0) });
        let warm = l.thing.light[80 * W + 38];
        assert!(warm[0] > warm[2] + 0.05, "{warm:?}");
        assert!(lit(&l.around, 80, 10) < -0.2);
    }

    #[test]
    fn a_face_has_a_lit_cheek_and_a_nose() {
        let face = Face { score: 1.0, rect: [45.0, 40.0, 70.0, 85.0], landmarks: [[65.0, 70.0], [95.0, 70.0], [80.0, 88.0], [67.0, 104.0], [93.0, 104.0]] };
        let l = shine(&vec![1.0; W * W], W, W, &[face], lamp(180.0, 25.0));
        assert!(lit(&l.thing, 52, 85) > 0.1 && lit(&l.thing, 108, 85) < -0.1, "cheeks");
        assert!(lit(&l.thing, 76, 85) > lit(&l.thing, 84, 85) + 0.05, "the sides of the nose");
    }
}
