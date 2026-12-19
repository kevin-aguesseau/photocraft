//! Starting a turn, running its requests each frame, and ending it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};

use craft::automation::control::Reply;
use craft::automation::screenshot::settle_ms;
use craft::ui::runtime::access::{Politeness, announce};
use photocraft_assistant::kept::Shared;
use photocraft_assistant::keychain::{self, Keychain};
use photocraft_assistant::{
    ApiError, Event, Given, HttpTransport, Mark, Memory, Model, Outcome, Painter, Picture, Quality, Transport, Turn, openai, painter, run_tool, run_turn,
    store, suggest,
};
use photocraft_doc::{DocId, Document};
use photocraft_engine::HistoryMark;
use serde_json::{Value, json};

use super::attach::Attached;
use super::edits::LastEdit;
use super::host::{Line, News};
use super::message::{Chip, Message, Role};
use super::{choices, choose};
use crate::PhotocraftApp;

/// Longest request shown in the History panel, in characters.
const LABEL: usize = 40;

pub(super) struct Running {
    news: Receiver<News>,
    pub cancel: Arc<AtomicBool>,
    document: DocId,
    /// Where the document's history stood.
    mark: HistoryMark,
    /// The document's revision after the turn's latest step: any other means the person edited too.
    revision: u64,
    edited_meanwhile: bool,
    /// The background job the latest step waits for.
    pub job: Option<u64>,
    model: Model,
    /// The request as History shows it.
    label: String,
    /// The image model's quality, when that is all that runs.
    direct: Option<Quality>,
    show_me: bool,
    /// What was attached to it.
    attached: Vec<Attached>,
    /// It was given what is drawn on the image.
    marked: bool,
}

/// A tool the person picked in the panel: it runs without asking the chat model.
#[derive(Clone)]
pub(crate) struct Direct {
    pub tool: &'static str,
    pub args: Value,
    /// What it is, in the person's words.
    pub text: String,
}

impl Direct {
    /// It runs on this computer alone: no key, no agreement, no cost.
    fn local(&self) -> bool {
        self.tool == super::USE_LOOK
    }

    /// It works from what is attached and drawn. The others say by themselves what they need.
    fn takes_given(&self) -> bool {
        matches!(self.tool, "ai_fill" | "ai_marks" | "ai_change_picture")
    }
}

/// Stands in for OpenAI where nothing is sent.
struct Nobody;

impl Transport for Nobody {
    fn respond(&mut self, _: &Value, _: &mut dyn FnMut(&str), _: &AtomicBool) -> Result<openai::Reply, ApiError> {
        Err(ApiError::NoKey)
    }
}

impl Painter for Nobody {
    fn paint(&mut self, _: &painter::Order, _: &AtomicBool) -> Result<painter::Painted, ApiError> {
        Err(ApiError::NoKey)
    }
}

/// What the worker hands back.
pub(super) struct Finished {
    outcome: Outcome,
    history: Vec<Value>,
    memory: Memory,
}

/// Send the draft. The first time, ask whether messages and previews may go to OpenAI.
pub(crate) fn send(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let text = app.assistant.draft.trim().to_string();
    if text.is_empty() || app.assistant.running() || app.assistant.tray.reading() || app.session.active().is_none() {
        return;
    }
    if !choices(app).agreed {
        // Agreeing now sends this message, not a fill that was asked for before it.
        app.assistant.waiting = None;
        app.assistant.asking_consent = true;
        changed(app, ctx);
        return;
    }
    app.assistant.draft.clear();
    start(app, ctx, text, None);
}

/// Draw the panel again: what it shows changed after it was drawn in this frame.
pub(crate) fn changed(app: &mut PhotocraftApp, ctx: &egui::Context) {
    app.assistant.changes += 1;
    ctx.request_repaint();
}

/// Run `what` on the open document.
pub(crate) fn direct(app: &mut PhotocraftApp, ctx: &egui::Context, what: Direct) {
    if app.assistant.running() || app.session.active().is_none() {
        return;
    }
    if !what.local() && !choices(app).agreed {
        app.assistant.waiting = Some(what);
        app.assistant.asking_consent = true;
        changed(app, ctx);
        return;
    }
    if !what.local() {
        app.assistant.fill_open = false;
        app.assistant.fill_draft.clear();
    }
    start(app, ctx, what.text.clone(), Some(what));
}

/// The person agreed to send, or not.
pub(crate) fn agree(app: &mut PhotocraftApp, ctx: &egui::Context, yes: bool) {
    app.assistant.asking_consent = false;
    changed(app, ctx);
    let waiting = app.assistant.waiting.take();
    if yes {
        choose(app, |c| c.agreed = true);
        match waiting {
            Some(what) => direct(app, ctx, what),
            None => send(app, ctx),
        }
    }
}

fn start(app: &mut PhotocraftApp, ctx: &egui::Context, text: String, mut direct: Option<Direct>) {
    // What is being typed on the canvas belongs to the person's own step.
    if app.ui.text_edit.is_some() {
        crate::type_tool::commit(app);
    }
    super::find_kept(app);
    let Some((document, name)) = app.session.active().map(|st| (st.doc.id, st.doc.name.clone())) else { return };
    let Some(mark) = app.session.mark_history(document) else { return };
    let revision = app.session.active().map_or(0, |st| st.revision);
    let chosen = choices(app);
    let (model, quality) = (photocraft_assistant::model(&chosen.model), chosen.quality());
    let label = history_label(&text, direct.is_some());
    let takes = direct.as_ref().is_none_or(Direct::takes_given);
    let marks = if takes { super::sketch::marks(app).to_vec() } else { Vec::new() };
    let a = &mut app.assistant;
    a.sketch.stop();
    let attached = if takes { std::mem::take(&mut a.tray.pictures) } else { Vec::new() };
    if let Some(d) = direct.as_mut().filter(|_| !attached.is_empty()) {
        d.args["references"] = (1..=attached.len()).map(|i| json!(format!("picture {}", a.pictures.len() + i))).collect();
    }
    a.pictures.extend(attached.iter().map(|p| p.picture.clone()));
    let mut with: Vec<&str> = attached.iter().map(|p| p.name.as_str()).collect();
    with.extend((!marks.is_empty()).then_some(tl!("what you drew")));
    let with = (!with.is_empty()).then(|| format!("{} {}", tl!("With:"), with.join(", ")));
    a.view = super::View::Chat;
    a.last = None;
    a.document.get_or_insert(name);
    a.conversation.get_or_insert_with(|| (store::new_id(), store::now_ms()));
    a.messages.push(Message { with, ..Message::new(Role::User, &text) });
    a.messages.push(Message::new(Role::Assistant, ""));

    let (news, rx) = channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let line = Line { news, requests: a.requests.clone(), cancel: Arc::clone(&cancel), ctx: ctx.clone(), paints: chosen.paints, reference: None };
    let job = Job {
        // A stand-in for the Keychain stays on this thread; the Keychain itself may ask the person, so it is read on
        // the worker.
        key: a.secrets.as_deref().map(keychain::api_key),
        endpoint: a.endpoint.clone(),
        model: model.id,
        quality,
        show_me: a.show_me && direct.is_none(),
        text,
        history: std::mem::take(&mut a.history),
        memory: a.memory.remove(&document).unwrap_or_default(),
        direct,
        kept: Arc::clone(&a.kept),
        pictures: a.pictures.clone(),
        new: attached.len(),
        marks,
    };
    let marked = !job.marks.is_empty();
    let show_me = job.show_me;
    let direct = job.direct.is_some().then_some(quality);
    let spawned = std::thread::Builder::new().name("assistant".into()).spawn(move || job.run(line));
    if let Err(e) = spawned {
        app.session.keep_history(&mark);
        app.assistant.messages.push(Message::new(Role::Note { error: true }, format!("{} {e}", tl!("The assistant couldn't start:"))));
        return;
    }
    app.assistant.running =
        Some(Running { news: rx, cancel, document, mark, revision, edited_meanwhile: false, job: None, model, label, direct, show_me, attached, marked });
}

/// The chat model and the image model.
type Models = (Box<dyn Transport>, Box<dyn Painter>);

/// What the worker runs.
struct Job {
    key: Option<Result<Option<String>, String>>,
    endpoint: Option<String>,
    model: &'static str,
    quality: Quality,
    show_me: bool,
    text: String,
    history: Vec<Value>,
    memory: Memory,
    direct: Option<Direct>,
    kept: Shared,
    /// The pictures attached in this conversation; the last `new` came with this message.
    pictures: Vec<Picture>,
    new: usize,
    marks: Vec<Mark>,
}

impl Job {
    fn run(mut self, line: Line) {
        let local = self.direct.as_ref().is_some_and(Direct::local);
        let reached = if local { Ok((Box::new(Nobody) as Box<dyn Transport>, Box::new(Nobody) as Box<dyn Painter>)) } else { self.reach() };
        let outcome = match reached {
            Ok((mut transport, mut painter)) => {
                let turn = Turn {
                    painter: painter.as_mut(),
                    transport: transport.as_mut(),
                    quality: self.quality,
                    host: &mut line.clone(),
                    hooks: &mut line.clone(),
                    model: self.model,
                    show_me: self.show_me,
                    text: &self.text,
                    given: Given { pictures: &self.pictures, new: self.new, marks: &self.marks },
                    history: &mut self.history,
                    memory: &mut self.memory,
                    kept: &self.kept,
                };
                match &self.direct {
                    Some(d) => run_tool(turn, d.tool, &d.args),
                    None => run_turn(turn),
                }
            }
            Err(e) => Outcome { error: Some(e), ..Outcome::default() },
        };
        // The app is gone when this fails.
        let _ = line.tell(News::Done(Box::new(Finished { outcome, history: self.history, memory: self.memory })));
    }

    /// OpenAI, for the chat and for pictures.
    fn reach(&mut self) -> Result<Models, ApiError> {
        let transport = self.transport()?;
        Ok((Box::new(transport.clone()), Box::new(transport)))
    }

    fn transport(&mut self) -> Result<HttpTransport, ApiError> {
        let key = self.key.take().unwrap_or_else(|| keychain::api_key(&Keychain::default()));
        let key = key.map_err(ApiError::Network)?.ok_or(ApiError::NoKey)?;
        match &self.endpoint {
            Some(e) => HttpTransport::with_endpoint(e, key),
            None => HttpTransport::new(key),
        }
    }
}

/// Every frame: run the steps the worker asked for and take in its news.
pub(crate) fn drain(app: &mut PhotocraftApp, ctx: &egui::Context) {
    forget_undone_layers(app);
    let (looked, read) = (super::opening::looked(&mut app.assistant.opening), app.assistant.tray.arrived());
    if super::sketch::follow(app) || looked || read {
        changed(app, ctx);
    }
    if !app.assistant.running() {
        return;
    }
    note_own_edits(app);
    // News first: the worker tells what it starts before it asks for the step.
    while let Some(news) = app.assistant.running.as_ref().and_then(|r| r.news.try_recv().ok()) {
        app.assistant.changes += 1;
        take(app, ctx, news);
    }
    run_requests(app, ctx);
}

/// Run the queued steps on the turn's document, behind the assistant's own gate.
fn run_requests(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let Some(mut channel) = app.assistant.channel.take() else { return };
    let settle = settle_ms(ctx.global_style().animation_time);
    while let Some(request) = channel.next_request() {
        let reply = match blocked(app) {
            Some(why) => Reply::from_result(Err(why.to_string())),
            None => {
                let outside = app.services.automation_authorize.replace(super::gate);
                let reply = crate::control::handle(app, ctx, &request);
                app.services.automation_authorize = outside;
                reply
            }
        };
        if let Some(running) = &mut app.assistant.running {
            running.job = if let Reply::AfterJob(job) = &reply { Some(*job) } else { None };
        }
        follow(app);
        channel.settle(request, reply, app.document_identity(), settle);
    }
    app.assistant.channel = Some(channel);
}

/// Why a step can't run now.
fn blocked(app: &PhotocraftApp) -> Option<&'static str> {
    let running = app.assistant.running.as_ref()?;
    if running.cancel.load(Ordering::Relaxed) {
        return Some("stopped by the person");
    }
    let active = app.session.active().map(|st| st.doc.id);
    (active != Some(running.document)).then_some("the person switched to another document; tell them to go back to it and ask again")
}

/// The document's revision is the turn's own from here.
fn follow(app: &mut PhotocraftApp) {
    let Some(running) = &mut app.assistant.running else { return };
    if let Some(st) = app.session.documents().iter().find(|st| st.doc.id == running.document) {
        running.revision = st.revision;
    }
}

/// Whether the person edited the document since the turn's latest step. A job's result is the turn's.
fn note_own_edits(app: &mut PhotocraftApp) {
    let Some(running) = &mut app.assistant.running else { return };
    if running.job.is_none()
        && let Some(st) = app.session.documents().iter().find(|st| st.doc.id == running.document)
        && st.revision != running.revision
    {
        running.edited_meanwhile = true;
        running.revision = st.revision;
    }
}

/// Job `job` ended: `reply` answers the step that waits for it.
pub(crate) fn job_ended(app: &mut PhotocraftApp, job: u64, reply: &Value) {
    if app.assistant.running.as_ref().is_none_or(|r| r.job != Some(job)) {
        return;
    }
    follow(app);
    if let Some(running) = &mut app.assistant.running {
        running.job = None;
    }
    if let Some(channel) = app.assistant.channel.as_mut() {
        channel.job_finished(job, reply);
    }
}

fn take(app: &mut PhotocraftApp, ctx: &egui::Context, news: News) {
    match news {
        News::Event(event) => show(app, event),
        News::Question(question) => {
            announce(ctx, tl!("The assistant has a question."), Politeness::Assertive);
            app.assistant.question = Some(question);
        }
        News::Document(reply) => {
            // The worker stopped waiting when this fails.
            let _ = reply.send(document(app));
        }
        News::Done(finished) => finish(app, ctx, *finished),
    }
}

fn document(app: &PhotocraftApp) -> Result<Arc<Document>, String> {
    match blocked(app) {
        Some(why) => Err(why.to_string()),
        None => app.session.active().map(|st| st.doc.clone()).ok_or_else(|| "no document is open".to_string()),
    }
}

fn show(app: &mut PhotocraftApp, event: Event) {
    let Some(reply) = app.assistant.reply() else { return };
    match event {
        Event::Text(text) => reply.text.push_str(&text),
        Event::Tool { name, detail } => {
            // What it says after using tools starts a paragraph of its own.
            if !reply.text.is_empty() && !reply.text.ends_with('\n') {
                reply.text.push_str("\n\n");
            }
            reply.chips.push(Chip { tool: name, detail, ..Chip::default() });
        }
        Event::ToolDone { error } => {
            if let Some(chip) = reply.chips.last_mut() {
                (chip.error, chip.done) = (error, true);
            }
        }
    }
}

fn finish(app: &mut PhotocraftApp, ctx: &egui::Context, finished: Finished) {
    let Some(running) = app.assistant.running.take() else { return };
    let Finished { outcome, history, memory } = finished;
    let spent = photocraft_assistant::cost(&running.model, &outcome.usage) + outcome.pictures;
    let by = match running.direct {
        Some(quality) => quality.label().to_string(),
        None if outcome.pictures > 0.0 => format!("{} + {}", running.model.label, choices(app).quality().label()),
        None => running.model.label.to_string(),
    };
    let a = &mut app.assistant;
    a.question = None;
    a.history = history;
    a.memory.insert(running.document, memory);
    a.spent += spent;
    // It never got as far as using them: they are there for the next try.
    let unused = outcome.edits == 0 && outcome.rounds <= 1 && (outcome.error.is_some() || outcome.problem.is_some());
    if unused && a.tray.pictures.is_empty() {
        a.pictures.truncate(a.pictures.len().saturating_sub(running.attached.len()));
        a.tray.pictures.clone_from(&running.attached);
    }
    // Marks have done their work once something came of them; a question back leaves them.
    if running.marked && outcome.edits > 0 {
        a.sketch.clear();
    }
    if let Some(reply) = a.reply() {
        let (text, suggestions) = suggest::split(&reply.text);
        reply.text = text.replace("**", "").trim().to_string();
        reply.suggestions = suggestions;
        reply.cost = (spent > 0.0).then_some((by, spent));
        for chip in &mut reply.chips {
            chip.done = true;
        }
        announce(ctx, reply.text.as_str(), Politeness::Polite);
    }
    if let Some(error) = &outcome.error {
        let stopped = *error == ApiError::Cancelled;
        if matches!(error, ApiError::NoKey | ApiError::Auth) {
            a.key_open = true;
        }
        let text = if stopped { tl!("Stopped.").to_string() } else { error.to_string() };
        a.messages.push(Message::new(Role::Note { error: !stopped }, text));
    } else if outcome.capped {
        a.messages.push(Message::new(Role::Note { error: false }, tl!("This took more steps than one request may. Say “go on” to continue.")));
    }
    if let Some(problem) = outcome.problem.clone().filter(|_| outcome.error.is_none()) {
        a.messages.push(Message::new(Role::Note { error: true }, problem));
    }
    a.messages.retain(|m| m.role != Role::Assistant || !m.text.is_empty() || !m.chips.is_empty());
    settle_history(app, running, &outcome);
    super::save(app);
}

fn history_label(text: &str, direct: bool) -> String {
    let mut request: String = text.lines().next().unwrap_or_default().chars().take(LABEL).collect();
    if request.len() < text.len() {
        request.push('…');
    }
    // What the person picked themselves names itself.
    if direct { request } else { format!("{} {request}", tl!("Assistant:")) }
}

/// Make the turn's steps one, unless the person's own are among them.
fn settle_history(app: &mut PhotocraftApp, running: Running, outcome: &Outcome) {
    if running.edited_meanwhile || running.show_me {
        app.session.keep_history(&running.mark);
        if outcome.edits > 0 {
            let note = tl!("You edited the image while I was working, so each change is a step of its own in History.");
            app.assistant.messages.push(Message::new(Role::Note { error: false }, note));
        }
        return;
    }
    let label = running.label;
    if app.session.fold_history(&running.mark, &label) {
        app.assistant.last = LastEdit::new(app, running.mark, label, &outcome.faders);
    }
}

/// A layer the assistant made and the person took back with Undo is no longer its own: a layer they add later may get
/// the same id, and deleting theirs has to ask.
fn forget_undone_layers(app: &mut PhotocraftApp) {
    let Some(st) = app.session.active() else { return };
    let Some(memory) = app.assistant.memory.get_mut(&st.doc.id) else { return };
    memory.ours.retain(|id| st.doc.layer(photocraft_doc::LayerId(*id)).is_some());
    memory.works.retain(|id, _| st.doc.layer(photocraft_doc::LayerId(*id)).is_some());
}
