use std::sync::Arc;

use photocraft_segment::{Failure, Finder, Found, GRID, Picture, Watch};
use serde_json::json;

use super::*;

const SKIN_TONE: [f32; 3] = [0.8, 0.6, 0.5];
const EYE: [f32; 3] = [0.1, 0.2, 0.6];

/// Knows "skin" (anything warm), "eye" (anything blue) and "person" (either).
struct Anatomy;

impl Finder for Anatomy {
    fn ready(&self) -> bool {
        true
    }

    fn find(&self, picture: &Picture, names: &[&str], _: Watch) -> std::result::Result<Vec<Vec<Found>>, Failure> {
        let warm = |p: &[u8]| p[0] > p[2].saturating_add(30);
        let blue = |p: &[u8]| p[2] > p[0].saturating_add(30);
        let look = |name: &str| {
            let logits: Vec<f32> = (0..GRID * GRID)
                .map(|i| {
                    let (x, y) = (i % GRID * picture.width / GRID, i / GRID * picture.height / GRID);
                    let p = &picture.rgb[(y * picture.width + x) * 3..][..3];
                    let on = match name {
                        // Like the real one, it takes eyes for skin.
                        "skin" | "person" => warm(p) || blue(p),
                        "eye" => blue(p),
                        _ => false,
                    };
                    if on { 8.0 } else { -8.0 }
                })
                .collect();
            if logits.iter().any(|l| *l > 0.0) { vec![Found { score: 0.9, logits }] } else { Vec::new() }
        };
        Ok(names.iter().map(|n| look(n)).collect())
    }
}

/// A gray picture with a patch of skin 400 × 400 at (100, 100), a blemish at its middle, uneven
/// tone, and an eye near its top.
fn session() -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width": 800, "height": 600})).unwrap();
    s.edit("Draw", |doc, _| {
        let surface = doc.layers[0].surface_mut().unwrap();
        let n = surface.channels();
        let at = |x: i32, y: i32| -> [f32; 3] {
            let far = |cx: i32, cy: i32| ((x - cx) as f32).hypot((y - cy) as f32);
            if !(100..500).contains(&x) || !(100..500).contains(&y) {
                return [0.5; 3];
            }
            if far(200, 180) < 20.0 {
                return EYE;
            }
            let spot = if far(300, 300) < 6.0 { 0.15 } else { 0.0 };
            [SKIN_TONE[0], SKIN_TONE[1] - spot, SKIN_TONE[2] - spot]
        };
        let px: Vec<f32> = (0..600).flat_map(|y| (0..800).map(move |x| (x, y))).flat_map(|(x, y)| at(x, y).into_iter().chain([1.0]).take(n)).collect();
        surface.write_region(Rect::new(0, 0, 800, 600), &px);
        Ok(())
    })
    .unwrap();
    s.set_finder(Arc::new(Anatomy));
    s
}

fn look(s: &Session, x: i32, y: i32) -> [f32; 4] {
    photocraft_compose::render(&s.active().unwrap().doc, Rect::new(x, y, x + 1, y + 1)).px[0]
}

#[test]
fn skin_clean_up_is_a_layer_that_leaves_eyes_and_the_rest_alone() {
    let mut s = session();
    let (spot, eye, wall) = (look(&s, 300, 300), look(&s, 200, 180), look(&s, 700, 300));
    let made = s.execute(SKIN, json!({})).unwrap();
    assert_eq!(made["found"], true, "{made}");
    assert!(look(&s, 300, 300)[1] > spot[1] + 0.1, "the blemish is gone");
    assert_eq!((look(&s, 200, 180), look(&s, 700, 300)), (eye, wall));
    assert_eq!(s.active().unwrap().doc.layers.len(), 2);
    s.execute("layer.delete", json!({})).unwrap();
    assert_eq!(look(&s, 300, 300), spot, "the picture itself wasn't changed");
}

#[test]
fn skin_clean_up_stays_inside_the_selection_and_needs_skin() {
    let mut s = session();
    let spot = look(&s, 300, 300);
    s.execute("select.rect", json!({"x": 350, "y": 100, "width": 150, "height": 400})).unwrap();
    s.execute(SKIN, json!({})).unwrap();
    assert_eq!(look(&s, 300, 300), spot);
    s.execute("select.rect", json!({"x": 600, "y": 100, "width": 100, "height": 100})).unwrap();
    let layers = s.active().unwrap().doc.layers.len();
    assert_eq!(s.execute(SKIN, json!({})).unwrap()["found"], false);
    assert_eq!(s.active().unwrap().doc.layers.len(), layers);
    assert!(s.execute(SKIN, json!({"amount": 200})).is_err());
}

#[test]
fn light_falls_on_the_side_it_comes_from_and_can_darken_the_rest() {
    let mut s = session();
    let (left, right, wall) = (look(&s, 115, 300), look(&s, 485, 300), look(&s, 700, 300));
    let made = s.execute(LIGHT, json!({"angle": 180, "dim": 60})).unwrap();
    assert!(made["subject"].is_array(), "{made}");
    assert!(look(&s, 115, 300)[1] > left[1] && look(&s, 485, 300)[1] < right[1]);
    assert!(look(&s, 700, 300)[1] < wall[1]);
    // A faded light is no light: grey changes nothing.
    s.execute("edit.undo", json!({})).unwrap();
    s.execute(LIGHT, json!({"angle": 180, "strength": 0})).unwrap();
    assert!((look(&s, 115, 300)[1] - left[1]).abs() < 0.01);
}

#[test]
fn letters_are_selected_and_described() {
    let mut s = session();
    s.edit("Write", |doc, _| {
        let surface = doc.layers[0].surface_mut().unwrap();
        let dark = vec![0.05; surface.channels() - 1].into_iter().chain([1.0]).collect::<Vec<f32>>();
        for x in [580, 600, 620, 640, 660] {
            surface.fill_rect(Rect::new(x, 200, x + 8, 230), &dark[dark.len() - surface.channels()..]);
        }
        Ok(())
    })
    .unwrap();
    let found = s.execute(LETTERS, json!({"box": [550, 170, 150, 90]})).unwrap();
    assert_eq!((&found["found"], &found["lines"]), (&json!(true), &json!(1)), "{found}");
    let bounds = s.active().unwrap().doc.selection.as_ref().unwrap().content_bounds();
    assert!(Rect::new(578, 198, 670, 232).contains_rect(&bounds) && bounds.contains_rect(&Rect::new(580, 200, 668, 230)), "{bounds:?}");
    // Nothing written there: the selection stays.
    assert_eq!(s.execute(LETTERS, json!({"box": [520, 400, 100, 100]})).unwrap()["found"], false);
    assert!(s.active().unwrap().doc.selection.is_some());
}
