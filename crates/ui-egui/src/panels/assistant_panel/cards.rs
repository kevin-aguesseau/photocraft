//! The cards above the conversation that wait for the person.

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Bind, Pad, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::style::{SurfaceKind, TypeRole, Variant};
use craft::ui::text::TextField;
use photocraft_assistant::{Ask, keychain};

use crate::PhotocraftApp;
use crate::assistant::{self, Key, Question};

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if app.assistant.key_open {
        key(app, ui);
    }
    if app.assistant.asking_consent {
        consent(app, ui);
    }
    question(app, ui);
}

/// A raised card titled `title`.
fn card(ui: &mut egui::Ui, title: &str, add: impl FnMut(&mut egui::Ui)) {
    let mut add = add;
    Stack::new().fill_width().surface(SurfaceKind::Raised).pad(Pad::Regular).label(title.to_owned()).show(ui, |ui, _| {
        Text::new(title.to_owned()).role(TypeRole::BodyStrong).show(ui);
        add(ui);
    });
}

/// Two buttons: the first says yes. `None` until one is clicked.
fn choice(ui: &mut egui::Ui, yes: &'static str, no: &'static str) -> Option<bool> {
    let mut answer = None;
    Row::new().show(ui, |ui, _| {
        if Button::new(yes).variant(Variant::PRIMARY).show(ui).clicked() {
            answer = Some(true);
        }
        if Button::new(no).variant(Variant::SECONDARY).show(ui).clicked() {
            answer = Some(false);
        }
    });
    answer
}

fn key(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    card(ui, tl!("Connect to OpenAI"), |ui| {
        let a = &mut app.assistant;
        if a.key == Key::Environment {
            Text::new(tl!("Using the key from OPENAI_API_KEY.")).shade(Shade::Muted).show(ui);
            return;
        }
        if !keychain::SUPPORTED && a.secrets.is_none() {
            Text::new(tl!("Start PhotoCraft with your key in the OPENAI_API_KEY environment variable.")).shade(Shade::Muted).show(ui);
            return;
        }
        Text::new(tl!("Paste your OpenAI API key. It is kept in your macOS Keychain, never in PhotoCraft's files.")).shade(Shade::Muted).show(ui);
        let field =
            TextField::new(tl!("OpenAI API key"), Bind::bound(&mut a.key_draft)).masked().placeholder("sk-…").submits().sizing(Sizing::FillWidth).show(ui);
        let (mut save, mut remove, mut close) = (field.submitted, false, false);
        Row::new().show(ui, |ui, _| {
            save |= Button::new(tl!("Save Key")).variant(Variant::PRIMARY).enabled(!a.key_draft.trim().is_empty()).show(ui).clicked();
            if a.key == Key::Saved {
                remove = Button::new(tl!("Remove Key")).variant(Variant::SECONDARY).show(ui).clicked();
                close = Button::new(tl!("Cancel")).variant(Variant::SECONDARY).show(ui).clicked();
            }
        });
        if save && !a.key_draft.trim().is_empty() {
            a.save_key();
        }
        if remove {
            a.remove_key();
        }
        if close {
            a.key_open = false;
            a.key_draft.clear();
        }
        if let Some(e) = &a.key_error {
            Text::new(e.clone()).tone(Tone::Bad).show(ui);
        }
    });
}

fn consent(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let mut answer = None;
    card(ui, tl!("Send this image to OpenAI?"), |ui| {
        let what = tl!(
            "The assistant sends what you write, the names of your layers and small previews of the image (1024 pixels at most) to OpenAI. The file itself stays here."
        );
        Text::new(what).shade(Shade::Muted).show(ui);
        answer = answer.or(choice(ui, tl!("Agree and send"), tl!("Not now")));
    });
    if let Some(yes) = answer {
        assistant::agree(app, ui.ctx(), yes);
    }
}

fn question(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let mut answer = None;
    match &app.assistant.question {
        None => return,
        Some(Question::Allow { ask, what, .. }) => {
            let (title, why) = words(*ask);
            card(ui, title, |ui| {
                Text::new(why).shade(Shade::Muted).show(ui);
                if !what.is_empty() {
                    Text::new(what.clone()).show(ui);
                }
                answer = answer.or(choice(ui, tl!("Allow"), tl!("Deny")));
            });
        }
        Some(Question::Plan { title, steps, .. }) => {
            let title = if title.is_empty() { tl!("Here is my plan") } else { title };
            card(ui, title, |ui| {
                for (i, step) in steps.iter().enumerate() {
                    Text::new(format!("{}. {step}", i + 1)).show(ui);
                }
                answer = answer.or(choice(ui, tl!("Go ahead"), tl!("Not like this")));
            });
        }
    }
    if let Some(yes) = answer {
        app.assistant.answer(yes);
    }
}

/// What the assistant wants to do, and why it asks.
fn words(ask: Ask) -> (&'static str, &'static str) {
    match ask {
        Ask::Flatten => (tl!("Merge layers?"), tl!("The merged layers can't be edited on their own any more.")),
        Ask::Rasterize => (tl!("Turn this into pixels?"), tl!("Its text, shape or settings can't be edited any more.")),
        Ask::Delete => (tl!("Delete something you made?"), tl!("The assistant didn't make this, so it asks first.")),
        Ask::ResizeImage => (tl!("Change the image's size?"), tl!("This changes the whole document.")),
        Ask::ColorMode => (tl!("Change the color mode?"), tl!("This can change colors in the whole document.")),
    }
}
