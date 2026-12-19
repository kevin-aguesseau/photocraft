use photocraft_codecs::{ChannelLayout, Format, Image, encode};
use photocraft_geom::Rect;
use photocraft_paint::tile::b64_encode;
use serde_json::json;

use super::pixels::{Joined, Prepared, Scene, beneath, context_area, finish, layer_mask, prepare, request_size, uncovered};
use crate::Session;

/// A picture of `w`×`h` whose pixels `at` gives, as PNG.
fn picture(w: u32, h: u32, at: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let px = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| at(x, y)).collect();
    encode(&Image::from_u8(w, h, ChannelLayout::Rgba, px).unwrap(), Format::Png, &Default::default()).unwrap()
}

fn pixels_of(png: &[u8]) -> (u32, Vec<[u8; 4]>) {
    let img = photocraft_codecs::decode_as(Format::Png, png).unwrap().convert(ChannelLayout::Rgba, photocraft_codecs::SampleType::U8);
    (img.width(), img.data().as_chunks::<4>().0.to_vec())
}

/// A soft left-to-right gradient with a red square selected in its middle.
fn session() -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width": 900, "height": 900})).unwrap();
    s.edit("Gradient", |doc, _| {
        let ramp: Vec<f32> = (0..900 * 900).flat_map(|i| [0.25, 0.4, 0.5].map(|c| c + (i % 900) as f32 / 3000.0).into_iter().chain([1.0])).collect();
        let surface = doc.layers[0].surface_mut().unwrap();
        let px: Vec<f32> = if surface.format().alpha { ramp } else { ramp.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect() };
        surface.write_region(Rect::new(0, 0, 900, 900), &px);
        surface.fill_rect(Rect::new(400, 400, 500, 500), if surface.format().alpha { &[1.0, 0.0, 0.0, 1.0] } else { &[1.0, 0.0, 0.0] });
        Ok(())
    })
    .unwrap();
    s.execute("select.rect", json!({"x": 400, "y": 400, "width": 100, "height": 100})).unwrap();
    s
}

fn look(s: &Session) -> Vec<[f32; 4]> {
    photocraft_compose::render(&s.active().unwrap().doc, s.active().unwrap().doc.bounds()).px.to_vec()
}

const SIZE: (u32, u32) = (832, 832);

fn ready(s: &Session, hidden: bool) -> (Prepared, Rect) {
    let doc = &s.active().unwrap().doc;
    let area = context_area(Rect::new(400, 400, 500, 500), doc.bounds());
    (prepare(&Scene { doc, area, coverage: doc.selection.as_ref(), hidden, size: SIZE }).unwrap(), area)
}

#[test]
fn a_hidden_selection_never_leaves_and_the_mask_opens_only_there() {
    let s = session();
    let (sent, area) = ready(&s, true);
    let (w, image) = pixels_of(&sent.image);
    let (_, mask) = pixels_of(&sent.mask.unwrap());
    let red = |p: &&[u8; 4]| p[0] > 180 && p[1] < 60;
    assert_eq!(image.iter().filter(red).count(), 0, "nothing of what is replaced is in the picture sent");
    assert!(image.iter().all(|p| p[3] == 255));
    let middle = (w / 2 * w + w / 2) as usize;
    assert_eq!((mask[middle][3], mask[0][3]), (0, 255), "open in the selection, closed outside it");
    assert!(area.contains_rect(&Rect::new(400, 400, 500, 500)));
    // For a change of what is there, the model has to see it.
    assert!(pixels_of(&ready(&s, false).0.image).1.iter().any(|p| red(&p)));
}

#[test]
fn a_relit_result_is_matched_and_changes_nothing_outside_its_mask() {
    let mut s = session();
    let (sent, area) = ready(&s, true);
    // The model paints green into the gap and brightens everything.
    let (w, shown) = pixels_of(&sent.image);
    let (_, mask) = pixels_of(&sent.mask.unwrap());
    let came = picture(w, w, |x, y| {
        let i = (y * w + x) as usize;
        if mask[i][3] < 128 { [60, 160, 60, 255] } else { shown[i].map(|c| c.saturating_add(24)) }
    });
    let (matched, joined) = finish(&came, &sent.reference, true).unwrap();
    assert_eq!(joined, Joined::Matched);
    let off = |png: &[u8]| pixels_of(png).1.iter().zip(&shown).take(40 * w as usize).map(|(a, b)| a[0].abs_diff(b[0]) as u32).max().unwrap();
    assert!(off(&matched) < off(&came) / 3, "{} then {}", off(&came), off(&matched));

    let before = look(&s);
    let reach = 4.0;
    let mask = layer_mask(s.active().unwrap().doc.selection.as_ref().unwrap(), area, reach).unwrap();
    let placed =
        json!({"images": [b64_encode(&matched)], "area": [area.x0, area.y0, area.width(), area.height()], "mask": b64_encode(&mask), "prompt": "grass"});
    s.execute("layer.generative.place", placed).unwrap();
    let after = look(&s);
    let edge = 3 * reach as usize;
    let mut changed = 0;
    for (i, (a, b)) in before.iter().zip(&after).enumerate() {
        let (x, y) = (i % 900, i / 900);
        if a != b {
            changed += 1;
            assert!((400 - edge..500 + edge).contains(&x) && (400 - edge..500 + edge).contains(&y), "changed at {x}, {y}");
        }
    }
    assert!(changed >= 100 * 100);
    let middle = after[450 * 900 + 450];
    assert!(middle[1] > middle[0] + 0.1, "the green shows: {middle:?}");
}

#[test]
fn a_shadow_painted_into_a_wide_soft_edge_stays() {
    let mut s = session();
    s.execute("select.modify.feather", json!({"radius": 40})).unwrap();
    let (sent, _) = ready(&s, false);
    let (w, shown) = pixels_of(&sent.image);
    let (_, mask) = pixels_of(&sent.mask.unwrap());
    let dark = |i: usize| (20..250).contains(&mask[i][3]);
    let came = picture(w, w, |x, y| {
        let i = (y * w + x) as usize;
        if dark(i) { shown[i].map(|c| c / 4).map(|c| c.max(1)) } else { shown[i] }.map(|c| c.saturating_add(10))
    });
    let (_, got) = pixels_of(&finish(&came, &sent.reference, true).unwrap().0);
    let light = |px: &[[u8; 4]]| (0..px.len()).filter(|&i| dark(i)).map(|i| u64::from(px[i][1])).sum::<u64>();
    assert!(light(&got) * 2 < light(&shown), "{} of {}", light(&got), light(&shown));
}

#[test]
fn a_restyled_or_misshapen_result_is_not_forced_onto_the_picture() {
    let (sent, _) = ready(&session(), true);
    let other = picture(SIZE.0, SIZE.1, |x, _| if x % 64 < 32 { [0, 0, 0, 255] } else { [255, 255, 255, 255] });
    assert_eq!(finish(&other, &sent.reference, true).unwrap().1, Joined::TooDifferent);
    assert!(finish(&picture(800, 400, |_, _| [9; 4]), &sent.reference, true).is_err());
    assert!(finish(b"not a picture", &sent.reference, true).is_err());
}

#[test]
fn requests_stay_within_what_a_model_accepts() {
    for (w, h) in [(40, 40), (900, 900), (6000, 4000), (3000, 8000), (1000, 400)] {
        for budget in [1_500_000, 3_700_000] {
            let (a, b) = request_size(Rect::new(0, 0, w, h), budget).unwrap();
            assert!(a % 16 == 0 && b % 16 == 0 && a.max(b) <= 3840, "{w}×{h}: {a}×{b}");
            assert!((655_360..=8_294_400).contains(&(a * b)), "{w}×{h}: {a}×{b}");
            assert!(a <= 3 * b && b <= 3 * a, "{w}×{h}: {a}×{b}");
        }
    }
    assert_eq!(request_size(Rect::new(0, 0, 4000, 300), 1_500_000), None);
    // A long thin selection takes in enough of the picture to be sent.
    let area = context_area(Rect::new(0, 1500, 4000, 1520), Rect::new(0, 0, 4000, 3000));
    assert!(request_size(area, 1_500_000).is_some(), "{area:?}");
}

#[test]
fn variations_add_up_and_undo_takes_the_layer_back() {
    let mut s = session();
    let before = look(&s);
    let one = |c: [u8; 4]| json!([b64_encode(&picture(64, 64, |_, _| c))]);
    let area = json!([100, 100, 64, 64]);
    s.execute("layer.generative.place", json!({"images": one([255, 255, 0, 255]), "area": area, "name": "Sun"})).unwrap();
    let r = s.execute("layer.generative.addVariation", json!({"images": one([0, 255, 255, 255]), "area": area})).unwrap();
    assert_eq!((&r["index"], &r["variations"]), (&json!(1), &json!(2)));
    let at = |s: &Session| look(s)[130 * 900 + 130];
    assert!(at(&s)[2] > 0.9, "the new one shows");
    s.execute("layer.generative.selectVariation", json!({"index": 0})).unwrap();
    assert!(at(&s)[2] < 0.1);
    for bad in [json!({"images": [], "area": area}), json!({"images": ["%%"], "area": area}), json!({"images": one([0; 4]), "area": [880, 0, 64, 64]})] {
        assert!(s.execute("layer.generative.place", bad.clone()).is_err(), "{bad}");
    }
    for _ in 0..3 {
        s.undo();
    }
    assert_eq!(look(&s), before);
}

#[test]
fn a_larger_canvas_is_open_where_nothing_shows_and_layers_above_stay_out_of_the_picture() {
    let mut s = session();
    let photo = s.active().unwrap().active_layer.unwrap();
    s.execute("image.canvasSize", json!({"width": 1200, "height": 900, "anchor": "left", "extensionColor": "transparent"})).unwrap();
    s.execute("layer.new.layer", json!({"name": "Title"})).unwrap();
    let doc = beneath(&s.active().unwrap().doc, photo, false);
    assert_eq!(doc.layers.iter().map(|l| l.visible).collect::<Vec<_>>(), [true, false]);
    let open = uncovered(&doc, doc.bounds(), Rect::new(0, 0, 900, 900)).unwrap();
    assert_eq!([open.sample_channel(1000, 10, 0), open.sample_channel(800, 10, 0)], [1.0, 0.0]);
    let without = beneath(&s.active().unwrap().doc, photo, true);
    assert!(without.layers.iter().all(|l| !l.visible));
}
