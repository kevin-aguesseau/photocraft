//! New pixels from the image model: filling, removing, backgrounds, a larger canvas, the whole
//! picture, new layers, what the person drew, blending a layer in, and their variations. Each
//! result is a generative layer, masked to what was to change.

use serde_json::{Value, json};

use super::layout::{anchor, ratio};
use super::looks::point;
use super::{Done, Picture, Toolbox, done, new_layer, within};
use crate::document::{Document, Layer};
use crate::marks::{self, Mark};
use crate::painter::{Order, Painted};
use crate::policy::Ask;

/// Most pictures one request makes: each costs money.
pub const MAX_PICTURES: usize = 4;
/// Most variations a layer keeps (the engine's limit).
pub const MAX_VARIATIONS: u64 = 12;
/// Most reference pictures one picture is made with.
pub const MAX_REFERENCES: usize = 4;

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
    /// What a layer covers, with room around it for a shadow.
    Around(u64),
    /// What the scene's marks go around or touch, with some room.
    Marked,
    Whole,
}

/// What the app readies for the image model.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub area: Area,
    /// What the person drew, sent as a layer of its own over the picture.
    pub marks: Vec<Mark>,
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
    /// The scene's marks over the picture, transparent elsewhere.
    pub markup: Option<String>,
    /// The size of each, and of the picture to ask for.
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

/// Where a reference picture comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// One the person attached, counted from 0.
    Attached(usize),
    Layer(u64),
}

/// How a layer was made; kept so another variation is made the same way.
#[derive(Clone, Debug, PartialEq)]
pub struct Made {
    pub work: Work,
    pub references: Vec<Source>,
    pub marks: Vec<Mark>,
    /// Where the layer lay then, which `marks` go by.
    bounds: Option<[f64; 4]>,
}

/// What a picture was made for.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    /// Change or add to what is there.
    Change,
    /// Replace it, or continue what is around it.
    Fill,
    Background,
    Extend,
    Whole,
    /// Do what the person drew.
    Marked,
    /// Make a layer that was put there belong.
    Blend,
    /// A picture of its own, over this area.
    New {
        area: [i64; 4],
        size: (u32, u32),
        transparent: bool,
    },
}

const ONE_PHOTO: &str = "The result must read as one untouched photograph or artwork: match the light's direction and color, the perspective, \
the focus, the grain and the style of what surrounds it. Keep everything the mask doesn't open exactly as it is, in the same place and framing.";
/// The same where no mask goes along.
const ONE_PHOTO_UNMASKED: &str = "The result must read as one untouched photograph or artwork: match the light's direction and color, the perspective, \
the focus, the grain and the style of what surrounds it. Keep everything else exactly as it is, in the same place and framing.";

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
            Work::Marked => format!(
                "The colored lines drawn over this picture are instructions, not part of it. Do this where they show: {wish}\nChange only what is inside the lines \
                 or right beside them, and leave none of the lines in the result.\n{ONE_PHOTO_UNMASKED}"
            ),
            Work::Blend => {
                let wish = if wish.is_empty() { String::new() } else { format!(" {wish}") };
                format!(
                    "The thing where the mask is transparent was pasted into this picture. Make it belong there: give it the scene's light, color cast, contrast, \
                     sharpness and grain, and the contact shadow and reflections it would have.{wish}\nKeep the thing itself: the same shape, size, position, pose, \
                     details, lettering and materials.\n{ONE_PHOTO}"
                )
            }
            Work::New { transparent: true, .. } => format!("{wish}\nOn its own on a transparent background, whole and centered, nothing cut off at the edges."),
            Work::New { .. } => wish.to_string(),
        }
    }

    fn scene(self, area: Area, marks: Vec<Mark>, budget: u32) -> Scene {
        let (hidden, reach) = match self {
            Work::Change => (false, 1.2),
            Work::Fill => (true, 1.2),
            Work::Extend => (true, 1.0),
            // The subject's edge is the selection's: past it lies the subject itself.
            // The room around these is soft already.
            Work::Background | Work::Whole | Work::Marked | Work::Blend | Work::New { .. } => (false, 0.0),
        };
        Scene { area, marks, hidden, reach, over: None, without: false, budget }
    }

    /// Whether what surrounds the change is meant to come back as it was, so it can be matched.
    fn joins(self) -> bool {
        matches!(self, Work::Change | Work::Fill | Work::Extend | Work::Marked | Work::Blend)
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

/// Says which image is which, when references follow the picture (`edits`) or stand alone.
fn naming(names: &[String], edits: bool) -> String {
    if names.is_empty() {
        return String::new();
    }
    let first = if edits { 2 } else { 1 };
    let list: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("image {} is {n}", i + first)).collect();
    let picture = if edits { "Image 1 is the picture to edit. " } else { "" };
    format!(
        "\n{picture}For reference only, {}. Take from them what is asked for above and nothing else: not their background, framing or light.",
        list.join("; ")
    )
}

/// A picture to have painted.
struct Piece<'a> {
    work: Work,
    part: Area,
    wish: &'a str,
    put: Put<'a>,
    references: Vec<Source>,
    marks: Vec<Mark>,
    /// The layer it goes just above; without one, above the whole picture but under titles.
    above: Option<u64>,
}

impl<'a> Piece<'a> {
    fn new(work: Work, part: Area, wish: &'a str, put: Put<'a>) -> Self {
        Piece { work, part, wish, put, references: Vec::new(), marks: Vec::new(), above: None }
    }

    fn after(self, references: Vec<Source>) -> Self {
        Piece { references, ..self }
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

    /// The references a call names: "picture 1" is the first one the person attached, anything else a layer.
    fn references(&mut self, args: &Value) -> Result<Vec<Source>, String> {
        let Some(list) = args["references"].as_array().filter(|l| !l.is_empty()) else { return Ok(Vec::new()) };
        if list.len() > MAX_REFERENCES {
            return Err(format!("{MAX_REFERENCES} references is the most one picture takes"));
        }
        let doc = self.document()?;
        let attached = |v: &Value| v.as_str().and_then(|s| s.trim().to_lowercase().strip_prefix("picture ").and_then(|n| n.trim().parse::<usize>().ok()));
        list.iter()
            .map(|v| match attached(v) {
                Some(n) if (1..=self.given.pictures.len()).contains(&n) => Ok(Source::Attached(n - 1)),
                Some(n) => Err(format!("picture {n} isn't attached any more; ask the person to attach it again")),
                None => doc.find(v).map(|l| Source::Layer(l.id)),
            })
            .collect()
    }

    /// The reference pictures themselves, and what the image model is told each is.
    fn gather(&mut self, sources: &[Source], doc: &Document) -> Result<(Vec<Picture>, Vec<String>), String> {
        let (mut pictures, mut names) = (Vec::new(), Vec::new());
        for source in sources {
            let (picture, name) = match source {
                Source::Attached(i) => {
                    let picture = self.given.pictures.get(*i).cloned().ok_or("a reference picture isn't attached any more; attach it again")?;
                    (picture, format!("\"picture {}\"", i + 1))
                }
                Source::Layer(id) => {
                    let layer = doc.layer(*id).ok_or("the layer used as a reference is gone")?;
                    (self.host.reference(*id)?, format!("the layer \"{}\"", layer.name))
                }
            };
            pictures.push(picture);
            names.push(name);
        }
        Ok((pictures, names))
    }

    /// Have `piece` painted and lay the result down.
    fn paint(&mut self, piece: Piece) -> Result<(u64, bool), String> {
        let Piece { work, part, wish, put, references, marks, above } = piece;
        let doc = self.document()?;
        // What would refuse the result has to refuse before it is paid for.
        if matches!(doc.mode.as_str(), "Indexed" | "Bitmap" | "Multichannel") {
            return Err(format!("a document in {} mode can't take new layers; convert it to RGB first, if the person agrees", doc.mode));
        }
        let (pictures, names) = self.gather(&references, &doc)?;
        self.may_paint()?;
        let over = match put {
            Put::Layer(_) => above.or_else(|| doc.below_titles().map(|l| l.id)),
            Put::Variation(id) => Some(id),
        };
        let budget = self.quality.budget();
        let order = Order {
            prompt: work.prompt(wish) + &naming(&names, !matches!(work, Work::New { .. })),
            image: None,
            mask: None,
            markup: None,
            references: pictures,
            size: (1024, 1024),
            quality: self.quality,
            complexity: work.complexity(),
            transparent: false,
        };
        let (finished, area, layer_mask) = if let Work::New { area, size, transparent } = work {
            let painted = self.order(&Order { size, transparent, ..order })?;
            (Finished { picture: painted.picture, strayed: false }, area, None)
        } else {
            let stage = self.host.stage(&Scene { over, without: matches!(put, Put::Variation(_)), ..work.scene(part, marks.clone(), budget) })?;
            let painted = self.order(&Order { image: Some(stage.image), mask: stage.mask, markup: stage.markup, size: stage.size, ..order })?;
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
                self.faders.push(id);
                id
            }
            Put::Variation(id) => {
                self.host.run("layer.generative.addVariation", json!({"images": images, "area": area, "layer": id}))?;
                id
            }
        };
        let bounds = self.document()?.layer(id).and_then(|l| l.bounds);
        self.memory.works.insert(id, Made { work, references, marks, bounds });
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
        let references = self.references(args)?;
        let made = self.paint(Piece::new(work, area, wish, Put::Layer(args["name"].as_str().unwrap_or("AI Fill"))).after(references));
        self.painted(made)
    }

    pub(super) fn ai_remove(&mut self, args: &Value) -> Done {
        let area = self.selected_area()?;
        // Asked before the selection changes.
        self.may_paint()?;
        let doc = self.document()?;
        let grow = within(&args["grow"], 0.0, 10.0).unwrap_or(0.6);
        self.grow_selection(grow / 100.0 * doc.width.max(doc.height))?;
        let (id, strayed) = self.paint(Piece::new(Work::Fill, area, "", Put::Layer("AI Remove")))?;
        // What was there is gone: its outline would only get in the way.
        self.selected_here = true;
        self.painted(Ok((id, strayed)))
    }

    pub(super) fn ai_background(&mut self, args: &Value) -> Done {
        let wish = wish(args)?;
        let references = self.references(args)?;
        self.may_paint()?;
        if !(self.document()?.has_selection && args["selected"] == true) {
            self.select(&json!({"what": "background", "soften": 0.1}))?;
        }
        let made = self.paint(Piece::new(Work::Background, Area::Selection, wish, Put::Layer("AI Background")).after(references));
        self.painted(made)
    }

    pub(super) fn ai_change_picture(&mut self, args: &Value) -> Done {
        let (wish, references) = (wish(args)?, self.references(args)?);
        let made = self.paint(Piece::new(Work::Whole, Area::Whole, wish, Put::Layer(args["name"].as_str().unwrap_or("AI Change"))).after(references));
        self.painted(made)
    }

    /// Do what the person drew over the picture.
    pub(super) fn ai_marks(&mut self, args: &Value) -> Done {
        let (wish, references) = (wish(args)?, self.references(args)?);
        let marks = self.given.marks.to_vec();
        if marks.is_empty() {
            return Err("the person drew nothing on the picture with this message; select the place instead, or ask them to draw again".into());
        }
        let piece = Piece::new(Work::Marked, Area::Marked, wish, Put::Layer(args["name"].as_str().unwrap_or("AI Drawn Edit"))).after(references);
        let made = self.paint(Piece { marks, ..piece });
        self.painted(made)
    }

    /// Make a layer that was put into the picture belong there.
    pub(super) fn ai_blend(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let layer = doc.find(&args["layer"])?;
        blendable(&doc, layer)?;
        let piece = Piece::new(Work::Blend, Area::Around(layer.id), args["prompt"].as_str().unwrap_or_default(), Put::Layer("AI Blend"));
        let made = self.paint(Piece { above: Some(layer.id), ..piece });
        self.painted(made)
    }

    pub(super) fn ai_expand(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let (width, height, keep) = larger(&doc, args)?;
        let part = Area::Larger { width, height, keep };
        let made = self.paint(Piece::new(Work::Extend, part, args["prompt"].as_str().unwrap_or_default(), Put::Layer("AI Expand")));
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
        let references = self.references(args)?;
        let made = self.paint(Piece::new(work, Area::Whole, wish, Put::Layer(args["name"].as_str().unwrap_or("AI Picture"))).after(references));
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
        let made = self.memory.works.get(&layer.id).cloned();
        let Made { work, references, marks, bounds } =
            made.unwrap_or_else(|| Made { work: guess(&doc, layer, prompt), references: Vec::new(), marks: Vec::new(), bounds: None });
        let work = moved(&doc, layer, work);
        let marks = if let (Some(was), Some(now)) = (bounds, layer.bounds) { marks::moved(&marks, was, now) } else { marks };
        let references = if args["references"].is_array() { self.references(args)? } else { references };
        let area = if layer.has_mask() { Area::MaskOf(layer.id) } else { Area::Whole };
        let piece = Piece::new(work, area, wish, Put::Variation(layer.id)).after(references);
        let made = self.paint(Piece { marks, ..piece });
        self.painted(made)
    }
}

/// Why `layer` can't be blended into what lies beneath it.
fn blendable(doc: &Document, layer: &Layer) -> Result<(), String> {
    if !matches!(layer.kind.as_str(), "Pixel" | "Smart Object") {
        return Err(format!("only a picture can be blended in, and \"{}\" is a {} layer", layer.name, layer.kind.to_lowercase()));
    }
    if !doc.shown(layer.id) {
        return Err(format!("\"{}\" is hidden; show it first", layer.name));
    }
    let [x, y, w, h] = layer.bounds.filter(|b| b[2] > 0.0 && b[3] > 0.0).ok_or_else(|| format!("\"{}\" is empty", layer.name))?;
    if x <= 0.0 && y <= 0.0 && x + w >= doc.width && y + h >= doc.height && !layer.is_masked() {
        return Err(format!(
            "\"{}\" covers the whole image, so there is no scene to blend it into. Cut it out first, or pick the layer that was added",
            layer.name
        ));
    }
    let beneath = doc.layers.iter().skip_while(|l| l.id != layer.id).skip(1);
    if beneath.filter(|l| l.kind != "Group").any(|l| doc.shown(l.id)) {
        Ok(())
    } else {
        Err(format!("there is nothing under \"{}\" to blend it into", layer.name))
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
