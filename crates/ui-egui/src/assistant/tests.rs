//! Whole turns through the app: a scripted model on a local port, the real engine behind it.

use std::collections::VecDeque;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use photocraft_assistant::keychain::SecretStore;
use photocraft_assistant::tools::{ADJUSTMENTS, EFFECTS, STYLES};
use photocraft_codecs::{ChannelLayout, Image, SampleType};
use photocraft_doc::{Document, LayerContent, LayerId};
use serde_json::{Value, json};

use super::{Message, Question, Role, choose, drain, last_edit, send, set_strength, undo};
use crate::PhotocraftApp;

struct Keys;

impl SecretStore for Keys {
    fn get(&self) -> Result<Option<String>, String> {
        Ok(Some("sk-test-0123456789abcdefghij".into()))
    }
    fn set(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn delete(&self) -> Result<(), String> {
        Ok(())
    }
}

type Calls = Vec<(&'static str, Value)>;

/// Answers each request with the next round of tool calls, then with "Done.". Returns its address and the requests.
fn model(rounds: Vec<Calls>) -> (String, Arc<Mutex<Vec<Value>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/v1/responses", listener.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Value>>> = Arc::default();
    let requests = Arc::clone(&seen);
    let mut rounds = VecDeque::from(rounds);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(n) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = n.trim().parse().unwrap();
                }
                if line.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap();
            requests.lock().unwrap().push(body.clone());
            if body["prompt"].is_string() {
                let reply = painted(&body).to_string();
                let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", reply.len());
                stream.write_all((head + &reply).as_bytes()).unwrap();
                continue;
            }
            let output: Vec<Value> = match rounds.pop_front() {
                Some(calls) => calls
                    .into_iter()
                    .enumerate()
                    .map(|(i, (name, args))| {
                        json!({"type": "function_call", "id": format!("fc{i}"), "call_id": format!("c{i}"), "name": name, "arguments": args.to_string()})
                    })
                    .collect(),
                None => {
                    vec![json!({"type": "message", "id": "m", "role": "assistant", "content": [{"type": "output_text", "text": "Done. [[suggest: Make it stronger]]"}]})]
                }
            };
            let mut events = String::new();
            if let Some(text) = output[0]["content"][0]["text"].as_str() {
                events += &format!("data: {}\n\n", json!({"type": "response.output_text.delta", "delta": text}));
            }
            let done = json!({"type": "response.completed", "response": {"output": output, "usage": {"input_tokens": 1000, "output_tokens": 100}}});
            events += &format!("data: {done}\n\n");
            let head = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", events.len());
            stream.write_all((head + &events).as_bytes()).unwrap();
        }
    });
    (address, seen)
}

/// The image model's answer: the picture it got, a little brighter all over as real ones come back, and yellow where
/// the mask is open. Without a picture, or without a mask, all yellow.
fn painted(body: &Value) -> Value {
    let (w, h) = body["size"].as_str().and_then(|s| s.split_once('x')).map(|(w, h)| (w.parse().unwrap(), h.parse().unwrap())).unwrap();
    let open = |v: &Value| {
        let data = v["image_url"].as_str()?.strip_prefix("data:image/png;base64,")?;
        let img = photocraft_codecs::decode_as(photocraft_codecs::Format::Png, &STANDARD.decode(data).unwrap()).unwrap();
        assert_eq!((img.width(), img.height()), (w, h), "the picture and its mask are the size asked for");
        Some(img.convert(ChannelLayout::Rgba, SampleType::U8).data().to_vec())
    };
    let px = match (open(&body["images"][0]), open(&body["mask"])) {
        (Some(image), Some(mask)) => {
            let pairs = image.as_chunks::<4>().0.iter().zip(mask.as_chunks::<4>().0);
            pairs
                .flat_map(|(p, m)| if m[3] < 128 { YELLOW } else { [p[0].saturating_add(12), p[1].saturating_add(12), p[2].saturating_add(12), 255] })
                .collect()
        }
        _ => YELLOW.repeat((w * h) as usize),
    };
    let img = Image::from_u8(w, h, ChannelLayout::Rgba, px).unwrap();
    let png = photocraft_codecs::encode(&img, photocraft_codecs::Format::Png, &Default::default()).unwrap();
    json!({"data": [{"b64_json": STANDARD.encode(png)}], "usage": {"input_tokens": 2000, "output_tokens": 5000, "input_tokens_details": {"text_tokens": 100, "image_tokens": 1900}}})
}

const YELLOW: [u8; 4] = [240, 220, 40, 255];

/// A small picture: blue above, green below, a red ball in the middle.
fn app() -> Box<PhotocraftApp> {
    let mut app = PhotocraftApp::new(photocraft_engine::Session::new(), crate::services::Services::default());
    PhotocraftApp::setup_context(&app.ctx().clone(), crate::theme::AppTheme::pro());
    app.run("file.new", json!({"width": 240, "height": 160, "name": "ball"})).unwrap();
    app.run("edit.fill", json!({"color": "#6090d0"})).unwrap();
    app.run("select.rect", json!({"x": 0, "y": 90, "width": 240, "height": 70})).unwrap();
    app.run("edit.fill", json!({"color": "#407030"})).unwrap();
    app.run("select.rect", json!({"ellipse": true, "x": 95, "y": 50, "width": 50, "height": 60})).unwrap();
    app.run("edit.fill", json!({"color": "#c03020"})).unwrap();
    app.run("select.deselect", json!({})).unwrap();
    app.assistant.secrets = Some(Box::new(Keys));
    choose(&app, |c| c.agreed = true);
    app
}

/// Run frames until the turn ends, answering `yes` to what it asks.
fn settle(app: &mut PhotocraftApp, yes: bool) -> Vec<String> {
    let ctx = app.ctx().clone();
    let start = Instant::now();
    let mut asked = Vec::new();
    while app.assistant.running() {
        assert!(start.elapsed() < Duration::from_secs(120), "the turn never ended");
        app.frame += 1;
        drain(app, &ctx);
        match &app.assistant.question {
            Some(Question::Allow { ask, .. }) => asked.push(format!("{ask:?}")),
            Some(Question::Plan { title, .. }) => asked.push(title.clone()),
            None => std::thread::sleep(Duration::from_millis(1)),
        }
        app.assistant.answer(yes);
    }
    asked
}

fn say(app: &mut PhotocraftApp, text: &str, rounds: Vec<Calls>) -> Arc<Mutex<Vec<Value>>> {
    let (address, seen) = model(rounds);
    app.assistant.endpoint = Some(address);
    app.assistant.draft = text.into();
    let ctx = app.ctx().clone();
    send(app, &ctx);
    assert!(app.assistant.running(), "the turn started");
    seen
}

fn doc(app: &PhotocraftApp) -> Arc<Document> {
    app.session.active().unwrap().doc.clone()
}

fn steps(app: &PhotocraftApp) -> usize {
    app.session.active().unwrap().history.past_len()
}

fn looks(app: &PhotocraftApp) -> Vec<u8> {
    photocraft_compose::thumbnail(&doc(app), 240).pixels
}

/// A pixel layer's own pixels, wherever the layer lies now.
fn pixels(app: &PhotocraftApp, id: LayerId) -> Vec<f32> {
    let doc = doc(app);
    let LayerContent::Raster(surface) = &doc.layer(id).expect("the picture is still there").content else { panic!("the picture is still pixels") };
    let b = surface.content_bounds();
    (b.y0..b.y1).flat_map(|y| (b.x0..b.x1).flat_map(move |x| surface.pixel(x, y))).collect()
}

fn reply(app: &PhotocraftApp) -> &Message {
    app.assistant.messages.iter().rev().find(|m| m.role == Role::Assistant).unwrap()
}

fn failures(app: &PhotocraftApp) -> Vec<String> {
    let chips = reply(app).chips.iter().filter_map(|c| c.error.as_ref().map(|e| format!("{}: {e}", c.tool)));
    let notes = app.assistant.messages.iter().filter(|m| matches!(m.role, Role::Note { .. })).map(|m| m.text.clone());
    chips.chain(notes).collect()
}

/// Ten everyday requests with the tool calls a model answers them with.
fn everyday() -> Vec<(&'static str, Vec<Calls>)> {
    let ball = || ("select", json!({"what": "ellipse", "region": [39.6, 31.2, 20.8, 37.5], "soften": 0.3}));
    vec![
        (
            "Make it warmer and a bit brighter",
            vec![vec![
                ("adjust", json!({"kind": "vibrance", "values": {"temperature": 25}, "name": "Warmer"})),
                ("adjust", json!({"kind": "curves", "values": {"points": [[0, 0], [128, 145], [255, 255]]}, "name": "Brighter"})),
            ]],
        ),
        (
            "Darken the sky",
            vec![
                vec![("select", json!({"what": "rectangle", "region": [0, 0, 100, 56], "soften": 2}))],
                vec![("adjust", json!({"kind": "light", "values": {"exposure": -0.8}, "area": "selection", "name": "Darker sky"}))],
            ],
        ),
        (
            "Brighten the person, leave the rest",
            vec![vec![ball(), ("adjust", json!({"kind": "light", "values": {"exposure": 0.7}, "area": "selection", "name": "Brighter person"}))]],
        ),
        (
            "Make it moody and cinematic",
            vec![vec![
                ("adjust", json!({"kind": "light", "values": {"contrast": 20, "shadows": -25, "saturation": -15}, "name": "Mood"})),
                ("adjust", json!({"kind": "colorLook", "values": {"lut": "tealOrange"}, "opacity": 40, "name": "Film color"})),
                ("effect", json!({"kind": "grain", "values": {"amount": 4, "distribution": "gaussian", "monochromatic": true}, "name": "Grain"})),
            ]],
        ),
        (
            "Black and white but keep the red",
            vec![vec![
                ("select", json!({"what": "reds"})),
                ("select", json!({"what": "opposite"})),
                ("adjust", json!({"kind": "hueSaturation", "values": {"saturation": -100}, "area": "selection", "name": "Only red stays"})),
            ]],
        ),
        ("Remove the object I've selected", vec![vec![("remove_selected", json!({}))]]),
        (
            "Blur the background",
            vec![vec![
                ball(),
                ("select", json!({"what": "opposite"})),
                ("effect", json!({"kind": "blur", "values": {"radius": 6}, "area": "selection", "name": "Background blur"})),
            ]],
        ),
        (
            "Add a title at the bottom in white",
            vec![vec![("add_text", json!({"text": "Summer", "place": "bottom", "size": 12, "color": "#ffffff", "weight": 700, "shadow": true}))]],
        ),
        ("Crop to 4:5 and centre the subject", vec![vec![("crop", json!({"aspect": "4:5", "focus_at": [50, 50]}))]]),
        (
            "Rename and group my layers",
            vec![vec![(
                "arrange_layers",
                json!({"steps": [{"do": "rename", "layer": "Layer 1", "name": "Ball photo"}, {"do": "group", "layers": ["Ball photo"], "name": "Photo"}]}),
            )]],
        ),
    ]
}

#[test]
fn everyday_requests_undo_in_one_step_and_keep_the_original_pixels() {
    for (request, rounds) in everyday() {
        let mut app = app();
        let picture = app.session.active().unwrap().active_layer.unwrap();
        app.run("layer.setProps", json!({"layer": picture.0, "name": "Layer 1"})).unwrap();
        if request.starts_with("Remove") {
            app.run("select.rect", json!({"ellipse": true, "x": 93, "y": 48, "width": 54, "height": 64})).unwrap();
        }
        let (before, count, shown, own) = (doc(&app), steps(&app), looks(&app), pixels(&app, picture));
        say(&mut app, request, rounds);
        assert_eq!(settle(&mut app, true), Vec::<String>::new(), "{request}: nothing to ask about");
        assert_eq!(failures(&app), Vec::<String>::new(), "{request}");
        assert_ne!(doc(&app), before, "{request}: the document changed");
        let tidies = request.starts_with("Rename");
        assert_eq!(looks(&app) == shown, tidies, "{request}: the image changes unless only layers are tidied");
        assert_eq!(pixels(&app, picture), own, "{request}: the picture's own pixels stay");
        assert_eq!(steps(&app), count + 1, "{request}: one step");
        assert_eq!(reply(&app).suggestions, ["Make it stronger"]);
        undo(&mut app);
        assert_eq!(doc(&app), before, "{request}: one Undo takes it all back");
    }
}

#[test]
fn every_kind_of_adjustment_effect_and_style_runs() {
    let mut app = app();
    let picture = app.session.active().unwrap().active_layer.unwrap();
    let values = |kind: &str| match kind {
        "light" => json!({"exposure": 0.5, "contrast": 10, "temperature": 10, "grainAmount": 10}),
        "curves" => json!({"points": [[0, 0], [128, 150], [255, 255]]}),
        "levels" => json!({"inBlack": 10, "gamma": 1.2, "inWhite": 240}),
        "exposure" => json!({"exposure": 0.5}),
        "brightnessContrast" => json!({"brightness": 20, "contrast": 10}),
        "vibrance" => json!({"vibrance": 30}),
        "hueSaturation" => json!({"hue": 20, "reds": {"saturation": -40}}),
        "colorBalance" => json!({"midtones": [20, 0, -20]}),
        "selectiveColor" => json!({"reds": [20, 0, 0, 10]}),
        "blackWhite" => json!({"reds": 60}),
        "photoFilter" => json!({"filter": "warming85", "density": 40}),
        "gradientMap" => json!({"stops": [[0, "#102040"], [1, "#ffe0c0"]]}),
        "colorLook" => json!({"lut": "warm"}),
        "posterize" => json!({"levels": 4}),
        "threshold" => json!({"level": 120}),
        "motionBlur" => json!({"angle": 20, "distance": 8}),
        "surfaceBlur" | "dustAndScratches" => json!({"radius": 3, "threshold": 10}),
        "sharpen" | "unsharpMask" => json!({"amount": 80, "radius": 1.5}),
        "grain" => json!({"amount": 6, "distribution": "gaussian"}),
        "pixelate" => json!({"cellSize": 8}),
        "channelMixer" | "invert" | "emboss" | "findEdges" => json!({}),
        _ => json!({"radius": 3}),
    };
    let mut calls: Calls = ADJUSTMENTS.iter().map(|(k, _)| ("adjust", json!({"kind": k, "values": values(k), "name": k}))).collect();
    calls.extend(EFFECTS.iter().map(|(k, _)| ("effect", json!({"kind": k, "values": values(k), "name": k}))));
    calls.push(("add_text", json!({"text": "Hi", "size": 20, "color": "#ffffff", "place": "center"})));
    let style = |s: &str| match s {
        "gradientOverlay" => json!({"from": "#ff0000", "to": "#0000ff", "angle": 90, "opacity": 50}),
        "bevelEmboss" => json!({"depth": 100, "size": 3}),
        "stroke" => json!({"color": "#000000", "size": 2, "position": "outside"}),
        _ => json!({"color": "#202020", "opacity": 50}),
    };
    calls.extend(STYLES.iter().map(|s| ("layer_style", json!({"layer": "Hi", "style": s, "values": style(s)}))));
    let own = pixels(&app, picture);
    let expected = calls.len();
    say(&mut app, "everything", vec![calls]);
    settle(&mut app, true);
    assert_eq!(failures(&app), Vec::<String>::new());
    assert_eq!(reply(&app).chips.len(), expected);
    assert_eq!(pixels(&app, picture), own);
    let names: Vec<String> = doc(&app).layers.iter().map(|l| l.name.clone()).collect();
    for (kind, _) in ADJUSTMENTS.iter().chain(EFFECTS) {
        assert!(names.iter().any(|n| n == kind), "{kind} made a layer: {names:?}");
    }
}

#[test]
fn the_retouching_and_layout_tools_run() {
    let mut app = app();
    let picture = app.session.active().unwrap().active_layer.unwrap();
    app.run("layer.setProps", json!({"layer": picture.0, "name": "Photo"})).unwrap();
    let (before, own) = (doc(&app), pixels(&app, picture));
    let sizes = json!([{"name": "Square", "width": 100, "height": 100}, {"name": "Story", "width": 90, "height": 160}]);
    let calls: Calls = vec![
        ("heal_spots", json!({"spots": [[50, 50, 4], [20, 20, 3]]})),
        ("add_text", json!({"text": "Hi", "size": 20, "color": "#ffffff", "place": "center"})),
        ("change_text", json!({"layer": "Hi", "text": "Hello", "color": "#ffee00"})),
        ("place_layer", json!({"layer": "Hello", "place": "top left", "scale": 60})),
        ("select", json!({"what": "rectangle", "region": [0, 0, 50, 100]})),
        ("mask", json!({"layer": "Hello", "do": "show_selection"})),
        ("mask", json!({"layer": "Hello", "do": "remove"})),
        ("make_sizes", json!({"sizes": sizes, "fit": "fill"})),
    ];
    say(&mut app, "everything else", vec![calls]);
    settle(&mut app, true);
    assert_eq!(failures(&app), Vec::<String>::new());
    let now = doc(&app);
    let boards: Vec<&str> = now.layers.iter().filter(|l| l.name == "Square" || l.name == "Story").map(|l| l.name.as_str()).collect();
    assert_eq!(boards.len(), 2, "one artboard for each size");
    assert_eq!(pixels(&app, picture), own);
    undo(&mut app);
    assert_eq!(doc(&app), before);
}

#[test]
fn strength_dials_the_edit_inside_its_one_step() {
    let mut app = app();
    let (before, count, original) = (doc(&app), steps(&app), looks(&app));
    say(&mut app, "darker", vec![vec![("adjust", json!({"kind": "light", "values": {"exposure": -2}, "opacity": 80, "name": "Darker"}))]]);
    settle(&mut app, true);
    let far = |app: &PhotocraftApp| looks(app).iter().zip(&original).map(|(a, b)| u64::from(a.abs_diff(*b))).sum::<u64>();
    let full = far(&app);
    set_strength(&mut app, 50.0);
    let half = far(&app);
    set_strength(&mut app, 0.0);
    assert!(full > half && half > 0, "{full} > {half} > 0");
    assert_eq!(far(&app), 0);
    set_strength(&mut app, 100.0);
    assert_eq!(far(&app), full, "full strength is what the assistant chose");
    assert_eq!(steps(&app), count + 1);
    undo(&mut app);
    assert_eq!(doc(&app), before);
    assert!(last_edit(&app).is_none(), "nothing left to dial");
}

#[test]
fn the_persons_own_edit_meanwhile_stays_a_step_of_its_own() {
    let mut app = app();
    let count = steps(&app);
    say(
        &mut app,
        "plan it",
        vec![vec![("show_plan", json!({"title": "P", "steps": ["one"]}))], vec![("adjust", json!({"kind": "invert", "values": {}, "name": "I"}))]],
    );
    let ctx = app.ctx().clone();
    while app.assistant.question.is_none() {
        drain(&mut app, &ctx);
    }
    app.run("layer.new.layer", json!({"name": "Mine"})).unwrap();
    settle(&mut app, true);
    assert_eq!(steps(&app), count + 2);
    app.run("edit.undo", json!({})).unwrap();
    assert!(doc(&app).layers.iter().any(|l| l.name == "Mine"), "undoing the assistant's step keeps the person's");
}

#[test]
fn deleting_the_persons_layer_asks_and_no_means_no() {
    let mut app = app();
    app.run("layer.new.layer", json!({"name": "Mine"})).unwrap();
    let before = doc(&app);
    say(&mut app, "delete it", vec![vec![("arrange_layers", json!({"steps": [{"do": "delete", "layer": "Mine"}]}))]]);
    assert_eq!(settle(&mut app, false), ["Delete"]);
    assert_eq!(doc(&app), before);
}

#[test]
fn flattening_names_every_layer_it_would_merge() {
    let mut app = app();
    app.run("layer.new.layer", json!({"name": "Mine"})).unwrap();
    let before = doc(&app);
    say(&mut app, "flatten", vec![vec![("run_command", json!({"command": "layer.flattenImage", "params": {}}))]]);
    let ctx = app.ctx().clone();
    while app.assistant.question.is_none() {
        drain(&mut app, &ctx);
    }
    let Some(Question::Allow { what, .. }) = &app.assistant.question else { panic!("it asks to allow it") };
    for layer in &before.layers {
        assert!(what.contains(&layer.name), "{what}");
    }
    settle(&mut app, false);
    assert_eq!(doc(&app), before);
}

#[test]
fn compare_shows_the_image_from_before_only_while_held() {
    let mut app = app();
    let before = doc(&app);
    say(&mut app, "invert", vec![vec![("adjust", json!({"kind": "invert", "values": {}, "name": "I"}))]]);
    settle(&mut app, true);
    assert!(super::can_compare(&app));
    assert!(super::display_doc(&app, 0).is_none());
    super::hold_compare(&mut app, true);
    assert_eq!(super::display_doc(&app, 0).unwrap().0, before);
    let held = super::canvas_key(&app);
    super::hold_compare(&mut app, false);
    assert!(super::display_doc(&app, 0).is_none());
    assert_ne!(super::canvas_key(&app), held, "the canvas draws again");
    say(&mut app, "crop", vec![vec![("crop", json!({"aspect": "1:1", "focus_at": [50, 50]}))]]);
    settle(&mut app, true);
    assert!(!super::can_compare(&app), "another size can't stand in");
}

#[test]
fn files_and_other_documents_are_out_of_reach() {
    let mut app = app();
    let target = std::env::temp_dir().join("photocraft-assistant-must-not-exist.png");
    let path = target.to_string_lossy();
    let commands =
        [("file.save", json!({})), ("file.new", json!({"width": 9, "height": 9})), ("file.export.exportAs", json!({"path": path})), ("file.close", json!({}))];
    // Through the tool, and straight at the gate in front of the engine.
    for (command, params) in &commands {
        assert!(super::gate(command, params).is_err(), "{command}");
    }
    say(&mut app, "save it", vec![commands.iter().map(|(c, p)| ("run_command", json!({"command": c, "params": p}))).collect()]);
    settle(&mut app, true);
    assert_eq!(failures(&app).len(), commands.len());
    assert_eq!(app.session.documents().len(), 1);
    assert!(!target.exists());
}

#[test]
fn stop_ends_a_turn_that_waits_for_an_answer() {
    let mut app = app();
    let before = doc(&app);
    say(
        &mut app,
        "plan it",
        vec![vec![("show_plan", json!({"title": "P", "steps": ["one"]}))], vec![("adjust", json!({"kind": "invert", "values": {}, "name": "I"}))]],
    );
    let ctx = app.ctx().clone();
    while app.assistant.question.is_none() {
        drain(&mut app, &ctx);
    }
    super::stop(&mut app);
    settle(&mut app, true);
    assert_eq!(doc(&app), before);
    assert!(app.assistant.messages.iter().any(|m| m.role == Role::Note { error: false }), "it says it stopped");
}

#[test]
fn show_me_offers_nothing_that_changes_the_image() {
    let mut app = app();
    let before = doc(&app);
    app.assistant.show_me = true;
    let seen = say(&mut app, "how?", vec![vec![("adjust", json!({"kind": "invert", "values": {}, "name": "I"}))]]);
    settle(&mut app, true);
    assert_eq!(doc(&app), before);
    assert!(seen.lock().unwrap()[0]["tools"].as_array().unwrap().iter().all(|t| t["name"] != "adjust"));
}

#[test]
fn nothing_is_sent_before_the_person_agrees() {
    let mut app = app();
    choose(&app, |c| c.agreed = false);
    app.assistant.draft = "hello".into();
    let ctx = app.ctx().clone();
    send(&mut app, &ctx);
    assert!(!app.assistant.running() && app.assistant.asking_consent);
    super::agree(&mut app, &ctx, false);
    assert!(!app.assistant.running());
    assert_eq!(app.assistant.draft, "hello", "the message is still there to send later");
}

#[test]
fn ai_fill_sends_nothing_before_the_person_agrees() {
    let mut app = app();
    choose(&app, |c| c.agreed = false);
    (app.assistant.fill, app.assistant.fill_open, app.assistant.fill_draft) = (super::Fill::Replace, true, "a sun".into());
    let ctx = app.ctx().clone();
    super::fill(&mut app, &ctx);
    assert!(!app.assistant.running() && app.assistant.asking_consent);
    super::agree(&mut app, &ctx, false);
    assert!(!app.assistant.running() && app.assistant.waiting.is_none());
    assert_eq!(app.assistant.fill_draft, "a sun", "the description is still there to use later");
}

#[test]
fn a_conversation_comes_back_without_its_pictures() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = app();
    app.services.settings_dir = Some(folder.path().to_path_buf());
    say(&mut app, "Invert it", vec![vec![("adjust", json!({"kind": "invert", "values": {}, "name": "Inverted"}))]]);
    settle(&mut app, true);
    let messages = app.assistant.messages.clone();
    app.assistant.start_over();
    super::show_history(&mut app);
    let id = app.assistant.past[0].id.clone();
    super::open(&mut app, &id);
    assert_eq!(app.assistant.messages, messages);
    assert!(!app.assistant.history.iter().any(|i| i.to_string().contains("data:image")));
    super::delete(&mut app, &id);
    assert!(app.assistant.past.is_empty() && app.assistant.messages.is_empty());
}

/// The document's pixels, row by row from the top left.
fn canvas(app: &PhotocraftApp) -> Vec<[f32; 4]> {
    let doc = doc(app);
    photocraft_compose::render(&doc, doc.bounds()).px.to_vec()
}

fn yellow(p: [f32; 4]) -> bool {
    p[0] > 0.7 && p[1] > 0.6 && p[2] < 0.4 && p[3] > 0.99
}

#[test]
fn pictures_change_what_they_were_made_for_and_not_a_pixel_more() {
    let ball = ("select", json!({"what": "rectangle", "region": [37.5, 25, 25, 50]}));
    for (tool, args) in [
        ("ai_fill", json!({"prompt": "a sun", "name": "Sun"})),
        ("ai_fill", json!({"prompt": "a sun", "name": "Sun", "replace": true})),
        ("ai_remove", json!({})),
        ("ai_background", json!({"prompt": "a beach", "selected": true})),
    ] {
        let mut app = app();
        let picture = app.session.active().unwrap().active_layer.unwrap();
        let (before, shown, own, count) = (doc(&app), canvas(&app), pixels(&app, picture), steps(&app));
        let seen = say(&mut app, "paint", vec![vec![ball.clone(), (tool, args.clone())]]);
        assert_eq!(settle(&mut app, true), ["Paint"], "{tool} asks the first time");
        assert_eq!(failures(&app), Vec::<String>::new(), "{tool}");
        let now = canvas(&app);
        // x 90..150, y 40..120, and a soft edge around it.
        let near = |i: usize, by: usize| (90 - by..150 + by).contains(&(i % 240)) && (40 - by..120 + by).contains(&(i / 240));
        for (i, (a, b)) in shown.iter().zip(&now).enumerate() {
            assert!(a == b || near(i, 10), "{tool}: changed at {}, {}", i % 240, i / 240);
        }
        assert!(yellow(now[80 * 240 + 120]), "{tool}: {:?}", now[80 * 240 + 120]);
        assert_eq!((pixels(&app, picture), steps(&app)), (own, count + 1), "{tool}");
        assert!(app.assistant.spent > 0.15, "the picture is counted");
        let sent = seen.lock().unwrap().iter().find(|b| b["prompt"].is_string()).cloned().unwrap();
        assert_eq!(sent["store"], json!(false));
        undo(&mut app);
        assert_eq!(doc(&app), before, "{tool}: one Undo takes it back");
    }
}

#[test]
fn expanding_fills_only_the_new_canvas_and_keeps_the_picture() {
    let mut app = app();
    let shown = canvas(&app);
    say(&mut app, "wider", vec![vec![("ai_expand", json!({"aspect": "2:1", "toward": "right"}))]]);
    settle(&mut app, true);
    assert_eq!(failures(&app), Vec::<String>::new());
    let (now, size) = (canvas(&app), doc(&app).size);
    assert_eq!((size.width, size.height), (320, 160));
    let bad: Vec<_> = now.iter().enumerate().filter(|(i, p)| !(p[3] > 0.99 && (i % 320 < 244 || yellow(**p)))).map(|(i, p)| (i % 320, i / 320, *p)).collect();
    assert!(bad.is_empty(), "the new part is filled to its edges: {} {:?} {:?}", bad.len(), &bad[..bad.len().min(6)], bad.last());
    let moved = now.iter().enumerate().filter(|(i, _)| i % 320 < 230).any(|(i, p)| *p != shown[i / 320 * 240 + i % 320]);
    assert!(!moved, "the picture stays");
}

#[test]
fn ai_fill_runs_without_the_chat_model_and_variations_switch_and_add_up() {
    let mut app = app();
    let ctx = app.ctx().clone();
    let (address, seen) = model(vec![]);
    app.assistant.endpoint = Some(address);
    crate::menus::invoke(&mut app, &ctx, "edit.aiFill", json!({})).unwrap();
    assert!(app.assistant.fill_open);
    app.run("select.rect", json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    (app.assistant.fill, app.assistant.fill_draft) = (super::Fill::Replace, "a sun".into());
    super::fill(&mut app, &ctx);
    while app.assistant.question.is_none() {
        drain(&mut app, &ctx);
    }
    super::answer(&mut app, true);
    settle(&mut app, true);
    assert_eq!(failures(&app), Vec::<String>::new());
    let layer = app.session.active().unwrap().active_layer.unwrap();
    let count = |app: &PhotocraftApp| doc(app).layer(layer).unwrap().generative.as_ref().map(|g| (g.selected, g.variations.len()));
    assert_eq!(count(&app), Some((0, 1)));
    super::another(&mut app, &ctx, layer);
    assert_eq!(settle(&mut app, true), Vec::<String>::new(), "asked once for good");
    assert_eq!(count(&app), Some((1, 2)));
    assert_eq!(photocraft_assistant::toolbox::MAX_VARIATIONS as usize, photocraft_engine::generative_cmds::MAX_VARIATIONS);
    let bodies = seen.lock().unwrap().clone();
    assert!(bodies.len() == 2 && bodies.iter().all(|b| b["prompt"].as_str().unwrap().contains("a sun")), "only pictures were asked for");
    assert_eq!(bodies[0]["images"], bodies[1]["images"], "another variation starts from the same picture, not from the first result");
}

#[test]
fn a_stop_while_a_picture_is_asked_for_leaves_the_canvas_alone() {
    let mut app = app();
    let before = doc(&app);
    say(&mut app, "wider", vec![vec![("ai_expand", json!({"aspect": "2:1"}))]]);
    let ctx = app.ctx().clone();
    while app.assistant.question.is_none() {
        drain(&mut app, &ctx);
    }
    super::stop(&mut app);
    settle(&mut app, true);
    assert_eq!(doc(&app), before);
}

#[test]
fn the_other_tools_go_on_working_over_a_generated_layer() {
    let mut app = app();
    let picture = app.session.active().unwrap().active_layer.unwrap();
    let own = pixels(&app, picture);
    let rect = |r: [i32; 4]| ("select", json!({"what": "rectangle", "region": r}));
    let calls: Calls = vec![
        ("ai_change_picture", json!({"prompt": "autumn", "name": "Autumn"})),
        rect([30, 30, 30, 30]),
        ("ai_fill", json!({"prompt": "a sun", "name": "Sun"})),
        ("heal_spots", json!({"spots": [[50, 50, 4]]})),
        rect([40, 40, 10, 10]),
        ("remove_selected", json!({})),
        ("run_command", json!({"command": "filter.blur.gaussianBlur", "params": {"radius": 2}})),
        ("place_layer", json!({"layer": "Sun", "place": "top left", "scale": 60})),
        ("ai_variation", json!({"layer": "Sun"})),
        ("ai_variation", json!({"layer": "Sun", "show": 1})),
    ];
    say(&mut app, "a lot", vec![calls]);
    settle(&mut app, true);
    assert_eq!(failures(&app), Vec::<String>::new());
    assert_eq!(pixels(&app, picture), own);
}
