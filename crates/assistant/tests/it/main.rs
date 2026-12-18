//! Scripted turns against a fake model and a small fake document.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use photocraft_assistant::agent::{KEEP_IMAGES, MAX_CHECKS, MAX_ROUNDS};
use photocraft_assistant::openai::Reply;
use photocraft_assistant::{ApiError, Ask, CommandInfo, Event, Hooks, Host, Memory, Outcome, Picture, Transport, Turn, Usage, View, run_turn};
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

/// A document with a photo (2) under a title (3), which answers the commands the tools use.
struct App {
    layers: Vec<Value>,
    next: u64,
    selected: bool,
    ran: Vec<(String, Value)>,
    looks: usize,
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
            "document.inspect" => json!({"name": "a.psd", "path": "/secret/a.psd", "width": 400, "height": 300, "resolution": 72, "mode": "Rgb", "depth": 8,
                "hasSelection": self.selected, "selectionBounds": [0, 0, 10, 10], "layers": self.layers, "activeLayer": 2, "selectedLayers": [2],
                "historySelection": {"rows": [{"stateId": self.ran.len().to_string(), "current": true}]}}),
            "layer.duplicate" => self.add("Pixel", &params),
            "layer.smartObjects.convertToSmartObject" => self.add("Smart Object", &params),
            "select.subject" => {
                self.selected = true;
                Value::Null
            }
            "select.deselect" => {
                self.selected = false;
                Value::Null
            }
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
}

impl Scene {
    fn new(replies: Vec<Result<Reply, ApiError>>) -> Scene {
        let model = Model { replies, bodies: Vec::new() };
        Scene { model, app: App::new(), person: Person::default(), history: Vec::new(), memory: Memory::default(), show_me: false }
    }

    fn ask(&mut self, text: &str) -> Outcome {
        run_turn(Turn {
            transport: &mut self.model,
            host: &mut self.app,
            hooks: &mut self.person,
            model: "m",
            show_me: self.show_me,
            text,
            history: &mut self.history,
            memory: &mut self.memory,
        })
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
