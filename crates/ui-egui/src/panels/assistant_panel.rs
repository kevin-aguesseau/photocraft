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

/// Work ready to ask for. The last two have pictures made.
fn recipes() -> [(&'static str, &'static str, &'static str); 5] {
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
        (
            tl!("Product shot"),
            tl!("A clean studio background behind your product, with a soft shadow. Makes a picture."),
            tl!(
                "Turn this into a clean product shot: keep the product exactly as it is, replace the background with a plain light studio backdrop, and give the product a soft contact shadow. If it isn't clear what the product is, ask me first."
            ),
        ),
        (
            tl!("Mockup"),
            tl!("Puts your design on a real-looking product. Makes a picture."),
            tl!(
                "Show this design as a mockup. Ask me what it should be on, such as a poster on a wall, a mug, a T-shirt, a tote bag or packaging, with short suggestions to pick from. Then make it: the design must stay readable and undistorted, with its own colors."
            ),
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
                variations(app, ui);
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
            if toggle(ui, "sparkles", tl!("AI Fill"), app.assistant.fill_open, true) {
                app.assistant.fill_open = !app.assistant.fill_open;
                (app.assistant.view, app.assistant.focus_fill) = (View::Chat, app.assistant.fill_open);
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

/// The variations of the selected layer, when the image model made it.
fn variations(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let Some(st) = app.session.active() else { return };
    let Some((layer, shown, count)) =
        st.active_layer.and_then(|id| st.doc.layer(id)).and_then(|l| l.generative.as_ref().map(|g| (l.id, g.selected, g.variations.len())))
    else {
        return;
    };
    let idle = !app.assistant.running();
    let full = count >= photocraft_engine::generative_cmds::MAX_VARIATIONS;
    let (mut go, mut more) = (None, false);
    Row::new().label(tl!("Variations")).show(ui, |ui, _| {
        let mut step = |ui: &mut egui::Ui, icon: &'static str, name: &'static str, to: Option<usize>| {
            if IconButton::new(IconId::new(icon)).label(name).tooltip(name).enabled(idle && to.is_some()).show(ui).clicked() {
                go = to;
            }
        };
        step(ui, "chevron_left", tl!("Previous variation"), shown.checked_sub(1));
        Text::new(format!("{} {}/{count}", tl!("Variation"), shown + 1)).show(ui);
        step(ui, "chevron_right", tl!("Next variation"), Some(shown + 1).filter(|n| *n < count));
        more = Button::new(tl!("Another"))
            .icon(IconId::new("plus"))
            .variant(Variant::SECONDARY)
            .tooltip(tl!("Make another variation. It is charged to your OpenAI account."))
            .enabled(can_ask(app) && !full)
            .show(ui)
            .clicked();
    });
    if let Some(index) = go
        && let Err(e) = app.run(photocraft_engine::generative_cmds::SELECT_VARIATION, serde_json::json!({"layer": layer.0, "index": index}))
    {
        app.ui.status = e;
    }
    if more {
        assistant::another(app, ui.ctx(), layer);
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
