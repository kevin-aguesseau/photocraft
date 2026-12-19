//! What the assistant may run. Everything not listed here is refused, so a command added to
//! PhotoCraft later stays out of reach until someone decides otherwise.
//!
//! Three answers: run it, ask the person first ([`Ask`]), or never. Files, preferences, plug-ins,
//! recorded Actions, the clipboard, saved presets and other open documents are never reachable,
//! whatever the model asks for. The panel checks [`refused`] again right before a command runs.

use serde_json::Value;

/// Why a command needs the person's OK first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    /// Flattens or merges layers.
    Flatten,
    /// Turns editable text, shapes, masks or smart objects into pixels.
    Rasterize,
    /// Deletes something the assistant didn't make.
    Delete,
    /// Resizes the whole image, or cuts or resamples it.
    ResizeImage,
    /// Changes the colour mode or bit depth.
    ColorMode,
    /// Sends part of the picture to the image model, which costs more than chat.
    Paint,
    /// Saves something the person said, to follow from now on.
    Remember,
}

/// The families of commands within reach.
const ALLOWED: &[&str] = &[
    "document.inspect",
    "document.pixel",
    "document.sampleColor",
    "edit.autoAlignLayers",
    "edit.autoBlendLayers",
    "edit.clear",
    "edit.contentAwareFill",
    "edit.contentAwareScale",
    "edit.deleteAndFillSelection",
    "edit.fill",
    "edit.findAndReplaceText",
    "edit.perspectiveWarp",
    "edit.puppetWarp",
    "edit.stroke",
    "edit.transform",
    "channel.",
    "filter.",
    "gradient.fill.",
    "image.",
    "layer.",
    "layerComp.",
    "paint.",
    "path.",
    "select.",
    "shape.",
    "type.",
];

/// Commands inside those families that reach files, the clipboard, libraries, tool settings,
/// other documents or a workspace of their own.
const REFUSED: &[&str] = &[
    "filter.filterGallery",
    "filter.lastFilter",
    "filter.vanishingPoint",
    "image.analysis.",
    "image.applyDataSet",
    "image.duplicate",
    "image.mode.colorTable",
    "image.trap",
    "image.variables.",
    "layer.blendIntoScene",
    "layer.convertToMockup",
    "layer.copyCSS",
    "layer.copyShapeAttributes",
    "layer.copySvg",
    "layer.copyToDocument",
    "layer.exportAs",
    "layer.frame.setContent",
    "layer.generative.",
    "layer.layerContentOptions",
    "layer.layerStyle.contours.",
    "layer.layerStyle.copyLayerStyle",
    "layer.layerStyle.defaultFor",
    "layer.layerStyle.makeDefault",
    "layer.layerStyle.pasteLayerStyle",
    "layer.newLayerBasedSlice",
    "layer.pasteShapeAttributes",
    "layer.quickExportAsPng",
    "layer.videoLayers.",
    "layer.xmpMetadata",
    "paint.mixerLoad",
    "paint.setSymmetry",
    "paint.symmetry",
    "paint.transformSymmetry",
    "path.copyComponents",
    "path.pasteComponents",
    "path.style.",
    "select.editInQuickMaskMode",
    "select.isolateLayers",
    "shape.presets.",
    "type.caret",
    "type.editStep",
    "type.font.",
    "type.hitTest",
    "type.language",
    "type.loadDefaultTypeStyles",
    "type.navigate",
    "type.pasteTextAttributes",
    "type.saveDefaultTypeStyles",
];

/// The only smart object commands within reach: the rest open, replace, relink or export files.
const SMART_OBJECT: &[&str] = &[
    "layer.smartObjects.convertToLayers",
    "layer.smartObjects.convertToSmartObject",
    "layer.smartObjects.newSmartObjectViaCopy",
    "layer.smartObjects.perspectiveWarp",
    "layer.smartObjects.puppetWarp",
    "layer.smartObjects.rasterize",
    "layer.smartObjects.resetTransform",
    "layer.smartObjects.stackMode.",
    "layer.smartObjects.warp",
];

/// Parameters that name a file, a folder or another document.
const FILE_KEYS: &[&str] = &["document", "documentName", "file", "files", "dir", "folder", "fileName", "data", "ui"];

/// Whether `id` is `entry`, or inside it when the entry ends with a dot.
fn within(id: &str, entry: &str) -> bool {
    if entry.ends_with('.') || entry == "edit.transform" || entry == "paint.symmetry" { id.starts_with(entry) } else { id == entry }
}

fn listed(id: &str, list: &[&str]) -> bool {
    list.iter().any(|e| within(id, e))
}

/// The steps the assistant's own tools take that the model can't ask for by name: going back to a
/// state of its own turn, and laying down the pictures it had made.
pub fn own_step(command: &str) -> bool {
    matches!(command, "history.selectState" | "layer.generative.place" | "layer.generative.addVariation" | "layer.generative.selectVariation")
}

/// Why `command` may never run for the assistant, or `None` when it may (perhaps after asking).
pub fn refused(command: &str, params: &Value) -> Option<String> {
    let smart = command.starts_with("layer.smartObjects.") && !listed(command, SMART_OBJECT);
    if !listed(command, ALLOWED) || listed(command, REFUSED) || smart {
        return Some(format!(
            "`{command}` is outside what the assistant may do (files, settings, presets, the clipboard and other documents are the person's)"
        ));
    }
    path_param(params, "").map(|key| format!("the assistant can't use `{key}`: it never reads or writes files or other documents"))
}

/// The first parameter that names a file or another document.
fn path_param(v: &Value, at: &str) -> Option<String> {
    match v {
        Value::Object(o) => o.iter().find_map(|(k, v)| {
            let named = FILE_KEYS.contains(&k.as_str()) || k.starts_with("__");
            if named && !v.is_null() {
                return Some(k.clone());
            }
            path_param(v, k)
        }),
        Value::Array(a) => a.iter().find_map(|v| path_param(v, at)),
        // Words for the document itself may hold anything.
        Value::String(s) if !matches!(at, "text" | "name" | "bullet" | "suffix" | "comment") && looks_like_path(s) => Some(at.to_string()),
        _ => None,
    }
}

fn looks_like_path(s: &str) -> bool {
    s.starts_with(['/', '~', '\\']) || s.starts_with("file:") || s.contains(":\\") || s.contains("../")
}

/// Whether `command` needs the person's OK. `ours` says whether what it deletes is the
/// assistant's own work.
pub fn ask(command: &str, ours: bool) -> Option<Ask> {
    let last = command.rsplit('.').next().unwrap_or_default();
    if command.starts_with("image.mode.") {
        return Some(Ask::ColorMode);
    }
    if matches!(last, "imageSize" | "canvasSize" | "trim" | "perspectiveCrop" | "arbitrary") && command.starts_with("image.") {
        return Some(Ask::ResizeImage);
    }
    if command.starts_with("layer.flatten") || command.starts_with("layer.merge") || matches!(last, "stampDown" | "mergeShapeComponents" | "mergeSpot") {
        return Some(Ask::Flatten);
    }
    let rasterizes = command.split('.').any(|part| part.starts_with("rasterize"));
    if rasterizes || matches!(command, "layer.layerMask.apply" | "type.convertToShape" | "channel.split" | "channel.merge") {
        return Some(Ask::Rasterize);
    }
    let deletes =
        last.starts_with("delete") || last.starts_with("clear") || command.starts_with("layer.delete") || command == "layer.smartFilter.clearSmartFilters";
    let pixels = command.starts_with("edit.");
    (deletes && !pixels && !ours).then_some(Ask::Delete)
}

/// Whether `command` writes into the pixels of the layer it works on.
pub fn paints(command: &str, params: &Value) -> bool {
    if params["target"].as_str().is_some_and(|t| t != "pixels") || params["newLayer"] == true {
        return false;
    }
    match command {
        "edit.contentAwareFill" => !matches!(params["output"].as_str(), Some("new" | "duplicate")),
        "image.adjustments.colorLookup.list" | "filter.convertForSmartFilters" => false,
        "edit.clear" | "edit.deleteAndFillSelection" | "edit.fill" | "edit.stroke" | "edit.autoBlendLayers" => true,
        "image.applyImage" | "image.autoColor" | "image.autoContrast" | "image.autoTone" => true,
        "layer.fillBehind" | "layer.new.layerViaCut" | "path.fill" | "path.stroke" | "type.fillPath" => true,
        _ => ["filter.", "image.adjustments.", "layer.matting.", "paint."].iter().any(|p| command.starts_with(p)),
    }
}

/// Whether `command` resamples the layer it works on.
pub fn resamples(command: &str) -> bool {
    command.starts_with("edit.transform") || matches!(command, "edit.contentAwareScale" | "edit.perspectiveWarp" | "edit.puppetWarp" | "edit.autoAlignLayers")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn files_settings_other_documents_and_libraries_are_out_of_reach() {
        for id in [
            "file.save",
            "file.open",
            "file.close",
            "file.placeEmbedded",
            "edit.preferences.general",
            "edit.copy",
            "edit.paste",
            "edit.purge.all",
            "edit.presets.presetManager",
            "actions.play",
            "plugin.run",
            "prefs.set",
            "history.clear",
            "document.activate",
            "layer.copyToDocument",
            "layer.smartObjects.replaceContents",
            "layer.smartObjects.exportContents",
            "layer.quickExportAsPng",
            "style.presets.importAsl",
            "shape.presets.importCsh",
            "image.duplicate",
            "type.saveDefaultTypeStyles",
            "somethingNew.later",
        ] {
            assert!(refused(id, &json!({})).is_some(), "{id}");
        }
        for id in ["layer.setProps", "select.subject", "filter.blur.gaussianBlur", "edit.transform", "edit.transform.flipHorizontal", "type.create"] {
            assert_eq!(refused(id, &json!({})), None, "{id}");
        }
    }

    #[test]
    fn a_path_in_any_parameter_is_refused_but_words_in_a_text_layer_are_not() {
        for p in [
            json!({"file": "x.cube"}),
            json!({"document": 1}),
            json!({"a": {"b": ["/etc/passwd"]}}),
            json!({"lut": "~/secret.cube"}),
            json!({"lut": "C:\\x"}),
            json!({"__trash": true}),
        ] {
            assert!(refused("layer.newAdjustmentLayer.colorLookup", &p).is_some(), "{p}");
        }
        assert_eq!(refused("type.create", &json!({"text": "/ˈfoʊtoʊ/ and ~more", "x": 1})), None);
        assert_eq!(refused("layer.duplicate", &json!({"layer": 3, "document": null})), None);
    }

    #[test]
    fn steps_that_lose_editability_ask_first() {
        for (id, want) in [
            ("layer.flattenImage", Ask::Flatten),
            ("layer.mergeDown", Ask::Flatten),
            ("layer.rasterize.type", Ask::Rasterize),
            ("layer.smartObjects.rasterize", Ask::Rasterize),
            ("type.rasterizeTypeLayer", Ask::Rasterize),
            ("layer.delete", Ask::Delete),
            ("layer.delete.hiddenLayers", Ask::Delete),
            ("channel.delete", Ask::Delete),
            ("image.imageSize", Ask::ResizeImage),
            ("image.canvasSize", Ask::ResizeImage),
            ("image.mode.cmyk", Ask::ColorMode),
        ] {
            assert_eq!(ask(id, false), Some(want), "{id}");
        }
        assert_eq!(ask("layer.delete", true), None, "its own layers go without asking");
        for id in ["layer.setProps", "image.crop", "edit.clear", "layer.newAdjustmentLayer.curves"] {
            assert_eq!(ask(id, false), None, "{id}");
        }
    }

    #[test]
    fn only_edits_in_place_count_as_painting() {
        assert!(paints("filter.blur.gaussianBlur", &json!({})));
        assert!(paints("edit.contentAwareFill", &json!({})));
        assert!(!paints("edit.contentAwareFill", &json!({"output": "new"})));
        assert!(!paints("paint.remove", &json!({"newLayer": true})));
        assert!(!paints("paint.stroke", &json!({"target": "mask"})));
        assert!(!paints("layer.newFilterLayer.blur.gaussianBlur", &json!({})));
        assert!(resamples("edit.transform.rotate180") && !resamples("layer.translate"));
    }
}
