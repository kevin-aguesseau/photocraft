//! Organising layers, styles and masks.

use serde_json::{Value, json};

use super::{Done, Toolbox, done, new_layer, within};
use crate::tools::STYLES;

/// Most steps one `arrange_layers` call runs.
const MAX_STEPS: usize = 200;

impl Toolbox<'_> {
    pub(super) fn arrange_layers(&mut self, args: &Value) -> Done {
        let steps = args["steps"].as_array().filter(|s| !s.is_empty()).ok_or("give at least one step")?;
        let mut results = Vec::new();
        for step in steps.iter().take(MAX_STEPS) {
            // One step that can't be done doesn't stop the others; the model reads which.
            results.push(match self.arrange(step) {
                Ok(v) => v,
                Err(e) => json!({"step": step, "error": e}),
            });
        }
        let failed = results.iter().filter(|r| r.get("error").is_some()).count();
        if failed == results.len() {
            return Err(Value::Array(results).to_string());
        }
        done(json!({"steps": results}))
    }

    fn arrange(&mut self, step: &Value) -> Result<Value, String> {
        let doc = self.document()?;
        let what = step["do"].as_str().unwrap_or_default();
        if what == "group" {
            let ids = step["layers"].as_array().into_iter().flatten().map(|l| doc.find(l).map(|l| l.id)).collect::<Result<Vec<u64>, String>>()?;
            if ids.is_empty() {
                return Err("`layers` lists the layers to group".into());
            }
            self.run("layer.select", json!({"layers": ids}))?;
            let name = step["name"].as_str().unwrap_or("Group");
            let group = new_layer(&self.run("layer.groupLayers", json!({"name": name}))?)?;
            return Ok(json!({"group": group, "name": name}));
        }
        let id = doc.find(&step["layer"])?.id;
        let name = || step["name"].as_str().ok_or_else(|| "this step needs a `name`".to_string());
        let set = |key: &str, value: Value| {
            let mut p = json!({"layer": id});
            p[key] = value;
            ("layer.setProps", p)
        };
        let (command, params) = match what {
            "rename" => ("layer.renameLayer", json!({"layer": id, "name": name()?})),
            "ungroup" => ("layer.ungroupLayers", json!({"layer": id})),
            "move" => {
                let to = doc.find(&step["to"])?.id;
                ("layer.moveTo", json!({"layer": id, "target": to, "position": step["position"].as_str().unwrap_or("above")}))
            }
            "show" => set("visible", json!(true)),
            "hide" => set("visible", json!(false)),
            "opacity" => set("opacity", json!(within(&step["value"], 0.0, 100.0).ok_or("`value` is the opacity, 0 to 100")? / 100.0)),
            "blend" => set("blend", json!(name()?)),
            "clip" => set("clipped", json!(true)),
            "unclip" => set("clipped", json!(false)),
            "duplicate" => ("layer.duplicate", json!({"layer": id})),
            "delete" => ("layer.delete", json!({"layer": id})),
            _ => return Err(format!("there is no step `{what}`")),
        };
        let v = self.run(command, params)?;
        Ok(json!({"done": what, "layer": v["layer"].as_u64().unwrap_or(id)}))
    }

    pub(super) fn layer_style(&mut self, args: &Value) -> Done {
        let id = self.document()?.find(&args["layer"])?.id;
        let style = args["style"].as_str().filter(|s| STYLES.contains(s)).ok_or("there is no such style")?;
        let Value::Object(mut p) = args["values"].clone() else { return Err("`values` must be an object".into()) };
        self.run("layer.select", json!({"layer": id}))?;
        // These two always work on the active layer, and are on once they are set.
        if matches!(style, "stroke" | "innerShadow") {
            p.remove("layer");
        } else {
            p.insert("layer".into(), json!(id));
            p.entry("enabled").or_insert(json!(true));
        }
        self.run(&format!("layer.layerStyle.{style}"), Value::Object(p))?;
        done(json!({"layer": id, "style": style}))
    }

    pub(super) fn mask(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let layer = doc.find(&args["layer"])?;
        let (id, masked) = (layer.id, layer.has_mask());
        let what = args["do"].as_str().unwrap_or_default();
        if what != "remove" && !doc.has_selection {
            return Err("nothing is selected; use select first".into());
        }
        if masked {
            // Taking off a mask the person made asks them first.
            self.run("layer.layerMask.delete", json!({"layer": id}))?;
        } else if what == "remove" {
            return Err(format!("layer {id} has no mask"));
        }
        match what {
            "show_selection" => self.run("layer.layerMask.revealSelection", json!({"layer": id}))?,
            "hide_selection" => self.run("layer.layerMask.hideSelection", json!({"layer": id}))?,
            "remove" => return done(json!({"layer": id})),
            _ => return Err(format!("can't `{what}` a mask")),
        };
        self.selection_used()?;
        done(json!({"layer": id}))
    }
}
