//! One assistant turn: the person's message with the document as it is now, then model calls and
//! tool calls until the model answers without calling a tool (or the round cap / Stop ends it).
//!
//! The conversation (`history`) is the Responses API input list, kept by the caller between turns.
//! It always stays valid to send again: every `function_call` the model made is followed by its
//! `function_call_output`, also when the turn stops early.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};

use crate::kept::{Shared, lock};
use crate::marks::{self, Mark};
use crate::openai::{ApiError, Transport, Usage, request_body};
use crate::painter::{Painter, Quality};
use crate::policy::Ask;
use crate::toolbox::{Host, Memory, Output, Picture, Toolbox};
use crate::{prompt, tools};

/// Model calls per turn at most (each may run several tools).
pub const MAX_ROUNDS: usize = 8;
/// How many times per turn the model is shown the result of its edits.
pub const MAX_CHECKS: usize = 3;
/// Previews kept in the conversation; older ones are replaced by a note (they cost tokens on
/// every call and the model has already seen them).
pub const KEEP_IMAGES: usize = 2;

/// What the panel shows while a turn runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// More reply text.
    Text(String),
    /// A tool started. `detail` is what it works on, when that says something ("Darker sky").
    Tool { name: String, detail: Option<String> },
    /// The tool that started last finished.
    ToolDone { error: Option<String> },
}

/// How the turn talks to the person (the Assistant panel).
pub trait Hooks {
    fn event(&mut self, e: Event);
    /// Whether the step `ask` describes may run; blocks until they answer (false = declined).
    /// `what` names the layers it would change.
    fn approve(&mut self, ask: Ask, what: &str) -> bool;
    /// Shows a plan; whether they said to go ahead.
    fn plan(&mut self, title: &str, steps: &[String]) -> bool;
    /// The turn's cancel flag (raised by the panel's Stop button).
    fn cancel(&self) -> Arc<AtomicBool>;
}

/// What the person gave along with the message.
#[derive(Clone, Copy, Debug, Default)]
pub struct Given<'a> {
    /// The pictures attached in this conversation, "picture 1" first.
    pub pictures: &'a [Picture],
    /// How many of them, the last ones, came with this message.
    pub new: usize,
    /// What they drew over the document.
    pub marks: &'a [Mark],
}

/// What a turn is given.
pub struct Turn<'a> {
    pub transport: &'a mut dyn Transport,
    pub painter: &'a mut dyn Painter,
    pub quality: Quality,
    pub host: &'a mut dyn Host,
    pub hooks: &'a mut dyn Hooks,
    pub model: &'a str,
    /// Explain how to do it in the app and change nothing.
    pub show_me: bool,
    pub text: &'a str,
    pub given: Given<'a>,
    pub history: &'a mut Vec<Value>,
    pub memory: &'a mut Memory,
    /// The person's preferences and saved looks.
    pub kept: &'a Shared,
}

/// How a turn ended. A turn that failed may still have changed the document first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub usage: Usage,
    pub rounds: usize,
    /// The round cap stopped the turn before the model finished.
    pub capped: bool,
    pub error: Option<ApiError>,
    /// Tool calls that changed the document.
    pub edits: usize,
    /// Layers the turn made whose strength can be dialled.
    pub faders: Vec<u64>,
    /// What the pictures made cost, US dollars.
    pub pictures: f64,
    /// Why the tool of [`run_tool`] didn't work, in its own words.
    pub problem: Option<String>,
}

/// Run one tool the person picked themselves, without asking the model. The conversation keeps a
/// note of it, so a later message can refer to it.
pub fn run_tool(turn: Turn, name: &str, args: &Value) -> Outcome {
    let Turn { host, hooks, painter, quality, text, given, history, memory, kept, .. } = turn;
    let cancel = hooks.cancel();
    let mut toolbox = Toolbox::new(host, hooks, memory, kept, painter, quality, false).given(given);
    let output = run_call(&mut toolbox, &json!({"name": name, "arguments": args.to_string()}));
    let mut out = Outcome { edits: toolbox.edits(), faders: toolbox.faders().to_vec(), pictures: toolbox.spent(), ..Outcome::default() };
    if cancel.load(Ordering::Relaxed) {
        out.error = Some(ApiError::Cancelled);
    } else {
        out.problem = output.error;
    }
    if out.edits > 0 {
        let note = format!("[The person used the panel's own controls: {text}]");
        history.push(json!({"role": "user", "content": [{"type": "input_text", "text": note}]}));
        history.push(json!({"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": output.value.to_string()}]}));
    }
    out
}

/// Run one turn. On an error before the model answered anything, `history` is left as it was.
pub fn run_turn(turn: Turn) -> Outcome {
    let Turn { transport, painter, quality, host, hooks, model, show_me, text, given, history, memory, kept } = turn;
    let cancel = hooks.cancel();
    let definitions = tools::definitions(show_me);
    let instructions = prompt::instructions(show_me) + &lock(kept).told();
    let mut toolbox = Toolbox::new(host, hooks, memory, kept, painter, quality, show_me).given(given);
    let start = history.len();
    history.push(user_message(text, given, &mut toolbox));
    prune_images(history, KEEP_IMAGES);

    let mut out = Outcome::default();
    let mut checks = 0;
    for round in 0..MAX_ROUNDS {
        out.rounds = round + 1;
        let body = request_body(model, &instructions, history, &definitions);
        let reply = match transport.respond(&body, &mut |t| toolbox.hooks().event(Event::Text(t.to_string())), &cancel) {
            Ok(r) => r,
            Err(e) => {
                if round == 0 {
                    history.truncate(start);
                }
                out.error = Some(e);
                break;
            }
        };
        out.usage.add(reply.usage);
        let calls: Vec<Value> = reply.output.iter().filter(|i| i["type"] == "function_call").cloned().collect();
        history.extend(reply.output.into_iter().filter_map(sanitize));
        if calls.is_empty() {
            break;
        }
        answer_calls(&calls, &mut toolbox, &cancel, &mut checks, history);
        prune_images(history, KEEP_IMAGES);
        if cancel.load(Ordering::Relaxed) {
            out.error = Some(ApiError::Cancelled);
            break;
        }
        out.capped = round + 1 == MAX_ROUNDS;
    }
    out.edits = toolbox.edits();
    out.faders = toolbox.faders().to_vec();
    out.pictures = toolbox.spent();
    out
}

/// Run the calls of one round. When they changed the document, the last answer carries a fresh
/// preview, so the model sees its result without asking for it.
fn answer_calls(calls: &[Value], toolbox: &mut Toolbox, cancel: &AtomicBool, checks: &mut usize, history: &mut Vec<Value>) {
    let edits = toolbox.edits();
    for (i, call) in calls.iter().enumerate() {
        let mut output =
            if cancel.load(Ordering::Relaxed) { Output { error: Some("stopped by the person".into()), ..Output::default() } } else { run_call(toolbox, call) };
        let edited = toolbox.edits() != edits;
        if i + 1 == calls.len() && edited && output.picture.is_none() && *checks < MAX_CHECKS && !cancel.load(Ordering::Relaxed) {
            *checks += 1;
            output.picture = toolbox.preview();
        }
        history.push(json!({"type": "function_call_output", "call_id": call["call_id"], "output": function_output(&output)}));
    }
}

fn run_call(toolbox: &mut Toolbox, call: &Value) -> Output {
    let name = call["name"].as_str().unwrap_or_default();
    let args = match call["arguments"].as_str().map(str::trim).filter(|a| !a.is_empty()).map(serde_json::from_str::<Value>) {
        Some(Ok(v)) if v.is_object() => v,
        Some(Ok(Value::Null)) | None => json!({}),
        _ => return Output { error: Some("the arguments weren't a JSON object; call the tool again with valid JSON".into()), ..Output::default() },
    };
    let detail = ["name", "title", "what", "query", "text", "prompt"].iter().find_map(|k| args[*k].as_str()).map(|d| crate::document::clipped(d, 60));
    let detail = detail.or_else(|| args["command"].as_str().map(command_words));
    toolbox.hooks().event(Event::Tool { name: name.to_string(), detail });
    let output = toolbox.call(name, &args);
    toolbox.hooks().event(Event::ToolDone { error: output.error.clone() });
    output
}

fn image_part(p: &Picture) -> Value {
    json!({"type": "input_image", "image_url": format!("data:{};base64,{}", p.mime, p.data)})
}

/// A tool's result as the API takes it: text, with the picture after it when there is one.
fn function_output(o: &Output) -> Value {
    let text = match &o.error {
        Some(e) => format!("Error: {e}"),
        None => o.value.as_str().map_or_else(|| o.value.to_string(), str::to_string),
    };
    match &o.picture {
        Some(p) => json!([{"type": "input_text", "text": text}, image_part(p)]),
        None => Value::String(text),
    }
}

/// How the text before an attached picture starts; [`prune_images`] tells them from previews by it.
const ATTACHED: &str = "[Attached: picture ";

fn user_message(text: &str, given: Given, toolbox: &mut Toolbox) -> Value {
    let say = |text: String| json!({"type": "input_text", "text": text});
    let mut content = vec![say(text.to_string())];
    match toolbox.document() {
        Ok(d) => {
            content.push(say(format!("<document>\n{}\n</document>", d.describe())));
            if given.marks.is_empty() {
                content.extend(toolbox.preview().iter().map(image_part));
            } else {
                let marks = marks::describe(given.marks, &d);
                content.push(say(format!(
                    "<drawn>\n{marks}\n</drawn>\nThe person drew these colored lines over the picture to show what they mean. They are on the preview but not in the document."
                )));
                content.extend(toolbox.marked_preview().iter().map(image_part));
            }
        }
        Err(_) => content.push(say("<document>\nNo document is open.\n</document>".into())),
    }
    let earlier = given.pictures.len().saturating_sub(given.new);
    if earlier > 0 {
        content.push(say(format!("[Attached earlier and still usable as references: picture 1 to picture {earlier}]")));
    }
    for (i, picture) in given.pictures.iter().enumerate().skip(earlier) {
        content.push(say(format!("{ATTACHED}{}. It is a separate picture, not part of the document]", i + 1)));
        content.push(image_part(picture));
    }
    json!({"role": "user", "content": content})
}

/// Output items go back in as input with only the fields the API accepts there: it returns more
/// than it takes back (a reasoning item's `content`, a message's `status` and `annotations`…).
/// Messages and calls lose their ids (with `store: false` there's nothing on the server to refer
/// to); reasoning items keep theirs, with their encrypted content. Other item types are dropped.
pub fn sanitize(item: Value) -> Option<Value> {
    let keep = |fields: &[&str]| {
        let mut out = serde_json::Map::new();
        for f in fields {
            if let Some(v) = item.get(*f).filter(|v| !v.is_null()) {
                out.insert((*f).to_string(), v.clone());
            }
        }
        Value::Object(out)
    };
    match item["type"].as_str()? {
        "reasoning" => Some(keep(&["type", "id", "summary", "encrypted_content"])),
        "function_call" => Some(keep(&["type", "call_id", "name", "arguments"])),
        "message" => {
            let parts: Vec<Value> = item["content"]
                .as_array()
                .map(|a| a.iter().filter(|p| p["type"] == "output_text").map(|p| json!({"type": "output_text", "text": p["text"]})).collect())
                .unwrap_or_default();
            if parts.is_empty() {
                return None;
            }
            let mut m = keep(&["type", "role"]);
            m["content"] = Value::Array(parts);
            Some(m)
        }
        _ => None,
    }
}

/// The images in `item`, each with whether the person attached it.
fn image_parts(item: &mut Value) -> Vec<(bool, &mut Value)> {
    // `get_mut`, not `item["content"]`: indexing a JSON object mutably inserts a missing key as
    // null, and the API refuses a reasoning item with `content: null` (HTTP 400 in the live test)
    let key = if item["type"] == "function_call_output" { "output" } else { "content" };
    match item.get_mut(key).and_then(Value::as_array_mut) {
        Some(a) => {
            let mut attached = false;
            let parts = a.iter_mut().map(|p| {
                let after = std::mem::replace(&mut attached, p["text"].as_str().is_some_and(|t| t.starts_with(ATTACHED)));
                (after, p)
            });
            parts.filter(|(_, p)| p["type"] == "input_image").collect()
        }
        None => Vec::new(),
    }
}

/// Keep the newest `keep` previews and what the person attached to their last message; other images
/// become a short text note.
pub fn prune_images(history: &mut [Value], keep: usize) {
    let mut seen = 0;
    let mut last_message = true;
    for item in history.iter_mut().rev() {
        let theirs = item["role"] == "user";
        for (attached, part) in image_parts(item).into_iter().rev() {
            if attached {
                if !last_message {
                    *part = json!({"type": "input_text", "text": "[shown before]"});
                }
                continue;
            }
            seen += 1;
            if seen > keep {
                *part = json!({"type": "input_text", "text": "[an earlier preview, no longer attached]"});
            }
        }
        last_message &= !theirs;
    }
}

/// A command's id in words: `layer.flattenImage` is "flatten image".
fn command_words(id: &str) -> String {
    let mut words = String::new();
    for c in id.rsplit('.').next().unwrap_or(id).chars() {
        if c.is_uppercase() {
            words.push(' ');
        }
        words.extend(c.to_lowercase());
    }
    words
}
