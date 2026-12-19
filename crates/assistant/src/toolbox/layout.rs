//! Text, placing, cropping and other sizes.

use serde_json::{Value, json};

use super::looks::{point, region};
use super::{Done, Toolbox, done, new_layer, within};
use crate::document::Document;

/// Space kept between a placed layer and the canvas's edge, in percent of the shorter side.
pub(super) const MARGIN: f64 = 5.0;
/// Widest a one-line title may get, in percent of the canvas width.
const WIDEST: f64 = 90.0;
/// Most artboards one request makes.
const MAX_SIZES: usize = 8;

/// Where `place` is: the document point, and the matching corner or side of the layer.
pub(super) fn anchor(doc: &Document, place: &str) -> (f64, f64, &'static str) {
    let m = MARGIN / 100.0 * doc.width.min(doc.height);
    let (left, mid_x, right) = (m, doc.width / 2.0, doc.width - m);
    let (top, mid_y, bottom) = (m, doc.height / 2.0, doc.height - m);
    match place {
        "top left" => (left, top, "topLeft"),
        "top" => (mid_x, top, "top"),
        "top right" => (right, top, "topRight"),
        "left" => (left, mid_y, "left"),
        "right" => (right, mid_y, "right"),
        "bottom left" => (left, bottom, "bottomLeft"),
        "bottom" => (mid_x, bottom, "bottom"),
        "bottom right" => (right, bottom, "bottomRight"),
        _ => (mid_x, mid_y, "center"),
    }
}

/// Width over height from "4:5", "4x5", "4/5" or "0.8".
pub(super) fn ratio(s: &str) -> Option<f64> {
    let parts: Vec<f64> = s.split([':', 'x', '/', '×']).filter_map(|p| p.trim().parse().ok()).collect();
    let r = match parts[..] {
        [w, h] if h > 0.0 => w / h,
        [r] => r,
        _ => return None,
    };
    (0.05..=20.0).contains(&r).then_some(r)
}

/// The largest frame of `ratio` inside the canvas (times `keep`), as close to centred on `focus`
/// as the canvas allows.
fn frame(doc: &Document, ratio: f64, keep: f64, focus: [f64; 2]) -> [f64; 4] {
    let w = (doc.width.min(doc.height * ratio) * keep).max(1.0);
    let h = (w / ratio).max(1.0);
    let x = (focus[0] - w / 2.0).clamp(0.0, (doc.width - w).max(0.0));
    let y = (focus[1] - h / 2.0).clamp(0.0, (doc.height - h).max(0.0));
    [x.round(), y.round(), w.round(), h.round()]
}

impl Toolbox<'_> {
    fn put(&mut self, doc: &Document, id: u64, args: &Value) -> Result<(), String> {
        let (x, y, corner) = match (point(doc, &args["at"]), args["place"].as_str()) {
            (Some([x, y]), _) => (x, y, "center"),
            (None, Some(place)) => anchor(doc, place),
            (None, None) => return Ok(()),
        };
        self.run("layer.setPosition", json!({"layer": id, "x": x.round() as i64, "y": y.round() as i64, "anchor": corner})).map(|_| ())
    }

    /// Letter height in percent of the canvas as a type size in points.
    fn points(doc: &Document, percent: f64) -> f64 {
        (percent / 100.0 * doc.height * 72.0 / doc.resolution).clamp(1.0, 1296.0)
    }

    pub(super) fn add_text(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let words = args["text"].as_str().filter(|t| !t.trim().is_empty()).ok_or("what should it say?")?;
        let size = Self::points(&doc, within(&args["size"], 0.5, 60.0).unwrap_or(6.0));
        let place = args["place"].as_str().unwrap_or(if args["at"].is_null() { "center" } else { "" });
        let align = if place.ends_with("left") {
            "left"
        } else if place.ends_with("right") {
            "right"
        } else {
            "center"
        };
        let mut p = json!({"x": (doc.width / 2.0).round(), "y": (doc.height / 2.0).round(), "text": words, "size": size, "align": align,
            "color": args["color"].as_str().unwrap_or("#ffffff")});
        for key in ["font", "weight"] {
            if !args[key].is_null() {
                p[key] = args[key].clone();
            }
        }
        let on_top = doc.layers.first().map(|l| l.id);
        if let Some(top) = on_top {
            self.run("layer.select", json!({"layer": top}))?;
        }
        let id = new_layer(&self.run("type.create", p)?)?;
        if let Some(top) = on_top {
            self.sit_above(id, top)?;
        }
        let shrunk = self.fit_width(&doc, id, size)?;
        self.put(&doc, id, &if args["at"].is_null() { json!({"place": place}) } else { args.clone() })?;
        if args["shadow"] == true {
            let px = |percent: f64| (percent / 100.0 * doc.height).round().max(1.0);
            let shadow = json!({"layer": id, "enabled": true, "color": "#000000", "opacity": 55, "distance": px(0.3), "size": px(1.2)});
            self.run("layer.layerStyle.dropShadow", shadow)?;
        }
        let now = self.document()?;
        let at = now.layer(id).and_then(|l| l.bounds).map(|b| now.percent(b));
        done(json!({"layer": id, "box": at, "note": if shrunk { "made smaller so it fits the width" } else { "" }}))
    }

    /// Make text wider than the canvas smaller. Returns whether it had to.
    fn fit_width(&mut self, doc: &Document, id: u64, size: f64) -> Result<bool, String> {
        let width = self.document()?.layer(id).and_then(|l| l.bounds).map_or(0.0, |b| b[2]);
        let widest = WIDEST / 100.0 * doc.width;
        if width <= widest {
            return Ok(false);
        }
        self.run("type.setStyle", json!({"layer": id, "size": (size * widest / width).max(1.0)}))?;
        Ok(true)
    }

    pub(super) fn change_text(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let layer = doc.find(&args["layer"])?;
        if layer.kind != "Type" {
            return Err(format!("layer {} isn't text", layer.id));
        }
        let id = layer.id;
        if let Some(text) = args["text"].as_str() {
            self.run("type.edit", json!({"layer": id, "text": text}))?;
        }
        let mut style = json!({"layer": id});
        for key in ["color", "font", "weight", "align"] {
            if !args[key].is_null() {
                style[key] = args[key].clone();
            }
        }
        if let Some(size) = within(&args["size"], 0.5, 60.0) {
            style["size"] = json!(Self::points(&doc, size));
        }
        if style.as_object().is_some_and(|o| o.len() > 1) {
            self.run("type.setStyle", style)?;
        }
        done(json!({"layer": id}))
    }

    pub(super) fn place_layer(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let mut id = doc.find(&args["layer"])?.id;
        let mut change = json!({});
        if let Some(scale) = within(&args["scale"], 1.0, 2000.0) {
            change["scaleX"] = json!(scale);
            change["scaleY"] = json!(scale);
        }
        if let Some(turn) = within(&args["rotate"], -360.0, 360.0) {
            change["rotate"] = json!(turn);
        }
        if change.as_object().is_some_and(|o| !o.is_empty()) {
            change["layer"] = json!(id);
            self.run("edit.transform", change)?;
            id = self.document()?.active.unwrap_or(id);
        }
        if let Some(flip) = args["flip"].as_str() {
            let command = if flip == "vertical" { "edit.transform.flipVertical" } else { "edit.transform.flipHorizontal" };
            self.run("layer.select", json!({"layer": id}))?;
            self.run(command, json!({}))?;
            id = self.document()?.active.unwrap_or(id);
        }
        self.put(&doc, id, args)?;
        let now = self.document()?;
        done(json!({"layer": id, "box": now.layer(id).and_then(|l| l.bounds).map(|b| now.percent(b))}))
    }

    /// The middle of the subject, or of the canvas when nothing stands out. Leaves the person's
    /// own selection as it was.
    fn subject(&mut self, doc: &Document) -> Result<[f64; 2], String> {
        let center = [doc.width / 2.0, doc.height / 2.0];
        let kept = doc.has_selection;
        let channel = "Assistant: selection";
        if kept {
            self.run("select.saveSelection", json!({"name": channel}))?;
        }
        let found = self.run("select.subject", json!({"sampleAllLayers": true, "method": "auto"}));
        let bounds = self.document()?.selection.filter(|_| found.is_ok_and(|r| r["changed"] != false));
        if kept {
            self.run("select.loadSelection", json!({"channel": channel}))?;
            self.host.run("channel.delete", json!({"channel": channel}))?;
        } else {
            self.deselect()?;
        }
        Ok(bounds.map_or(center, |[x, y, w, h]| [x + w / 2.0, y + h / 2.0]))
    }

    pub(super) fn crop(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let area = if args["region"].is_null() {
            let aspect = match args["aspect"].as_str() {
                Some(a) => ratio(a).ok_or("`aspect` must look like 4:5")?,
                None => doc.width / doc.height,
            };
            let focus = match point(&doc, &args["focus_at"]) {
                Some(p) => p,
                None if args["focus"] == "center" => [doc.width / 2.0, doc.height / 2.0],
                None => self.subject(&doc)?,
            };
            frame(&doc, aspect, within(&args["tightness"], 5.0, 100.0).unwrap_or(100.0) / 100.0, focus)
        } else {
            region(&doc, &args["region"])?
        };
        let angle = within(&args["straighten"], -45.0, 45.0).unwrap_or(0.0);
        let [x, y, w, h] = area;
        self.run("image.crop", json!({"x": x, "y": y, "width": w, "height": h, "angle": angle}))?;
        let now = self.document()?;
        done(json!({"size": [now.width, now.height], "note": "what was cut off is still there outside the canvas"}))
    }

    pub(super) fn resize_image(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let side = |v: &Value| within(v, 1.0, 30_000.0);
        let (w, h) = match (side(&args["width"]), side(&args["height"])) {
            (Some(w), Some(h)) => (w, h),
            (Some(w), None) => (w, (w * doc.height / doc.width).round().max(1.0)),
            (None, Some(h)) => ((h * doc.width / doc.height).round().max(1.0), h),
            (None, None) => return Err("give a width or a height in pixels".into()),
        };
        done(self.run("image.imageSize", json!({"width": w, "height": h}))?)
    }

    pub(super) fn make_sizes(&mut self, args: &Value) -> Done {
        let doc = self.document()?;
        let sizes: Vec<(String, f64, f64)> = args["sizes"]
            .as_array()
            .into_iter()
            .flatten()
            .take(MAX_SIZES)
            .filter_map(|s| Some((s["name"].as_str()?.to_string(), within(&s["width"], 16.0, 8000.0)?, within(&s["height"], 16.0, 8000.0)?)))
            .collect();
        if sizes.is_empty() {
            return Err("which sizes? Give a name, a width and a height in pixels for each".into());
        }
        let design: Vec<u64> = doc.layers.iter().filter(|l| l.depth == 0 && l.visible && !l.is_artboard()).map(|l| l.id).collect();
        if design.is_empty() {
            return Err("there is nothing visible to resize".into());
        }
        let focus = self.subject(&doc)?;
        self.deselect()?;
        // One smart object holds a copy of the whole design; each size shows it.
        self.run("layer.select", json!({"layers": design}))?;
        self.run("layer.duplicate", json!({"inPlace": true}))?;
        let copies = self.document()?.selected;
        let packed = new_layer(&self.run("layer.smartObjects.convertToSmartObject", json!({}))?)?;
        self.memory.ours.extend(copies);
        self.memory.ours.insert(packed);
        let gap = (doc.width * 0.05).round().max(40.0);
        let shown = self.document()?;
        let right_of = |b: [f64; 4]| b[0] + b[2];
        let mut x = shown.layers.iter().filter_map(|l| l.bounds).map(right_of).fold(shown.width, f64::max).round() + gap;
        let design = Design { size: [doc.width, doc.height], focus, whole: args["fit"] == "whole" };
        let mut made = Vec::new();
        for (i, (name, w, h)) in sizes.iter().enumerate() {
            let last = i + 1 == sizes.len();
            let source = if last { packed } else { new_layer(&self.run("layer.duplicate", json!({"layer": packed, "inPlace": true}))?)? };
            self.one_size(&design, source, name, [x, 0.0, *w, *h])?;
            x += w + gap;
            made.push(json!({"name": name, "size": [w, h]}));
        }
        done(json!({"artboards": made, "note": "the original is unchanged on the left"}))
    }

    /// One artboard at `board` showing `source` scaled to it.
    fn one_size(&mut self, design: &Design, source: u64, name: &str, board: [f64; 4]) -> Result<(), String> {
        let new = json!({"rect": board, "name": name, "exactFit": true});
        let artboard = new_layer(&self.run("layer.new.artboard", new)?)?;
        let [x, y, w, h] = design.placed(board);
        let corners = [[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        self.run("edit.transform", json!({"layer": source, "rect": [0, 0, design.size[0], design.size[1]], "quad": corners}))?;
        self.run("layer.moveTo", json!({"layer": source, "target": artboard, "position": "into"}))?;
        self.run("layer.renameLayer", json!({"layer": source, "name": format!("{name} design")}))?;
        Ok(())
    }
}

/// What every size shows.
struct Design {
    size: [f64; 2],
    /// The point kept as near the middle as the edges allow.
    focus: [f64; 2],
    /// Show all of it rather than cover the artboard.
    whole: bool,
}

impl Design {
    /// Where the design goes to cover `board`, or to sit whole inside it.
    fn placed(&self, board: [f64; 4]) -> [f64; 4] {
        let [x, y, w, h] = board;
        let (across, down) = (w / self.size[0], h / self.size[1]);
        let scale = if self.whole { across.min(down) } else { across.max(down) };
        let (dw, dh) = (self.size[0] * scale, self.size[1] * scale);
        if self.whole {
            return [x + (w - dw) / 2.0, y + (h - dh) / 2.0, dw, dh];
        }
        let slide = |focus: f64, board: f64, side: f64| (board / 2.0 - focus * scale).clamp(board - side, 0.0);
        [x + slide(self.focus[0], w, dw), y + slide(self.focus[1], h, dh), dw, dh]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(width: f64, height: f64) -> Document {
        Document::parse(&json!({"width": width, "height": height, "layers": []})).unwrap()
    }

    #[test]
    fn a_crop_keeps_its_shape_stays_inside_and_follows_the_subject() {
        let d = doc(3000.0, 2000.0);
        let r = ratio("4:5").unwrap();
        let [x, y, w, h] = frame(&d, r, 1.0, [2900.0, 1000.0]);
        assert!((w / h - 0.8).abs() < 0.01);
        assert_eq!((h, y), (2000.0, 0.0), "as tall as the picture");
        assert_eq!(x + w, 3000.0, "a subject at the edge doesn't push the frame off the canvas");
        let centred = frame(&d, r, 0.5, [1500.0, 1000.0]);
        assert_eq!(centred[0] + centred[2] / 2.0, 1500.0);
        assert!(centred[3] < h);
        for bad in ["", "4:0", "wide", "1:2:3", "0:5"] {
            assert_eq!(ratio(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_design_covers_its_artboard_or_sits_whole_inside_it() {
        let board = [5000.0, 0.0, 1080.0, 1920.0];
        let mut d = Design { size: [3000.0, 2000.0], focus: [2990.0, 10.0], whole: false };
        let [x, y, w, h] = d.placed(board);
        assert!(x <= board[0] + 0.01 && y <= 0.01 && x + w >= board[0] + 1079.9 && y + h >= 1919.9, "no gap at any edge");
        assert!((w / h - 1.5).abs() < 0.001, "never stretched");
        d.whole = true;
        let [x, _, w, h] = d.placed(board);
        assert!(x >= board[0] && w <= 1080.1 && h <= 1920.1);
    }
}
