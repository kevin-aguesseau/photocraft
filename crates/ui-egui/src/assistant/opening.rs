//! What a new conversation offers to start with, chosen for the open document.

use std::sync::mpsc::{Receiver, TryRecvError, channel};

use photocraft_compose::thumbnail;
use photocraft_doc::{DocId, Document, Layer, LayerContent};

use crate::PhotocraftApp;

/// How many ideas show.
pub(crate) const IDEAS: usize = 4;
/// Longest side of the picture that is looked at.
const SIDE: u32 = 640;
/// The surest a face must be, so a pattern isn't taken for one.
const FACE: f32 = 0.7;

/// What the picture itself tells.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Picture {
    /// Nothing, or one colour all over.
    empty: bool,
    /// Some of it is see-through.
    clear: bool,
    faces: bool,
    dark: bool,
    bright: bool,
    flat: bool,
}

/// What was looked at: a new one is worth another look, a brush stroke isn't.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Key {
    document: DocId,
    size: (u32, u32),
    layers: usize,
}

#[derive(Default)]
pub(crate) struct Opening {
    seen: Option<(Key, Picture)>,
    looking: Option<(Key, Receiver<Picture>)>,
}

/// Look at `doc` as it shows.
pub(super) fn look_at(doc: &Document) -> Picture {
    let shown = photocraft_engine::mode_cmds::display_document(doc);
    let image = thumbnail(shown.as_ref().unwrap_or(doc), SIDE);
    let pixels = image.pixels.as_chunks::<4>().0;
    let solid: Vec<&[u8; 4]> = pixels.iter().filter(|p| p[3] > 127).collect();
    let share = |n: usize| n as f32 / pixels.len().max(1) as f32;
    let clear = share(pixels.len() - solid.len()) > 0.1;
    let one_color = (0..3).all(|k| {
        let (low, high) = solid.iter().fold((255, 0), |(l, h), p| (p[k].min(l), p[k].max(h)));
        high <= low.saturating_add(6)
    });
    if share(solid.len()) < 0.01 || (one_color && !clear) {
        return Picture { empty: true, ..Picture::default() };
    }
    let mut light: Vec<u8> = solid.iter().map(|p| ((u32::from(p[0]) * 54 + u32::from(p[1]) * 183 + u32::from(p[2]) * 19) / 256) as u8).collect();
    light.sort_unstable();
    let at = |t: f32| light.get((t * (light.len() - 1) as f32) as usize).copied().unwrap_or(0);
    let (low, middle, high) = (at(0.05), at(0.5), at(0.95));
    let rgba: Vec<[f32; 4]> = pixels.iter().map(|p| p.map(|v| f32::from(v) / 255.0)).collect();
    let faces = photocraft_algo::faces::detect(&rgba, image.width as usize, image.height as usize, FACE).is_some_and(|f| !f.is_empty());
    Picture { empty: false, clear, faces, dark: middle < 60, bright: middle > 190 && high > 250, flat: high - low < 110 }
}

/// Whether `name` is one the app gave ("Layer 12", "Layer 1 copy 2").
fn unnamed(name: &str) -> bool {
    let given = ["Layer ", "Group ", "Shape "].iter().find_map(|w| name.strip_prefix(w));
    given.is_some_and(|rest| rest.split_whitespace().all(|w| w == "copy" || w.bytes().all(|b| b.is_ascii_digit())))
}

/// Whether the topmost layer is a picture put over part of another one.
fn pasted(doc: &Document, layers: &[&Layer]) -> bool {
    let [beneath @ .., top] = layers else { return false };
    let canvas = doc.bounds();
    let picture = |l: &Layer| l.visible && matches!(l.content, LayerContent::Raster(_) | LayerContent::Smart(_));
    let shown = photocraft_compose::layer_bounds(top, canvas).intersect(&canvas);
    let part = !shown.is_empty() && shown != canvas;
    picture(top) && part && beneath.iter().any(|l| picture(l))
}

/// The ideas for `doc`, the most telling first.
pub(super) fn ideas(doc: &Document, picture: Option<Picture>) -> Vec<&'static str> {
    let layers: Vec<&Layer> = doc.walk().into_iter().map(|(_, _, l)| l).collect();
    let see = picture.unwrap_or_default();
    let mut out = Vec::new();
    let mut offer = |fits: bool, idea: &'static str| {
        if fits {
            out.push(idea);
        }
    };
    let selected = doc.selection.is_some();
    offer(selected && !see.empty, tl!("Remove what I've selected"));
    offer(selected && !see.empty, tl!("Make what I've selected stand out"));
    if see.empty {
        offer(true, tl!("Make a picture of a misty lake at sunrise"));
        offer(true, tl!("Help me plan a poster"));
        offer(true, tl!("Add a title in the middle"));
        return out;
    }
    let untidy = layers.iter().filter(|l| unnamed(&l.name)).count();
    offer(layers.len() >= 4 && untidy * 2 >= layers.len(), tl!("Name and group my layers"));
    offer(pasted(doc, &layers), tl!("Make the top layer fit into the photo"));
    offer(see.faces, tl!("Clean up the skin, but keep it natural"));
    offer(see.dark, tl!("It's too dark: brighten it"));
    offer(see.bright, tl!("Bring back detail in the bright parts"));
    offer(see.flat, tl!("Give it more contrast"));
    offer(see.clear, tl!("Put a soft background behind it"));
    offer(layers.iter().any(|l| matches!(l.content, LayerContent::Text(_))), tl!("Find a font that suits this better"));
    offer(see.faces, tl!("Blur the background a little"));
    // Always one that says what is possible, whatever else there is.
    out.truncate(IDEAS - 1);
    out.push(tl!("What would you improve here?"));
    for idea in [tl!("Make it warmer and a bit brighter"), tl!("Crop it for a stronger picture"), tl!("Make it moody and cinematic")] {
        if out.len() < IDEAS {
            out.push(idea);
        }
    }
    out
}

/// The ideas for the open document. The picture is looked at on a thread of its own: until that is
/// done, they go by the layers and the selection alone.
pub(crate) fn opening(app: &mut PhotocraftApp, ctx: &egui::Context) -> Vec<&'static str> {
    let Some(doc) = app.session.active().map(|st| st.doc.clone()) else {
        return vec![tl!("What would you improve here?"), tl!("Make it warmer and a bit brighter"), tl!("Crop it for a stronger picture")];
    };
    let key = Key { document: doc.id, size: (doc.size.width, doc.size.height), layers: doc.walk().len() };
    let opening = &mut app.assistant.opening;
    let seen = opening.seen.filter(|(k, _)| *k == key).map(|(_, p)| p);
    let picture = seen.or(opening.seen.filter(|(k, _)| k.document == key.document).map(|(_, p)| p));
    let ideas = ideas(&doc, picture);
    if seen.is_none() && opening.looking.is_none() {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let look = move || {
            // Nobody waits any more when this fails.
            let _ = tx.send(look_at(&doc));
            ctx.request_repaint();
        };
        // Without a thread the ideas stay the general ones.
        if std::thread::Builder::new().name("assistant-opening".into()).spawn(look).is_ok() {
            opening.looking = Some((key, rx));
        }
    }
    ideas
}

/// Every frame: take in what was seen. Whether there is something new to show.
pub(super) fn looked(opening: &mut Opening) -> bool {
    let Some((key, rx)) = &opening.looking else { return false };
    let picture = match rx.try_recv() {
        Ok(picture) => picture,
        Err(TryRecvError::Empty) => return false,
        // It failed: go on without, rather than trying for ever.
        Err(TryRecvError::Disconnected) => Picture::default(),
    };
    opening.seen = Some((*key, picture));
    opening.looking = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use photocraft_engine::Session;
    use serde_json::json;

    fn made(steps: &[(&str, serde_json::Value)]) -> Vec<&'static str> {
        let mut s = Session::new();
        s.execute("file.new", json!({"width": 200, "height": 150})).unwrap();
        for (command, params) in steps {
            s.execute(command, params.clone()).unwrap();
        }
        let doc = &s.active().unwrap().doc;
        let ideas = ideas(doc, Some(look_at(doc)));
        assert!(ideas.len() <= IDEAS && !ideas.is_empty());
        ideas
    }

    /// Two tones side by side.
    fn tones(a: &str, b: &str) -> Vec<(&'static str, serde_json::Value)> {
        vec![
            ("edit.fill", json!({"color": a})),
            ("select.rect", json!({"x": 0, "y": 0, "width": 60, "height": 150})),
            ("edit.fill", json!({"color": b})),
            ("select.deselect", json!({})),
        ]
    }

    #[test]
    fn the_ideas_follow_the_document() {
        let picture = tl!("Make a picture of a misty lake at sunrise");
        assert!(made(&[]).contains(&picture), "nothing there yet");
        let plain = made(&tones("#a0a0a0", "#181818"));
        assert!(!plain.contains(&picture));
        assert!(made(&tones("#101010", "#282828")).contains(&tl!("It's too dark: brighten it")));
        assert!(made(&tones("#808080", "#989898")).contains(&tl!("Give it more contrast")));
        for idea in [tl!("It's too dark: brighten it"), tl!("Give it more contrast"), tl!("Name and group my layers"), tl!("Remove what I've selected")] {
            assert!(!plain.contains(&idea), "{idea}");
        }
        let mut more = tones("#a0a0a0", "#181818");
        more.push(("select.rect", json!({"x": 10, "y": 10, "width": 20, "height": 20})));
        assert_eq!(made(&more)[0], tl!("Remove what I've selected"));
        let fits = tl!("Make the top layer fit into the photo");
        assert!(!plain.contains(&fits));
        let mut pasted = tones("#a0a0a0", "#181818");
        pasted.push(("layer.new.layer", json!({})));
        pasted.push(("select.rect", json!({"x": 10, "y": 10, "width": 20, "height": 20})));
        pasted.push(("edit.fill", json!({"color": "#c03020"})));
        pasted.push(("select.deselect", json!({})));
        assert!(made(&pasted).contains(&fits));
        let mut many = tones("#a0a0a0", "#181818");
        many.extend((0..4).map(|_| ("layer.new.layer", json!({}))));
        assert!(made(&many).contains(&tl!("Name and group my layers")));
        assert!(unnamed("Layer 1 copy 2") && !unnamed("Layer of paint"));
    }
}
