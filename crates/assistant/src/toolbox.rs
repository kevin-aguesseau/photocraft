//! Runs the model's tool calls as PhotoCraft commands.
//!
//! Every command goes through [`Toolbox::run`], which applies [`policy`] and keeps the original
//! pixels safe: painting on a picture the assistant didn't make happens on a copy of it, and a
//! transform turns it into a smart object first.

mod keeping;
mod layers;
mod layout;
mod looks;
mod photo;
mod pictures;

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};

use crate::agent::{Given, Hooks};
use crate::document::Document;
use crate::kept::Shared;
use crate::marks::Mark;
use crate::painter::{Painter, Quality};
use crate::policy;
use crate::tools;

pub use pictures::{Area, Finished, MAX_PICTURES, MAX_REFERENCES, MAX_VARIATIONS, Made, Scene, Source, Stage, Work};

/// Longest side of the pictures the model is sent.
pub const PREVIEW_SIDE: u32 = 1024;
/// Most commands `find_command` returns.
const MAX_FOUND: usize = 12;
/// Longest command reply passed on, in characters.
const MAX_REPLY: usize = 4000;

/// A command as `find_command` shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandInfo {
    pub id: String,
    pub label: String,
    /// Where it is in the menus ("Filter › Render"), empty when it has no place there.
    pub menu: String,
    pub params: String,
}

/// What to render.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Image,
    /// The image with the selection tinted red.
    Selection,
    /// One layer on its own.
    Layer(u64),
}

/// A small picture of the document, base64-encoded.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub data: String,
    pub mime: &'static str,
}

/// The app, as the assistant reaches it.
pub trait Host {
    /// Run a command on the turn's document.
    fn run(&mut self, command: &str, params: Value) -> Result<Value, String>;
    /// Every command there is.
    fn commands(&mut self) -> Result<Vec<CommandInfo>, String>;
    /// Render the document no larger than `max_side`.
    fn look(&mut self, view: View, max_side: u32) -> Result<Picture, String>;
    /// Render the document with what the person drew over it.
    fn look_marked(&mut self, marks: &[Mark], max_side: u32) -> Result<Picture, String>;
    /// One layer cut out on its own, in enough detail for the image model to go by.
    fn reference(&mut self, layer: u64) -> Result<Picture, String>;
    /// Ready `scene` for the image model.
    fn stage(&mut self, scene: &Scene) -> Result<Stage, String>;
    /// Ready the picture that came back for the latest stage. `joins`: what surrounds the change
    /// was to stay as it was, so match the colors to it.
    fn finish(&mut self, picture: &str, joins: bool) -> Result<Finished, String>;
}

/// What a tool call gives back to the model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub value: Value,
    pub picture: Option<Picture>,
    pub error: Option<String>,
}

impl Output {
    fn error(e: impl Into<String>) -> Output {
        Output { error: Some(e.into()), ..Output::default() }
    }
}

/// What outlives a turn: which layers the assistant made, and what for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Memory {
    /// Layers the assistant made, which it may change and delete freely.
    pub ours: BTreeSet<u64>,
    /// How the layers from the image model were made.
    pub works: BTreeMap<u64, Made>,
}

/// Where the document was before an edit. Showing and hiding layers makes no history state, so
/// the eyes are kept beside it.
struct Before {
    state: Option<String>,
    eyes: BTreeMap<u64, bool>,
}

impl Before {
    fn of(doc: &Document) -> Before {
        Before { state: doc.state.clone(), eyes: doc.layers.iter().map(|l| (l.id, l.visible)).collect() }
    }

    fn differs(&self, doc: &Document) -> bool {
        self.state != doc.state || doc.layers.iter().any(|l| self.eyes.get(&l.id).is_some_and(|v| *v != l.visible))
    }
}

/// The tools of one turn.
pub struct Toolbox<'a> {
    host: &'a mut dyn Host,
    hooks: &'a mut dyn Hooks,
    memory: &'a mut Memory,
    kept: &'a Shared,
    painter: &'a mut dyn Painter,
    quality: Quality,
    show_me: bool,
    /// What the person gave along with the message.
    given: Given<'a>,
    /// Pictures made in this turn and what they cost, US dollars.
    painted: usize,
    spent: f64,
    /// The person agreed to pictures being made.
    may_paint: bool,
    catalogue: Option<Vec<CommandInfo>>,
    /// Layers made in this turn whose strength the person can dial.
    faders: Vec<u64>,
    /// Where the document was before each edit, for `undo_last`.
    before: Vec<Before>,
    /// Whether the selection there is was made by a tool.
    selected_here: bool,
    edits: usize,
}

type Done = Result<Output, String>;

fn done(value: Value) -> Done {
    Ok(Output { value, ..Output::default() })
}

impl<'a> Toolbox<'a> {
    pub fn new(
        host: &'a mut dyn Host,
        hooks: &'a mut dyn Hooks,
        memory: &'a mut Memory,
        kept: &'a Shared,
        painter: &'a mut dyn Painter,
        quality: Quality,
        show_me: bool,
    ) -> Self {
        Toolbox {
            host,
            hooks,
            memory,
            kept,
            painter,
            quality,
            show_me,
            given: Given::default(),
            painted: 0,
            spent: 0.0,
            may_paint: false,
            catalogue: None,
            faders: Vec::new(),
            before: Vec::new(),
            selected_here: false,
            edits: 0,
        }
    }

    /// The same tools with what the person attached and drew.
    pub fn given(self, given: Given<'a>) -> Self {
        Toolbox { given, ..self }
    }

    pub fn hooks(&mut self) -> &mut dyn Hooks {
        self.hooks
    }

    /// The layers this turn made that can be faded, as far as they still exist.
    pub fn faders(&self) -> &[u64] {
        &self.faders
    }

    /// How many tool calls changed the document.
    pub fn edits(&self) -> usize {
        self.edits
    }

    /// Run one tool call.
    pub fn call(&mut self, name: &str, args: &Value) -> Output {
        if !tools::offered(name, self.show_me) {
            return Output::error(format!("there is no tool named `{name}`"));
        }
        self.dispatch(name, args).unwrap_or_else(Output::error)
    }

    fn dispatch(&mut self, name: &str, args: &Value) -> Done {
        match name {
            "look" => self.look(args),
            "read_document" => done(self.document()?.describe()),
            "find_faces" => self.find_faces(),
            "find_command" => self.find_command(args),
            "select" => self.select(args),
            "undo_last" => self.undo_last(),
            "show_plan" => self.show_plan(args),
            "remember" => self.remember(args),
            "save_look" => self.save_look(args),
            _ => self.edit(name, args),
        }
    }

    /// A tool that changes the document: remembers where it started, so `undo_last` can go back.
    fn edit(&mut self, name: &str, args: &Value) -> Done {
        let before = Before::of(&self.document()?);
        let result = match name {
            "adjust" => self.adjust(args),
            "effect" => self.effect(args),
            "change_layer" => self.change_layer(args),
            "remove_selected" => self.remove_selected(args),
            "heal_spots" => self.heal_spots(args),
            "clean_skin" => self.clean_skin(args),
            "relight" => self.relight(args),
            "change_photo_text" => self.change_photo_text(args),
            "use_look" => self.use_look(args),
            "cut_out" => self.cut_out(args),
            "add_text" => self.add_text(args),
            "change_text" => self.change_text(args),
            "place_layer" => self.place_layer(args),
            "crop" => self.crop(args),
            "resize_image" => self.resize_image(args),
            "make_sizes" => self.make_sizes(args),
            "arrange_layers" => self.arrange_layers(args),
            "layer_style" => self.layer_style(args),
            "mask" => self.mask(args),
            "ai_fill" => self.ai_fill(args),
            "ai_remove" => self.ai_remove(args),
            "ai_background" => self.ai_background(args),
            "ai_expand" => self.ai_expand(args),
            "ai_change_picture" => self.ai_change_picture(args),
            "ai_new_layer" => self.ai_new_layer(args),
            "ai_marks" => self.ai_marks(args),
            "ai_blend" => self.ai_blend(args),
            "ai_variation" => self.ai_variation(args),
            "run_command" => self.run_command(args),
            _ => Err(format!("there is no tool named `{name}`")),
        };
        // A tool that failed half way may have changed something too.
        if self.document().is_ok_and(|d| before.differs(&d)) {
            self.before.push(before);
            self.edits += 1;
        }
        result
    }

    /// The document now.
    pub fn document(&mut self) -> Result<Document, String> {
        let v = self.host.run("document.inspect", json!({}))?;
        Document::parse(&v).ok_or_else(|| "no document is open".to_string())
    }

    // ---- running commands ----

    /// Run a command the assistant may use, asking first where the policy says so.
    fn run(&mut self, command: &str, params: Value) -> Result<Value, String> {
        if let Some(why) = policy::refused(command, &params) {
            return Err(why);
        }
        let doc = self.document()?;
        let targets = targets(&doc, &params)?;
        if let Some(ask) = policy::ask(command, self.all_ours(&doc, &targets, &params))
            && !self.hooks.approve(ask, &affected(command, &doc, &targets))
        {
            return Err(format!("the person declined `{command}`. Don't try it another way; say what you would have done"));
        }
        let params = self.keep_originals(command, params, &doc, &targets)?;
        let result = self.host.run(command, params)?;
        self.note_new(command, &doc)?;
        Ok(result)
    }

    /// Whether the assistant made every layer in `targets`, with all they hold.
    fn all_ours(&self, doc: &Document, targets: &[u64], params: &Value) -> bool {
        let only_group = params["groupOnly"] == true;
        !targets.is_empty()
            && targets
                .iter()
                .all(|id| if only_group { self.memory.ours.contains(id) } else { doc.with_contents(*id).iter().all(|l| self.memory.ours.contains(l)) })
    }

    /// The pixels the person started with are never written: paint on a copy, transform a smart
    /// object. Returns the parameters aimed at the copy.
    fn keep_originals(&mut self, command: &str, mut params: Value, doc: &Document, targets: &[u64]) -> Result<Value, String> {
        if command == "image.crop" {
            params["deleteCroppedPixels"] = json!(false);
            return Ok(params);
        }
        let theirs = |id: &u64| !self.memory.ours.contains(id) && doc.layer(*id).is_some_and(|l| l.kind == "Pixel");
        let originals: Vec<u64> = targets.iter().copied().filter(theirs).collect();
        let (paints, resamples) = (policy::paints(command, &params), policy::resamples(command));
        if originals.is_empty() || !(paints || resamples) {
            return Ok(params);
        }
        let [original] = originals[..] else {
            return Err("that would change several original layers at once; do one layer at a time".into());
        };
        let copy = if paints {
            let copy = self.copy_of(original)?;
            self.memory.ours.insert(copy);
            self.faders.push(copy);
            copy
        } else {
            let v = self.host.run("layer.smartObjects.convertToSmartObject", json!({"layer": original}))?;
            new_layer(&v)?
        };
        self.host.run("layer.select", json!({"layer": copy}))?;
        if params.get("layer").is_some_and(|l| !l.is_null()) {
            params["layer"] = json!(copy);
        }
        if params.get("layers").is_some_and(|l| !l.is_null()) {
            params["layers"] = json!([copy]);
        }
        Ok(params)
    }

    fn copy_of(&mut self, id: u64) -> Result<u64, String> {
        let v = self.host.run("layer.duplicate", json!({"layer": id}))?;
        new_layer(&v)
    }

    /// Remember layers a command made, except where it only re-wrapped the person's own.
    fn note_new(&mut self, command: &str, before: &Document) -> Result<(), String> {
        let wraps = [
            "layer.smartObjects.convertTo",
            "layer.merge",
            "layer.flatten",
            "layer.new.layerFromBackground",
            "filter.convertForSmartFilters",
            "layer.rasterize",
        ];
        if wraps.iter().any(|w| command.starts_with(w)) {
            return Ok(());
        }
        let known = before.ids();
        let made: Vec<u64> = self.document()?.ids().into_iter().filter(|id| !known.contains(id)).collect();
        self.memory.ours.extend(made);
        Ok(())
    }

    /// Drop a selection a tool made once it has been used, so it doesn't limit the next edit.
    fn selection_used(&mut self) -> Result<(), String> {
        if std::mem::take(&mut self.selected_here) { self.deselect() } else { Ok(()) }
    }

    /// Select nothing. The command is off when nothing is selected, as after a step that used the selection up.
    fn deselect(&mut self) -> Result<(), String> {
        if self.document()?.has_selection {
            self.run("select.deselect", json!({}))?;
        }
        Ok(())
    }

    // ---- the general tools ----

    fn look(&mut self, args: &Value) -> Done {
        let view = match args["what"].as_str() {
            Some("selection") => View::Selection,
            Some("layer") => View::Layer(self.document()?.find(&args["layer"])?.id),
            _ => View::Image,
        };
        let picture = self.host.look(view, PREVIEW_SIDE)?;
        Ok(Output { value: json!("The picture now:"), picture: Some(picture), error: None })
    }

    /// The whole picture with what the person drew on it.
    pub(crate) fn marked_preview(&mut self) -> Option<Picture> {
        self.host.look_marked(self.given.marks, PREVIEW_SIDE).ok()
    }

    /// The whole picture, for the preview that follows edits.
    pub fn preview(&mut self) -> Option<Picture> {
        self.host.look(View::Image, PREVIEW_SIDE).ok()
    }

    fn find_faces(&mut self) -> Done {
        let doc = self.document()?;
        let v = self.host.run("image.detectFaces", json!({}))?;
        let point = |p: &Value| match (p[0].as_f64(), p[1].as_f64()) {
            (Some(x), Some(y)) => json!([tenth(x / doc.width * 100.0), tenth(y / doc.height * 100.0)]),
            _ => Value::Null,
        };
        let faces: Vec<Value> = v["faces"]
            .as_array()
            .into_iter()
            .flatten()
            .take(20)
            .filter_map(|f| {
                let r = f["rect"].as_array()?;
                let n = |i: usize| r.get(i).and_then(Value::as_f64);
                let marks: serde_json::Map<String, Value> = f["landmarks"].as_object()?.iter().map(|(k, p)| (k.clone(), point(p))).collect();
                Some(json!({"region": doc.percent([n(0)?, n(1)?, n(2)?, n(3)?]), "at": marks}))
            })
            .collect();
        done(json!({"faces": faces}))
    }

    fn find_command(&mut self, args: &Value) -> Done {
        let query = args["query"].as_str().unwrap_or_default().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        if words.is_empty() {
            return Err("say what to look for".into());
        }
        if self.catalogue.is_none() {
            self.catalogue = Some(self.host.commands()?);
        }
        let score = |c: &CommandInfo| {
            let (id, label) = (c.id.to_lowercase(), c.label.to_lowercase());
            words.iter().map(|w| usize::from(label.contains(w)) * 2 + usize::from(id.contains(w))).sum::<usize>()
        };
        let show_me = self.show_me;
        let mut hits: Vec<(usize, &CommandInfo)> = self
            .catalogue
            .iter()
            .flatten()
            // Someone learning the app may be pointed at any command.
            .filter(|c| show_me || policy::refused(&c.id, &Value::Null).is_none())
            .map(|c| (score(c), c))
            .filter(|(s, _)| *s > 0)
            .collect();
        hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.id.len().cmp(&b.1.id.len())));
        let found: Vec<Value> = hits
            .iter()
            .take(MAX_FOUND)
            .map(|(_, c)| json!({"command": c.id, "name": c.label, "menu": c.menu, "params": crate::document::clipped(&c.params, 900)}))
            .collect();
        done(json!({"commands": found, "more": hits.len().saturating_sub(MAX_FOUND)}))
    }

    fn run_command(&mut self, args: &Value) -> Done {
        let Some(command) = args["command"].as_str() else { return Err("which command? Give its id from find_command".into()) };
        let params = match &args["params"] {
            Value::Null => json!({}),
            p if p.is_object() => p.clone(),
            _ => return Err("`params` must be an object".into()),
        };
        let v = self.run(command, params)?;
        done(json!({"done": command, "result": crate::document::clipped(&v.to_string(), MAX_REPLY)}))
    }

    fn undo_last(&mut self) -> Done {
        let Some(before) = self.before.pop() else { return Err("there is nothing of yours to undo in this request".into()) };
        let doc = self.document()?;
        if doc.state != before.state {
            let Some(index) = before.state.as_deref().and_then(|s| doc.state_index(s)) else { return Err("that step can't be undone any more".into()) };
            self.host.run("history.selectState", json!({"state": index}))?;
        }
        let doc = self.document()?;
        for layer in &doc.layers {
            if let Some(visible) = before.eyes.get(&layer.id).filter(|v| **v != layer.visible) {
                self.host.run("layer.setProps", json!({"layer": layer.id, "visible": visible}))?;
            }
        }
        let now = doc.ids();
        self.faders.retain(|id| now.contains(id));
        self.edits = self.edits.saturating_sub(1);
        done(json!("undone"))
    }

    fn show_plan(&mut self, args: &Value) -> Done {
        let steps: Vec<String> = args["steps"].as_array().into_iter().flatten().filter_map(Value::as_str).take(12).map(str::to_string).collect();
        if steps.is_empty() {
            return Err("a plan needs steps".into());
        }
        let go = self.hooks.plan(args["title"].as_str().unwrap_or_default(), &steps);
        done(json!(if go {
            "The person said to go ahead. Carry out the plan."
        } else {
            "The person doesn't want this plan. Change nothing; ask what they'd like instead."
        }))
    }
}

/// The layers a command works on: the ones it names, else the selected ones.
fn targets(doc: &Document, params: &Value) -> Result<Vec<u64>, String> {
    if let Some(list) = params["layers"].as_array() {
        return list.iter().map(|l| doc.find(l).map(|l| l.id)).collect();
    }
    match &params["layer"] {
        Value::Null => Ok(if doc.selected.is_empty() { doc.active.into_iter().collect() } else { doc.selected.clone() }),
        // Other references (`{"background": true}`) would slip past the checks made on ids.
        v if v.is_object() => Err("name the layer by its id".into()),
        v => Ok(vec![doc.find(v)?.id]),
    }
}

/// The layers `command` works on, for the question to the person; nothing when it is the document itself.
fn affected(command: &str, doc: &Document, targets: &[u64]) -> String {
    match command {
        "layer.flattenImage" => describe_targets(doc, &doc.ids().into_iter().collect::<Vec<_>>()),
        "layer.mergeVisible" => describe_targets(doc, &doc.layers.iter().filter(|l| l.visible).map(|l| l.id).collect::<Vec<_>>()),
        c if c.starts_with("image.") => String::new(),
        _ => describe_targets(doc, targets),
    }
}

fn describe_targets(doc: &Document, targets: &[u64]) -> String {
    let names: Vec<&str> = targets.iter().filter_map(|id| doc.layer(*id)).map(|l| l.name.as_str()).take(4).collect();
    let more = targets.len().saturating_sub(names.len());
    let list = names.join(", ");
    if more > 0 { format!("{list} +{more}") } else { list }
}

/// The layer a command says it made.
fn new_layer(v: &Value) -> Result<u64, String> {
    v["layer"].as_u64().ok_or_else(|| "the command didn't say which layer it made".to_string())
}

fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A list of exactly `N` finite numbers.
fn numbers<const N: usize>(v: &Value) -> Option<[f64; N]> {
    let a = v.as_array().filter(|a| a.len() == N)?;
    let list: Vec<f64> = a.iter().filter_map(Value::as_f64).filter(|n| n.is_finite()).collect();
    list.try_into().ok()
}

/// A number argument held to its range.
fn within(v: &Value, low: f64, high: f64) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite()).map(|n| n.clamp(low, high))
}
