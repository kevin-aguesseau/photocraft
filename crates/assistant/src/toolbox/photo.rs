//! Photo work in one step: evening out skin, lighting the subject from one side, and changing the
//! words on a sign.

use serde_json::{Map, Value, json};

use super::looks::region;
use super::{Done, Toolbox, done, new_layer, numbers, within};

/// Where light can come from, as seen in the picture: degrees counter-clockwise from the right, and
/// how far in front of the picture.
const LAMPS: &[(&str, f64, f64)] = &[
    ("right", 0.0, 30.0),
    ("top right", 45.0, 35.0),
    ("top", 90.0, 35.0),
    ("top left", 135.0, 35.0),
    ("left", 180.0, 30.0),
    ("bottom left", 225.0, 35.0),
    ("bottom", 270.0, 35.0),
    ("bottom right", 315.0, 35.0),
    ("front", 90.0, 75.0),
    ("behind right", 25.0, -25.0),
    ("behind left", 155.0, -25.0),
];

impl Toolbox<'_> {
    pub(super) fn clean_skin(&mut self, args: &Value) -> Done {
        let picture = self.document()?.picture(None).ok_or("there is no picture to clean up")?.id;
        let mut params = Map::new();
        params.insert("amount".into(), json!(within(&args["amount"], 0.0, 100.0).unwrap_or(60.0)));
        params.insert("blemishes".into(), json!(args["blemishes"] != false));
        params.insert("name".into(), json!("Skin clean-up"));
        params.insert("layer".into(), json!(picture));
        // Straight above the photo, so color changes over it go on working.
        let id = self.cover("layer.newSkinCleanUp", params, &json!({"area": args["area"], "above": picture}))?;
        done(json!({"layer": id}))
    }

    pub(super) fn relight(&mut self, args: &Value) -> Done {
        let from = args["from"].as_str().unwrap_or_default();
        let (_, angle, elevation) = LAMPS.iter().find(|l| l.0 == from).ok_or("say where the light comes `from`")?;
        let mut params = Map::new();
        params.insert("angle".into(), json!(angle));
        params.insert("elevation".into(), json!(elevation));
        params.insert("strength".into(), json!(within(&args["strength"], 0.0, 100.0).unwrap_or(55.0)));
        params.insert("warmth".into(), json!(within(&args["warmth"], -100.0, 100.0).unwrap_or(0.0)));
        params.insert("dim".into(), json!(within(&args["darken_rest"], 0.0, 100.0).unwrap_or(0.0)));
        params.insert("subject".into(), json!(args["area"] != "picture"));
        params.insert("name".into(), json!(args["name"].as_str().unwrap_or("Light")));
        let id = self.cover("layer.newLightLayer", params, &json!({"area": args["area"]}))?;
        done(json!({"layer": id, "note": "a group of two layers, Light and Shade"}))
    }

    pub(super) fn change_photo_text(&mut self, args: &Value) -> Done {
        let words = |key: &str| args[key].as_str().map(str::trim).filter(|t| !t.is_empty());
        let old = words("old_text").ok_or("what do the old words say? Give `old_text` exactly as written")?;
        let new = words("new_text").ok_or("what should it say? Give `new_text`")?;
        let doc = self.document()?;
        let [x, y, w, h] = region(&doc, &args["region"])?;
        let picture = doc.picture(Some([x, y, w, h])).ok_or("there is no picture there")?.id;
        // The letters' own color: what is above changes the new ones just as it did these.
        let found = self.run_below(&doc, picture, "select.letters", json!({"box": [x, y, w, h], "text": old}))?;
        if found["found"] != true {
            return Err(
                "no clear letters there. Give a closer `region`, just around the words and on one plain surface; on a busy or bent surface use ai_fill".into(),
            );
        }
        let set = &found["type"];
        let (Some(baseline), Some(size), Some([cx, cy])) = (set["baseline"].as_f64(), set["style"]["size"].as_f64(), numbers::<2>(&found["center"])) else {
            self.deselect()?;
            return Err(format!(
                "there are {} lines of letters there, which isn't what `old_text` says. Give it exactly as written, \\n between lines, or a `region` around one line",
                found["lines"]
            ));
        };
        // The soft edge the letters have in the photo goes too.
        let tall = numbers::<2>(&found["size"]).map_or(h, |s| s[1]) / found["lines"].as_f64().unwrap_or(1.0).max(1.0);
        self.grow_selection((tall * 0.05).max(2.0).ceil())?;
        let area = self.document()?.selection;
        let gone = self.on_picture("edit.contentAwareFill", json!({"output": "new"}), area, "Old words removed")?;
        self.selected_here = false;
        self.deselect()?;

        let align = args["align"].as_str().unwrap_or("center");
        let mut p = set["style"].clone();
        p["x"] = set[if align == "center" { "middle" } else { align }].clone();
        p["y"] = json!(baseline);
        p["size"] = json!((size * within(&args["scale"], 10.0, 400.0).unwrap_or(100.0) / 100.0).max(1.0));
        p["text"] = json!(new);
        p["align"] = json!(align);
        p["color"] = json!(args["color"].as_str().or(found["color"].as_str()).unwrap_or("#000000"));
        if let Some(font) = args["font"].as_str() {
            p["font"] = json!(font);
            for key in ["fontStyle", "variations"] {
                p.as_object_mut().map(|o| o.remove(key));
            }
        }
        let font = format!("{} {}", p["font"].as_str().unwrap_or_default(), p["fontStyle"].as_str().unwrap_or_default());
        self.run("layer.select", json!({"layer": gone}))?;
        let id = new_layer(&self.run("type.create", p)?)?;
        self.sit_above(id, gone)?;
        if let Some(angle) = found["angle"].as_f64().filter(|a| a.abs() >= 0.3) {
            self.run("edit.transform", json!({"layer": id, "rotate": angle, "reference": [cx, cy]}))?;
        }
        let now = self.document()?;
        let at = now.layer(id).and_then(|l| l.bounds).map(|b| now.percent(b));
        done(json!({"layer": id, "box": at, "font": font.trim(), "like the old letters, percent": set["match"], "other fonts like it": set["alternatives"]}))
    }
}
