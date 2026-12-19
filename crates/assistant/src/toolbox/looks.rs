//! Selecting, adjusting and effects, and filling gaps.

use serde_json::{Map, Value, json};

use super::{Done, Output, PREVIEW_SIDE, Toolbox, View, done, new_layer, numbers, within};
use crate::document::{Document, Layer};
use crate::tools::{ADJUSTMENTS, EFFECTS};

const NOTHING: &str = "nothing matched; try another name or another way to select it";

fn longer(doc: &Document) -> f64 {
    doc.width.max(doc.height)
}

/// A percent rectangle in whole document pixels, inside the canvas.
pub(super) fn region(doc: &Document, v: &Value) -> Result<[f64; 4], String> {
    let [x, y, w, h] = numbers::<4>(v).ok_or("`region` must be [left, top, width, height] in percent")?;
    let (l, t) = ((x / 100.0 * doc.width).clamp(0.0, doc.width), (y / 100.0 * doc.height).clamp(0.0, doc.height));
    let (r, b) = (((x + w) / 100.0 * doc.width).clamp(l, doc.width), ((y + h) / 100.0 * doc.height).clamp(t, doc.height));
    let out = [l.round(), t.round(), (r - l).round(), (b - t).round()];
    if out[2] < 1.0 || out[3] < 1.0 { Err("that region is empty".into()) } else { Ok(out) }
}

pub(super) fn point(doc: &Document, v: &Value) -> Option<[f64; 2]> {
    numbers::<2>(v).map(|[x, y]| [x / 100.0 * doc.width, y / 100.0 * doc.height])
}

/// The selection command for `what`, and whether to swap the result.
fn selecting(doc: &Document, what: &str, mode: &str, args: &Value) -> Result<(&'static str, Value, bool), String> {
    let rect = |ellipse: bool| -> Result<Value, String> {
        let [x, y, w, h] = region(doc, &args["region"])?;
        Ok(json!({"x": x as i64, "y": y as i64, "width": w as i64, "height": h as i64, "ellipse": ellipse, "mode": mode}))
    };
    Ok(match what {
        "thing" => {
            let name = args["name"].as_str().map(str::trim).filter(|n| !n.is_empty()).ok_or("which thing? Give its `name`")?;
            let mut p = json!({"name": name, "mode": mode});
            if let Some(which) = args["which"].as_str() {
                p["at"] = json!(which);
            }
            ("select.byDescription", p, false)
        }
        "subject" => ("select.subject", json!({"sampleAllLayers": true, "mode": mode, "method": "auto"}), false),
        "background" if mode == "replace" => ("select.subject", json!({"sampleAllLayers": true, "method": "auto"}), true),
        "background" => return Err("`background` only replaces the selection; combine `subject` with subtract or intersect instead".into()),
        "sky" => ("select.sky", json!({"mode": mode}), false),
        "object" => {
            let mut p = json!({"sampleAllLayers": true, "mode": mode});
            match point(doc, &args["point"]) {
                Some(at) if args["region"].is_null() => p["point"] = json!(at),
                _ => p["rect"] = json!(region(doc, &args["region"])?),
            }
            ("select.object", p, false)
        }
        "color" => {
            let color = args["color"].as_str().ok_or("which colour? Give `color` as #rrggbb")?;
            let fuzziness = within(&args["tolerance"], 0.0, 200.0).unwrap_or(40.0);
            ("select.colorRange", json!({"select": "sampledColors", "color": color, "fuzziness": fuzziness, "mode": mode}), false)
        }
        "skin" => ("select.colorRange", json!({"select": "skinTones", "mode": mode}), false),
        "reds" | "yellows" | "greens" | "cyans" | "blues" | "magentas" | "highlights" | "midtones" | "shadows" => {
            ("select.colorRange", json!({"select": what, "mode": mode}), false)
        }
        "rectangle" => ("select.rect", rect(false)?, false),
        "ellipse" => ("select.rect", rect(true)?, false),
        "polygon" => {
            let points: Vec<[f64; 2]> = args["points"].as_array().into_iter().flatten().filter_map(|p| point(doc, p)).collect();
            if points.len() < 3 {
                return Err("a polygon needs at least three points".into());
            }
            ("select.lasso", json!({"points": points, "polygonal": true, "mode": mode}), false)
        }
        "everything" => ("select.all", json!({}), false),
        "opposite" => ("select.inverse", json!({}), false),
        _ => return Err(format!("can't select `{what}`")),
    })
}

/// The new layer's opacity, name and blend mode, as the `layer.newAdjustmentLayer` commands take them.
fn look_of(args: &Value, params: &mut Map<String, Value>) {
    if let Some(name) = args["name"].as_str() {
        params.insert("name".into(), json!(name));
    }
    if let Some(o) = within(&args["opacity"], 0.0, 100.0) {
        params.insert("opacity".into(), json!(o / 100.0));
    }
    if let Some(mode) = args["blend"].as_str() {
        params.insert("mode".into(), json!(mode));
    }
    if args["only_layer_below"] == true {
        params.insert("clipToPrevious".into(), json!(true));
    }
}

fn values(args: &Value) -> Result<Map<String, Value>, String> {
    match &args["values"] {
        Value::Object(o) => Ok(o.clone()),
        Value::Null => Ok(Map::new()),
        _ => Err("`values` must be an object".into()),
    }
}

impl Toolbox<'_> {
    /// Select what the person drew around; returns the last step of it, as [`selecting`] does.
    fn marked(&mut self, mode: &str) -> Result<(&'static str, Value, bool), String> {
        let loops: Vec<_> = self.given.marks.iter().filter(|m| m.is_loop()).map(|m| m.points.clone()).collect();
        let around = |points: &Vec<[f64; 2]>, mode: &str| ("select.lasso", json!({"points": points, "mode": mode}), false);
        let (last, rest) = loops.split_last().ok_or("the person drew around nothing with this message; find the place by its region instead")?;
        if rest.is_empty() {
            return Ok(around(last, mode));
        }
        if mode == "intersect" {
            return Err("they drew around several things; combine them one way only, with replace, add or subtract".into());
        }
        let next = if mode == "subtract" { mode } else { "add" };
        for (i, points) in rest.iter().enumerate() {
            let (command, params, _) = around(points, if i == 0 { mode } else { next });
            self.run(command, params)?;
        }
        Ok(around(last, next))
    }

    pub(super) fn select(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let what = args["what"].as_str().unwrap_or_default();
        if what == "nothing" {
            self.deselect()?;
            self.selected_here = false;
            return done(json!("nothing is selected now"));
        }
        let mode = args["combine"].as_str().unwrap_or("replace");
        let (command, params, swap) = if what == "marked" { self.marked(mode)? } else { selecting(&doc, what, mode, args)? };
        let result = self.run(command, params)?;
        // The selection there was is still there: it isn't what was asked for.
        if result["changed"] == false {
            return Err(format!("{NOTHING}. The selection is as it was"));
        }
        if swap {
            self.run("select.inverse", json!({}))?;
        }
        let pixels = |v: &Value| v.as_f64().filter(|p| p.is_finite()).map(|p| p / 100.0 * longer(&doc));
        if let Some(grow) = pixels(&args["grow"]) {
            self.grow_selection(grow)?;
        }
        if let Some(soft) = pixels(&args["soften"]).filter(|s| *s >= 0.1) {
            self.run("select.modify.feather", json!({"radius": soft.min(1000.0)}))?;
        }
        let now = self.document()?;
        self.selected_here = now.has_selection;
        if !now.has_selection {
            return Err(NOTHING.into());
        }
        let picture = self.host.look(View::Selection, PREVIEW_SIDE).ok();
        let mut value = json!({"selected": now.selection.map(|b| now.percent(b)), "note": "red shows what is selected"});
        // Several of them: where each is, to choose by `which`.
        if let Some(found) = result["matches"].as_array().filter(|m| m.len() > 1) {
            let place = |m: &Value| numbers::<4>(&m["bounds"]).map(|b| json!({"at": now.percent(b), "selected": m["selected"]}));
            value["found"] = found.iter().take(12).filter_map(place).collect();
        }
        Ok(Output { value, picture, error: None })
    }

    pub(super) fn grow_selection(&mut self, pixels: f64) -> Result<(), String> {
        let radius = pixels.abs().round().clamp(0.0, 500.0);
        if radius >= 1.0 {
            let command = if pixels > 0.0 { "select.modify.expand" } else { "select.modify.contract" };
            self.run(command, json!({"radius": radius as i64}))?;
        }
        Ok(())
    }

    pub(super) fn adjust(&mut self, args: &Value) -> Done {
        let kind = args["kind"].as_str().unwrap_or_default();
        let Some((_, engine)) = ADJUSTMENTS.iter().find(|(n, _)| *n == kind) else { return Err(format!("there is no adjustment `{kind}`")) };
        let mut params = values(args)?;
        look_of(args, &mut params);
        let id = self.cover(&format!("layer.newAdjustmentLayer.{engine}"), params, args)?;
        done(json!({"layer": id}))
    }

    pub(super) fn effect(&mut self, args: &Value) -> Done {
        let kind = args["kind"].as_str().unwrap_or_default();
        let Some((_, engine)) = EFFECTS.iter().find(|(n, _)| *n == kind) else { return Err(format!("there is no effect `{kind}`")) };
        let id = self.cover(&format!("layer.newFilterLayer.{engine}"), values(args)?, args)?;
        // These commands take the effect's own settings only.
        let mut look = json!({"layer": id, "name": args["name"].as_str().unwrap_or(kind)});
        if let Some(o) = within(&args["opacity"], 0.0, 100.0) {
            look["opacity"] = json!(o / 100.0);
        }
        self.run("layer.setProps", look)?;
        done(json!({"layer": id}))
    }

    /// A new adjustment or effect layer over the picture, limited to the selection when asked.
    pub(super) fn cover(&mut self, command: &str, params: Map<String, Value>, args: &Value) -> Result<u64, String> {
        let doc = self.document()?;
        let masked = args["area"] == "selection";
        if masked && !doc.has_selection {
            return Err("nothing is selected; use select first".into());
        }
        let under = match &args["above"] {
            Value::Null => doc.below_titles().ok_or("the document has no layers")?.id,
            v => doc.find(v)?.id,
        };
        // Without this the person's own selection would become the new layer's mask.
        let set_aside = doc.has_selection && !masked;
        if set_aside {
            self.deselect()?;
        }
        self.run("layer.select", json!({"layer": under}))?;
        let made = self.run(command, Value::Object(params)).and_then(|v| if v["found"] == false { Err("there is none there".into()) } else { new_layer(&v) });
        if set_aside {
            self.run("select.reselect", json!({}))?;
        }
        let id = made?;
        self.sit_above(id, under)?;
        self.faders.push(id);
        if masked {
            self.selection_used()?;
        }
        Ok(id)
    }

    /// Make sure layer `id` is just above `under` (new layers go inside an open group).
    pub(super) fn sit_above(&mut self, id: u64, under: u64) -> Result<(), String> {
        let doc = self.document()?;
        let same_stack = doc.layer(id).map(|l| l.parent) == doc.layer(under).map(|l| l.parent);
        if same_stack && doc.beneath(id) == Some(under) {
            return Ok(());
        }
        self.run("layer.moveTo", json!({"layer": id, "target": under, "position": "above"})).map(|_| ())
    }

    pub(super) fn change_layer(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let layer = doc.find(&args["layer"])?;
        let id = layer.id;
        let values = values(args)?;
        if !values.is_empty() {
            match layer.kind.as_str() {
                "Adjustment" => {
                    let mut p = values;
                    p.insert("layer".into(), json!(id));
                    self.run("layer.setAdjustment", Value::Object(p))?;
                }
                "Filter" => {
                    let mut all = layer.values().and_then(Value::as_object).cloned().unwrap_or_default();
                    all.extend(values);
                    self.run("layer.setFilterLayer", json!({"layer": id, "params": all}))?;
                }
                kind => return Err(format!("layer {id} is a {kind} layer; change_layer is for adjustment and effect layers")),
            }
        }
        if let Some(o) = within(&args["opacity"], 0.0, 100.0) {
            self.run("layer.setProps", json!({"layer": id, "opacity": o / 100.0}))?;
        }
        if !self.faders.contains(&id) {
            self.faders.push(id);
        }
        done(json!({"layer": id}))
    }

    // ---- filling gaps ----

    /// Run `command` on the topmost picture in `area`, seeing the pictures beneath it but none of
    /// the adjustments, effects and titles above, which would otherwise be baked into the result
    /// and then apply a second time.
    pub(super) fn on_picture(&mut self, command: &str, mut params: Value, area: Option<[f64; 4]>, name: &str) -> Result<u64, String> {
        let doc = self.document()?;
        let found = doc.picture(area).ok_or("there is no picture there")?;
        let (picture, made) = (found.id, found.generative().is_some());
        self.run("layer.select", json!({"layer": picture}))?;
        // Nothing paints from a layer the image model made: an empty one above it stands in.
        let stand_in = if made { Some(new_layer(&self.run("layer.new.layer", json!({"name": name}))?)?) } else { None };
        params["layer"] = json!(stand_in.unwrap_or(picture));
        params["sampleAllLayers"] = json!(true);
        let before = self.document()?.ids();
        let result = self.run_below(&doc, picture, command, params);
        let after = self.document()?;
        if let Some(id) = stand_in {
            self.host.run("layer.delete", json!({"layer": id}))?;
        }
        result?;
        let made = after.layers.iter().find(|l| !before.contains(&l.id)).ok_or("nothing was filled")?.id;
        self.run("layer.renameLayer", json!({"layer": made, "name": name}))?;
        Ok(made)
    }

    /// Run `command` with what `doc` shows over `picture` out of the way for as long as it takes.
    pub(super) fn run_below(&mut self, doc: &Document, picture: u64, command: &str, params: Value) -> Result<Value, String> {
        let over: Vec<u64> = doc.layers.iter().take_while(|l| l.id != picture).filter(|l| hides(doc, l, picture)).map(|l| l.id).collect();
        if !over.is_empty() {
            self.run("layer.setProps", json!({"layers": over, "visible": false}))?;
        }
        let result = self.run(command, params);
        if !over.is_empty() {
            self.run("layer.setProps", json!({"layers": over, "visible": true}))?;
        }
        result
    }

    pub(super) fn remove_selected(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        if !doc.has_selection {
            return Err("nothing is selected; use select first".into());
        }
        let grow = within(&args["grow"], 0.0, 10.0).unwrap_or(0.4);
        self.grow_selection(grow / 100.0 * longer(&doc))?;
        let area = self.document()?.selection;
        let id = self.on_picture("edit.contentAwareFill", json!({"output": "new"}), area, "Removed object")?;
        // What was there is gone: its outline would only get in the way.
        self.selected_here = false;
        self.deselect()?;
        done(json!({"layer": id}))
    }

    pub(super) fn heal_spots(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let spots: Vec<[f64; 3]> = args["spots"].as_array().into_iter().flatten().filter_map(numbers::<3>).take(60).collect();
        let Some(first) = spots.first().copied() else { return Err("give at least one spot as [x, y, diameter]".into()) };
        let at = |s: [f64; 3]| [s[0] / 100.0 * doc.width, s[1] / 100.0 * doc.height];
        let size = |s: [f64; 3]| (s[2] / 100.0 * longer(&doc)).clamp(2.0, 1000.0);
        let strokes: Vec<Value> = spots.iter().map(|s| json!({"points": [at(*s)], "size": size(*s), "hardness": 70})).collect();
        let [x, y] = at(first);
        let half = size(first) / 2.0;
        let area = Some([x - half, y - half, half * 2.0, half * 2.0]);
        let id = self.on_picture("paint.remove", json!({"strokes": strokes, "newLayer": true}), area, "Healed spots")?;
        self.faders.push(id);
        done(json!({"layer": id, "spots": spots.len()}))
    }

    pub(super) fn cut_out(&mut self, args: &Value) -> Done {
        let id = self.document()?.find(&args["layer"])?.id;
        let v = self.run("layer.removeBackground", json!({"layer": id, "method": "auto"}))?;
        self.selection_used()?;
        done(json!({"layer": v["layer"].as_u64().unwrap_or(id)}))
    }
}

/// Whether `l`, listed above `picture`, shows over it and isn't a group around it.
fn hides(doc: &Document, l: &Layer, picture: u64) -> bool {
    l.visible
        && doc.shown(l.id)
        && !doc.with_contents(l.id).contains(&picture)
        && !l.parent.is_some_and(|p| doc.shown(p) && !doc.with_contents(p).contains(&picture))
}
