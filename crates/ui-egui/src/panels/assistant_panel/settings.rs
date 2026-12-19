//! The assistant's settings: the OpenAI key, what it remembers, and the guide.

use craft::behavior::IconId;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Bind, Props as _, Scroll, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::SubmitKey;
use craft::ui::style::{TypeRole, Variant};
use craft::ui::text::TextField;
use photocraft_assistant::kept::{Kept, lock};

use crate::PhotocraftApp;
use crate::assistant::{Key, Sure, View};

/// A change to what is kept.
type Change = Box<dyn FnOnce(&mut Kept) -> Result<(), String>>;

/// What a click asks for.
enum Pick {
    Guide,
    Key,
    Change(Change),
    Edit(String),
    Reword(String),
    Cancel,
    ForgetAll,
    Add,
}

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let mut picked = None;
    Stack::new().fill().scroll(Scroll::vertical()).label(tl!("Assistant settings")).show(ui, |ui, _| {
        if Button::new(tl!("How it works")).icon(IconId::new("info")).variant(Variant::SECONDARY).show(ui).clicked() {
            picked = Some(Pick::Guide);
        }
        Text::new(tl!("OpenAI API key")).role(TypeRole::BodyStrong).show(ui);
        Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
            let state = match app.assistant.key {
                Key::Saved => tl!("Saved in your Keychain"),
                Key::Environment => tl!("From OPENAI_API_KEY"),
                Key::Missing | Key::Unknown => tl!("None yet"),
            };
            Text::new(state).shade(Shade::Muted).show(ui);
            if Button::new(tl!("Change…")).variant(Variant::SECONDARY).enabled(!app.assistant.key_open).show(ui).clicked() {
                picked = Some(Pick::Key);
            }
        });
        if let Some(pick) = preferences(app, ui) {
            picked = Some(pick);
        }
    });
    let Some(pick) = picked else { return };
    let a = &mut app.assistant;
    a.kept_error = None;
    let change: Change = match pick {
        Pick::Guide => return a.view = View::Guide,
        Pick::Key => return a.key_open = true,
        Pick::Edit(text) => return a.rewording = Some((text.clone(), text)),
        Pick::Cancel => return (a.rewording, a.sure) = (None, None),
        Pick::Add => {
            let text = a.preference_draft.clone();
            Box::new(move |k| k.remember(&text))
        }
        Pick::Reword(old) => {
            let text = a.rewording.as_ref().map(|(_, new)| new.clone()).unwrap_or_default();
            Box::new(move |k| k.reword(&old, &text))
        }
        Pick::ForgetAll if a.sure != Some(Sure::ForgetAll) => return a.sure = Some(Sure::ForgetAll),
        Pick::ForgetAll => Box::new(Kept::forget_all),
        Pick::Change(change) => change,
    };
    let done = change(&mut lock(&a.kept));
    match done {
        Ok(()) => {
            a.preference_draft.clear();
            (a.rewording, a.sure) = (None, None);
        }
        Err(e) => a.kept_error = Some(e),
    }
}

fn preferences(app: &mut PhotocraftApp, ui: &mut egui::Ui) -> Option<Pick> {
    let a = &mut app.assistant;
    let (preferences, problem) = {
        let kept = lock(&a.kept);
        (kept.preferences().to_vec(), kept.problem().map(str::to_string))
    };
    let mut picked = None;
    Text::new(tl!("What it remembers")).role(TypeRole::BodyStrong).show(ui);
    Text::new(tl!("Sent with every message, so you don't have to say it again. The assistant adds to this only when you agree.")).shade(Shade::Muted).show(ui);
    if let Some(e) = problem.or_else(|| a.kept_error.clone()) {
        Text::new(e).tone(Tone::Bad).show(ui);
    }
    for (i, text) in preferences.iter().enumerate() {
        if let Some((_, draft)) = a.rewording.as_mut().filter(|(old, _)| old == text) {
            let field = TextField::new(tl!("Preference"), Bind::bound(draft))
                .lines(1)
                .max_lines(4)
                .submits()
                .submit_key(SubmitKey::Enter)
                .edit_target(("assistant-preference", i))
                .sizing(Sizing::FillWidth)
                .show(ui);
            let mut save = field.submitted;
            Row::new().show(ui, |ui, _| {
                save |= Button::new(tl!("Save")).variant(Variant::PRIMARY).show(ui).clicked();
                if Button::new(tl!("Cancel")).variant(Variant::SECONDARY).show(ui).clicked() {
                    picked = Some(Pick::Cancel);
                }
            });
            if save {
                picked = Some(Pick::Reword(text.clone()));
            }
            continue;
        }
        Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
            Text::new(text.clone()).sizing(Sizing::FillWidth).show(ui);
            if IconButton::new(IconId::new("pencil")).label(format!("{} {text}", tl!("Edit:"))).tooltip(tl!("Edit")).id_salt((i, "edit")).show(ui).clicked() {
                picked = Some(Pick::Edit(text.clone()));
            }
            if IconButton::new(IconId::new("trash"))
                .label(format!("{} {text}", tl!("Forget:")))
                .tooltip(tl!("Forget"))
                .id_salt((i, "forget"))
                .show(ui)
                .clicked()
            {
                let text = text.clone();
                picked = Some(Pick::Change(Box::new(move |k| k.forget(&text))));
            }
        });
    }
    let field = TextField::new(tl!("Something to remember"), Bind::bound(&mut a.preference_draft))
        .lines(1)
        .max_lines(4)
        .placeholder(tl!("For example: keep my edits subtle"))
        .submits()
        .submit_key(SubmitKey::Enter)
        .edit_target(("assistant-new-preference", preferences.len()))
        .sizing(Sizing::FillWidth)
        .show(ui);
    let ready = !a.preference_draft.trim().is_empty();
    let sure = a.sure == Some(Sure::ForgetAll);
    Row::new().show(ui, |ui, _| {
        if (Button::new(tl!("Remember this")).variant(Variant::SECONDARY).enabled(ready).show(ui).clicked() || field.submitted) && ready {
            picked = Some(Pick::Add);
        }
        if preferences.len() > 1 {
            let (words, variant) = if sure { (tl!("Yes, forget all"), Variant::DANGER) } else { (tl!("Forget all"), Variant::SECONDARY) };
            if Button::new(words).variant(variant).id_salt("forget-all").show(ui).clicked() {
                picked = Some(Pick::ForgetAll);
            }
            if sure && Button::new(tl!("Keep them")).variant(Variant::SECONDARY).show(ui).clicked() {
                picked = Some(Pick::Cancel);
            }
        }
    });
    picked
}
