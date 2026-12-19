//! #17389: with Rich Tooltips on (the default), resting on a toolbar tool shows a card with the tool's name in sentence
//! case, its key as a badge and one line about what it does, in place of the plain "Brush Tool (B)". Rich Tooltips off,
//! or quiet mode on (#17390), brings the plain label back; with Tooltips off as well nothing shows. Tooltips off alone
//! keeps the card (#17390).

use egui::{Pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use serde_json::json;

use super::PhotocraftApp;
use crate::app::framework::BuildApp as _;

type H = Harness<'static, Box<PhotocraftApp>>;

const PLAIN: &str = "Brush Tool (B)";
const NAME: &str = "Brush tool";
const ABOUT: &str = "Paints strokes in the foreground color with the current brush.";

fn leaf_shapes<'a>(shape: &'a egui::Shape, out: &mut Vec<&'a egui::Shape>) {
    match shape {
        egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| leaf_shapes(shape, out)),
        egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|clipped| leaf_shapes(&clipped.shape, out)),
        shape => out.push(shape),
    }
}

/// The toolbar of an app with one document and `prefs` set.
fn toolbar(prefs: serde_json::Value) -> H {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::Services::default());
    app.run("file.new", json!({"width": 80, "height": 80})).unwrap();
    if prefs.as_object().is_some_and(|values| !values.is_empty()) {
        app.run("prefs.set", json!({"values": prefs})).unwrap();
    }
    let mut h = Harness::builder().with_size(vec2(400.0, 1800.0)).with_step_dt(1.0 / 60.0).build_app(|ui, app| crate::panels::toolbar(app, ui), app);
    h.run_steps(4);
    h
}

/// The texts drawn outside the Brush button after the pointer rested on it.
fn hover_brush(h: &mut H) -> Vec<String> {
    // The Brush slot's own button, not Selection Brush's.
    let brush = h
        .query_all_by_label_contains("Brush Tool")
        .find(|node| node.accesskit_node().label().is_some_and(|label| label.starts_with("Brush Tool")))
        .expect("the Brush slot is visible")
        .rect();
    h.hover_at(Pos2::new(380.0, 1780.0));
    h.run_steps(45);
    h.hover_at(brush.center());
    h.run_steps(60);
    let mut shapes = Vec::new();
    for clipped in &h.output().shapes {
        leaf_shapes(&clipped.shape, &mut shapes);
    }
    shapes
        .iter()
        .filter_map(|shape| match shape {
            egui::Shape::Text(text) if !brush.contains(text.pos) => Some(text.galley.text().to_owned()),
            _ => None,
        })
        .collect()
}

#[test]
fn rich_tooltips_show_the_card_in_place_of_the_plain_label() {
    let mut h = toolbar(json!({}));
    let texts = hover_brush(&mut h);
    assert!(texts.iter().any(|t| t == NAME), "the card names the tool in sentence case: {texts:?}");
    assert!(texts.iter().any(|t| t == ABOUT), "the card says what the tool does: {texts:?}");
    assert!(texts.iter().any(|t| t == "B"), "the card shows the tool's key as a badge: {texts:?}");
    assert!(!texts.iter().any(|t| t == PLAIN), "the plain label gives way to the card: {texts:?}");
}

/// Without a box of its own the card's words stand over the toolbar and the image.
#[test]
fn the_card_stands_on_a_box_of_its_own() {
    let mut h = toolbar(json!({}));
    hover_brush(&mut h);
    let mut shapes = Vec::new();
    for clipped in &h.output().shapes {
        leaf_shapes(&clipped.shape, &mut shapes);
    }
    let text = |wanted: &str| {
        let found = shapes.iter().enumerate().find_map(|(i, shape)| match shape {
            egui::Shape::Text(text) if text.galley.text() == wanted => Some((i, text.visual_bounding_rect())),
            _ => None,
        });
        found.unwrap_or_else(|| panic!("{wanted} is drawn"))
    };
    let (name, about) = (text(NAME), text(ABOUT));
    let behind = shapes[..name.0.min(about.0)].iter().any(|shape| match shape {
        // The toolbar's own surface, which starts in the corner, is no box.
        egui::Shape::Rect(rect) => {
            !rect.rect.contains(Pos2::ZERO) && rect.fill.is_opaque() && rect.rect.contains_rect(name.1) && rect.rect.contains_rect(about.1)
        }
        _ => false,
    });
    assert!(behind, "an opaque box is painted behind the words");
}

#[test]
fn rich_tooltips_off_shows_the_plain_label() {
    let mut h = toolbar(json!({"notifications.richTooltips": false}));
    let texts = hover_brush(&mut h);
    assert!(texts.iter().any(|t| t == PLAIN), "the plain label shows: {texts:?}");
    assert!(!texts.iter().any(|t| t == NAME || t == ABOUT), "no card: {texts:?}");
}

#[test]
fn quiet_mode_shows_the_plain_label() {
    let mut h = toolbar(json!({"notifications.quietMode": true}));
    let texts = hover_brush(&mut h);
    assert!(texts.iter().any(|t| t == PLAIN), "quiet mode turns the card off and the plain label shows: {texts:?}");
    assert!(!texts.iter().any(|t| t == NAME || t == ABOUT), "no card: {texts:?}");
}

#[test]
fn tooltips_and_rich_tooltips_off_show_nothing() {
    let mut h = toolbar(json!({"notifications.richTooltips": false, "notifications.showTooltips": false}));
    let texts = hover_brush(&mut h);
    assert!(!texts.iter().any(|t| t == PLAIN || t == NAME || t == ABOUT), "nothing shows: {texts:?}");
}

#[test]
fn tooltips_off_keeps_the_card_while_rich_tooltips_is_on() {
    let mut h = toolbar(json!({"notifications.showTooltips": false}));
    let texts = hover_brush(&mut h);
    assert!(texts.iter().any(|t| t == NAME) && texts.iter().any(|t| t == ABOUT), "the card still shows: {texts:?}");
    assert!(!texts.iter().any(|t| t == PLAIN), "the plain label stays off: {texts:?}");
}

#[test]
fn tooltips_off_and_quiet_mode_show_nothing() {
    let mut h = toolbar(json!({"notifications.showTooltips": false, "notifications.quietMode": true}));
    let texts = hover_brush(&mut h);
    assert!(!texts.iter().any(|t| t == PLAIN || t == NAME || t == ABOUT), "nothing shows: {texts:?}");
}
