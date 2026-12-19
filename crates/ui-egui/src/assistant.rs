//! The Assistant: a chat that edits the open document (`panels/assistant_panel.rs` draws it).
//!
//! A turn runs on a worker thread ([`photocraft_assistant::run_turn`]). Its tool calls come back here
//! as control requests and run on the UI thread through [`crate::control::handle`], the path the
//! automation interface takes, behind a gate of the assistant's own ([`gate`]). When a turn ends
//! its steps become one, so a single Undo takes the whole request back.

mod attach;
mod edits;
mod host;
mod marked;
mod message;
mod opening;
mod picture;
mod scene;
pub(crate) mod sketch;
mod turn;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Sender, channel};

use craft::automation::control::{ControlChannel, ControlRequest};
use craft::ui::runtime::memory::{SaveKey, saved_value, set_saved_value};
use photocraft_assistant::kept::{self, Kept, Shared};
use photocraft_assistant::keychain::{self, Keychain, SecretStore};
use photocraft_assistant::store::{self, Conversation, Store, Summary};
use photocraft_assistant::{Ask, Memory, Picture, Quality};
use photocraft_doc::DocId;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::PhotocraftApp;

pub(crate) use attach::{add_layer, choose_files};
pub(crate) use edits::{LastEdit, can_compare, canvas_key, display_doc, hold_compare, last_edit, set_strength, undo};
pub(crate) use message::{Chip, Message, Role};
pub(crate) use opening::opening;
pub(crate) use turn::{Direct, agree, changed, direct, drain, job_ended, send};

/// The panel's id in the registry.
pub(crate) const PANEL: &str = "assistant";

/// The tool that uses a saved look.
const USE_LOOK: &str = "use_look";

/// The choices that outlive a session.
const CHOICES: SaveKey = SaveKey::new("photocraft.assistant");

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Choices {
    /// The model's id; an empty or unknown one is the default.
    pub model: String,
    /// The person has agreed to send messages and previews to OpenAI.
    pub agreed: bool,
    /// The person has agreed to have pictures made, which costs more than chat.
    pub paints: bool,
    /// Make pictures quicker, cheaper and smaller.
    pub fast_pictures: bool,
}

impl Choices {
    pub fn quality(&self) -> Quality {
        if self.fast_pictures { Quality::Fast } else { Quality::Best }
    }
}

/// What AI Fill does with the selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Fill {
    /// Add to what is there, or change it.
    #[default]
    Change,
    Replace,
    Remove,
}

/// What the panel shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    Chat,
    Recipes,
    History,
    Settings,
    Guide,
}

/// What waits for a second click.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Sure {
    ForgetAll,
    DropLook(String),
}

/// Where the OpenAI key comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Key {
    Unknown,
    Missing,
    Saved,
    Environment,
}

/// What a turn waits for the person to answer.
pub(crate) enum Question {
    Allow { ask: Ask, what: String, answer: Sender<bool> },
    Plan { title: String, steps: Vec<String>, answer: Sender<bool> },
}

impl Question {
    fn answer(self, yes: bool) {
        let (Question::Allow { answer, .. } | Question::Plan { answer, .. }) = self;
        // The turn may have been stopped meanwhile.
        let _ = answer.send(yes);
    }
}

pub(crate) struct Assistant {
    pub messages: Vec<Message>,
    pub draft: String,
    /// Explain how to do it and change nothing.
    pub show_me: bool,
    pub view: View,
    pub key: Key,
    pub key_draft: String,
    pub key_open: bool,
    pub key_error: Option<String>,
    /// The AI Fill card shows.
    pub fill_open: bool,
    pub fill: Fill,
    pub fill_draft: String,
    /// The card's field takes the keyboard when it next shows.
    pub focus_fill: bool,
    /// What waits for the person to agree to sending, when it isn't the draft.
    waiting: Option<Direct>,
    pub question: Option<Question>,
    /// The first message waits for the person to agree to sending it.
    pub asking_consent: bool,
    /// Estimated cost of this conversation, US dollars.
    pub spent: f64,
    pub past: Vec<Summary>,
    /// The conversation whose Delete waits for a second click.
    pub confirm_delete: Option<String>,
    pub store_error: Option<String>,
    /// The person's preferences and saved looks, which a running request shares.
    pub kept: Shared,
    kept_loaded: bool,
    pub kept_error: Option<String>,
    pub preference_draft: String,
    /// The preference being changed, as it was and as it is typed now.
    pub rewording: Option<(String, String)>,
    pub sure: Option<Sure>,
    pub look_draft: String,
    /// What became of the look saved last.
    pub look_note: Option<String>,
    opening: opening::Opening,
    /// What is attached to the next message.
    pub tray: attach::Tray,
    /// The pictures attached in this conversation, as its messages number them.
    pictures: Vec<Picture>,
    /// What the person drew on the image.
    pub sketch: sketch::Sketch,
    /// Counts what changes here without input to the panel, for its version.
    pub changes: u64,
    /// The conversation as the model gets it.
    history: Vec<Value>,
    memory: HashMap<DocId, Memory>,
    /// The open conversation's id and when it started, once it has a message.
    conversation: Option<(String, u64)>,
    document: Option<String>,
    running: Option<turn::Running>,
    last: Option<LastEdit>,
    requests: Sender<ControlRequest>,
    channel: Option<ControlChannel>,
    /// Stands in for the Keychain in tests.
    pub secrets: Option<Box<dyn SecretStore>>,
    /// Stands in for OpenAI in tests.
    pub endpoint: Option<String>,
}

impl Default for Assistant {
    fn default() -> Self {
        let (requests, rx) = channel();
        Assistant {
            messages: Vec::new(),
            draft: String::new(),
            show_me: false,
            view: View::Chat,
            key: Key::Unknown,
            key_draft: String::new(),
            key_open: false,
            key_error: None,
            fill_open: false,
            fill: Fill::default(),
            fill_draft: String::new(),
            focus_fill: false,
            waiting: None,
            question: None,
            asking_consent: false,
            spent: 0.0,
            past: Vec::new(),
            confirm_delete: None,
            store_error: None,
            kept: Shared::default(),
            kept_loaded: false,
            kept_error: None,
            preference_draft: String::new(),
            rewording: None,
            sure: None,
            look_draft: String::new(),
            look_note: None,
            opening: opening::Opening::default(),
            tray: attach::Tray::default(),
            pictures: Vec::new(),
            sketch: sketch::Sketch::default(),
            changes: 0,
            history: Vec::new(),
            memory: HashMap::new(),
            conversation: None,
            document: None,
            running: None,
            last: None,
            requests,
            channel: Some(ControlChannel::new(rx)),
            secrets: None,
            endpoint: None,
        }
    }
}

impl Assistant {
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    pub fn conversation_id(&self) -> Option<&str> {
        self.conversation.as_ref().map(|(id, _)| id.as_str())
    }

    fn with_secrets<T>(&self, f: impl FnOnce(&dyn SecretStore) -> T) -> T {
        match &self.secrets {
            Some(s) => f(s.as_ref()),
            None => f(&Keychain::default()),
        }
    }

    /// Look the key up, once: the panel calls this when it first shows.
    pub fn find_key(&mut self) {
        if std::env::var("OPENAI_API_KEY").is_ok_and(|k| !k.trim().is_empty()) {
            self.key = Key::Environment;
            return;
        }
        self.key = match self.with_secrets(|s| s.get()) {
            Ok(Some(_)) => Key::Saved,
            Ok(None) => Key::Missing,
            Err(e) => {
                self.key_error = Some(e);
                Key::Missing
            }
        };
        self.key_open = self.key == Key::Missing;
    }

    /// Keep the typed key in the Keychain and forget the typed text.
    pub fn save_key(&mut self) {
        let key = std::mem::take(&mut self.key_draft);
        if !keychain::valid_key(key.trim()) {
            self.key_error = Some(tl!("That doesn't look like an OpenAI API key. Keys start with sk-.").to_string());
            return;
        }
        match self.with_secrets(|s| s.set(key.trim())) {
            Ok(()) => (self.key, self.key_open, self.key_error) = (Key::Saved, false, None),
            Err(e) => self.key_error = Some(e),
        }
    }

    pub fn remove_key(&mut self) {
        match self.with_secrets(|s| s.delete()) {
            Ok(()) => (self.key, self.key_open, self.key_error) = (Key::Missing, true, None),
            Err(e) => self.key_error = Some(e),
        }
    }

    /// Answer what the turn waits for.
    pub fn answer(&mut self, yes: bool) {
        if let Some(q) = self.question.take() {
            q.answer(yes);
        }
    }

    /// Start a new conversation; the current one was saved after each turn.
    pub fn start_over(&mut self) {
        if self.running() {
            return;
        }
        self.messages.clear();
        self.history.clear();
        self.memory.clear();
        self.pictures.clear();
        self.spent = 0.0;
        self.conversation = None;
        self.document = None;
        self.last = None;
        self.view = View::Chat;
    }

    /// The last reply, which a running turn writes into.
    fn reply(&mut self) -> Option<&mut Message> {
        self.messages.iter_mut().rev().find(|m| m.role == Role::Assistant)
    }
}

pub(crate) fn choices(app: &PhotocraftApp) -> Choices {
    saved_value(app.ctx(), &CHOICES)
}

pub(crate) fn choose(app: &PhotocraftApp, change: impl FnOnce(&mut Choices)) {
    let mut choices = choices(app);
    change(&mut choices);
    set_saved_value(app.ctx(), &CHOICES, choices);
}

/// Answer what the turn waits for. A yes to having pictures made holds from then on.
pub(crate) fn answer(app: &mut PhotocraftApp, yes: bool) {
    if yes && matches!(app.assistant.question, Some(Question::Allow { ask: Ask::Paint, .. })) {
        choose(app, |c| c.paints = true);
    }
    app.assistant.answer(yes);
}

/// Show the AI Fill card (Edit › AI Fill…), ready to type in.
pub(crate) fn open_fill(app: &mut PhotocraftApp) -> Result<(), String> {
    crate::panel_docking::show_panel(app, PANEL, Some(true))?;
    let a = &mut app.assistant;
    (a.view, a.fill_open) = (View::Chat, true);
    a.focus_fill = true;
    a.changes += 1;
    Ok(())
}

/// Have what the AI Fill card says done.
pub(crate) fn fill(app: &mut PhotocraftApp, ctx: &egui::Context) {
    let prompt = app.assistant.fill_draft.trim().to_string();
    let selected = app.session.active().is_some_and(|st| st.doc.selection.is_some());
    let name = photocraft_assistant::document::clipped(&prompt, 24);
    let (tool, args, text) = match app.assistant.fill {
        _ if !sketch::marks(app).is_empty() => ("ai_marks", json!({"prompt": prompt, "name": name}), format!("{} {prompt}", tl!("AI Fill, where you drew:"))),
        _ if !selected => ("ai_change_picture", json!({"prompt": prompt, "name": name}), format!("{} {prompt}", tl!("AI Fill, whole image:"))),
        Fill::Remove => ("ai_remove", json!({}), tl!("AI Fill: remove what is selected").to_string()),
        how => ("ai_fill", json!({"prompt": prompt, "name": name, "replace": how == Fill::Replace}), format!("{} {prompt}", tl!("AI Fill:"))),
    };
    direct(app, ctx, Direct { tool, args, text });
}

/// Have another variation of `layer` made.
pub(crate) fn another(app: &mut PhotocraftApp, ctx: &egui::Context, layer: photocraft_doc::LayerId) {
    direct(app, ctx, Direct { tool: "ai_variation", args: json!({"layer": layer.0}), text: tl!("Another variation").to_string() });
}

/// Layer › AI Blend into Scene: make the selected layer belong in the picture under it.
pub(crate) fn blend(app: &mut PhotocraftApp, ctx: &egui::Context) -> Result<(), String> {
    if app.assistant.running() {
        return Err(tl!("The assistant is still working. Try again when it has finished.").to_string());
    }
    let layer = app.session.active().and_then(|st| st.active_layer.and_then(|id| st.doc.layer(id)));
    let (id, name) = layer.map(|l| (l.id, l.name.clone())).ok_or_else(|| tl!("Select a layer first.").to_string())?;
    crate::panel_docking::show_panel(app, PANEL, Some(true))?;
    app.assistant.view = View::Chat;
    let text = format!("{} {name}", tl!("AI Blend into Scene:"));
    direct(app, ctx, Direct { tool: "ai_blend", args: json!({"layer": id.0}), text });
    changed(app, ctx);
    Ok(())
}

/// Stop the turn. It ends after the step it is in; a background job it waits for is cancelled.
pub(crate) fn stop(app: &mut PhotocraftApp) {
    app.assistant.answer(false);
    let Some(running) = &app.assistant.running else { return };
    running.cancel.store(true, Ordering::Relaxed);
    if let Some(job) = running.job {
        // A job that can't be cancelled any more ends by itself.
        let _ = crate::jobs_ui::try_cancel(app, photocraft_engine::jobs::JobId(job));
    }
}

// ---- preferences and looks ----

/// Read the preferences and looks, once.
pub(crate) fn find_kept(app: &mut PhotocraftApp) {
    if !std::mem::replace(&mut app.assistant.kept_loaded, true) {
        *kept::lock(&app.assistant.kept) = Kept::load(app.services.settings_dir.as_deref());
    }
}

/// Use a saved look on the open document. It needs no key and sends nothing.
pub(crate) fn use_look(app: &mut PhotocraftApp, ctx: &egui::Context, name: String) {
    let text = format!("{} {name}", tl!("Look:"));
    direct(app, ctx, Direct { tool: USE_LOOK, args: json!({"name": name}), text });
}

/// Save the open document's look under the typed name.
pub(crate) fn save_look(app: &mut PhotocraftApp) {
    find_kept(app);
    let inspected = app.run("document.inspect", json!({}));
    let a = &mut app.assistant;
    (a.look_note, a.kept_error) = (None, None);
    let saved = inspected.and_then(|v| {
        let doc = photocraft_assistant::document::Document::parse(&v).ok_or("no document is open")?;
        let (look, left) = kept::look_of(&doc, &a.look_draft, None)?;
        let name = look.name.clone();
        kept::lock(&a.kept).keep_look(look)?;
        Ok((name, left))
    });
    match saved {
        Ok((name, left)) => {
            a.look_draft.clear();
            let mut note = format!("{} {name}.", tl!("Saved:"));
            if !left.is_empty() {
                note += &format!(" {} {}.", tl!("Left out:"), left.join("; "));
            }
            a.look_note = Some(note);
        }
        Err(e) => a.kept_error = Some(e),
    }
}

// ---- saved conversations ----

fn conversations(app: &PhotocraftApp) -> Option<Store> {
    app.services.settings_dir.clone().map(|dir: PathBuf| Store::in_settings(&dir))
}

/// Whether conversations can be kept here.
pub(crate) fn keeps_conversations(app: &PhotocraftApp) -> bool {
    app.services.settings_dir.is_some()
}

fn save(app: &mut PhotocraftApp) {
    let (Some(store), Some((id, created))) = (conversations(app), app.assistant.conversation.clone()) else { return };
    let model = photocraft_assistant::model(&choices(app).model).id.to_string();
    let a = &app.assistant;
    let first = a.messages.iter().find(|m| m.role == Role::User).map_or("", |m| m.text.as_str());
    let saved = store.save(&Conversation {
        id,
        title: store::title_from(first),
        created,
        updated: store::now_ms(),
        document: a.document.clone(),
        model,
        spent: a.spent,
        messages: a.messages.iter().map(Message::to_json).collect(),
        history: store::without_images(&a.history),
    });
    app.assistant.store_error = saved.err();
}

/// Show the list of past conversations.
pub(crate) fn show_history(app: &mut PhotocraftApp) {
    app.assistant.past = conversations(app).map(|s| s.list()).unwrap_or_default();
    app.assistant.confirm_delete = None;
    app.assistant.view = View::History;
}

/// Open a past conversation, to read it or carry on.
pub(crate) fn open(app: &mut PhotocraftApp, id: &str) {
    let Some(store) = conversations(app).filter(|_| !app.assistant.running()) else { return };
    match store.load(id) {
        Ok(c) => {
            let a = &mut app.assistant;
            a.start_over();
            a.messages = c.messages.iter().filter_map(Message::from_json).collect();
            a.history = c.history;
            a.spent = c.spent;
            a.document = c.document;
            a.conversation = Some((c.id, c.created));
            a.store_error = None;
        }
        Err(e) => app.assistant.store_error = Some(e),
    }
}

pub(crate) fn delete(app: &mut PhotocraftApp, id: &str) {
    let Some(store) = conversations(app) else { return };
    match store.delete(id) {
        Ok(()) => {
            if app.assistant.conversation_id() == Some(id) {
                app.assistant.start_over();
            }
            show_history(app);
        }
        Err(e) => app.assistant.store_error = Some(e),
    }
}

/// What the assistant's commands pass before they run, also inside a command that runs others. The
/// worker checks the same list first; this one holds whatever the worker does.
fn gate(command: &str, params: &Value) -> photocraft_engine::Result<()> {
    if photocraft_assistant::policy::own_step(command) {
        return Ok(());
    }
    photocraft_assistant::policy::refused(command, params).map_or(Ok(()), |message| {
        Err(photocraft_engine::EngineError::Automation { code: photocraft_engine::error::AutomationErrorCode::CommandDisabled, message })
    })
}

#[cfg(test)]
mod tests;
