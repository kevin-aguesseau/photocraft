//! Select › By Description: "the red car", "hair", "the tree on the right". A [`Finder`] (SAM 3 on
//! this computer, see `photocraft_segment`) finds the things; this module decides which of them
//! were meant and turns them into a selection. Select › Subject and Sky and Remove Background ask
//! the same finder when there is one, and work as before without it.

use std::ops::ControlFlow;
use std::sync::{Arc, OnceLock};

use photocraft_algo::segment::{Region, Sampler, named};
use photocraft_geom::Rect;
pub use photocraft_segment::{Failure, Finder, Found, GRID, Picture, Stage, Watch};
use serde_json::{Value, json};

use crate::commands::CommandSpec;
use crate::jobs::JobCtx;
use crate::smartselect_cmds::{apply, mode, with_doc_sampler};
use crate::{EngineError, Result, Session};

pub const CMD: &str = "select.byDescription";

/// What every new session starts with.
static INSTALLED: OnceLock<Arc<dyn Finder>> = OnceLock::new();

/// The finder sessions made from now on use. The apps call it once, at the start.
pub fn install_finder(finder: Arc<dyn Finder>) {
    let _ = INSTALLED.set(finder);
}

/// A session's finder (a slot).
pub struct FinderSlot(Option<Arc<dyn Finder>>);

impl Default for FinderSlot {
    fn default() -> Self {
        Self(INSTALLED.get().cloned())
    }
}

impl Session {
    /// Use `finder` in this session.
    pub fn set_finder(&mut self, finder: Arc<dyn Finder>) {
        *self.slot_or_default_mut::<FinderSlot>() = FinderSlot(Some(finder));
    }

    /// The finder, when it can be asked now.
    pub fn finder(&self) -> Option<Arc<dyn Finder>> {
        self.slot_or_default::<FinderSlot>().0.clone().filter(|f| f.ready())
    }
}

// ---------------------------------------------------------------- Which one

/// Which of the things found were meant.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Which {
    All,
    /// The furthest that way (x right, y down), or of several the ones on that side.
    Toward(f32, f32),
    Middle,
    Biggest,
    Smallest,
}

impl Which {
    fn parse(word: &str) -> Option<Self> {
        Some(match word {
            "all" => Which::All,
            "left" | "leftmost" => Which::Toward(-1.0, 0.0),
            "right" | "rightmost" => Which::Toward(1.0, 0.0),
            "top" | "topmost" | "highest" => Which::Toward(0.0, -1.0),
            "bottom" | "bottommost" | "lowest" => Which::Toward(0.0, 1.0),
            "middle" | "center" | "centre" => Which::Middle,
            "biggest" | "largest" => Which::Biggest,
            "smallest" | "tiniest" => Which::Smallest,
            _ => return None,
        })
    }
}

/// A description: what to look for (the finder knows things, not places), which of them, and
/// whether it asks for several. "Her hair" and "the man's hat" have an owner, the most prominent
/// woman or man.
#[derive(Clone, Debug, PartialEq)]
struct Phrase {
    name: String,
    owner: Option<String>,
    which: Which,
    several: bool,
}

/// Words before the name that say nothing about the thing.
const BEFORE: [&str; 19] =
    ["select", "the", "a", "an", "my", "her", "his", "their", "our", "your", "its", "this", "that", "these", "those", "all", "every", "each", "both"];
/// Words after a place: "the right-hand side", "the top left corner".
const AFTER_PLACE: [&str; 7] = ["side", "hand", "corner", "half", "part", "edge", "area"];
const PICTURE: [&str; 7] = ["picture", "photo", "photograph", "image", "frame", "screen", "canvas"];
/// "Left hand" names the hand, not its place in the picture.
const BODY: [&str; 15] = ["hand", "arm", "eye", "ear", "leg", "foot", "shoulder", "knee", "elbow", "cheek", "shoe", "wing", "sleeve", "eyebrow", "glove"];

fn phrase(text: &str) -> Phrase {
    let text = text.to_lowercase().replace('-', " ");
    let mut words: Vec<&str> = text.split_whitespace().map(|w| w.trim_matches(|c: char| !c.is_alphanumeric())).filter(|w| !w.is_empty()).collect();
    let mut which = Which::All;
    let mut several = false;
    let mut owner = None;
    while let Some(first) = words.first().filter(|w| BEFORE.contains(w)) {
        match *first {
            "her" => owner = Some("woman".to_string()),
            "his" => owner = Some("man".to_string()),
            _ => {}
        }
        several |= matches!(*first, "all" | "every" | "each" | "both" | "these" | "those");
        words.remove(0);
    }
    if let [first, next, ..] = words[..]
        && first != "all"
        // "Top hat", "center piece"
        && !matches!(first, "top" | "bottom" | "center" | "centre")
        && !BODY.contains(&next)
        && !AFTER_PLACE.contains(&next)
        && let Some(w) = Which::parse(first)
    {
        which = w;
        words.remove(0);
    }
    if let Some((name, place)) = place_at_end(&words) {
        which = place;
        words.truncate(name);
    }
    let whose = words.iter().enumerate().find_map(|(i, w)| w.strip_suffix("'s").or(w.strip_suffix("’s")).map(|who| (i, who)));
    if let Some((i, who)) = whose.filter(|(i, _)| i + 1 < words.len()) {
        owner = Some(words[..i].iter().copied().chain([who]).collect::<Vec<_>>().join(" "));
        words.drain(..=i);
    }
    let plural = words.last().is_some_and(|w| (w.ends_with('s') && !w.ends_with("ss")) || matches!(*w, "people" | "men" | "women" | "children"));
    Phrase { name: words.join(" "), owner, which, several: several || plural }
}

/// "… on the far right", "… in the top left corner of the picture": how many words are before it,
/// and the place.
fn place_at_end(words: &[&str]) -> Option<(usize, Which)> {
    let strip = |words: &mut &[&str], any: &[&str]| {
        while let [rest @ .., last] = *words
            && any.contains(last)
        {
            *words = rest;
        }
    };
    let mut left = words;
    if let [rest @ .., "of" | "in", "the" | "this", last] = left
        && PICTURE.contains(last)
    {
        left = rest;
    }
    strip(&mut left, &AFTER_PLACE);
    let (mut to, mut middle, mut any) = ((0.0f32, 0.0f32), false, false);
    while let [rest @ .., last] = left {
        match Which::parse(last) {
            Some(Which::Toward(x, y)) => to = (to.0 + x, to.1 + y),
            Some(Which::Middle) => middle = true,
            _ => break,
        }
        (left, any) = (rest, true);
    }
    strip(&mut left, &["far", "very", "the", "her", "his", "their"]);
    let [rest @ .., "on" | "at" | "in" | "to"] = left else { return None };
    // "In the middle left" is on the left.
    let which = if to != (0.0, 0.0) {
        Which::Toward(to.0, to.1)
    } else if middle {
        Which::Middle
    } else {
        return None;
    };
    (any && !rest.is_empty()).then_some((rest.len(), which))
}

/// The share of the largest thing's area another needs to be the one somebody points out by its
/// place: not the speck behind it.
const NOTABLE: f32 = 0.1;

/// A thing seen: its index, its area, and its centre from the picture's middle.
type Seen = (usize, f32, [f32; 2]);

/// The indices of the ones meant among `found`.
fn choose(found: &[Found], phrase: &Phrase) -> Vec<usize> {
    let seen: Vec<Seen> = found
        .iter()
        .enumerate()
        .filter_map(|(i, f)| f.extent().map(|(area, [x0, y0, x1, y1])| (i, area, [(x0 + x1) / 2.0 - 0.5, (y0 + y1) / 2.0 - 0.5])))
        .collect();
    let largest = seen.iter().map(|s| s.1).fold(0.0, f32::max);
    let most = |key: &dyn Fn(&Seen) -> f32, least_area: f32| -> Vec<usize> {
        seen.iter().filter(|s| s.1 >= least_area).max_by(|a, b| key(a).total_cmp(&key(b))).map(|s| s.0).into_iter().collect()
    };
    let notable = NOTABLE * largest;
    match phrase.which {
        Which::All => seen.iter().map(|s| s.0).collect(),
        Which::Biggest => most(&|s| s.1, 0.0),
        Which::Smallest => most(&|s| -s.1, 0.0),
        Which::Toward(x, y) => {
            let along = |s: &Seen| s.2[0] * x + s.2[1] * y;
            let side: Vec<usize> = seen.iter().filter(|s| along(s) > 0.0).map(|s| s.0).collect();
            if phrase.several && !side.is_empty() { side } else { most(&along, notable) }
        }
        Which::Middle => {
            let off = |s: &Seen| s.2[0].hypot(s.2[1]);
            let near: Vec<usize> = seen.iter().filter(|s| off(s) < 0.2).map(|s| s.0).collect();
            if phrase.several && !near.is_empty() { near } else { most(&|s| -off(s), notable) }
        }
    }
}

/// Of `found`, the things on the most prominent of `owners`; all of them when none is.
fn owned(found: Vec<Found>, owners: &[Found]) -> Vec<Found> {
    let covers = |f: &Found| f.extent().map_or(0.0, |e| e.0);
    let Some(owner) = owners.iter().max_by(|a, b| covers(a).total_cmp(&covers(b))) else { return found };
    let on = |f: &Found| {
        let cells = || f.logits.iter().zip(&owner.logits).filter(|(l, _)| **l > 0.0);
        2 * cells().filter(|(_, o)| **o > 0.0).count() > cells().count()
    };
    if found.iter().any(on) { found.into_iter().filter(on).collect() } else { found }
}

// ---------------------------------------------------------------- Looking

/// About the longest side of the pictures a finder gets. Its own input is 1008 pixels a side.
const LOOK_SIDE: usize = 1500;

fn picture(smp: &dyn Sampler, area: Rect) -> Picture {
    let step = ((area.width().max(area.height()) as usize) / LOOK_SIDE).max(1);
    let img = smp.rgb_scaled(area, step);
    Picture { width: img.w, height: img.h, rgb: img.px.iter().flat_map(|p| p.map(|v| (v * 255.0).round() as u8)).collect() }
}

/// Ask for `names` in `area`, reporting between `lo` and `hi` of the job.
fn ask(finder: &dyn Finder, picture: &Picture, names: &[&str], ctx: &JobCtx, (lo, hi): (f32, f32)) -> Result<Vec<Vec<Found>>> {
    let watch = |stage: Stage, done: f32| {
        let (from, to, message) = match stage {
            Stage::Loading => (0.0, 0.4, "Loading the model"),
            Stage::Studying => (0.4, 0.9, "Studying the picture"),
            Stage::Finding => (0.9, 1.0, "Finding it"),
        };
        ctx.progress(lo + (hi - lo) * (from + (to - from) * done.clamp(0.0, 1.0)), message);
        if ctx.cancelled() { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    };
    finder.find(picture, names, &watch).map_err(|e| match e {
        Failure::Cancelled => EngineError::Cancelled,
        Failure::Failed(why) => EngineError::Other(why),
    })
}

/// Everything any of `found` covers, as one grid.
fn together<'a>(found: impl IntoIterator<Item = &'a Found>) -> Option<Vec<f32>> {
    found.into_iter().map(|f| f.logits.clone()).reduce(|a, b| a.iter().zip(&b).map(|(a, b)| a.max(*b)).collect())
}

/// Things at most this share of the picture's sides are looked at again, closer.
const CLOSER: f32 = 0.6;
/// The room left around them.
const ROOM: f32 = 0.15;

/// The part of `area` around what `grid` covers, and whether looking at it alone shows more.
fn around(area: Rect, grid: &[f32]) -> Option<(Rect, bool)> {
    let whole = Found { score: 1.0, logits: grid.to_vec() };
    let (_, [x0, y0, x1, y1]) = whole.extent()?;
    let (w, h) = (area.width() as f32, area.height() as f32);
    let room = ROOM * ((x1 - x0) * w).max((y1 - y0) * h);
    let part = Rect::new(
        area.x0 + (x0 * w - room).floor() as i32,
        area.y0 + (y0 * h - room).floor() as i32,
        area.x0 + (x1 * w + room).ceil() as i32,
        area.y0 + (y1 * h + room).ceil() as i32,
    )
    .intersect(&area);
    let small = part.width() as f32 <= CLOSER * w && part.height() as f32 <= CLOSER * h;
    Some((part, small && w.max(h) > 2.0 * GRID as f32))
}

/// The region of `grid` over `area`. A small thing on a big picture covers few grid cells, so the
/// finder looks again at the part of the picture around it, for a finer edge.
fn outline(finder: &dyn Finder, smp: &dyn Sampler, area: Rect, grid: &[f32], names: &[&str], ctx: &JobCtx, (lo, hi): (f32, f32)) -> Result<Option<Region>> {
    let Some((part, closer)) = around(area, grid) else { return Ok(None) };
    let (w, h) = (area.width() as f32, area.height() as f32);
    let mut look = (area, grid.to_vec());
    let split = lo + (hi - lo) * 0.9;
    if closer {
        // The first look's cells, seen from the part.
        let before = |i: usize| {
            let at = |v: usize, from: i32, len: i32, start: i32, full: f32| {
                let px = (from - start) as f32 + (v as f32 + 0.5) * len as f32 / GRID as f32;
                ((px * GRID as f32 / full) as usize).min(GRID - 1)
            };
            let (x, y) = (at(i % GRID, part.x0, part.width() as i32, area.x0, w), at(i / GRID, part.y0, part.height() as i32, area.y0, h));
            grid.get(y * GRID + x).is_some_and(|l| *l > 0.0)
        };
        let again = ask(finder, &picture(smp, part), names, ctx, (lo, split))?;
        // Only what was meant: the part may show others.
        let same = again.iter().flatten().filter(|f| {
            let (mut on, mut n) = (0usize, 0usize);
            for (i, _) in f.logits.iter().enumerate().filter(|(_, l)| **l > 0.0) {
                (on, n) = (on + usize::from(before(i)), n + 1);
            }
            2 * on > n
        });
        if let Some(closer) = together(same) {
            let (mut both, mut either) = (0usize, 0usize);
            for (i, l) in closer.iter().enumerate() {
                (both, either) = (both + usize::from(*l > 0.0 && before(i)), either + usize::from(*l > 0.0 || before(i)));
            }
            // Up close it can take the thing for something else.
            if 2 * both > either {
                look = (part, closer);
            }
        }
    }
    let region = ctx.stage(split, hi, "Fitting the edge", |ctl| named::region(smp, look.0, &look.1, GRID, ctl));
    region.map_err(|_| EngineError::Cancelled)
}

// ---------------------------------------------------------------- Subject and Sky

/// A subject is usually somebody; of several, the ones about as large as the largest.
const SOMEBODY: [&str; 2] = ["person", "animal"];
const PROMINENT: f32 = 0.25;
/// Without anybody, the surest of these that is neither a speck nor everything.
const SOMETHING: [&str; 6] = ["tree", "building", "vehicle", "boat", "flower", "food"];
const SUBJECT_AREA: std::ops::RangeInclusive<f32> = 0.005..=0.9;

/// The subject of `area`, or `None` when the finder doesn't know one.
pub(crate) fn find_subject(finder: &dyn Finder, smp: &dyn Sampler, area: Rect, ctx: &JobCtx, (lo, hi): (f32, f32)) -> Result<Option<Region>> {
    let (picture, half) = (picture(smp, area), lo + (hi - lo) * 0.5);
    let area_of = |f: &Found| f.extent().map_or(0.0, |e| e.0);
    let found = ask(finder, &picture, &SOMEBODY, ctx, (lo, half))?;
    let largest = found.iter().flatten().map(area_of).fold(0.0, f32::max);
    if SUBJECT_AREA.start() <= &largest {
        let grid = together(found.iter().flatten().filter(|f| area_of(f) >= PROMINENT * largest)).unwrap_or_default();
        return outline(finder, smp, area, &grid, &SOMEBODY, ctx, (half, hi));
    }
    let found = ask(finder, &picture, &SOMETHING, ctx, (half, half))?;
    let things = SOMETHING.iter().zip(&found).flat_map(|(name, f)| f.iter().map(move |f| (*name, f)));
    let Some((name, f)) = things.filter(|(_, f)| SUBJECT_AREA.contains(&area_of(f))).max_by(|a, b| a.1.score.total_cmp(&b.1.score)) else {
        return Ok(None);
    };
    outline(finder, smp, area, &f.logits, &[name], ctx, (half, hi))
}

/// [`find_subject`] over `layer`'s pixels in `doc` (or the composite), read in the document's CMYK
/// profile, which a worker thread doesn't have.
pub(crate) fn find_subject_in(
    finder: &dyn Finder,
    doc: &photocraft_doc::Document,
    layer: Option<photocraft_doc::LayerId>,
    all_layers: bool,
    area: Rect,
    ctx: &JobCtx,
    span: (f32, f32),
) -> Result<Option<Region>> {
    let cmyk = photocraft_compose::cmyk_space(doc);
    photocraft_color::convert::with_cmyk_space(cmyk.as_ref(), || with_doc_sampler(doc, layer, all_layers, |smp, _| find_subject(finder, smp, area, ctx, span)))
}

/// The sky in `area`.
pub(crate) fn find_sky(finder: &dyn Finder, smp: &dyn Sampler, area: Rect, ctx: &JobCtx) -> Result<Option<Region>> {
    let found = ask(finder, &picture(smp, area), &["sky"], ctx, (0.0, 0.5))?;
    let Some(grid) = together(found.iter().flatten()) else { return Ok(None) };
    outline(finder, smp, area, &grid, &["sky"], ctx, (0.5, 1.0))
}

/// What is on skin, or taken for it, and isn't.
const NOT_SKIN: [&str; 6] = ["eye", "eyebrow", "mouth", "beard", "hair", "glasses"];
/// How far the room left around those reaches, in the finder's own units of certainty.
const CLEAR: f32 = 2.0;

/// The bare skin in `area`, without eyes, brows, mouths and beards.
pub(crate) fn find_skin(finder: &dyn Finder, smp: &dyn Sampler, area: Rect, ctx: &JobCtx, (lo, hi): (f32, f32)) -> Result<Option<Region>> {
    let at = |t: f32| lo + (hi - lo) * t;
    let seen = picture(smp, area);
    let first = ask(finder, &seen, &["skin"], ctx, (lo, at(0.3)))?;
    let Some(grid) = together(first.iter().flatten()) else { return Ok(None) };
    let Some((part, closer)) = around(area, &grid) else { return Ok(None) };
    let (look, seen, grid) = if closer {
        let seen = picture(smp, part);
        let again = ask(finder, &seen, &["skin"], ctx, (at(0.3), at(0.5)))?;
        match together(again.iter().flatten()) {
            Some(grid) => (part, seen, grid),
            None => return Ok(None),
        }
    } else {
        (area, seen, grid)
    };
    let others = ask(finder, &seen, &NOT_SKIN, ctx, (at(0.5), at(0.9)))?;
    let skin = match together(others.iter().flatten()) {
        Some(other) => grid.iter().zip(&other).map(|(s, o)| s.min(-o - CLEAR)).collect(),
        None => grid,
    };
    ctx.stage(at(0.9), hi, "Fitting the edge", |ctl| named::region(smp, look, &skin, GRID, ctl)).map_err(|_| EngineError::Cancelled)
}

// ---------------------------------------------------------------- The command

/// Why the command is off without a finder.
pub const NO_MODEL: &str = "selecting by description needs the SAM 3 model, which isn't on this computer";

fn enabled(s: &Session) -> std::result::Result<(), String> {
    s.active().ok_or("no document open")?;
    if s.finder().is_some() { Ok(()) } else { Err(NO_MODEL.into()) }
}

fn run(s: &mut Session, p: &Value) -> Result<Value> {
    let bad = |msg: &str| EngineError::BadParams { cmd: CMD.into(), msg: msg.into() };
    let finder = s.finder().ok_or_else(|| EngineError::Other(NO_MODEL.into()))?;
    let mut wanted = phrase(p.get("name").and_then(Value::as_str).ok_or_else(|| bad("say what to select in `name`"))?);
    if let Some(at) = p.get("at").and_then(Value::as_str) {
        wanted.which = Which::parse(at).ok_or_else(|| bad("`at` is all, left, right, top, bottom, middle, biggest or smallest"))?;
    }
    if wanted.name.is_empty() {
        return Err(bad("say what to select in `name`"));
    }
    let d = s.active().ok_or(EngineError::NoDocument)?;
    let (doc, layer) = (d.doc.clone(), d.active_layer);
    let all_layers = p.get("sampleAllLayers").and_then(Value::as_bool).unwrap_or(true);
    let m = mode(p, "replace");
    let name = wanted.name.clone();
    crate::jobs::run(
        s,
        "Select By Description",
        true,
        move |ctx| {
            with_doc_sampler(&doc, layer, all_layers, |smp, doc| {
                let area = doc.bounds();
                let names: Vec<&str> = [Some(&wanted.name), wanted.owner.as_ref()].into_iter().flatten().map(String::as_str).collect();
                let mut found = ask(&*finder, &picture(smp, area), &names, ctx, (0.0, 0.5))?.into_iter();
                let found = owned(found.next().unwrap_or_default(), &found.next().unwrap_or_default());
                let chosen = choose(&found, &wanted);
                let Some(grid) = together(chosen.iter().filter_map(|i| found.get(*i))) else { return Ok((None, Vec::new())) };
                let region = outline(&*finder, smp, area, &grid, &[&wanted.name], ctx, (0.5, 1.0))?;
                let px = |v: f32, len: u32| (v * len as f32).round() as i32;
                let matches = found.iter().enumerate().filter_map(|(i, f)| {
                    let (_, [x0, y0, x1, y1]) = f.extent()?;
                    let (w, h) = (area.width(), area.height());
                    let bounds = [px(x0, w), px(y0, h), px(x1 - x0, w), px(y1 - y0, h)];
                    Some(json!({"bounds": bounds, "sure": (f.score * 100.0).round(), "selected": chosen.contains(&i)}))
                });
                Ok((region, matches.collect()))
            })
        },
        move |s, (region, matches): (Option<Region>, Vec<Value>)| {
            let mut out = apply(s, "Select By Description", region.as_ref(), m)?;
            out["name"] = json!(name);
            out["matches"] = json!(matches);
            Ok(out)
        },
    )
}

pub fn specs() -> Vec<CommandSpec> {
    vec![CommandSpec {
        id: CMD,
        label: "By Description…",
        menu: &["Select"],
        shortcut: None,
        params: r##"{"name":str,"at":"all|left|right|top|bottom|middle|biggest|smallest"?,"mode":"replace|add|subtract|intersect"="replace","sampleAllLayers":bool=true} → {selected, changed, bounds [x,y,w,h], name, matches [{bounds, sure (percent), selected}]} (name says what to select in a few English words: "her hair", "the red car", "the tree on the right"; at picks one of several and overrides the place in name; runs the SAM 3 model on this computer, uploads nothing, and is unavailable without it)"##,
        enabled,
        run,
        journal: true,
    }]
}

#[cfg(test)]
mod tests;
