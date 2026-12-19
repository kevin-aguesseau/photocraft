//! The open document as the assistant sees it, read from `document.inspect`.

use std::collections::BTreeSet;

use serde_json::{Value, json};

/// Most layers described to the model.
pub const MAX_LAYERS: usize = 120;

/// One layer, groups before their contents, from the top of the stack down.
#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    pub kind: String,
    pub depth: usize,
    pub parent: Option<u64>,
    pub visible: bool,
    /// Left, top, width and height in document pixels.
    pub bounds: Option<[f64; 4]>,
    raw: Value,
}

impl Layer {
    /// Pixels or a picture in a smart object.
    pub fn is_picture(&self) -> bool {
        matches!(self.kind.as_str(), "Pixel" | "Smart Object")
    }

    pub fn is_artboard(&self) -> bool {
        self.raw.get("artboard").is_some_and(|a| !a.is_null())
    }

    /// The settings of an adjustment or filter layer.
    pub fn values(&self) -> Option<&Value> {
        self.raw["adjustment"].get("params").or_else(|| self.raw["filterLayer"].get("params"))
    }

    pub fn opacity(&self) -> f64 {
        self.raw["opacity"].as_f64().unwrap_or(1.0)
    }

    /// The prompt, how many variations there are and which one shows (from 0), for a layer the
    /// image model made.
    pub fn generative(&self) -> Option<(&str, u64, u64)> {
        let g = self.raw.get("generative")?;
        Some((g["prompt"].as_str()?, g["variations"].as_u64()?, g["selected"].as_u64()?))
    }

    pub fn has_mask(&self) -> bool {
        self.raw["hasMask"] == true
    }

    /// A mask of either kind hides part of it. New adjustment layers have one that hides nothing.
    pub fn is_masked(&self) -> bool {
        self.raw["maskHides"] == true || self.raw["vectorMaskEnabled"] == true
    }

    pub fn is_clipped(&self) -> bool {
        self.raw["clipped"] == true
    }

    pub fn blend(&self) -> &str {
        self.raw["blend"].as_str().unwrap_or_default()
    }

    /// The kind of an adjustment layer.
    pub fn adjustment(&self) -> Option<&str> {
        self.raw["adjustment"]["kind"].as_str()
    }

    /// The filter command of an effect layer.
    pub fn effect(&self) -> Option<&str> {
        self.raw["filterLayer"]["command"].as_str()
    }
}

/// The document.
#[derive(Clone, Debug, PartialEq)]
pub struct Document {
    pub name: String,
    pub width: f64,
    pub height: f64,
    pub resolution: f64,
    pub mode: String,
    pub bits: u64,
    /// The selection's bounds in document pixels.
    pub selection: Option<[f64; 4]>,
    pub has_selection: bool,
    pub layers: Vec<Layer>,
    pub active: Option<u64>,
    pub selected: Vec<u64>,
    /// The history state shown now, by its stable id.
    pub state: Option<String>,
    states: Vec<String>,
}

fn rect(v: &Value) -> Option<[f64; 4]> {
    let a = v.as_array()?;
    let n = |i: usize| a.get(i).and_then(Value::as_f64);
    Some([n(0)?, n(1)?, n(2)?, n(3)?])
}

fn collect(rows: &Value, depth: usize, parent: Option<u64>, out: &mut Vec<Layer>) {
    for r in rows.as_array().into_iter().flatten() {
        let Some(id) = r["id"].as_u64() else { continue };
        out.push(Layer {
            id,
            name: r["name"].as_str().unwrap_or_default().to_string(),
            kind: r["kind"].as_str().unwrap_or_default().to_string(),
            depth,
            parent,
            visible: r["visible"] != false,
            bounds: rect(&r["bounds"]),
            raw: r.clone(),
        });
        // The document itself bounds how deep groups nest.
        collect(&r["children"], depth + 1, Some(id), out);
    }
}

impl Document {
    /// From a `document.inspect` reply.
    pub fn parse(v: &Value) -> Option<Document> {
        let mut layers = Vec::new();
        collect(&v["layers"], 0, None, &mut layers);
        let rows = v["historySelection"]["rows"].as_array();
        let state_id = |r: &Value| r["stateId"].as_str().map(str::to_string);
        Some(Document {
            name: v["name"].as_str().unwrap_or_default().to_string(),
            width: v["width"].as_f64().filter(|w| *w > 0.0)?,
            height: v["height"].as_f64().filter(|h| *h > 0.0)?,
            resolution: v["resolution"].as_f64().filter(|r| *r > 0.0).unwrap_or(72.0),
            mode: v["mode"].as_str().unwrap_or_default().to_string(),
            bits: v["depth"].as_u64().unwrap_or(8),
            selection: rect(&v["selectionBounds"]),
            has_selection: v["hasSelection"] == true,
            layers,
            active: v["activeLayer"].as_u64(),
            selected: v["selectedLayers"].as_array().into_iter().flatten().filter_map(Value::as_u64).collect(),
            state: rows.and_then(|r| r.iter().find(|r| r["current"] == true)).and_then(state_id),
            states: rows.into_iter().flatten().filter_map(state_id).collect(),
        })
    }

    pub fn layer(&self, id: u64) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    /// The layer a tool argument names: its id, or its name when only one layer has it.
    pub fn find(&self, v: &Value) -> Result<&Layer, String> {
        if let Some(id) = v.as_u64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok())) {
            return self.layer(id).ok_or_else(|| format!("there is no layer {id}; read_document lists them"));
        }
        let Some(name) = v.as_str() else { return Err("which layer? Give its id from read_document".into()) };
        let mut hits = self.layers.iter().filter(|l| l.name == name);
        match (hits.next(), hits.next()) {
            (Some(l), None) => Ok(l),
            (Some(_), Some(_)) => Err(format!("several layers are called \"{name}\"; use the layer's id")),
            _ => Err(format!("there is no layer called \"{name}\"; read_document lists them")),
        }
    }

    pub fn ids(&self) -> BTreeSet<u64> {
        self.layers.iter().map(|l| l.id).collect()
    }

    /// `id` and everything inside it.
    pub fn with_contents(&self, id: u64) -> Vec<u64> {
        let mut out = vec![id];
        for l in &self.layers {
            if l.parent.is_some_and(|p| out.contains(&p)) {
                out.push(l.id);
            }
        }
        out
    }

    /// Whether `id` and the groups around it are visible.
    pub fn shown(&self, id: u64) -> bool {
        let mut at = self.layer(id);
        while let Some(l) = at {
            if !l.visible {
                return false;
            }
            at = l.parent.and_then(|p| self.layer(p));
        }
        true
    }

    /// The topmost visible picture that reaches into `area` (document pixels), or anywhere.
    pub fn picture(&self, area: Option<[f64; 4]>) -> Option<&Layer> {
        self.layers.iter().find(|l| l.is_picture() && self.shown(l.id) && l.bounds.is_some_and(|b| area.is_none_or(|a| overlaps(a, b))))
    }

    /// The layer a new effect goes above: the topmost one that isn't text or a shape, so titles
    /// stay as they are.
    pub fn below_titles(&self) -> Option<&Layer> {
        let top = || self.layers.iter().filter(|l| l.depth == 0);
        top().find(|l| !matches!(l.kind.as_str(), "Type" | "Shape")).or_else(|| top().next())
    }

    /// The layer just beneath `id` in its own stack.
    pub fn beneath(&self, id: u64) -> Option<u64> {
        let parent = self.layer(id)?.parent;
        let mut siblings = self.layers.iter().filter(|l| l.parent == parent);
        siblings.find(|l| l.id == id)?;
        siblings.next().map(|l| l.id)
    }

    /// Where a history state is in the panel's list now.
    pub fn state_index(&self, id: &str) -> Option<usize> {
        self.states.iter().position(|s| s == id)
    }

    /// A rectangle in document pixels as percentages of the canvas.
    pub fn percent(&self, r: [f64; 4]) -> Value {
        let p = |v: f64, of: f64| (v / of * 1000.0).round() / 10.0;
        json!([p(r[0], self.width), p(r[1], self.height), p(r[2], self.width), p(r[3], self.height)])
    }

    /// What the model reads about the document: no file path, positions as percentages.
    pub fn describe(&self) -> Value {
        let layers: Vec<Value> = self.layers.iter().take(MAX_LAYERS).map(|l| self.describe_layer(l)).collect();
        let mut v = json!({
            "name": self.name,
            "size": [self.width, self.height],
            "colorMode": self.mode,
            "bitsPerChannel": self.bits,
            "selection": if self.has_selection { self.selection.map_or(json!("yes"), |b| self.percent(b)) } else { json!("none") },
            "layersTopToBottom": layers,
        });
        if self.layers.len() > MAX_LAYERS {
            v["moreLayers"] = json!(self.layers.len() - MAX_LAYERS);
        }
        v
    }

    fn describe_layer(&self, l: &Layer) -> Value {
        let mut v = json!({"id": l.id, "name": clipped(&l.name, 80), "kind": l.kind});
        if l.depth > 0 {
            v["inGroup"] = json!(l.parent);
        }
        if !l.visible {
            v["hidden"] = json!(true);
        }
        if l.is_artboard() {
            v["kind"] = json!("Artboard");
        }
        if self.active == Some(l.id) {
            v["active"] = json!(true);
        }
        if let Some(b) = l.bounds {
            v["box"] = self.percent(b);
        }
        if let Some((prompt, count, at)) = l.generative() {
            v["generated"] = json!({"prompt": clipped(prompt, 200), "variation": format!("{} of {count}", at + 1)});
        }
        if l.opacity() < 0.999 {
            v["opacity"] = json!((l.opacity() * 100.0).round());
        }
        if l.raw["blend"].as_str().is_some_and(|b| !matches!(b, "Normal" | "Pass Through")) {
            v["blend"] = l.raw["blend"].clone();
        }
        if l.raw["clipped"] == true {
            v["clipped"] = json!(true);
        }
        if let Some(kind) = l.raw["adjustment"]["kind"].as_str() {
            v["adjustment"] = json!(kind);
        }
        if let Some(command) = l.raw["filterLayer"]["command"].as_str() {
            v["effect"] = json!(command.trim_start_matches("filter."));
        }
        if let Some(values) = l.values() {
            v["values"] = changed_values(values);
        }
        if let Some(text) = l.raw["text"]["text"].as_str() {
            v["text"] = json!(clipped(text, 200));
            v["font"] = l.raw["text"]["font"].clone();
        }
        v
    }
}

/// An adjustment's settings without the ones at zero or off, which say nothing.
fn changed_values(v: &Value) -> Value {
    let Value::Object(o) = v else { return v.clone() };
    let quiet = |v: &Value| match v {
        Value::Null | Value::Bool(false) => true,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::Array(a) => a.iter().all(|n| n.as_f64() == Some(0.0)),
        _ => false,
    };
    let kept: serde_json::Map<String, Value> = o.iter().filter(|(_, v)| !quiet(v)).map(|(k, v)| (k.clone(), v.clone())).collect();
    let v = Value::Object(kept);
    if v.to_string().len() > 600 { json!("many settings") } else { v }
}

/// `s` with at most `max` characters.
pub fn clipped(s: &str, max: usize) -> String {
    if s.chars().count() <= max { s.to_string() } else { format!("{}…", s.chars().take(max).collect::<String>()) }
}

fn overlaps(a: [f64; 4], b: [f64; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::parse(&json!({
            "name": "beach.psd", "path": "/Users/someone/Private/beach.psd", "width": 2000, "height": 1000, "mode": "Rgb", "depth": 8,
            "resolution": 72.0, "hasSelection": true, "selectionBounds": [200, 100, 1000, 500], "activeLayer": 2, "selectedLayers": [2],
            "historySelection": {"rows": [{"stateId": "0", "current": false}, {"stateId": "7", "current": true}]},
            "layers": [
                {"id": 9, "name": "Title", "kind": "Type", "visible": true, "bounds": [0, 900, 400, 50], "text": {"text": "Hi", "font": "Inter"}},
                {"id": 5, "name": "Look", "kind": "Group", "visible": false, "bounds": null, "children": [
                    {"id": 4, "name": "Sun", "kind": "Pixel", "visible": true, "bounds": [0, 0, 100, 100]},
                    {"id": 3, "name": "Warm", "kind": "Adjustment", "visible": true, "bounds": null, "adjustment": {"kind": "vibrance", "params": {"vibrance": 20, "tint": 0}}}]},
                {"id": 2, "name": "Background", "kind": "Pixel", "visible": true, "bounds": [0, 0, 2000, 1000]},
            ],
        }))
        .unwrap()
    }

    #[test]
    fn the_description_leaves_the_file_path_out_and_uses_percentages() {
        let d = doc();
        let v = d.describe();
        assert!(!v.to_string().contains("Private"), "{v}");
        assert_eq!(v["selection"], json!([10.0, 10.0, 50.0, 50.0]));
        assert_eq!(v["layersTopToBottom"][3]["values"], json!({"vibrance": 20}));
        assert_eq!(v["layersTopToBottom"][3]["inGroup"], 5);
    }

    #[test]
    fn layers_are_found_by_id_or_a_name_only_one_has() {
        let d = doc();
        assert_eq!(d.find(&json!(4)).unwrap().name, "Sun");
        assert_eq!(d.find(&json!("4")).unwrap().name, "Sun");
        assert_eq!(d.find(&json!("Warm")).unwrap().id, 3);
        assert!(d.find(&json!("Nope")).is_err() && d.find(&Value::Null).is_err());
        assert_eq!(d.with_contents(5), [5, 4, 3]);
    }

    #[test]
    fn new_effects_go_under_titles_and_hidden_pictures_are_skipped() {
        let d = doc();
        assert_eq!(d.below_titles().unwrap().id, 5);
        assert_eq!(d.picture(None).unwrap().id, 2, "the one above is in a hidden group");
        assert_eq!(d.beneath(5), Some(2));
        assert_eq!(d.beneath(2), None);
        assert_eq!((d.state.as_deref(), d.state_index("7")), (Some("7"), Some(1)));
    }
}
