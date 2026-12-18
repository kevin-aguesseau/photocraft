//! The tools the model is offered, as OpenAI function definitions.
//!
//! Positions and sizes are percentages of the canvas, so they mean the same in the small preview
//! the model sees and in the full-size document.

use serde_json::{Value, json};

/// Every kind `adjust` makes, with the engine's name for it.
pub const ADJUSTMENTS: &[(&str, &str)] = &[
    ("light", "rawDevelop"),
    ("curves", "curves"),
    ("levels", "levels"),
    ("exposure", "exposure"),
    ("brightnessContrast", "brightnessContrast"),
    ("vibrance", "vibrance"),
    ("hueSaturation", "hueSaturation"),
    ("colorBalance", "colorBalance"),
    ("selectiveColor", "selectiveColor"),
    ("blackWhite", "blackWhite"),
    ("photoFilter", "photoFilter"),
    ("gradientMap", "gradientMap"),
    ("colorLook", "colorLookup"),
    ("channelMixer", "channelMixer"),
    ("invert", "invert"),
    ("posterize", "posterize"),
    ("threshold", "threshold"),
];

/// Every kind `effect` makes, with its filter command (after `filter.`).
pub const EFFECTS: &[(&str, &str)] = &[
    ("blur", "blur.gaussianBlur"),
    ("boxBlur", "blur.boxBlur"),
    ("motionBlur", "blur.motionBlur"),
    ("surfaceBlur", "blur.surfaceBlur"),
    ("sharpen", "sharpen.smartSharpen"),
    ("unsharpMask", "sharpen.unsharpMask"),
    ("grain", "noise.addNoise"),
    ("median", "noise.median"),
    ("dustAndScratches", "noise.dustAndScratches"),
    ("pixelate", "pixelate.mosaic"),
    ("emboss", "stylize.emboss"),
    ("findEdges", "stylize.findEdges"),
    ("highPass", "other.highPass"),
    ("minimum", "other.minimum"),
    ("maximum", "other.maximum"),
];

/// Every layer style `layer_style` sets.
pub const STYLES: &[&str] = &["dropShadow", "innerShadow", "outerGlow", "innerGlow", "stroke", "colorOverlay", "gradientOverlay", "bevelEmboss"];

/// The tools that change nothing: all that Show me offers.
pub const READ_ONLY: &[&str] = &["look", "read_document", "find_faces", "find_command"];

const PERCENT_RECT: &str = "[left, top, width, height] in percent of the canvas";

fn names(list: &[(&str, &str)]) -> Vec<String> {
    list.iter().map(|(n, _)| (*n).to_string()).collect()
}

fn tool(name: &str, description: &str, properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "function",
        "name": name,
        "description": description,
        // Optional fields stay optional, which strict mode doesn't allow.
        "strict": false,
        "parameters": {"type": "object", "properties": properties, "required": required, "additionalProperties": false},
    })
}

fn numbers(description: &str) -> Value {
    json!({"type": "array", "items": {"type": "number"}, "description": description})
}

fn text(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn number(description: &str) -> Value {
    json!({"type": "number", "description": description})
}

fn layer() -> Value {
    json!({"type": ["integer", "string"], "description": "The layer's id from the context or read_document"})
}

fn choice(options: &[&str], description: &str) -> Value {
    json!({"type": "string", "enum": options, "description": description})
}

fn values(description: &str) -> Value {
    json!({"type": "object", "additionalProperties": true, "description": description})
}

/// The definitions sent with every request; `show_me` keeps only the ones that change nothing.
pub fn definitions(show_me: bool) -> Vec<Value> {
    let mut all = reading();
    if !show_me {
        all.extend(looks());
        all.extend(retouching());
        all.extend(layout());
        all.extend(layers());
        all.extend(general());
    }
    all
}

fn reading() -> Vec<Value> {
    vec![
        tool(
            "look",
            "See the document as it is now. `image`: the whole picture; `selection`: the picture with what is selected tinted red; `layer`: one layer on its own. Edits already come back with a fresh preview, so you rarely need this after an edit.",
            json!({"what": choice(&["image", "selection", "layer"], "What to look at"), "layer": layer()}),
            &["what"],
        ),
        tool("read_document", "The document's size, selection and layers (top to bottom) as they are now.", json!({}), &[]),
        tool("find_faces", "Where the faces are: each face's rectangle, eyes, nose and mouth, in percent of the canvas.", json!({}), &[]),
        tool(
            "find_command",
            "Search PhotoCraft's commands by words (\"lens flare\", \"vignette\"). Returns each one's id, menu place and parameters.",
            json!({"query": text("A few words")}),
            &["query"],
        ),
    ]
}

fn looks() -> Vec<Value> {
    let area = || choice(&["everything", "selection"], "`everything` (the default), or only what is selected now: the selection becomes the layer's mask");
    let above =
        || json!({"type": ["integer", "string"], "description": "Put the new layer just above this one; by default above the whole picture but under titles"});
    vec![
        tool(
            "select",
            "Select part of the picture for the next tool. Comes back with the picture, what is selected tinted red: check it before using it.\n\
             subject: the main person or thing; background: everything but the subject; sky; object: the thing inside `region` or at `point`; \
             color: everything close to `color`; reds, yellows, greens, cyans, blues, magentas, highlights, midtones, shadows, skin: by tone; \
             rectangle or ellipse: `region`; polygon: `points`; everything; nothing; opposite: swap selected and not.",
            json!({
                "what": choice(&["subject", "background", "sky", "object", "color", "reds", "yellows", "greens", "cyans", "blues", "magentas", "highlights", "midtones",
                    "shadows", "skin", "rectangle", "ellipse", "polygon", "everything", "nothing", "opposite"], "What to select"),
                "region": numbers(PERCENT_RECT),
                "point": numbers("[x, y] in percent of the canvas"),
                "points": json!({"type": "array", "items": {"type": "array", "items": {"type": "number"}}, "description": "Corners [[x, y], …] in percent"}),
                "color": text("#rrggbb, for `color`"),
                "tolerance": number("0–200, how far from `color` still counts (default 40)"),
                "combine": choice(&["replace", "add", "subtract", "intersect"], "How it joins the selection there is (default replace)"),
                "grow": number("Grow the edge by this many percent of the canvas's longer side; negative shrinks it"),
                "soften": number("Feather the edge by this many percent of the longer side (0.2–0.5 for people, 2–10 for a gradual light change)"),
            }),
            &["what"],
        ),
        tool(
            "adjust",
            "Change colour or light with an adjustment layer; the picture's own pixels stay as they are. `values` by kind:\n\
             curves (best for brighter, darker and contrast): points, red, green, blue as [[in, out], …] 0..255\n\
             levels: inBlack, gamma, inWhite, outBlack, outWhite\n\
             exposure: exposure -20..20 stops, offset, gamma\n\
             brightnessContrast: brightness -150..150, contrast -50..100\n\
             vibrance (best for warmer, cooler, richer or softer colour): vibrance, saturation, temperature (positive is warmer), tint -100..100\n\
             hueSaturation: hue -180..180, saturation, lightness -100..100, colorize; or per colour reds, yellows, greens, cyans, blues, magentas {hue, saturation, lightness}\n\
             colorBalance: shadows, midtones, highlights as [cyan-red, magenta-green, yellow-blue] -100..100\n\
             selectiveColor: per colour reds…, whites, neutrals, blacks as [c, m, y, k] -100..100\n\
             blackWhite: reds, yellows, greens, cyans, blues, magentas -200..300 (brightness of each), tint, tintColor\n\
             photoFilter: filter (warming85, cooling80, sepia, …), density 0..100\n\
             gradientMap: stops [[0..1, \"#rrggbb\"], …]\n\
             colorLook: lut warm, cool, tealOrange, bleachBypass, fadedFilm, dayForNight, monoContrast, crossProcess\n\
             light (only for what the others can't do, as the person can't fine-tune it by hand and it redraws slowly): highlights, shadows, whites, blacks, \
             clarity, texture, dehaze -100..100, also exposure -5..5, contrast, temperature, tint, vibrance, saturation; grainAmount 0..100\n\
             channelMixer, invert, posterize, threshold: find_command has their parameters.",
            json!({
                "kind": json!({"type": "string", "enum": names(ADJUSTMENTS)}),
                "values": values("The settings to change; leave the others out"),
                "area": area(),
                "name": text("A short name that says what it does, such as \"Darker sky\""),
                "opacity": number("0–100 (default 100)"),
                "blend": text("Blend mode, such as \"Soft Light\" (default Normal)"),
                "only_layer_below": json!({"type": "boolean", "description": "Affect only the layer just beneath it"}),
                "above": above(),
            }),
            &["kind", "values", "name"],
        ),
        tool(
            "effect",
            "Blur, sharpen, add grain and the like as an effect layer over the picture; its pixels stay as they are and the effect can be changed later. `values` by kind (sizes in document pixels):\n\
             blur: radius; boxBlur: radius; motionBlur: angle, distance; surfaceBlur: radius, threshold; sharpen: amount 1..500, radius, reduceNoise; unsharpMask: amount, radius, threshold; \
             grain: amount 0.1..400 (3–8 is film-like), distribution \"gaussian\", monochromatic; median: radius; dustAndScratches: radius, threshold; pixelate: cellSize; highPass: radius; minimum, maximum: radius.",
            json!({
                "kind": json!({"type": "string", "enum": names(EFFECTS)}),
                "values": values("The settings"),
                "area": area(),
                "name": text("A short name that says what it does"),
                "opacity": number("0–100 (default 100)"),
                "above": above(),
            }),
            &["kind", "values", "name"],
        ),
        tool(
            "change_layer",
            "Change the settings of an adjustment or effect layer there already is, instead of stacking another. Give only the values to change.",
            json!({"layer": layer(), "values": values("As in adjust or effect"), "opacity": number("0–100")}),
            &["layer"],
        ),
    ]
}

fn retouching() -> Vec<Value> {
    vec![
        tool(
            "remove_selected",
            "Remove what is selected and fill the gap from its surroundings, on a new layer. Select it first (or use the person's own selection). It continues nearby texture; it can't invent new things.",
            json!({"grow": number("Grow the area a little first so no rim stays, in percent of the longer side (default 0.4)")}),
            &[],
        ),
        tool(
            "heal_spots",
            "Remove small blemishes, dust or marks, on a new layer. One circle per spot, just larger than the mark.",
            json!({"spots": json!({"type": "array", "items": {"type": "array", "items": {"type": "number"}},
                "description": "[[x, y, diameter], …]: the centre in percent of the canvas, the diameter in percent of its longer side"})}),
            &["spots"],
        ),
        tool("cut_out", "Hide a layer's background behind a mask that can be changed or removed later.", json!({"layer": layer()}), &["layer"]),
    ]
}

fn layout() -> Vec<Value> {
    let place = || {
        choice(&["top left", "top", "top right", "left", "center", "right", "bottom left", "bottom", "bottom right"], "Where it goes, inside a small margin")
    };
    vec![
        tool(
            "add_text",
            "Add a text layer. It stays editable.",
            json!({
                "text": text("The words; \\n starts a new line"),
                "place": place(),
                "at": numbers("[x, y] of its centre in percent, instead of `place`"),
                "size": number("Letter height in percent of the canvas height (a title: 6–12, a caption: 2–4)"),
                "color": text("#rrggbb"),
                "font": text("A font family; the default is Inter"),
                "weight": number("100–900 (bold is 700)"),
                "shadow": json!({"type": "boolean", "description": "A soft shadow that keeps it readable over a busy picture"}),
            }),
            &["text", "size", "color"],
        ),
        tool(
            "change_text",
            "Change a text layer's words or look.",
            json!({"layer": layer(), "text": text("New words"), "size": number("Letter height in percent of the canvas height"), "color": text("#rrggbb"),
                "font": text("A font family"), "weight": number("100–900"), "align": choice(&["left", "center", "right"], "Line alignment")}),
            &["layer"],
        ),
        tool(
            "place_layer",
            "Move, scale, turn or flip a layer. A picture becomes a smart object first, so its own pixels are kept.",
            json!({"layer": layer(), "place": place(), "at": numbers("[x, y] for its centre in percent"), "scale": number("Percent of its size now"),
                "rotate": number("Degrees clockwise"), "flip": choice(&["horizontal", "vertical"], "Mirror it")}),
            &["layer"],
        ),
        tool(
            "crop",
            "Crop the picture. What is cut off is kept outside the canvas, not deleted. Give `aspect` with `focus`, or an exact `region`.",
            json!({
                "aspect": text("Width:height, such as 4:5, 1:1, 16:9"),
                "focus": choice(&["subject", "center"], "What to centre on (default subject)"),
                "focus_at": numbers("[x, y] in percent to centre on instead"),
                "tightness": number("100 keeps as much as possible (the default); 80 crops in closer"),
                "region": numbers(PERCENT_RECT),
                "straighten": number("Degrees to turn the picture, for a crooked horizon"),
            }),
            &[],
        ),
        tool(
            "resize_image",
            "Resize the whole image, every layer. The person is asked first.",
            json!({"width": number("Pixels"), "height": number("Pixels")}),
            &[],
        ),
        tool(
            "make_sizes",
            "Make the design in other sizes: one artboard each, next to the original in the same document, centred on the subject. The original stays as it is.",
            json!({
                "sizes": json!({"type": "array", "items": {"type": "object", "properties": {"name": {"type": "string"}, "width": {"type": "integer"}, "height": {"type": "integer"}},
                    "required": ["name", "width", "height"], "additionalProperties": false}}),
                "fit": choice(&["fill", "whole"], "`fill` covers the size and crops the rest (default); `whole` shows everything with a margin, for designs with text near the edges"),
            }),
            &["sizes"],
        ),
    ]
}

fn layers() -> Vec<Value> {
    vec![
        tool(
            "arrange_layers",
            "Rename, group, reorder, show, hide or delete layers, in order. Deleting a layer you didn't make asks the person.\n\
             rename: layer, name; group: layers, name; ungroup: layer; move: layer, to, position; show, hide, duplicate, delete: layer; opacity: layer, value 0–100; \
             blend: layer, name (the mode); clip, unclip: layer (affect only the layer beneath).",
            json!({"steps": json!({"type": "array", "items": {"type": "object", "additionalProperties": false, "required": ["do"], "properties": {
                "do": {"type": "string", "enum": ["rename", "group", "ungroup", "move", "show", "hide", "duplicate", "delete", "opacity", "blend", "clip", "unclip"]},
                "layer": layer(),
                "layers": {"type": "array", "items": {"type": ["integer", "string"]}},
                "name": {"type": "string"},
                "value": {"type": "number"},
                "to": layer(),
                "position": {"type": "string", "enum": ["above", "below", "into"]},
            }}})}),
            &["steps"],
        ),
        tool(
            "layer_style",
            "Give a layer a style, such as a shadow or an outline. values: dropShadow, innerShadow: color, opacity 0..100, angle, distance, size (pixels); outerGlow, innerGlow: color, opacity, size; \
             stroke: color, size, position inside|outside|center; colorOverlay: color, opacity; gradientOverlay: from, to, angle, opacity; bevelEmboss: depth, size.",
            json!({"layer": layer(), "style": choice(STYLES, "The style"), "values": values("Its settings")}),
            &["layer", "style", "values"],
        ),
        tool(
            "mask",
            "Show only part of a layer, without erasing anything. `show_selection` keeps what is selected; `hide_selection` hides it; `remove` takes the mask off.",
            json!({"layer": layer(), "do": choice(&["show_selection", "hide_selection", "remove"], "What to do")}),
            &["layer", "do"],
        ),
    ]
}

fn general() -> Vec<Value> {
    vec![
        tool("undo_last", "Take back your last edit in this request.", json!({}), &[]),
        tool(
            "show_plan",
            "For a bigger job (four or more separate edits, or anything that is a matter of taste), show the person your plan and wait for their go-ahead before editing.",
            json!({"title": text("The job in a few words"), "steps": json!({"type": "array", "items": {"type": "string"}, "description": "3–7 short steps in plain words"})}),
            &["title", "steps"],
        ),
        tool(
            "run_command",
            "Run any other PhotoCraft command found with find_command. Its parameters are in document pixels, not percent. Files, preferences and other documents are out of reach, and steps that lose editability ask the person.",
            json!({"command": text("The command id"), "params": values("Its parameters")}),
            &["command"],
        ),
    ]
}

/// Whether `name` is offered in this mode.
pub fn offered(name: &str, show_me: bool) -> bool {
    definitions(show_me).iter().any(|t| t["name"] == name)
}
