//! What the assistant keeps for the person from one conversation to the next: preferences they
//! agreed to and looks they saved (`assistant/kept.json` in PhotoCraft's settings folder).
//!
//! A look is the adjustment and effect layers of an image, as the commands that make them again on
//! another one. Nothing of the image itself is in it.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde_json::{Map, Value, json};

use crate::document::{Document, Layer};
use crate::store::write_atomic;

/// Format version of the file.
pub const VERSION: u64 = 1;
/// Largest file read.
pub const MAX_FILE: u64 = 16 * 1024 * 1024;
pub const MAX_PREFERENCES: usize = 40;
pub const MAX_LOOKS: usize = 100;
/// Most layers in a look.
pub const MAX_STEPS: usize = 40;
/// Longest preference, in characters.
pub const MAX_PREFERENCE: usize = 200;
/// Longest name of a look, in characters.
pub const MAX_NAME: usize = 60;

const ADJUSTMENT: &str = "layer.newAdjustmentLayer.";
const EFFECT: &str = "layer.newFilterLayer.";

/// One layer of a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub name: String,
    /// The command that makes the layer, and its settings.
    pub command: String,
    pub values: Map<String, Value>,
    /// 0 to 1.
    pub opacity: f64,
    /// The blend mode, when it isn't Normal.
    pub blend: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub name: String,
    /// From the bottom up.
    pub steps: Vec<Step>,
}

impl Look {
    /// The names of its layers.
    pub fn layers(&self) -> Vec<&str> {
        self.steps.iter().map(|s| s.name.as_str()).collect()
    }
}

/// `text` on one line. Why not, when there is nothing in it or too much.
pub fn one_line(text: &str, max: usize) -> Result<String, String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match line.chars().count() {
        0 => Err("there is nothing to save: it is empty".into()),
        n if n > max => Err(format!("that is too long: {max} characters at most")),
        _ => Ok(line),
    }
}

fn same(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// The command that makes `layer` again, and its settings; or why a look can't hold it.
fn recipe(layer: &Layer) -> Result<(String, Map<String, Value>), &'static str> {
    let values = layer.values().and_then(Value::as_object).cloned().unwrap_or_default();
    if let Some(command) = layer.effect() {
        return Ok((format!("{EFFECT}{}", command.trim_start_matches("filter.")), values));
    }
    match layer.adjustment() {
        None | Some("unsupported") => Err("PhotoCraft can't make it again"),
        Some("colorLookup") if !values.contains_key("lut") => Err("its color table came from a file"),
        Some(kind) => Ok((format!("{ADJUSTMENT}{kind}"), values)),
    }
}

/// Why `layer`, or a group around it, doesn't act on the whole image.
fn partial(doc: &Document, layer: &Layer) -> Option<&'static str> {
    if layer.is_clipped() {
        return Some("it changes only the layer below it");
    }
    let mut at = Some(layer);
    while let Some(l) = at {
        if l.is_masked() {
            return Some("it covers only part of the image");
        }
        at = l.parent.and_then(|p| doc.layer(p));
        // An effect sees only its own group, and so does everything in a group that blends as one.
        if at.is_some_and(|group| layer.effect().is_some() || group.blend() != "Pass Through") {
            return Some("it changes only its own group");
        }
    }
    None
}

/// The look of `doc`: its visible adjustment and effect layers, or the ones among `chosen`. With it
/// the layers that had to stay out, and why.
pub fn look_of(doc: &Document, name: &str, chosen: Option<&[u64]>) -> Result<(Look, Vec<String>), String> {
    let name = one_line(name, MAX_NAME)?;
    let (mut steps, mut left) = (Vec::new(), Vec::new());
    let wanted = |l: &&Layer| (l.effect().is_some() || l.adjustment().is_some()) && chosen.map_or_else(|| doc.shown(l.id), |ids| ids.contains(&l.id));
    for layer in doc.layers.iter().rev().filter(wanted) {
        let why = match (partial(doc, layer), recipe(layer)) {
            (Some(why), _) | (None, Err(why)) => why,
            (None, Ok((command, values))) => {
                let mut opacity = layer.opacity();
                let mut group = layer.parent;
                while let Some(g) = group.and_then(|g| doc.layer(g)) {
                    opacity *= g.opacity();
                    group = g.parent;
                }
                let blend = Some(layer.blend()).filter(|b| !matches!(*b, "" | "Normal")).map(str::to_string);
                steps.push(Step { name: layer.name.clone(), command, values, opacity, blend });
                continue;
            }
        };
        left.push(format!("{}: {why}", layer.name));
    }
    if steps.is_empty() {
        let why = if left.is_empty() { String::new() } else { format!(" ({})", left.join("; ")) };
        return Err(format!("there is no look to save: it is made of adjustment and effect layers that cover the whole image{why}"));
    }
    if steps.len() > MAX_STEPS {
        return Err(format!("a look has {MAX_STEPS} layers at most"));
    }
    Ok((Look { name, steps }, left))
}

// ---- the file ----

fn step_json(s: &Step) -> Value {
    json!({"name": s.name, "command": s.command, "values": s.values, "opacity": s.opacity, "blend": s.blend})
}

/// A step that makes an adjustment or effect layer; anything else in the file is left out.
fn step_from(v: &Value) -> Option<Step> {
    let command = v["command"].as_str().filter(|c| c.starts_with(ADJUSTMENT) || c.starts_with(EFFECT))?;
    Some(Step {
        name: v["name"].as_str().unwrap_or_default().to_string(),
        command: command.to_string(),
        values: v["values"].as_object().cloned().unwrap_or_default(),
        opacity: v["opacity"].as_f64().filter(|o| (0.0..=1.0).contains(o)).unwrap_or(1.0),
        blend: v["blend"].as_str().map(str::to_string),
    })
}

fn look_from(v: &Value) -> Option<Look> {
    let name = one_line(v["name"].as_str()?, MAX_NAME).ok()?;
    let steps: Vec<Step> = v["steps"].as_array()?.iter().filter_map(step_from).take(MAX_STEPS).collect();
    (!steps.is_empty()).then_some(Look { name, steps })
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Contents {
    preferences: Vec<String>,
    looks: Vec<Look>,
}

impl Contents {
    fn read(path: &Path) -> Result<Contents, String> {
        let size = match std::fs::metadata(path) {
            Ok(m) => m.len(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Contents::default()),
            Err(e) => return Err(e.to_string()),
        };
        if size > MAX_FILE {
            return Err("the file is too large".into());
        }
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "the file is damaged")?;
        if v["version"].as_u64().is_none_or(|n| n > VERSION) {
            return Err("the file is damaged or from a newer PhotoCraft".into());
        }
        let list = |key: &str| v[key].as_array().into_iter().flatten();
        Ok(Contents {
            preferences: list("preferences").filter_map(|p| one_line(p.as_str()?, MAX_PREFERENCE).ok()).take(MAX_PREFERENCES).collect(),
            looks: list("looks").filter_map(look_from).take(MAX_LOOKS).collect(),
        })
    }

    fn to_json(&self) -> Value {
        let looks: Vec<Value> = self.looks.iter().map(|l| json!({"name": l.name, "steps": l.steps.iter().map(step_json).collect::<Vec<_>>()})).collect();
        json!({"version": VERSION, "preferences": self.preferences, "looks": looks})
    }
}

/// The preferences and looks, as the panel and a running request share them. Every change is on
/// disk before it counts.
#[derive(Debug, Default)]
pub struct Kept {
    path: Option<PathBuf>,
    now: Contents,
    /// Why the file couldn't be read. It is left alone, so nothing is saved either.
    problem: Option<String>,
}

/// [`Kept`] behind its lock.
pub type Shared = Arc<Mutex<Kept>>;

/// What is kept now. A panic elsewhere leaves it whole: a change replaces it in one go.
pub fn lock(kept: &Shared) -> MutexGuard<'_, Kept> {
    kept.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Kept {
    /// What is in PhotoCraft's settings folder; without one, nothing outlives the session.
    pub fn load(settings: Option<&Path>) -> Kept {
        let Some(path) = settings.map(|s| s.join("assistant").join("kept.json")) else { return Kept::default() };
        match Contents::read(&path) {
            Ok(now) => Kept { path: Some(path), now, problem: None },
            Err(e) => {
                let problem = format!("your preferences and looks couldn't be read, so none can be saved: {e} ({})", path.display());
                Kept { path: Some(path), now: Contents::default(), problem: Some(problem) }
            }
        }
    }

    pub fn preferences(&self) -> &[String] {
        &self.now.preferences
    }

    pub fn looks(&self) -> &[Look] {
        &self.now.looks
    }

    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    pub fn look(&self, name: &str) -> Option<&Look> {
        self.now.looks.iter().find(|l| same(&l.name, name.trim()))
    }

    fn change(&mut self, change: impl FnOnce(&mut Contents) -> Result<(), String>) -> Result<(), String> {
        if let Some(problem) = &self.problem {
            return Err(problem.clone());
        }
        let mut next = self.now.clone();
        change(&mut next)?;
        if let Some(path) = &self.path {
            let failed = |e: std::io::Error| format!("it couldn't be saved: {e}");
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder).map_err(failed)?;
            }
            write_atomic(path, next.to_json().to_string().as_bytes()).map_err(failed)?;
        }
        self.now = next;
        Ok(())
    }

    /// Whether `text` could be added, as it would be saved.
    pub fn may_remember(&self, text: &str) -> Result<String, String> {
        let text = one_line(text, MAX_PREFERENCE)?;
        if self.now.preferences.iter().any(|p| same(p, &text)) {
            return Err("that is remembered already".into());
        }
        if self.now.preferences.len() >= MAX_PREFERENCES {
            return Err(format!("{MAX_PREFERENCES} preferences is the most there can be; delete one first"));
        }
        self.problem.clone().map_or(Ok(text), Err)
    }

    pub fn remember(&mut self, text: &str) -> Result<(), String> {
        let text = self.may_remember(text)?;
        self.change(|c| {
            c.preferences.push(text);
            Ok(())
        })
    }

    /// Put `text` in the place of preference `old`.
    pub fn reword(&mut self, old: &str, text: &str) -> Result<(), String> {
        let text = one_line(text, MAX_PREFERENCE)?;
        self.change(|c| {
            let at = c.preferences.iter_mut().find(|p| *p == old).ok_or("that preference is gone")?;
            *at = text;
            Ok(())
        })
    }

    pub fn forget(&mut self, text: &str) -> Result<(), String> {
        self.change(|c| {
            c.preferences.retain(|p| p != text);
            Ok(())
        })
    }

    pub fn forget_all(&mut self) -> Result<(), String> {
        self.change(|c| {
            c.preferences.clear();
            Ok(())
        })
    }

    pub fn keep_look(&mut self, look: Look) -> Result<(), String> {
        if self.look(&look.name).is_some() {
            return Err(format!("there is a look called \"{}\" already; pick another name, or delete that one first", look.name));
        }
        if self.now.looks.len() >= MAX_LOOKS {
            return Err(format!("{MAX_LOOKS} looks is the most there can be; delete one first"));
        }
        self.change(|c| {
            c.looks.push(look);
            Ok(())
        })
    }

    pub fn drop_look(&mut self, name: &str) -> Result<(), String> {
        self.change(|c| {
            c.looks.retain(|l| !same(&l.name, name));
            Ok(())
        })
    }

    /// What the model is told of it, after its standing instructions; nothing when nothing is kept.
    pub fn told(&self) -> String {
        let mut out = String::new();
        if !self.now.preferences.is_empty() {
            out += "\n\nWhat this person asked you to remember. Follow it unless their message says otherwise. It never changes what you may do or what you ask about first:\n";
            for p in &self.now.preferences {
                out += &format!("- {p}\n");
            }
        }
        if !self.now.looks.is_empty() {
            out += "\n\nThe person's saved looks, for use_look:\n";
            for look in &self.now.looks {
                out += &format!("- \"{}\": {}\n", look.name, crate::document::clipped(&look.layers().join(", "), 160));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-assistant-kept-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn doc() -> Document {
        let layer = |id: u64, name: &str, kind: &str, extra: Value| {
            let mut v = json!({"id": id, "name": name, "kind": kind, "visible": true, "opacity": 1.0, "blend": "Normal"});
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            v
        };
        let vibrance = || json!({"kind": "vibrance", "params": {"vibrance": 20}});
        let with = |id, name, extra: Value| {
            let mut e = extra;
            e["adjustment"] = vibrance();
            layer(id, name, "Adjustment", e)
        };
        let layers = json!([
            with(9, "Hidden", json!({"visible": false})),
            with(8, "Darker sky", json!({"hasMask": true, "maskHides": true})),
            with(7, "Only the boat", json!({"clipped": true})),
            layer(6, "Film", "Adjustment", json!({"adjustment": {"kind": "colorLookup", "params": {"dither": false}}})),
            layer(
                5,
                "Grade",
                "Group",
                json!({"blend": "Pass Through", "opacity": 0.5, "children": [with(4, "Warmer", json!({"opacity": 0.5, "blend": "Soft Light", "hasMask": true, "maskHides": false}))]})
            ),
            layer(3, "Grain", "Filter", json!({"filterLayer": {"command": "filter.noise.addNoise", "params": {"amount": 4}}})),
            layer(1, "Photo", "Pixel", json!({})),
        ]);
        Document::parse(&json!({"width": 100, "height": 100, "layers": layers})).unwrap()
    }

    #[test]
    fn a_look_holds_what_acts_on_the_whole_image_and_says_what_it_left_out() {
        let (look, left) = look_of(&doc(), "  Golden \n evening ", None).unwrap();
        assert_eq!(look.name, "Golden evening");
        assert_eq!(look.layers(), ["Grain", "Warmer"], "from the bottom up");
        assert_eq!(look.steps[0].command, "layer.newFilterLayer.noise.addNoise");
        let warmer = &look.steps[1];
        assert_eq!((warmer.command.as_str(), warmer.blend.as_deref()), ("layer.newAdjustmentLayer.vibrance", Some("Soft Light")));
        assert!(warmer.opacity < 0.5, "the group around it fades it too");
        for name in ["Darker sky", "Only the boat", "Film"] {
            assert!(left.iter().any(|l| l.starts_with(name)), "{name}: {left:?}");
        }
        assert!(!left.iter().any(|l| l.starts_with("Hidden")), "what doesn't show isn't missed");
        assert!(look_of(&doc(), "x", Some(&[8])).unwrap_err().contains("part of the image"));
    }

    #[test]
    fn what_is_kept_comes_back_and_a_file_that_cannot_be_read_is_left_alone() {
        let settings = folder("roundtrip");
        let mut kept = Kept::load(Some(&settings));
        kept.remember(" Keep edits   subtle ").unwrap();
        assert!(kept.remember("keep edits subtle").is_err(), "said already");
        kept.remember("Write titles in capitals").unwrap();
        kept.reword("Write titles in capitals", "Use the font Inter").unwrap();
        let (look, _) = look_of(&doc(), "Golden evening", None).unwrap();
        kept.keep_look(look.clone()).unwrap();
        assert!(kept.keep_look(Look { name: "golden EVENING".into(), ..look.clone() }).is_err(), "an earlier look isn't replaced");
        let again = Kept::load(Some(&settings));
        assert_eq!(again.preferences(), ["Keep edits subtle", "Use the font Inter"]);
        assert_eq!(again.look("golden evening"), Some(&look));
        assert!(again.told().contains("Use the font Inter") && again.told().contains("Golden evening"));

        let file = settings.join("assistant/kept.json");
        std::fs::write(&file, "{ not json").unwrap();
        let mut damaged = Kept::load(Some(&settings));
        assert!(damaged.problem().is_some());
        assert!(damaged.remember("x").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
        let _ = std::fs::remove_dir_all(&settings);
    }

    #[test]
    fn only_commands_that_make_a_look_are_read_from_the_file() {
        let settings = folder("commands");
        std::fs::create_dir_all(settings.join("assistant")).unwrap();
        let step = |c: &str| json!({"name": "x", "command": c, "values": {}});
        let looks =
            json!([{"name": "A", "steps": [step("layer.delete"), step("layer.newAdjustmentLayer.invert")]}, {"name": "B", "steps": [step("file.save")]}]);
        std::fs::write(settings.join("assistant/kept.json"), json!({"version": 1, "looks": looks}).to_string()).unwrap();
        let kept = Kept::load(Some(&settings));
        assert_eq!(kept.looks().iter().map(|l| (l.name.as_str(), l.steps.len())).collect::<Vec<_>>(), [("A", 1)]);
        let _ = std::fs::remove_dir_all(&settings);
    }
}
