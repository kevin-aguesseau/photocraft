//! Finds the installed font that known words are set in, from a picture of them.
//!
//! [`crate::match_font`] doesn't know what the letters are, so it compares them with every letter of
//! every face. Here the words are known: the faces whose own setting of them has about the right
//! shape are drawn and laid over the picture, and the closest fit wins.

use photocraft_color::PixelFormat;
use photocraft_doc::TextLayer;
use photocraft_doc::text::{CharStyle, FontVariation, TextRun};
use photocraft_raster::Interrupt;
use skrifa::MetadataProvider;
use skrifa::instance::{LocationRef, Size};

use crate::TextEngine;
use crate::match_font::MatchFontError;

/// Level letters as coverage (0 = none, 1 = ink), cut close around them.
pub struct Words<'a> {
    pub ink: &'a [f32],
    pub width: usize,
    pub height: usize,
}

/// A face, and how to set the words in it so they cover the picture.
#[derive(Clone, Debug, PartialEq)]
pub struct WordsMatch {
    pub family: String,
    pub style: String,
    pub postscript_name: Option<String>,
    pub weight: f32,
    pub italic: bool,
    pub variations: Vec<FontVariation>,
    /// 0 = the same; lower is closer.
    pub score: f32,
    /// In pixels of the picture.
    pub size: f32,
    /// Thousandths of an em between letters.
    pub tracking: f32,
    /// Where the baseline starts, from the picture's top left corner.
    pub origin: [f32; 2],
}

/// Faces drawn at most.
const DRAWN: usize = 90;
/// The most a face's width may differ from the picture's: letters are spaced out on signs.
const STRETCH: std::ops::RangeInclusive<f32> = 0.8..=1.9;
/// Height letters are drawn and compared at.
const COMPARE: usize = 40;
const LONGEST: usize = 900;
/// What spacing the letters out counts for, next to their shapes.
const SPACING: f32 = 0.35;

/// The closest faces to `words`, which show `text`, best first.
pub fn match_words(engine: &mut TextEngine, words: &Words, text: &str, most: usize, ctl: &Interrupt) -> Result<Vec<WordsMatch>, MatchFontError> {
    let text = text.trim();
    if text.is_empty() || words.height == 0 || words.width == 0 || words.ink.len() != words.width * words.height {
        return Ok(Vec::new());
    }
    let wanted = words.width as f32 / words.height as f32;
    let mut faces = Vec::new();
    for family in engine.fonts.families() {
        ctl.check().map_err(|_| MatchFontError::Cancelled)?;
        for face in likely(engine, &family, text) {
            let stretch = wanted / face.shape;
            if STRETCH.contains(&stretch) {
                faces.push((stretch.ln().abs(), face));
            }
        }
    }
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    faces.dedup_by(|a, b| a.1.family == b.1.family && a.1.style == b.1.style);
    faces.truncate(DRAWN);
    let (h, w) = (COMPARE, ((COMPARE as f32 * wanted).round() as usize).clamp(1, LONGEST));
    let sample = resize(words.ink, words.width, words.height, w, h);
    let mut found = Vec::new();
    for (_, face) in faces {
        ctl.check().map_err(|_| MatchFontError::Cancelled)?;
        found.extend(fit(engine, words, &sample, (w, h), text, &face));
    }
    found.sort_by(|a, b| a.score.total_cmp(&b.score));
    found.truncate(most);
    Ok(found)
}

struct Face {
    family: String,
    style: String,
    postscript_name: Option<String>,
    weight: f32,
    italic: bool,
    variations: Vec<FontVariation>,
    /// Width over height of the words' ink.
    shape: f32,
    /// Ink height for a size of 1.
    tall: f32,
}

/// The faces of `family` that have every letter of `text`, with its shape from their metrics alone.
fn likely(engine: &mut TextEngine, family: &str, text: &str) -> Vec<Face> {
    let faces = engine.fonts.faces(family);
    let Some(info) = engine.fonts.fcx.collection.family_by_name(family) else { return Vec::new() };
    let fonts: Vec<_> = info.fonts().to_vec();
    let mut out = Vec::new();
    for (face, font) in faces.into_iter().zip(fonts) {
        let Some(blob) = font.load(Some(&mut engine.fonts.fcx.source_cache)) else { continue };
        let Ok(sk) = skrifa::FontRef::from_index(blob.as_ref(), font.index()) else { continue };
        let charmap = sk.charmap();
        let Some(glyphs) = text.chars().map(|c| charmap.map(c)).collect::<Option<Vec<_>>>() else { continue };
        let mut add = |style: &str, variations: Vec<FontVariation>, location: LocationRef| {
            let metrics = sk.glyph_metrics(Size::new(1.0), location);
            let (mut x, mut ink) = (0.0f32, None::<[f32; 4]>);
            for g in &glyphs {
                if let Some(b) = metrics.bounds(*g).filter(|b| b.x_max > b.x_min) {
                    let b = [x + b.x_min, b.y_min, x + b.x_max, b.y_max];
                    ink = Some(ink.map_or(b, |i| [i[0].min(b[0]), i[1].min(b[1]), i[2].max(b[2]), i[3].max(b[3])]));
                }
                x += metrics.advance_width(*g).unwrap_or(0.0);
            }
            if let Some([x0, y0, x1, y1]) = ink.filter(|i| i[2] > i[0] && i[3] > i[1]) {
                out.push(Face {
                    family: face.family.clone(),
                    style: style.to_string(),
                    postscript_name: face.postscript_name.clone(),
                    weight: face.weight,
                    italic: face.italic,
                    variations,
                    shape: (x1 - x0) / (y1 - y0),
                    tall: y1 - y0,
                });
            }
        };
        if face.instances.is_empty() {
            add(&face.style, Vec::new(), LocationRef::default());
        }
        for instance in &face.instances {
            let axes: Vec<_> = instance.coordinates.iter().map(|(tag, v)| (skrifa::Tag::new(tag), *v)).collect();
            let variations = instance.coordinates.iter().map(|(tag, v)| FontVariation { axis: String::from_utf8_lossy(tag).into_owned(), value: *v }).collect();
            add(&instance.name, variations, LocationRef::from(&sk.axes().location(axes)));
        }
    }
    out
}

/// Draw `text` in `face` and lay it over the sample.
fn fit(engine: &mut TextEngine, words: &Words, sample: &[f32], (w, h): (usize, usize), text: &str, face: &Face) -> Option<WordsMatch> {
    let size = (COMPARE as f32 / face.tall).clamp(8.0, 200.0);
    let style = CharStyle {
        font_family: face.family.clone(),
        font_style: face.style.clone(),
        postscript_name: face.postscript_name.clone(),
        weight: face.weight.round().clamp(1.0, 1000.0) as u16,
        italic: face.italic,
        size_pt: size,
        variations: face.variations.clone(),
        ..Default::default()
    };
    let layer = TextLayer { text: text.to_string(), runs: vec![TextRun { len: text.len(), style }], ..Default::default() };
    let (_, rendered) = engine.render(&layer, 72.0, PixelFormat::GRAYA8);
    let r = rendered.rect;
    let (rw, rh) = (r.width() as usize, r.height() as usize);
    if r.is_empty() || rw > 4 * LONGEST || rh > 8 * COMPARE {
        return None;
    }
    let mut px = vec![[0.0f32; 4]; rw * rh];
    rendered.surface.read_rgba_into(r, &mut px);
    let on = |i: usize| px[i][3] > 0.5;
    let (mut x0, mut y0, mut x1, mut y1) = (rw, rh, 0, 0);
    for i in (0..rw * rh).filter(|i| on(*i)) {
        (x0, y0, x1, y1) = (x0.min(i % rw), y0.min(i / rw), x1.max(i % rw + 1), y1.max(i / rw + 1));
    }
    if x0 >= x1 {
        return None;
    }
    let (iw, ih) = (x1 - x0, y1 - y0);
    let ink: Vec<f32> = (0..iw * ih).map(|i| px[(y0 + i / iw) * rw + x0 + i % iw][3]).collect();
    let drawn = resize(&ink, iw, ih, w, h);
    let (apart, both) = sample.iter().zip(&drawn).fold((0.0, 0.0), |(d, n), (a, b)| (d + (a - b).abs(), n + a + b));
    let scale = words.height as f32 / ih as f32;
    let extra = words.width as f32 / scale - iw as f32;
    let gaps = text.chars().count().saturating_sub(1).max(1) as f32;
    // A hair's difference is the picture's, not the spacing's.
    let spacing = extra / iw as f32;
    let tracking = if spacing.abs() < 0.015 { 0.0 } else { (extra / gaps / size * 1000.0).round() };
    Some(WordsMatch {
        family: face.family.clone(),
        style: face.style.clone(),
        postscript_name: face.postscript_name.clone(),
        weight: face.weight,
        italic: face.italic,
        variations: face.variations.clone(),
        score: apart / f32::max(both, 1.0) + SPACING * spacing.abs(),
        size: size * scale,
        tracking,
        origin: [-((r.x0 + x0 as i32) as f32) * scale, -((r.y0 + y0 as i32) as f32) * scale],
    })
}

/// `px` (`w` × `h`) averaged or stretched to `tw` × `th`.
fn resize(px: &[f32], w: usize, h: usize, tw: usize, th: usize) -> Vec<f32> {
    let line = |src: &[f32], n: usize, stride: usize, from: usize, tn: usize| -> Vec<f32> {
        let step = n as f32 / tn as f32;
        (0..tn)
            .map(|t| {
                let (a, b) = (t as f32 * step, (t + 1) as f32 * step);
                let (mut sum, mut weight) = (0.0, 0.0);
                for i in a as usize..(b.ceil() as usize).min(n) {
                    let share = (b.min(i as f32 + 1.0) - a.max(i as f32)).max(0.0);
                    (sum, weight) = (sum + share * src[from + i * stride], weight + share);
                }
                sum / f32::max(weight, 1e-6)
            })
            .collect()
    };
    let across: Vec<f32> = (0..h).flat_map(|y| line(px, w, 1, y * w, tw)).collect();
    let down: Vec<Vec<f32>> = (0..tw).map(|x| line(&across, h, tw, x, th)).collect();
    (0..tw * th).map(|i| down[i % tw][i / tw]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` drawn in `family`, cut close.
    fn drawn(engine: &mut TextEngine, family: &str, text: &str, tracking: f32) -> (Vec<f32>, usize, usize) {
        let style = CharStyle { font_family: family.into(), size_pt: 90.0, tracking, ..Default::default() };
        let layer = TextLayer { text: text.into(), runs: vec![TextRun { len: text.len(), style }], ..Default::default() };
        let (_, rendered) = engine.render(&layer, 72.0, PixelFormat::GRAYA8);
        let r = rendered.rect;
        let (w, h) = (r.width() as usize, r.height() as usize);
        let mut px = vec![[0.0f32; 4]; w * h];
        rendered.surface.read_rgba_into(r, &mut px);
        (px.iter().map(|p| p[3]).collect(), w, h)
    }

    #[test]
    fn the_font_size_and_spacing_of_known_words_are_found() {
        let mut engine = TextEngine::new();
        for (family, tracking) in [("Inter", 0.0), ("JetBrains Mono", 60.0)] {
            let (ink, width, height) = drawn(&mut engine, family, "Open daily", tracking);
            let found = match_words(&mut engine, &Words { ink: &ink, width, height }, "Open daily", 5, &Interrupt::NONE).unwrap();
            let same = found.iter().find(|m| m.family == family).unwrap_or_else(|| panic!("{family} isn't among {found:?}"));
            assert!((same.size - 90.0).abs() < 5.0 && (same.tracking - tracking).abs() < 25.0, "{same:?}");
        }
        let blank = match_words(&mut engine, &Words { ink: &[], width: 0, height: 0 }, "a", 5, &Interrupt::NONE).unwrap();
        assert_eq!(blank, Vec::new());
    }
}
