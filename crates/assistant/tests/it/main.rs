//! Scripted turns against a fake model and a small fake document.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use photocraft_assistant::agent::{KEEP_IMAGES, MAX_CHECKS, MAX_ROUNDS};
use photocraft_assistant::kept::{Shared, lock};
use photocraft_assistant::openai::Reply;
use photocraft_assistant::painter::{Order, Painted};
use photocraft_assistant::toolbox::{MAX_PICTURES, MAX_VARIATIONS};
use photocraft_assistant::{ApiError, Ask, CommandInfo, Event, Hooks, Host, Memory, Outcome, Picture, Transport, Turn, Usage, View, run_turn};
use photocraft_assistant::{Area, Finished, Given, Ink, Mark, Painter, Quality, Scene as Shot, Stage, run_tool};
use serde_json::{Value, json};

/// Replies from a script, then the last one for ever.
struct Model {
    replies: Vec<Result<Reply, ApiError>>,
    bodies: Vec<Value>,
}

impl Transport for Model {
    fn respond(&mut self, body: &Value, on_text: &mut dyn FnMut(&str), _cancel: &AtomicBool) -> Result<Reply, ApiError> {
        self.bodies.push(body.clone());
        let r = if self.replies.len() > 1 { self.replies.remove(0) } else { self.replies[0].clone() };
        for item in r.iter().flat_map(|r| &r.output) {
            if let Some(t) = item["content"][0]["text"].as_str() {
                on_text(t);
            }
        }
        r
    }
}

fn says(text: &str) -> Result<Reply, ApiError> {
    Ok(Reply {
        output: vec![
            json!({"type": "message", "id": "m", "role": "assistant", "status": "completed", "content": [{"type": "output_text", "text": text, "annotations": []}]}),
        ],
        usage: Usage { input: 100, cached: 10, output: 5 },
    })
}

fn calls(list: &[(&str, Value)]) -> Result<Reply, ApiError> {
    let mut output = vec![json!({"type": "reasoning", "id": "rs", "summary": [], "encrypted_content": "opaque", "status": null})];
    for (i, (name, args)) in list.iter().enumerate() {
        output.push(json!({"type": "function_call", "id": format!("fc{i}"), "call_id": format!("c{i}"), "name": name, "arguments": args.to_string()}));
    }
    Ok(Reply { output, usage: Usage { input: 100, cached: 10, output: 5 } })
}

/// Paints the same picture each time, or fails.
#[derive(Default)]
struct Studio {
    orders: Vec<Order>,
    fails: Option<ApiError>,
}

impl Painter for Studio {
    fn paint(&mut self, order: &Order, _cancel: &AtomicBool) -> Result<Painted, ApiError> {
        self.orders.push(order.clone());
        self.fails.clone().map_or(Ok(Painted { picture: "painted".into(), cost: 0.05 }), Err)
    }
}

/// A document with a photo (2) under a title (3), which answers the commands the tools use.
struct App {
    layers: Vec<Value>,
    next: u64,
    selected: bool,
    ran: Vec<(String, Value)>,
    looks: usize,
    shots: Vec<Shot>,
    mode: &'static str,
}

impl App {
    fn new() -> App {
        App {
            layers: vec![
                json!({"id": 3, "name": "Title", "kind": "Type", "visible": true, "bounds": [10, 10, 100, 20]}),
                json!({"id": 2, "name": "Photo", "kind": "Pixel", "visible": true, "bounds": [0, 0, 400, 300]}),
            ],
            next: 10,
            selected: false,
            ran: Vec::new(),
            looks: 0,
            shots: Vec::new(),
            mode: "Rgb",
        }
    }

    fn commands_run(&self) -> Vec<&str> {
        self.ran.iter().map(|(c, _)| c.as_str()).filter(|c| *c != "document.inspect").collect()
    }

    fn add(&mut self, kind: &str, params: &Value) -> Value {
        self.next += 1;
        self.layers.insert(1, json!({"id": self.next, "name": params["name"], "kind": kind, "visible": true, "bounds": [0, 0, 400, 300]}));
        json!({"layer": self.next})
    }
}

impl Host for App {
    fn run(&mut self, command: &str, params: Value) -> Result<Value, String> {
        self.ran.push((command.to_string(), params.clone()));
        Ok(match command {
            "document.inspect" => {
                json!({"name": "a.psd", "path": "/secret/a.psd", "width": 400, "height": 300, "resolution": 72, "mode": self.mode, "depth": 8,
                "hasSelection": self.selected, "selectionBounds": [0, 0, 10, 10], "layers": self.layers, "activeLayer": 2, "selectedLayers": [2],
                "historySelection": {"rows": [{"stateId": self.ran.len().to_string(), "current": true}]}})
            }
            "layer.duplicate" => self.add("Pixel", &params),
            "layer.smartObjects.convertToSmartObject" => self.add("Smart Object", &params),
            "layer.generative.place" => {
                let v = self.add("Pixel", &params);
                self.layers[1]["generative"] = json!({"prompt": params["prompt"], "variations": 1, "selected": 0});
                self.layers[1]["hasMask"] = json!(!params["mask"].is_null());
                v
            }
            "select.rect" => {
                self.selected = true;
                Value::Null
            }
            "select.subject" => {
                self.selected = true;
                Value::Null
            }
            "select.byDescription" => {
                let found = params["name"] != "unicorn";
                self.selected |= found;
                let one = |x: i32, on: bool| json!({"bounds": [x, 30, 40, 60], "selected": on});
                json!({"changed": found, "matches": if found { vec![one(0, false), one(200, true)] } else { vec![] }})
            }
            "layer.newSkinCleanUp" if self.mode == "Grayscale" => json!({"found": false}),
            "layer.newSkinCleanUp" => self.add("Pixel", &params),
            "layer.newLightLayer" => self.add("Group", &params),
            "select.letters" => {
                self.selected = true;
                let set = json!({"style": {"font": "Futura", "fontStyle": "Medium", "size": 40.0, "tracking": 0.0}, "left": 100.0, "middle": 200.0, "right": 300.0,
                    "baseline": 150.0, "match": 92, "alternatives": []});
                // One line of letters, whatever it is said to be.
                let one_line = !params["text"].as_str().unwrap().contains('\n');
                json!({"found": true, "center": [200.0, 130.0], "size": [200.0, 40.0], "angle": -5.0, "color": "#7a1f1a", "lines": 1,
                    "type": if one_line { set } else { Value::Null }})
            }
            "edit.contentAwareFill" => self.add("Pixel", &params),
            "type.create" => self.add("Type", &params),
            "select.deselect" => {
                self.selected = false;
                Value::Null
            }
            "image.canvasSize" => json!({"offset": [0, 0]}),
            c if c.starts_with("layer.newAdjustmentLayer.") => self.add("Adjustment", &params),
            c if c.starts_with("layer.newFilterLayer.") => self.add("Filter", &params),
            "layer.delete" => {
                self.layers.retain(|l| l["id"] != params["layer"]);
                Value::Null
            }
            _ => Value::Null,
        })
    }

    fn commands(&mut self) -> Result<Vec<CommandInfo>, String> {
        let c = |id: &str, label: &str| CommandInfo { id: id.into(), label: label.into(), ..CommandInfo::default() };
        Ok(vec![c("filter.render.lensFlare", "Lens Flare…"), c("file.export.exportAs", "Export As…")])
    }

    fn look(&mut self, _: View, _: u32) -> Result<Picture, String> {
        self.looks += 1;
        Ok(Picture { data: format!("look{}", self.looks), mime: "image/jpeg" })
    }

    fn look_marked(&mut self, marks: &[Mark], _: u32) -> Result<Picture, String> {
        Ok(Picture { data: format!("with{}marks", marks.len()), mime: "image/jpeg" })
    }

    fn reference(&mut self, layer: u64) -> Result<Picture, String> {
        Ok(Picture { data: format!("layer{layer}"), mime: "image/png" })
    }

    fn stage(&mut self, scene: &Shot) -> Result<Stage, String> {
        self.shots.push(scene.clone());
        let mask = (scene.area != Area::Whole).then(|| "mask".to_string());
        let markup = (!scene.marks.is_empty()).then(|| "lines".to_string());
        Ok(Stage { image: "photo".into(), layer_mask: mask.clone(), mask, markup, size: (1024, 768), area: [0, 0, 400, 300] })
    }

    fn finish(&mut self, picture: &str, _: bool) -> Result<Finished, String> {
        Ok(Finished { picture: format!("{picture}, matched"), strayed: false })
    }
}

#[derive(Default)]
struct Person {
    events: Vec<Event>,
    /// Answers yes when asked.
    agrees: bool,
    asked: Vec<(Ask, String)>,
    cancel: Arc<AtomicBool>,
    /// Press Stop when this tool starts.
    stop_at: Option<&'static str>,
}

impl Hooks for Person {
    fn event(&mut self, e: Event) {
        if let (Event::Tool { name, .. }, Some(stop)) = (&e, self.stop_at)
            && name == stop
        {
            self.cancel.store(true, Ordering::Relaxed);
        }
        self.events.push(e);
    }
    fn approve(&mut self, ask: Ask, what: &str) -> bool {
        self.asked.push((ask, what.to_string()));
        self.agrees
    }
    fn plan(&mut self, _: &str, _: &[String]) -> bool {
        self.agrees
    }
    fn cancel(&self) -> Arc<AtomicBool> {
        self.cancel.clone()
    }
}

struct Scene {
    model: Model,
    app: App,
    person: Person,
    history: Vec<Value>,
    memory: Memory,
    show_me: bool,
    studio: Studio,
    kept: Shared,
    pictures: Vec<Picture>,
    new: usize,
    marks: Vec<Mark>,
}

impl Scene {
    fn new(replies: Vec<Result<Reply, ApiError>>) -> Scene {
        let model = Model { replies, bodies: Vec::new() };
        let (memory, studio, kept) = (Memory::default(), Studio::default(), Shared::default());
        Scene {
            model,
            app: App::new(),
            person: Person::default(),
            history: Vec::new(),
            memory,
            show_me: false,
            studio,
            kept,
            pictures: Vec::new(),
            new: 0,
            marks: Vec::new(),
        }
    }

    fn ask(&mut self, text: &str) -> Outcome {
        run_turn(self.turn(text))
    }

    fn turn<'a>(&'a mut self, text: &'a str) -> Turn<'a> {
        Turn {
            transport: &mut self.model,
            painter: &mut self.studio,
            quality: Quality::Fast,
            host: &mut self.app,
            hooks: &mut self.person,
            model: "m",
            show_me: self.show_me,
            text,
            given: Given { pictures: &self.pictures, new: self.new, marks: &self.marks },
            history: &mut self.history,
            memory: &mut self.memory,
            kept: &self.kept,
        }
    }

    fn outputs(&self) -> Vec<String> {
        self.history.iter().filter(|i| i["type"] == "function_call_output").map(|i| i["output"].to_string()).collect()
    }

    /// Every call the model made has its answer: OpenAI refuses a conversation where one is missing.
    fn assert_calls_answered(&self) {
        for call in self.history.iter().filter(|i| i["type"] == "function_call") {
            assert!(self.history.iter().any(|o| o["type"] == "function_call_output" && o["call_id"] == call["call_id"]), "{call}");
        }
    }
}

#[test]
fn an_edit_makes_a_layer_shows_its_result_and_keeps_the_file_path_private() {
    let warm = json!({"kind": "light", "values": {"temperature": 15}, "name": "Warmer"});
    let mut s = Scene::new(vec![calls(&[("adjust", warm)]), says("Warmed it up.")]);
    let out = s.ask("warmer please");
    assert_eq!((out.error.clone(), out.rounds, out.edits, out.usage.input), (None, 2, 1, 200));
    assert_eq!(out.faders.len(), 1, "its strength can be dialled");
    assert_eq!(s.app.layers[1]["name"], "Warmer", "between the photo and the title");
    assert!(s.outputs()[0].contains("input_image"), "the model sees what it did");
    assert!(!json!(s.model.bodies).to_string().contains("/secret/"));
    assert!(s.person.events.contains(&Event::Tool { name: "adjust".into(), detail: Some("Warmer".into()) }));
    s.assert_calls_answered();
}

#[test]
fn painting_on_the_persons_picture_happens_on_a_copy() {
    let blur = json!({"command": "filter.blur.gaussianBlur", "params": {"radius": 4}});
    let mut s = Scene::new(vec![calls(&[("run_command", blur.clone()), ("run_command", blur)]), says("ok")]);
    s.ask("blur it");
    let ran = s.app.commands_run();
    assert_eq!(ran[..3], ["layer.duplicate", "layer.select", "filter.blur.gaussianBlur"]);

    let turn = json!({"command": "edit.transform", "params": {"layer": 2, "rotate": 10}});
    let mut s = Scene::new(vec![calls(&[("run_command", turn)]), says("ok")]);
    s.ask("turn it");
    let (_, params) = s.app.ran.iter().find(|(c, _)| c == "edit.transform").unwrap();
    assert_ne!(params["layer"], 2, "the smart object made from it turns, not its pixels");
}

#[test]
fn deleting_the_persons_layer_asks_and_a_no_is_final() {
    let delete = |id: u64| ("arrange_layers", json!({"steps": [{"do": "delete", "layer": id}]}));
    let mut s = Scene::new(vec![calls(&[delete(2)]), says("ok")]);
    s.ask("delete the photo");
    assert_eq!(s.person.asked, [(Ask::Delete, "Photo".to_string())]);
    assert!(!s.app.commands_run().contains(&"layer.delete"));
    assert!(s.outputs()[0].contains("declined"));

    // A layer the assistant made itself goes without a question, in a later turn too.
    let own = json!({"kind": "curves", "values": {}, "name": "Contrast"});
    let mut s = Scene::new(vec![calls(&[("adjust", own)]), says("ok"), calls(&[delete(11)]), says("gone")]);
    s.ask("more contrast");
    s.ask("remove that again");
    assert!(s.person.asked.is_empty());
    assert!(s.app.commands_run().contains(&"layer.delete"));
}

#[test]
fn files_stay_out_of_reach_whatever_the_model_asks() {
    let tries = ["file.save", "file.export.exportAs", "edit.preferences.general", "history.clear", "document.activate"];
    let list: Vec<(&str, Value)> = tries.iter().map(|c| ("run_command", json!({"command": c}))).collect();
    let mut s = Scene::new(vec![calls(&list), calls(&[("find_command", json!({"query": "export lens"}))]), says("ok")]);
    s.person.agrees = true;
    s.ask("save it");
    assert!(s.app.commands_run().is_empty(), "{:?}", s.app.commands_run());
    let found = s.outputs().pop().unwrap();
    assert!(found.contains("lensFlare") && !found.contains("file.export"), "{found}");
}

#[test]
fn show_me_changes_nothing() {
    let mut s = Scene::new(vec![
        calls(&[("adjust", json!({"kind": "curves", "values": {}, "name": "x"})), ("find_command", json!({"query": "export"}))]),
        says("1. Open…"),
    ]);
    s.show_me = true;
    let out = s.ask("how do I export?");
    assert_eq!(out.edits, 0);
    assert!(s.app.commands_run().is_empty());
    assert!(s.outputs()[1].contains("file.export"), "it may point at any command");
    let offered = s.model.bodies[0]["tools"].to_string();
    assert!(!offered.contains("\"adjust\"") && !offered.contains("run_command"));
}

#[test]
fn a_masked_edit_uses_up_its_selection_but_the_persons_own_stays() {
    let light = |area: &str| ("adjust", json!({"kind": "light", "values": {"exposure": -0.5}, "name": "x", "area": area}));
    let mut s = Scene::new(vec![calls(&[("select", json!({"what": "subject"})), light("selection")]), says("ok")]);
    s.ask("darken the person");
    assert!(!s.app.selected);

    let mut s = Scene::new(vec![calls(&[light("selection")]), says("ok")]);
    s.app.selected = true;
    s.ask("darken what I selected");
    assert!(s.app.selected);

    let mut s = Scene::new(vec![calls(&[light("selection")]), says("ok")]);
    s.ask("darken the selection");
    assert!(s.outputs()[0].contains("nothing is selected"));
}

/// Things are selected by name, the answer says where each one is, and a miss is an error even when
/// something was selected before.
#[test]
fn things_are_selected_by_name() {
    let tree = ("select", json!({"what": "thing", "name": "tree", "which": "right"}));
    let mut s = Scene::new(vec![calls(&[tree, ("select", json!({"what": "thing", "name": "unicorn"}))]), says("ok")]);
    s.ask("select the tree on the right, and the unicorn");
    let asked = s.app.ran.iter().find(|(c, _)| c == "select.byDescription").unwrap();
    assert_eq!(asked.1, json!({"name": "tree", "mode": "replace", "at": "right"}));
    let out = s.outputs();
    let places = out[0].replace('\\', "");
    assert!(places.contains(r#""found":[{"at":[0.0,10.0,10.0,20.0],"selected":false}"#), "{places}");
    assert!(out[1].contains("nothing matched"), "{}", out[1]);
}

/// Skin goes straight above the photo and light above the colour changes, both under titles.
#[test]
fn skin_and_light_are_layers_that_can_be_dialled() {
    let warm = ("adjust", json!({"kind": "curves", "values": {}, "name": "Warmer"}));
    let light = ("relight", json!({"from": "left", "warmth": 60, "darken_rest": 40, "name": "Evening"}));
    let mut s = Scene::new(vec![calls(&[warm, light, ("clean_skin", json!({}))]), says("ok")]);
    let out = s.ask("polish it");
    assert_eq!((out.edits, out.faders.len()), (3, 3), "{:?}", s.outputs());
    let moved: Vec<&Value> = s.app.ran.iter().filter(|(c, _)| c == "layer.moveTo").map(|(_, p)| p).collect();
    assert_eq!((&moved[0]["target"], &moved[0]["position"]), (&json!(2), &json!("above")), "the skin is cleaned under the colour changes");
    let light = &s.app.ran.iter().find(|(c, _)| c == "layer.newLightLayer").unwrap().1;
    assert_eq!((&light["angle"], &light["dim"]), (&json!(180.0), &json!(40.0)));

    let mut s = Scene::new(vec![calls(&[("clean_skin", json!({})), ("relight", json!({"from": "the moon"}))]), says("ok")]);
    s.app.mode = "Grayscale";
    s.ask("polish it");
    assert!(s.outputs()[0].contains("there is none there") && s.outputs()[1].contains("where the light comes"), "{:?}", s.outputs());
}

#[test]
fn words_in_the_photo_are_set_again_where_they_were() {
    let change = |old: &str| ("change_photo_text", json!({"region": [20, 30, 60, 30], "old_text": old, "new_text": "FLOWERS"}));
    let mut s = Scene::new(vec![calls(&[change("BAKERY"), change("THE\nBAKERY")]), says("ok")]);
    s.ask("make the sign say flowers");
    let param = |command: &str| &s.app.ran.iter().find(|(c, _)| c == command).unwrap_or_else(|| panic!("{command}")).1;
    let set = param("type.create");
    assert_eq!(
        (&set["font"], &set["color"], &set["x"], &set["align"], &set["text"]),
        (&json!("Futura"), &json!("#7a1f1a"), &json!(200.0), &json!("center"), &json!("FLOWERS"))
    );
    assert_eq!((&param("edit.transform")["rotate"], &param("edit.transform")["reference"]), (&json!(-5.0), &json!([200.0, 130.0])));
    assert_eq!(param("edit.contentAwareFill")["output"], "new", "the photo keeps its own letters");
    assert!(!s.app.selected);
    assert!(s.outputs()[1].contains("isn't what `old_text` says"), "{}", s.outputs()[1]);
    assert_eq!(s.app.commands_run().iter().filter(|c| **c == "type.create").count(), 1);
}

#[test]
fn the_round_cap_and_the_checks_hold() {
    let again = calls(&[("adjust", json!({"kind": "curves", "values": {}, "name": "x"}))]);
    let mut s = Scene::new(vec![again]);
    let out = s.ask("never finish");
    assert_eq!((out.rounds, out.capped), (MAX_ROUNDS, true));
    assert_eq!(s.app.looks, 1 + MAX_CHECKS, "the message's own preview, then the checks");
    assert!(s.history.iter().map(|i| i.to_string().matches("\"input_image\"").count()).sum::<usize>() <= KEEP_IMAGES);
    s.assert_calls_answered();
}

#[test]
fn stop_ends_the_turn_and_the_conversation_can_go_on() {
    let one = ("adjust", json!({"kind": "curves", "values": {}, "name": "x"}));
    let mut s = Scene::new(vec![calls(&[one.clone(), one]), says("hello again")]);
    s.person.stop_at = Some("adjust");
    let out = s.ask("go");
    assert_eq!((out.error, out.edits), (Some(ApiError::Cancelled), 1), "what it did before Stop is reported, so it can be undone");
    s.assert_calls_answered();
    s.person.cancel.store(false, Ordering::Relaxed);
    s.person.stop_at = None;
    assert_eq!(s.ask("hi").error, None);
}

#[test]
fn a_failed_first_call_leaves_no_trace_in_the_conversation() {
    let mut s = Scene::new(vec![Err(ApiError::Auth)]);
    assert_eq!(s.ask("hi").error, Some(ApiError::Auth));
    assert!(s.history.is_empty());
}

#[test]
fn what_the_api_returned_goes_back_with_only_the_fields_it_takes() {
    let mut s = Scene::new(vec![calls(&[("read_document", json!({}))]), says("ok")]);
    s.ask("hi");
    let sent = s.model.bodies[1]["input"].as_array().unwrap();
    let item = |kind: &str| sent.iter().find(|i| i["type"] == kind).unwrap().as_object().unwrap().keys().cloned().collect::<Vec<_>>();
    assert_eq!(item("reasoning"), ["encrypted_content", "id", "summary"].iter().chain(&["type"]).map(|s| (*s).to_string()).collect::<Vec<_>>());
    assert_eq!(item("function_call"), ["arguments", "call_id", "name", "type"].map(String::from).to_vec());
}

#[test]
fn bad_arguments_are_answered_not_fatal() {
    let mut s = Scene::new(vec![
        Ok(Reply { output: vec![json!({"type": "function_call", "call_id": "c", "name": "adjust", "arguments": "{oops"})], usage: Usage::default() }),
        calls(&[
            ("no_such_tool", json!({})),
            ("adjust", json!({"kind": "nope", "name": "x"})),
            ("crop", json!({"aspect": "wide"})),
            ("select", json!({"what": "polygon"})),
        ]),
        says("ok"),
    ]);
    assert_eq!(s.ask("hi").error, None);
    assert!(s.outputs().iter().all(|o| o.contains("Error")), "{:?}", s.outputs());
}

fn fill(prompt: &str) -> (&'static str, Value) {
    ("ai_fill", json!({"prompt": prompt, "name": "Boat"}))
}

#[test]
fn a_picture_is_asked_for_once_then_placed_masked_under_the_title_and_paid_for() {
    let spot = ("select", json!({"what": "rectangle", "region": [10, 10, 30, 30]}));
    let again = ("ai_variation", json!({"layer": 11}));
    let mut s = Scene::new(vec![calls(&[spot, fill("a small red boat")]), calls(&[again]), says("There it is.")]);
    s.person.agrees = true;
    let out = s.ask("add a boat");
    assert_eq!(s.person.asked, [(Ask::Paint, String::new())], "asked once, not for each picture");
    assert_eq!((out.edits, out.faders.clone()), (2, vec![11]));
    assert!((out.pictures - 0.1).abs() < 1e-9);
    let order = &s.studio.orders[0];
    assert!(order.prompt.contains("a small red boat") && order.mask.is_some() && order.size == (1024, 768));
    assert_eq!((s.app.shots[0].over, s.app.shots[0].without), (Some(2), false), "the title stays out of the picture sent");
    assert_eq!((s.app.shots[1].area, s.app.shots[1].over, s.app.shots[1].without), (Area::MaskOf(11), Some(11), true), "so does the variation it replaces");
    let (_, placed) = s.app.ran.iter().find(|(c, _)| c == "layer.generative.place").unwrap();
    assert_eq!((&placed["images"][0], &placed["mask"], &placed["layer"]), (&json!("painted, matched"), &json!("mask"), &json!(2)));
    assert!(!s.app.selected);
}

#[test]
fn a_no_makes_no_picture_and_there_is_a_most_per_request() {
    let mut s = Scene::new(vec![calls(&[fill("a boat"), ("ai_expand", json!({"aspect": "16:9"}))]), says("ok")]);
    s.app.selected = true;
    s.ask("add a boat");
    assert!(s.studio.orders.is_empty() && s.app.shots.is_empty());
    assert!(!s.app.commands_run().contains(&"image.canvasSize"), "nothing else of it is done either");

    let mut s = Scene::new(vec![calls(&vec![("ai_change_picture", json!({"prompt": "autumn", "name": "Autumn"})); MAX_PICTURES + 2]), says("ok")]);
    s.person.agrees = true;
    s.ask("autumn, many times");
    assert_eq!(s.studio.orders.len(), MAX_PICTURES);
}

#[test]
fn what_would_refuse_the_result_refuses_before_it_is_paid_for() {
    let mut s = Scene::new(vec![
        calls(&[("ai_variation", json!({"layer": 2}))]),
        says("ok"),
        calls(&[("ai_new_layer", json!({"prompt": "a star", "name": "Star"}))]),
        says("ok"),
    ]);
    s.person.agrees = true;
    s.app.layers[1]["generative"] = json!({"prompt": "x", "variations": MAX_VARIATIONS, "selected": 0});
    s.ask("another");
    s.app.mode = "Indexed";
    s.ask("a star");
    assert!(s.studio.orders.is_empty());
    assert!(s.outputs()[0].contains("variations") && s.outputs()[1].contains("Indexed"), "{:?}", s.outputs());
}

#[test]
fn the_canvas_grows_only_once_its_picture_is_there() {
    let wide = calls(&[("ai_expand", json!({"aspect": "16:9"}))]);
    let mut s = Scene::new(vec![wide.clone(), says("It was blocked."), wide, says("Done.")]);
    s.person.agrees = true;
    s.studio.fails = Some(ApiError::Blocked);
    let out = s.ask("make it wide");
    assert_eq!((out.error, out.pictures), (None, 0.0));
    assert!(s.app.commands_run().is_empty(), "{:?}", s.app.commands_run());
    assert!(s.outputs()[0].contains("safety rules"));
    s.studio.fails = None;
    s.ask("again");
    assert_eq!(s.app.commands_run(), ["image.canvasSize", "layer.generative.place"]);
}

#[test]
fn the_models_own_commands_cannot_lay_down_pictures_and_show_me_offers_none() {
    let mut s = Scene::new(vec![calls(&[("run_command", json!({"command": "layer.generative.place", "params": {}}))]), says("ok")]);
    s.person.agrees = true;
    s.ask("x");
    assert!(s.app.commands_run().is_empty());
    s.show_me = true;
    s.ask("how?");
    assert!(!s.model.bodies.last().unwrap()["tools"].to_string().contains("ai_fill"));
}

#[test]
fn a_tool_run_from_the_panel_needs_no_chat_model_but_the_conversation_knows() {
    let mut s = Scene::new(vec![says("never asked")]);
    (s.person.agrees, s.app.selected) = (true, true);
    let (tool, args) = fill("a boat");
    let out = run_tool(s.turn("AI Fill: a boat"), tool, &args);
    assert_eq!((out.edits, out.problem, out.rounds), (1, None, 0));
    assert!(s.model.bodies.is_empty());
    assert!(json!(s.history).to_string().contains("AI Fill: a boat"));
    s.app.selected = false;
    let out = run_tool(s.turn("AI Fill: a boat"), tool, &args);
    assert!(out.problem.unwrap().contains("nothing is selected"));
}

#[test]
fn a_preference_is_kept_only_with_a_yes_and_goes_with_every_later_message() {
    let says_so = || calls(&[("remember", json!({"text": "Keep edits subtle"}))]);
    let mut s = Scene::new(vec![says_so(), says("All right."), says_so(), says("Noted."), says("Hello.")]);
    s.ask("keep edits subtle from now on");
    assert_eq!(s.person.asked, [(Ask::Remember, "Keep edits subtle".to_string())]);
    assert!(lock(&s.kept).preferences().is_empty());
    s.person.agrees = true;
    let out = s.ask("yes, remember it");
    assert_eq!((out.error, out.edits), (None, 0), "the image is as it was");
    assert_eq!(lock(&s.kept).preferences(), ["Keep edits subtle"]);
    assert!(!s.model.bodies[0].to_string().contains("asked you to remember"));
    s.ask("hi");
    let last = s.model.bodies.last().unwrap();
    assert!(last.to_string().contains("asked you to remember"), "{last}");
}

fn attached(name: &str) -> Picture {
    Picture { data: name.into(), mime: "image/jpeg" }
}

#[test]
fn an_attached_picture_reaches_the_picture_made_and_its_variations() {
    let boat = || ("ai_fill", json!({"prompt": "the boat in picture 2", "name": "Boat", "references": ["picture 2", 3]}));
    let again = ("ai_variation", json!({"layer": 11}));
    let mut s = Scene::new(vec![calls(&[boat()]), calls(&[again]), says("ok"), says("ok"), calls(&[boat()]), says("ok")]);
    (s.person.agrees, s.app.selected) = (true, true);
    (s.pictures, s.new) = (vec![attached("sofa"), attached("boat")], 2);
    s.ask("put this boat there");
    for order in &s.studio.orders {
        let given: Vec<&str> = order.references.iter().map(|p| p.data.as_str()).collect();
        assert_eq!(given, ["boat", "layer3"]);
        assert!(order.prompt.contains("image 2 is \"picture 2\"") && order.prompt.contains("image 3 is the layer \"Title\""), "{}", order.prompt);
    }
    assert_eq!(s.studio.orders.len(), 2);

    // The model sees a picture with the message it came with, and the document again and again meanwhile.
    let sent = |s: &Scene, i: usize| s.model.bodies[i].to_string();
    assert!(sent(&s, 2).contains("base64,sofa") && sent(&s, 2).contains("base64,boat"));
    s.new = 0;
    s.ask("thanks");
    assert!(!sent(&s, 3).contains("base64,boat") && sent(&s, 3).contains("picture 1 to picture 2"));

    // A conversation opened again has none of them.
    s.pictures.clear();
    s.app.selected = true;
    s.ask("and once more");
    assert_eq!(s.studio.orders.len(), 2, "nothing was paid for");
    assert!(s.outputs().last().unwrap().contains("attach it again"), "{:?}", s.outputs());
}

fn circle(x: f64, y: f64) -> Mark {
    Mark { ink: Ink::Blue, points: (0..=12).map(|i| (f64::from(i) / 2.0).sin_cos()).map(|(s, c)| [x + 20.0 * c, y + 20.0 * s]).collect() }
}

#[test]
fn what_the_person_drew_is_seen_selected_and_painted() {
    let marked = || ("ai_marks", json!({"prompt": "a lamp in the blue circle", "name": "Lamp"}));
    let select = ("select", json!({"what": "marked"}));
    let mut s = Scene::new(vec![calls(&[marked(), select]), calls(&[("ai_variation", json!({"layer": 11}))]), says("ok"), calls(&[marked()]), says("ok")]);
    s.person.agrees = true;
    s.marks = vec![circle(100.0, 100.0), circle(300.0, 100.0), Mark { ink: Ink::Red, points: vec![[0.0, 0.0], [50.0, 50.0]] }];
    s.ask("a lamp here");
    let first = s.model.bodies[0].to_string();
    assert!(first.contains("with3marks") && first.contains("<drawn>") && !first.contains("base64,look"), "{first}");
    assert_eq!((s.app.shots[0].area, s.app.shots[0].marks.len()), (Area::Marked, 3));
    assert_eq!((s.app.shots[1].area, s.app.shots[1].marks.len()), (Area::MaskOf(11), 3), "a variation goes by the same marks");
    assert!(s.studio.orders.iter().all(|o| o.markup.is_some()));
    let outlines: Vec<&Value> = s.app.ran.iter().filter(|(c, _)| c == "select.lasso").map(|(_, p)| &p["mode"]).collect();
    assert_eq!(outlines, ["replace", "add"], "both circles, not the arrow");

    s.marks.clear();
    s.ask("and here");
    assert_eq!(s.studio.orders.len(), 2, "without marks there is nothing to go by");
}

#[test]
fn a_layer_is_blended_into_what_lies_under_it_and_stays() {
    let blend = |layer: u64| ("ai_blend", json!({"layer": layer}));
    let mut s = Scene::new(vec![calls(&[blend(5), blend(2), blend(3)]), says("ok")]);
    s.person.agrees = true;
    s.app.layers.insert(1, json!({"id": 5, "name": "Cup", "kind": "Smart Object", "visible": true, "bounds": [50, 50, 40, 60]}));
    s.ask("make the cup fit in");
    assert_eq!(s.studio.orders.len(), 1, "not the whole photo, and not the title");
    assert_eq!((s.app.shots[0].area, s.app.shots[0].over), (Area::Around(5), Some(5)), "the title stays out of the picture sent");
    let (_, placed) = s.app.ran.iter().find(|(c, _)| c == "layer.generative.place").unwrap();
    assert_eq!(placed["layer"], 5);
    assert!(s.app.layers.iter().any(|l| l["id"] == 5 && l["visible"] == true));
}
