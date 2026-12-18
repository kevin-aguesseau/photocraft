//! The Assistant panel: a conversation that edits the open document (`crate::assistant` runs it).
//!
//! From top to bottom: Do it / Show me and the panel's actions; a card while the panel needs an
//! answer (the OpenAI key, whether messages may be sent, Allow / Deny, a plan); the conversation,
//! or the recipes or past conversations in its place; what the latest edit can still do (strength,
//! compare, undo); the message field with the model.

mod cards;
mod chat;
mod history;

use craft::behavior::{DocKey, IconId};
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Pad, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::form::SliderField;
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::primitives::SubmitKey;
use craft::ui::runtime::env::{Label, UnitKind};
use craft::ui::style::Variant;
use craft::ui::text::TextField;

use crate::PhotocraftApp;
use crate::assistant::{self, Key, View};

/// The message field's document key.
const MESSAGE: DocKey = DocKey::new("photocraft.assistant-message");

/// Work that needs no image model, ready to ask for.
fn recipes() -> [(&'static str, &'static str, &'static str); 3] {
    [
        (
            tl!("Clean up layers"),
            tl!("Clear names, tidy groups, a sensible order. The image looks the same."),
            tl!(
                "Clean up my layers: give each one a clear name, group the ones that belong together and put them in a sensible order. The image must look exactly the same."
            ),
        ),
        (
            tl!("Portrait polish"),
            tl!("Gentle light, skin, eyes and blemishes. Natural, not plastic."),
            tl!(
                "Polish this portrait: even out the light on the face, soften the skin a little but keep its texture, brighten the eyes slightly and heal small blemishes. Keep it natural."
            ),
        ),
        (
            tl!("Social sizes"),
            tl!("Square, 4:5 and story, one artboard each in this document."),
            tl!("Make social sizes of this image: square 1:1, portrait 4:5 and story 9:16, one artboard each, with the subject well placed in every one."),
        ),
    ]
}

fn starters() -> [&'static str; 4] {
    [tl!("What would you improve here?"), tl!("Make it warmer and a bit brighter"), tl!("Darken the sky"), tl!("Brighten the person and leave the rest")]
}

/// The panel body.
pub(super) fn body(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if app.assistant.key == Key::Unknown {
        app.assistant.find_key();
    }
    Stack::new().fill().pad(Pad::Control).show(ui, |ui, _| {
        header(app, ui);
        cards::show(app, ui);
        match app.assistant.view {
            View::Chat => {
                chat::show(app, ui);
                latest_edit(app, ui);
                composer(app, ui);
            }
            View::Recipes => recipe_list(app, ui),
            View::History => history::show(app, ui),
        }
    });
}

/// Put `text` in the message field and send it.
fn ask(app: &mut PhotocraftApp, ui: &egui::Ui, text: &str) {
    app.assistant.draft = text.to_string();
    assistant::send(app, ui.ctx());
}

fn can_ask(app: &PhotocraftApp) -> bool {
    !app.assistant.running() && app.assistant.key != Key::Missing && app.session.active().is_some()
}

fn header(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let running = app.assistant.running();
    Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
        let modes = [Entry::new(false, Label::from(tl!("Do it"))), Entry::new(true, Label::from(tl!("Show me")))];
        let mode = Segmented::new(tl!("What the assistant does"), Bind::given(app.assistant.show_me), &modes).enabled(!running).show(ui);
        if let Some(show_me) = mode.events.committed() {
            app.assistant.show_me = *show_me;
        }
        Row::new().show(ui, |ui, _| {
            let view = app.assistant.view;
            let toggle = |ui: &mut egui::Ui, icon: &'static str, name: &'static str, on: bool, enabled: bool| {
                IconButton::new(IconId::new(icon)).label(name).tooltip(name).selected(on).enabled(enabled).show(ui).clicked()
            };
            if toggle(ui, "wand_sparkles", tl!("Recipes"), view == View::Recipes, true) {
                app.assistant.view = if view == View::Recipes { View::Chat } else { View::Recipes };
            }
            if toggle(ui, "clock", tl!("Past conversations"), view == View::History, true) {
                if view == View::History { app.assistant.view = View::Chat } else { assistant::show_history(app) }
            }
            if toggle(ui, "plus", tl!("New conversation"), false, !running) {
                app.assistant.start_over();
            }
            if toggle(ui, "settings", tl!("OpenAI API key"), app.assistant.key_open, true) {
                app.assistant.key_open = !app.assistant.key_open;
                app.assistant.key_draft.clear();
            }
        });
    });
}

fn recipe_list(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let enabled = can_ask(app);
    let mut picked = None;
    for (name, detail, request) in recipes() {
        Stack::new().fill_width().show(ui, |ui, _| {
            if Button::new(name).icon(IconId::new("wand_sparkles")).variant(Variant::SECONDARY).enabled(enabled).show(ui).clicked() {
                picked = Some(request);
            }
            Text::new(detail).shade(Shade::Muted).show(ui);
        });
    }
    if app.session.active().is_none() {
        Text::new(tl!("Open an image to use these.")).shade(Shade::Muted).show(ui);
    }
    if let Some(request) = picked {
        ask(app, ui, request);
    }
}

/// Strength, compare and undo for the latest edit, while nothing else has changed the image.
fn latest_edit(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some((fades, strength)) = assistant::last_edit(app).map(|l| (l.can_fade(), l.strength)) else { return };
    let compares = assistant::can_compare(app);
    let (mut undo, mut held) = (false, false);
    if fades {
        let field = SliderField::new(tl!("Strength"), Bind::given(strength).reset(100.0), 0.0..=100.0).step(1.0).unit_kind(UnitKind::Percent).show(ui);
        for event in &field.events {
            if let Some(percent) = event.landed() {
                assistant::set_strength(app, *percent);
            }
        }
    }
    Row::new().show(ui, |ui, _| {
        let compare = Button::new(tl!("Hold to compare")).icon(IconId::new("eye")).variant(Variant::SECONDARY).enabled(compares).show(ui);
        // Held by the pointer, or by Space while it has the keyboard focus.
        held = compare.held || (compare.response.has_focus() && ui.input(|i| i.key_down(egui::Key::Space)));
        undo = Button::new(tl!("Undo edit")).icon(IconId::new("undo")).variant(Variant::SECONDARY).show(ui).clicked();
    });
    assistant::hold_compare(app, compares && held);
    if undo {
        assistant::undo(app);
    }
}

fn composer(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let running = app.assistant.running();
    let open = app.session.active().is_some();
    let hint = match (open, app.assistant.show_me) {
        (false, _) => tl!("Open an image to start"),
        (true, false) => tl!("Ask for an edit…"),
        (true, true) => tl!("Ask how to do something…"),
    };
    // A sent message starts a new draft: the field lets go of the text it was editing.
    let sent = app.assistant.messages.len();
    let field = TextField::new(tl!("Message to the assistant"), Bind::bound(&mut app.assistant.draft))
        .lines(2)
        .max_lines(6)
        .placeholder(hint)
        .submits()
        .submit_key(SubmitKey::Enter)
        .edit_target(("assistant-message", sent))
        .doc_key(MESSAGE)
        .sizing(Sizing::FillWidth)
        .enabled(open)
        .show(ui);
    let mut send = field.submitted;
    let mut stop = false;
    Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
        let current = photocraft_assistant::model(&assistant::choices(app).model);
        let models: Vec<Entry<&'static str>> = photocraft_assistant::MODELS.iter().map(|m| Entry::new(m.id, Label::from(m.label))).collect();
        let picked = Select::new(tl!("Model"), Bind::given(current.id), &models).enabled(!running).sizing(Sizing::FillWidth).show(ui);
        if let Some(id) = picked.events.committed() {
            assistant::choose(app, |c| c.model = (*id).to_string());
        }
        if running {
            stop = Button::new(tl!("Stop")).icon(IconId::new("square")).show(ui).clicked();
        } else {
            let ready = can_ask(app) && !app.assistant.draft.trim().is_empty();
            send |= Button::new(tl!("Send")).icon(IconId::new("arrow_up")).variant(Variant::PRIMARY).enabled(ready).show(ui).clicked();
        }
    });
    if stop {
        assistant::stop(app);
    }
    if send && can_ask(app) {
        assistant::send(app, ui.ctx());
    }
    let mut note = tl!("Sends your message and a small preview of the image to OpenAI.").to_string();
    if app.assistant.spent > 0.0 {
        note = format!("{note} {} {}", tl!("This conversation:"), chat::dollars(app.assistant.spent));
    }
    Text::new(note).shade(Shade::Faint).show(ui);
}
