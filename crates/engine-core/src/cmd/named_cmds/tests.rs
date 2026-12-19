use std::sync::Mutex;

use super::*;

const RED: [f32; 3] = [0.9, 0.1, 0.1];
const GREEN: [f32; 3] = [0.1, 0.7, 0.1];

/// Knows "red" and "green" things: every run of columns that holds the colour is one of them.
#[derive(Default)]
struct ByColour {
    asked: Mutex<Vec<String>>,
    /// Fails with this instead.
    broken: Option<Failure>,
}

impl Finder for ByColour {
    fn ready(&self) -> bool {
        true
    }

    fn find(&self, picture: &Picture, names: &[&str], watch: Watch) -> std::result::Result<Vec<Vec<Found>>, Failure> {
        if watch(Stage::Studying, 0.5).is_break() {
            return Err(Failure::Cancelled);
        }
        if let Some(e) = &self.broken {
            return Err(e.clone());
        }
        self.asked.lock().unwrap().extend(names.iter().map(|n| (*n).to_string()));
        let find = |name: &str| {
            let channel = match name {
                "red car" | "red cars" | "animal" => 0,
                "tree" | "sky" => 1,
                _ => return Vec::new(),
            };
            let on = |i: usize| {
                let (x, y) = (i % GRID * picture.width / GRID, i / GRID * picture.height / GRID);
                let px = &picture.rgb[(y * picture.width + x) * 3..][..3];
                px[channel] > 120 && px.iter().enumerate().all(|(c, v)| c == channel || *v < 100)
            };
            let mut found: Vec<Found> = Vec::new();
            let mut before = false;
            for x in 0..GRID {
                let cells: Vec<usize> = (0..GRID).map(|y| y * GRID + x).filter(|i| on(*i)).collect();
                if !cells.is_empty() && !before {
                    found.push(Found { score: 0.9, logits: vec![-8.0; GRID * GRID] });
                }
                before = !cells.is_empty();
                for i in cells {
                    found.last_mut().unwrap().logits[i] = 8.0;
                }
            }
            found
        };
        Ok(names.iter().map(|n| find(n)).collect())
    }
}

/// A gray 1200 × 600 picture with boxes `(x, y, w, h, colour)`.
fn session(boxes: &[(i32, i32, i32, i32, [f32; 3])]) -> Session {
    let mut s = crate::session();
    s.execute("file.new", json!({"width": 1200, "height": 600, "depth": 8})).unwrap();
    s.edit("paint", |doc, _| {
        let bg = doc.layers[0].surface_mut().unwrap();
        let n = bg.channels();
        let mut fill = |r: Rect, c: [f32; 3]| {
            let px: Vec<f32> = c.into_iter().chain([1.0]).take(n).collect();
            bg.write_region(r, &px.repeat((r.width() * r.height()) as usize));
        };
        fill(Rect::new(0, 0, 1200, 600), [0.5; 3]);
        for (x, y, w, h, c) in boxes {
            fill(Rect::new(*x, *y, x + w, y + h), *c);
        }
        Ok(())
    })
    .unwrap();
    s
}

fn with_finder(boxes: &[(i32, i32, i32, i32, [f32; 3])], finder: ByColour) -> (Session, Arc<ByColour>) {
    let mut s = session(boxes);
    let finder = Arc::new(finder);
    s.set_finder(finder.clone());
    (s, finder)
}

/// The selection's box, to the pixel or two a fitted edge is off.
fn selects(s: &Session, [x, y, w, h]: [i32; 4]) {
    let b = s.active().unwrap().doc.selection.as_ref().expect("a selection").content_bounds();
    for (got, want) in [(b.x0, x), (b.y0, y), (b.x1, x + w), (b.y1, y + h)] {
        assert!((got - want).abs() <= 2, "{b:?} is not {:?}", [x, y, w, h]);
    }
}

#[test]
fn descriptions_are_a_name_and_a_place() {
    let cases = [
        ("the tree on the right", "tree", Which::Toward(1.0, 0.0), false),
        ("the red car", "red car", Which::All, false),
        ("the cars on the left-hand side of the photo", "cars", Which::Toward(-1.0, 0.0), true),
        ("bird in the top left corner", "bird", Which::Toward(-1.0, -1.0), false),
        ("the person in the middle", "person", Which::Middle, false),
        ("the biggest dog", "dog", Which::Biggest, false),
        ("leftmost window", "window", Which::Toward(-1.0, 0.0), false),
        ("all the trees", "trees", Which::All, true),
        ("every lamp at the far right", "lamp", Which::Toward(1.0, 0.0), true),
        // not places
        ("the left hand", "left hand", Which::All, false),
        ("top hat", "top hat", Which::All, false),
        ("bird in the sky", "bird in the sky", Which::All, false),
        ("dress", "dress", Which::All, false),
        ("the right side", "right side", Which::All, false),
        ("the", "", Which::All, false),
    ];
    for (text, name, which, several) in cases {
        assert_eq!(phrase(text), Phrase { name: name.into(), owner: None, which, several }, "{text}");
    }
    for (text, name, owner) in [("Her hair.", "hair", "woman"), ("his eyes", "eyes", "man"), ("the old man's hat", "hat", "old man")] {
        let p = phrase(text);
        assert_eq!((p.name.as_str(), p.owner.as_deref()), (name, Some(owner)), "{text}");
    }
}

/// "Her hair" is the hair on the most prominent woman; with nobody there, all of it.
#[test]
fn an_owner_has_the_things_on_them() {
    let columns =
        |from: usize, to: usize| Found { score: 0.9, logits: (0..GRID * GRID).map(|i| if (from..to).contains(&(i % GRID)) { 5.0 } else { -5.0 }).collect() };
    let hair = || vec![columns(10, 20), columns(100, 130), columns(250, 260)];
    let women = [columns(0, 30), columns(90, 180)];
    assert_eq!(owned(hair(), &women), [columns(100, 130)]);
    assert_eq!(owned(hair(), &[]), hair());
    assert_eq!(owned(hair(), &[columns(200, 280)]), [columns(250, 260)]);
    assert_eq!(owned(hair(), &[columns(40, 60)]), hair());
}

#[test]
fn the_place_chooses_among_the_things_found() {
    let cars = [(60, 200, 120, 100, RED), (500, 240, 200, 160, RED), (900, 60, 140, 110, RED), (1150, 10, 8, 8, RED)];
    let (mut s, _) = with_finder(&cars, ByColour::default());
    for (name, want) in [
        ("the red car on the left", [60, 200, 120, 100]),
        // not the speck further right
        ("the red car on the right", [900, 60, 140, 110]),
        ("the red car in the middle", [500, 240, 200, 160]),
        ("the biggest red car", [500, 240, 200, 160]),
        ("the red car at the top", [900, 60, 140, 110]),
        ("the smallest red car", [1150, 10, 8, 8]),
        ("the red cars on the right", [900, 10, 258, 160]),
        ("the red car", [60, 10, 1098, 390]),
    ] {
        let r = s.execute(CMD, json!({"name": name})).unwrap();
        assert_eq!(r["matches"].as_array().unwrap().len(), 4, "{name}: {r}");
        selects(&s, want);
    }
    // `at` wins over the words, and a mode combines.
    s.execute(CMD, json!({"name": "the red car on the left", "at": "top"})).unwrap();
    selects(&s, [900, 60, 140, 110]);
    s.execute(CMD, json!({"name": "red car", "at": "left", "mode": "add"})).unwrap();
    selects(&s, [60, 60, 980, 240]);
}

#[test]
fn nothing_found_leaves_the_selection_alone() {
    let (mut s, _) = with_finder(&[(60, 200, 120, 100, RED)], ByColour::default());
    s.execute("select.rect", json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let r = s.execute(CMD, json!({"name": "a unicorn"})).unwrap();
    assert_eq!((&r["changed"], &r["name"]), (&json!(false), &json!("unicorn")));
    selects(&s, [10, 10, 30, 30]);
    for bad in [json!({}), json!({"name": "  "}), json!({"name": "car", "at": "behind"})] {
        assert!(s.execute(CMD, bad).is_err());
    }
}

#[test]
fn subject_and_sky_ask_the_finder_when_there_is_one() {
    let boxes = [(0, 0, 1200, 200, GREEN), (300, 260, 200, 200, RED), (700, 300, 160, 180, RED)];
    let (mut s, finder) = with_finder(&boxes, ByColour::default());
    // Both animals: they are about as large.
    s.execute("select.subject", json!({})).unwrap();
    selects(&s, [300, 260, 560, 220]);
    let r = s.execute("select.sky", json!({})).unwrap();
    assert!((r["coverage"].as_f64().unwrap() - 1.0 / 3.0).abs() < 0.02, "{r}");
    selects(&s, [0, 0, 1200, 200]);
    // Again on the same pixels: not asked again.
    let asked = finder.asked.lock().unwrap().len();
    s.execute("select.subject", json!({})).unwrap();
    assert_eq!(finder.asked.lock().unwrap().len(), asked);
    // Nobody there: the thing that is.
    let (mut s, _) = with_finder(&[(300, 200, 200, 200, GREEN)], ByColour::default());
    s.execute("layer.removeBackground", json!({})).unwrap();
    let d = s.active().unwrap();
    let mask = d.doc.layer(d.active_layer.unwrap()).unwrap().mask.as_ref().unwrap();
    let b = mask.surface.content_bounds();
    assert!((b.x0 - 300).abs() <= 2 && (b.y1 - 400).abs() <= 2, "{b:?}");
}

/// Without the model, or when it fails, Subject and Sky work as they always did, and By
/// Description says why it doesn't.
#[test]
fn everything_else_works_without_the_model() {
    let boxes = [(300, 200, 260, 200, RED)];
    let mut plain = session(&boxes);
    let want = plain.execute("select.subject", json!({})).unwrap();
    assert_eq!(want["changed"], json!(true));
    let why = plain.execute(CMD, json!({"name": "the red car"})).unwrap_err().to_string();
    assert!(why.contains(NO_MODEL), "{why}");
    let failing = || ByColour { broken: Some(Failure::Failed("out of memory".into())), ..ByColour::default() };
    let (mut broken, _) = with_finder(&boxes, failing());
    assert_eq!(broken.execute("select.subject", json!({})).unwrap(), want);
    assert_eq!(broken.execute("select.sky", json!({})).unwrap(), plain.execute("select.sky", json!({})).unwrap());
    let why = broken.execute(CMD, json!({"name": "the red car"})).unwrap_err().to_string();
    assert!(why.contains("out of memory"), "{why}");
}

#[test]
fn cancelling_leaves_the_document_as_it_was() {
    for (id, params) in [(CMD, json!({"name": "red car"})), ("select.subject", json!({})), ("select.sky", json!({}))] {
        let (mut s, _) = with_finder(&[(300, 200, 260, 200, RED)], ByColour { broken: Some(Failure::Cancelled), ..ByColour::default() });
        assert!(matches!(s.execute(id, params), Err(EngineError::Cancelled)), "{id}");
        assert!(s.active().unwrap().doc.selection.is_none());
    }
}

/// A subject model that takes everything it is shown for the subject.
struct Whole;

impl crate::subject_model::SubjectModel for Whole {
    fn status(&self) -> crate::subject_model::ModelStatus {
        crate::subject_model::ModelStatus::Ready { model: "Whole".into() }
    }
    fn matte(&self, image: &crate::subject_model::SubjectImage, _: &dyn Fn() -> bool) -> std::result::Result<Vec<u8>, crate::subject_model::ModelError> {
        Ok(vec![255; image.width as usize * image.height as usize])
    }
    fn install(&self, _: &dyn Fn(f32, &str), _: &dyn Fn() -> bool) -> std::result::Result<(), crate::subject_model::ModelError> {
        Ok(())
    }
}

/// A subject model of its own comes first, then this finder, then the built-in method; asking for
/// the built-in method gets it.
#[test]
fn the_finder_stands_between_the_subject_model_and_the_built_in_method() {
    let boxes = [(300, 200, 260, 200, RED)];
    let background = |s: &mut Session, p: Value| s.execute("layer.removeBackground", p).unwrap()["method"].clone();
    let (mut s, finder) = with_finder(&boxes, ByColour::default());
    s.execute("select.subject", json!({"method": "classic"})).unwrap();
    assert!(finder.asked.lock().unwrap().is_empty());
    // The same pixels, but another method: the first answer doesn't stand for this one.
    s.execute("select.subject", json!({})).unwrap();
    assert!(!finder.asked.lock().unwrap().is_empty());
    assert_eq!(background(&mut s, json!({"method": "classic"})), json!("classic"));
    s.undo();
    assert_eq!(background(&mut s, json!({})), json!("named"));
    s.undo();
    s.set_subject_model(Some(Arc::new(Whole)));
    assert_eq!(background(&mut s, json!({})), json!("model"));
    s.undo();
    s.execute("select.subject", json!({})).unwrap();
    selects(&s, [0, 0, 1200, 600]);
}
