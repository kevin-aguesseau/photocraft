//! Recipes to ask for, and the person's saved looks, which go on an image without the AI.

use craft::behavior::IconId;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Bind, Props as _, Scroll, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::{HAlign, SubmitKey};
use craft::ui::style::{TypeRole, Variant};
use craft::ui::text::TextField;
use photocraft_assistant::kept::lock;

use super::{ask, can_ask, recipes};
use crate::PhotocraftApp;
use crate::assistant::{self, Sure};

enum Pick {
    Recipe(&'static str),
    Use(String),
    Drop(String),
    Keep,
    Save,
}

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let mut picked = None;
    Stack::new().fill().scroll(Scroll::vertical()).label(tl!("Recipes and looks")).show(ui, |ui, _| {
        saved(app, ui, &mut picked);
        Text::new(tl!("Recipes")).role(TypeRole::BodyStrong).show(ui);
        let enabled = can_ask(app);
        for (name, detail, request) in recipes() {
            Stack::new().fill_width().show(ui, |ui, _| {
                if Button::new(name).icon(IconId::new("wand_sparkles")).variant(Variant::SECONDARY).enabled(enabled).show(ui).clicked() {
                    picked = Some(Pick::Recipe(request));
                }
                Text::new(detail).shade(Shade::Muted).show(ui);
            });
        }
        if app.session.active().is_none() {
            Text::new(tl!("Open an image to use these.")).shade(Shade::Muted).show(ui);
        }
    });
    match picked {
        None => {}
        Some(Pick::Recipe(request)) => ask(app, ui, request),
        Some(Pick::Use(name)) => assistant::use_look(app, ui.ctx(), name),
        Some(Pick::Save) => assistant::save_look(app),
        Some(Pick::Keep) => app.assistant.sure = None,
        Some(Pick::Drop(name)) => {
            let a = &mut app.assistant;
            let sure = Some(Sure::DropLook(name.clone()));
            if a.sure != sure {
                a.sure = sure;
                return;
            }
            a.sure = None;
            a.kept_error = lock(&a.kept).drop_look(&name).err();
        }
    }
}

fn saved(app: &mut PhotocraftApp, ui: &mut egui::Ui, picked: &mut Option<Pick>) {
    let ready = app.session.active().is_some() && !app.assistant.running();
    let a = &mut app.assistant;
    let (looks, problem) = {
        let kept = lock(&a.kept);
        let rows: Vec<(String, String)> = kept.looks().iter().map(|l| (l.name.clone(), l.layers().join(", "))).collect();
        (rows, kept.problem().map(str::to_string))
    };
    Text::new(tl!("Your looks")).role(TypeRole::BodyStrong).show(ui);
    if let Some(e) = problem.or_else(|| a.kept_error.clone()) {
        Text::new(e).tone(Tone::Bad).show(ui);
    }
    if looks.is_empty() {
        let none = tl!("Save the colors and effects of this image, then use them on others with one click. Looks run on this computer and cost nothing.");
        Text::new(none).shade(Shade::Muted).show(ui);
    }
    for (name, layers) in &looks {
        Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
            let apply = Button::new(name.clone())
                .align(HAlign::Start)
                .variant(Variant::SECONDARY)
                .tooltip(tl!("Use this look on the open image"))
                .enabled(ready)
                .id_salt((name, "use"));
            if apply.show(ui).clicked() {
                *picked = Some(Pick::Use(name.clone()));
            }
            let trash =
                IconButton::new(IconId::new("trash")).label(format!("{} {name}", tl!("Delete look:"))).tooltip(tl!("Delete look")).id_salt((name, "drop"));
            if trash.show(ui).clicked() {
                *picked = Some(Pick::Drop(name.clone()));
            }
        });
        Text::new(photocraft_assistant::document::clipped(layers, 80)).shade(Shade::Muted).show(ui);
        if a.sure == Some(Sure::DropLook(name.clone())) {
            Row::new().show(ui, |ui, _| {
                if Button::new(tl!("Delete it")).variant(Variant::DANGER).show(ui).clicked() {
                    *picked = Some(Pick::Drop(name.clone()));
                }
                if Button::new(tl!("Keep it")).variant(Variant::SECONDARY).show(ui).clicked() {
                    *picked = Some(Pick::Keep);
                }
            });
        }
    }
    let field = TextField::new(tl!("Name for this image's look"), Bind::bound(&mut a.look_draft))
        .lines(1)
        .placeholder(tl!("A name, such as Golden evening"))
        .submits()
        .submit_key(SubmitKey::Enter)
        .edit_target(("assistant-look", looks.len()))
        .sizing(Sizing::FillWidth)
        .enabled(ready)
        .show(ui);
    let can = ready && !a.look_draft.trim().is_empty();
    let save = Button::new(tl!("Save this image's look")).variant(Variant::SECONDARY).enabled(can).show(ui).clicked();
    if (save || field.submitted) && can {
        *picked = Some(Pick::Save);
    }
    if let Some(note) = &a.look_note {
        Text::new(note.clone()).shade(Shade::Muted).show(ui);
    }
}
