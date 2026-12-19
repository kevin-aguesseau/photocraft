//! What outlives the conversation: preferences and saved looks.

use serde_json::{Value, json};

use super::{Done, Toolbox, done, within};
use crate::kept::{lock, look_of};
use crate::policy::Ask;

impl Toolbox<'_> {
    pub(super) fn remember(&mut self, args: &Value) -> Done {
        let text = lock(self.kept).may_remember(args["text"].as_str().unwrap_or_default())?;
        // Not under the lock: the panel reads it while the question shows.
        if !self.hooks.approve(Ask::Remember, &text) {
            return Err("the person doesn't want this remembered; carry on without".into());
        }
        lock(self.kept).remember(&text)?;
        done(json!("remembered, from the next message on"))
    }

    pub(super) fn save_look(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let mut chosen = Vec::new();
        for layer in args["layers"].as_array().into_iter().flatten() {
            chosen.extend(doc.with_contents(doc.find(layer)?.id));
        }
        let (look, left) = look_of(&doc, args["name"].as_str().unwrap_or_default(), (!chosen.is_empty()).then_some(&chosen))?;
        let mut value = json!({"saved": look.name, "layers": look.layers()});
        if !left.is_empty() {
            value["left_out"] = json!(left);
        }
        lock(self.kept).keep_look(look)?;
        done(value)
    }

    pub(super) fn use_look(&mut self, args: &Value) -> Done {
        let name = args["name"].as_str().unwrap_or_default();
        let look = {
            let kept = lock(self.kept);
            kept.look(name).cloned().ok_or_else(|| match kept.looks() {
                [] => "the person has no saved looks".to_string(),
                looks => format!("there is no look called \"{name}\". There are: {}", looks.iter().map(|l| l.name.as_str()).collect::<Vec<_>>().join(", ")),
            })?
        };
        let strength = within(&args["strength"], 0.0, 100.0).unwrap_or(100.0) / 100.0;
        let mut above = self.document()?.below_titles().ok_or("the document has no layers")?.id;
        let (mut made, mut failed) = (Vec::new(), Vec::new());
        for step in look.steps {
            match self.cover(&step.command, step.values, &json!({"above": above})) {
                Ok(id) => {
                    let mut props = json!({"layer": id, "name": step.name, "opacity": step.opacity * strength});
                    if let Some(blend) = step.blend {
                        props["blend"] = json!(blend);
                    }
                    self.run("layer.setProps", props)?;
                    above = id;
                    made.push(json!({"layer": id, "name": step.name}));
                }
                // Some settings don't exist in every color mode.
                Err(e) => failed.push(format!("{}: {e}", step.name)),
            }
        }
        if made.is_empty() {
            return Err(format!("the look doesn't work on this image: {}", failed.join("; ")));
        }
        let mut value = json!({"layers": made});
        if !failed.is_empty() {
            value["left_out"] = json!(failed);
        }
        done(value)
    }
}
