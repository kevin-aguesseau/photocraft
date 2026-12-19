//! New pixels from the image model: filling, removing, backgrounds, a larger canvas, the whole
//! picture, new layers, and their variations. Each result is a generative layer, masked to what
//! was to change.

use serde_json::{Value, json};

use super::layout::{anchor, ratio};
use super::looks::point;
use super::{Done, Toolbox, done, new_layer, within};
use crate::document::{Document, Layer};
use crate::painter::{Order, Painted};
use crate::policy::Ask;

/// Most pictures one request makes: each costs money.
pub const MAX_PICTURES: usize = 4;
/// Most variations a layer keeps (the engine's limit).
pub const MAX_VARIATIONS: u64 = 12;

/// Which part of the document a picture is for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Area {
    /// What is selected.
    Selection,
    /// What a canvas this large gains when the picture stays at `keep` (an `image.canvasSize` anchor).
    Larger {
        width: f64,
        height: f64,
        keep: &'static str,
    },
    /// What a layer's mask shows.
    MaskOf(u64),
    Whole,
}

/// What the app readies for the image model.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    pub area: Area,
    /// Keep what is there now from the model, so it can't paint it back.
    pub hidden: bool,
    /// How far the result reaches past what changes, to blend in, in percent of its longer side.
    pub reach: f64,
    /// Leave out what lies over this layer, and the layer itself when `without` is set.
    pub over: Option<u64>,
    pub without: bool,
    /// About how many pixels to ask for at most.
    pub budget: u32,
}

/// What the app readied. Pictures are base64 PNGs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stage {
    pub image: String,
    /// Transparent where the picture may change.
    pub mask: Option<String>,
    /// The size of both, and of the picture to ask for.
    pub size: (u32, u32),
    /// Where they lie in the document: left, top, width and height in pixels.
    pub area: [i64; 4],
    /// The mask for the new layer over `area`.
    pub layer_mask: Option<String>,
}

/// A picture that came back, ready to place.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Finished {
    pub picture: String,
    /// What should have stayed the same came back different, so the join may show.
    pub strayed: bool,
}

/// What a picture was made for; kept so another variation is made the same way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// Change or add to what is there.
    Change,
    /// Replace it, or continue what is around it.
    Fill,
    Background,
    Extend,
    Whole,
    /// A picture of its own, over this area.
    New {
        area: [i64; 4],
        size: (u32, u32),
        transparent: bool,
    },
}

const ONE_PHOTO: &str = "The result must read as one untouched photograph or artwork: match the light's direction and color, the perspective, \
the focus, the grain and the style of what surrounds it. Keep everything the mask doesn't open exactly as it is, in the same place and framing.";

impl Work {
    /// What the model is told. `wish` is what the person wants to see, perhaps nothing.
    fn prompt(self, wish: &str) -> String {
        let wish = wish.trim();
        match self {
            Work::Change => format!("Edit this picture only where the mask is transparent: {wish}\n{ONE_PHOTO}"),
            Work::Fill if wish.is_empty() => format!(
                "The dark, blurred patch is a gap where the mask is transparent. Fill it by continuing what surrounds it, as if nothing had ever been there. \
                 Add no new objects.\n{ONE_PHOTO}"
            ),
            Work::Fill => format!("The dark, blurred patch is a gap where the mask is transparent. Fill it with this: {wish}\n{ONE_PHOTO}"),
            Work::Background => format!(
                "Replace the background, where the mask is transparent, with this: {wish}\nKeep the subject exactly as it is: same shape, pose, size and \
                 position. Where it stands on or near something, give it a believable contact shadow. Match the new background's light and perspective to the subject."
            ),
            Work::Extend => {
                let wish = if wish.is_empty() { String::new() } else { format!(" In the new part: {wish}") };
                format!(
                    "The dark, blurred border is the part of the picture that is missing, where the mask is transparent. Continue the picture into it \
                     naturally, carrying on its lines, textures and horizon. Don't repeat the subject.{wish}\n{ONE_PHOTO}"
                )
            }
            Work::Whole => format!("{wish}\nKeep the composition, the framing and everyone's and everything's identity and shape unless this asks otherwise."),
            Work::New { transparent: true, .. } => format!("{wish}\nOn its own on a transparent background, whole and centered, nothing cut off at the edges."),
            Work::New { .. } => wish.to_string(),
        }
    }

    fn scene(self, area: Area, budget: u32) -> Scene {
        let (hidden, reach) = match self {
            Work::Change => (false, 1.2),
            Work::Fill => (true, 1.2),
            Work::Extend => (true, 1.0),
            // The subject's edge is the selection's: past it lies the subject itself.
            Work::Background | Work::Whole | Work::New { .. } => (false, 0.0),
        };
        Scene { area, hidden, reach, over: None, without: false, budget }
    }

    /// Whether what surrounds the change is meant to come back as it was, so it can be matched.
    fn joins(self) -> bool {
        matches!(self, Work::Change | Work::Fill | Work::Extend)
    }

    /// The least planning that does the job: more invites changes nobody asked for.
    fn complexity(self) -> &'static str {
        match self {
            Work::Whole => "medium",
            Work::New { .. } => "high",
            _ => "low",
        }
    }
}

/// Where the result goes.
enum Put<'a> {
    /// A new layer of this name above the picture.
    Layer(&'a str),
    /// Another variation of this layer.
    Variation(u64),
}

fn wish(args: &Value) -> Result<&str, String> {
    let w = args["prompt"].as_str().unwrap_or_default().trim();
    if w.is_empty() { Err("describe what should appear in `prompt`".into()) } else { Ok(w) }
}

impl Toolbox<'_> {
    /// US dollars spent on pictures in this turn.
    pub fn spent(&self) -> f64 {
        self.spent
    }

    /// Whether another picture may be made: not too many, and with the person's OK.
    fn may_paint(&mut self) -> Result<(), String> {
        if self.painted >= MAX_PICTURES {
            return Err(format!("that is {MAX_PICTURES} pictures in this request already, the most there may be; stop here and say what you'd try next"));
        }
        if !self.may_paint {
            self.may_paint = self.hooks.approve(Ask::Paint, "");
        }
        if self.may_paint { Ok(()) } else { Err("the person declined to have pictures made. Don't try another way to make one".into()) }
    }

    fn order(&mut self, order: &Order) -> Result<Painted, String> {
        let cancel = self.hooks.cancel();
        let painted = self.painter.paint(order, &cancel).map_err(|e| e.to_string())?;
        self.painted += 1;
        self.spent += painted.cost;
        Ok(painted)
    }

    /// Have `work` painted over `area` and lay the result down.
    fn paint(&mut self, work: Work, part: Area, wish: &str, put: &Put) -> Result<(u64, bool), String> {
        let doc = self.document()?;
        // What would refuse the result has to refuse before it is paid for.
        if matches!(doc.mode.as_str(), "Indexed" | "Bitmap" | "Multichannel") {
            return Err(format!("a document in {} mode can't take new layers; convert it to RGB first, if the person agrees", doc.mode));
        }
        self.may_paint()?;
        let over = match put {
            Put::Layer(_) => doc.below_titles().map(|l| l.id),
            Put::Variation(id) => Some(*id),
        };
        let budget = self.quality.budget();
        let order = Order {
            prompt: work.prompt(wish),
            image: None,
            mask: None,
            size: (1024, 1024),
            quality: self.quality,
            complexity: work.complexity(),
            transparent: false,
        };
        let (finished, area, layer_mask) = if let Work::New { area, size, transparent } = work {
            let painted = self.order(&Order { size, transparent, ..order })?;
            (Finished { picture: painted.picture, strayed: false }, area, None)
        } else {
            let stage = self.host.stage(&Scene { over, without: matches!(put, Put::Variation(_)), ..work.scene(part, budget) })?;
            let painted = self.order(&Order { image: Some(stage.image), mask: stage.mask, size: stage.size, ..order })?;
            (self.host.finish(&painted.picture, work.joins())?, stage.area, stage.layer_mask)
        };
        // The picture fits the document it was made from, and takes a while.
        let now = self.document()?;
        if (now.width, now.height) != (doc.width, doc.height) {
            return Err("the image's size was changed while the picture was being made, so it no longer fits".into());
        }
        if let Area::Larger { width, height, keep } = part {
            self.host.run("image.canvasSize", json!({"width": width, "height": height, "anchor": keep, "extensionColor": "transparent"}))?;
        }
        let images = json!([finished.picture]);
        let id = match put {
            Put::Layer(name) => {
                let v = self
                    .host
                    .run("layer.generative.place", json!({"images": images, "area": area, "mask": layer_mask, "prompt": wish, "name": name, "layer": over}))?;
                let id = new_layer(&v)?;
                self.memory.ours.insert(id);
                self.memory.works.insert(id, work);
                self.faders.push(id);
                id
            }
            Put::Variation(id) => {
                self.host.run("layer.generative.addVariation", json!({"images": images, "area": area, "layer": id}))?;
                *id
            }
        };
        Ok((id, finished.strayed))
    }

    fn painted(&mut self, made: Result<(u64, bool), String>) -> Done {
        let (id, strayed) = made?;
        self.selection_used()?;
        let note = if strayed { "the model changed more than it was asked to, so look closely at the edges" } else { "look at the edges before you report" };
        done(json!({"layer": id, "note": note}))
    }

    fn selected_area(&mut self) -> Result<Area, String> {
        if self.document()?.has_selection { Ok(Area::Selection) } else { Err("nothing is selected; use select first".into()) }
    }

    pub(super) fn ai_fill(&mut self, args: &Value) -> Done {
        let (wish, area) = (wish(args)?, self.selected_area()?);
        let work = if args["replace"] == true { Work::Fill } else { Work::Change };
        let made = self.paint(work, area, wish, &Put::Layer(args["name"].as_str().unwrap_or("AI Fill")));
        self.painted(made)
    }

    pub(super) fn ai_remove(&mut self, args: &Value) -> Done {
        let area = self.selected_area()?;
        // Asked before the selection changes.
        self.may_paint()?;
        let doc = self.document()?;
        let grow = within(&args["grow"], 0.0, 10.0).unwrap_or(0.6);
        self.grow_selection(grow / 100.0 * doc.width.max(doc.height))?;
        let (id, strayed) = self.paint(Work::Fill, area, "", &Put::Layer("AI Remove"))?;
        // What was there is gone: its outline would only get in the way.
        self.selected_here = true;
        self.painted(Ok((id, strayed)))
    }

    pub(super) fn ai_background(&mut self, args: &Value) -> Done {
        let wish = wish(args)?;
        self.may_paint()?;
        if !(self.document()?.has_selection && args["selected"] == true) {
            self.select(&json!({"what": "background", "soften": 0.1}))?;
        }
        let made = self.paint(Work::Background, Area::Selection, wish, &Put::Layer("AI Background"));
        self.painted(made)
    }

    pub(super) fn ai_change_picture(&mut self, args: &Value) -> Done {
        let made = self.paint(Work::Whole, Area::Whole, wish(args)?, &Put::Layer(args["name"].as_str().unwrap_or("AI Change")));
        self.painted(made)
    }

    pub(super) fn ai_expand(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let (width, height, keep) = larger(&doc, args)?;
        let part = Area::Larger { width, height, keep };
        let made = self.paint(Work::Extend, part, args["prompt"].as_str().unwrap_or_default(), &Put::Layer("AI Expand"));
        self.painted(made)
    }

    pub(super) fn ai_new_layer(&mut self, args: &Value) -> Done {
        let wish = wish(args)?;
        let doc = self.document()?;
        let size = match args["shape"].as_str() {
            Some("wide") => (1536, 1024),
            Some("tall") => (1024, 1536),
            _ => (1024, 1024),
        };
        let work = Work::New { area: spot(&doc, size, args), size, transparent: args["cut_out"] != false };
        let made = self.paint(work, Area::Whole, wish, &Put::Layer(args["name"].as_str().unwrap_or("AI Picture")));
        self.painted(made)
    }

    pub(super) fn ai_variation(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let layer = doc.find(&args["layer"])?;
        let Some((prompt, count, shown)) = layer.generative() else { return Err("that layer wasn't made by the image model, so it has no variations".into()) };
        if let Some(number) = args["show"].as_u64() {
            if number < 1 || number > count {
                return Err(format!("that layer has {count} variations, numbered from 1"));
            }
            self.host.run("layer.generative.selectVariation", json!({"layer": layer.id, "index": number - 1}))?;
            return done(json!({"layer": layer.id, "showing": number}));
        }
        if count >= MAX_VARIATIONS {
            return Err(format!("that layer has {MAX_VARIATIONS} variations, the most it keeps"));
        }
        // Showing the one that shows changes nothing, and fails now if the layer is locked.
        self.host.run("layer.generative.selectVariation", json!({"layer": layer.id, "index": shown}))?;
        let wish = args["prompt"].as_str().filter(|p| !p.trim().is_empty()).unwrap_or(prompt);
        let work = self.memory.works.get(&layer.id).copied().unwrap_or_else(|| guess(&doc, layer, prompt));
        let work = moved(&doc, layer, work);
        let area = if layer.has_mask() { Area::MaskOf(layer.id) } else { Area::Whole };
        let made = self.paint(work, area, wish, &Put::Variation(layer.id));
        self.painted(made)
    }
}

/// What a layer from an earlier session was made for, as far as it shows.
fn guess(doc: &Document, layer: &Layer, prompt: &str) -> Work {
    let covers = layer.bounds.is_some_and(|[x, y, w, h]| x <= 0.0 && y <= 0.0 && x + w >= doc.width && y + h >= doc.height);
    match (layer.has_mask(), prompt.trim().is_empty()) {
        (true, true) => Work::Fill,
        (true, false) => Work::Change,
        (false, _) if covers => Work::Whole,
        (false, _) => {
            let b = layer.bounds.unwrap_or([0.0, 0.0, doc.width, doc.height]);
            let size = if b[2] > b[3] * 1.25 {
                (1536, 1024)
            } else if b[3] > b[2] * 1.25 {
                (1024, 1536)
            } else {
                (1024, 1024)
            };
            Work::New { area: b.map(|v| v.round() as i64), size, transparent: true }
        }
    }
}

/// `work` for a new picture where its layer lies now, inside the canvas.
fn moved(doc: &Document, layer: &Layer, work: Work) -> Work {
    let (Work::New { area, size, transparent }, Some([x, y, w, h])) = (work, layer.bounds) else { return work };
    let fit = (doc.width / area[2] as f64).min(doc.height / area[3] as f64).min(1.0);
    let (aw, ah) = ((area[2] as f64 * fit).floor().max(1.0), (area[3] as f64 * fit).floor().max(1.0));
    let start = |mid: f64, len: f64, of: f64| (mid - len / 2.0).clamp(0.0, (of - len).max(0.0)).round() as i64;
    Work::New { area: [start(x + w / 2.0, aw, doc.width), start(y + h / 2.0, ah, doc.height), aw as i64, ah as i64], size, transparent }
}

/// The canvas `ai_expand` asks for, and which side of it the picture stays at.
fn larger(doc: &Document, args: &Value) -> Result<(f64, f64, &'static str), String> {
    let toward = args["toward"].as_str().unwrap_or("all");
    let keep = match toward {
        "left" => "right",
        "right" => "left",
        "up" => "bottom",
        "down" => "top",
        _ => "center",
    };
    if let Some(aspect) = args["aspect"].as_str() {
        let r = ratio(aspect).ok_or("`aspect` must look like 16:9")?;
        let (w, h) = (doc.width.max(doc.height * r).round(), doc.height.max(doc.width / r).round());
        if w - doc.width < 1.0 && h - doc.height < 1.0 {
            return Err("the picture has that shape already".into());
        }
        let wider = w > doc.width;
        return Ok((w, h, if wider == matches!(keep, "left" | "right") { keep } else { "center" }));
    }
    let by = within(&args["by"], 1.0, 100.0).ok_or("give `aspect`, or `by` in percent")? / 100.0;
    let (w, h) = match toward {
        "left" | "right" => (1.0 + by, 1.0),
        "up" | "down" => (1.0, 1.0 + by),
        _ => (1.0 + 2.0 * by, 1.0 + 2.0 * by),
    };
    Ok(((doc.width * w).round(), (doc.height * h).round(), keep))
}

/// Where a new picture of `size` goes: `width` percent of the canvas wide, whole inside it.
fn spot(doc: &Document, size: (u32, u32), args: &Value) -> [i64; 4] {
    let shape = f64::from(size.0) / f64::from(size.1);
    let width = within(&args["width"], 2.0, 100.0).unwrap_or(40.0) / 100.0 * doc.width;
    let w = width.min(doc.width).min(doc.height * shape).floor().max(1.0);
    let h = (w / shape).floor().clamp(1.0, doc.height);
    let (cx, cy) = match (point(doc, &args["at"]), args["place"].as_str()) {
        (Some([x, y]), _) => (x, y),
        (None, place) => {
            let (x, y, _) = anchor(doc, place.unwrap_or("center"));
            (x, y)
        }
    };
    // A spot at an edge keeps its margin: the picture is pushed inside, not centered on it.
    let m = super::layout::MARGIN / 100.0 * doc.width.min(doc.height);
    let start = |mid: f64, len: f64, of: f64| {
        let room = (of - len).max(0.0);
        let edge = m.min(room / 2.0);
        (mid - len / 2.0).clamp(edge, room - edge).round() as i64
    };
    [start(cx, w, doc.width), start(cy, h, doc.height), w as i64, h as i64]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::parse(&json!({"width": 3000, "height": 2000, "layers": []})).unwrap()
    }

    #[test]
    fn a_larger_canvas_never_cuts_and_keeps_the_picture_on_the_right_side() {
        let d = doc();
        for (args, wider, taller, keep) in [
            (json!({"aspect": "16:9"}), true, false, "center"),
            (json!({"aspect": "16:9", "toward": "right"}), true, false, "left"),
            (json!({"aspect": "1:1", "toward": "right"}), false, true, "center"),
            (json!({"by": 20, "toward": "up"}), false, true, "bottom"),
            (json!({"by": 10}), true, true, "center"),
        ] {
            let (w, h, k) = larger(&d, &args).unwrap();
            assert_eq!((w > d.width, h > d.height, k), (wider, taller, keep), "{args}");
            assert!(w >= d.width && h >= d.height, "{args}");
        }
        assert!(larger(&d, &json!({"aspect": "3:2"})).is_err() && larger(&d, &json!({})).is_err());
    }

    #[test]
    fn a_new_picture_lies_whole_inside_the_canvas() {
        let d = doc();
        for args in [json!({}), json!({"place": "bottom right"}), json!({"at": [99, 1], "width": 80}), json!({"width": 100, "place": "top"})] {
            for size in [(1024, 1024), (1024, 1536), (1536, 1024)] {
                let [x, y, w, h] = spot(&d, size, &args);
                assert!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= 3000 && y + h <= 2000, "{args}: {x} {y} {w} {h}");
            }
        }
        let [x, y, w, h] = spot(&d, (1024, 1024), &json!({"place": "bottom right"}));
        assert!(x + w / 2 > 1500 && y + h / 2 > 1000);
    }
}
