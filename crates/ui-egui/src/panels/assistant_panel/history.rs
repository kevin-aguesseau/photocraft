//! Past conversations: open one to read it or carry on, delete one after a second click.

use craft::behavior::IconId;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::contract::{Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::HAlign;
use craft::ui::style::Variant;
use photocraft_assistant::store::{ago, now_ms};

use crate::PhotocraftApp;
use crate::assistant;

/// What a click in the list asks for.
enum Pick {
    Open(String),
    Ask(String),
    Delete(String),
    Keep,
}

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let running = app.assistant.running();
    let keeps = assistant::keeps_conversations(app);
    let mut picked = None;
    Stack::new().fill().scroll(Scroll::vertical()).label(tl!("Past conversations")).show(ui, |ui, _| {
        let a = &app.assistant;
        if let Some(e) = &a.store_error {
            Text::new(e.clone()).tone(Tone::Bad).show(ui);
        }
        if a.past.is_empty() {
            let none = if keeps { tl!("No conversations yet.") } else { tl!("Conversations aren't kept here.") };
            Text::new(none).shade(Shade::Muted).show(ui);
        }
        let now = now_ms();
        for row in &a.past {
            let mut about: Vec<String> = row.document.iter().cloned().collect();
            about.push(ago(row.updated, now));
            if row.spent > 0.0 {
                about.push(super::chat::dollars(row.spent));
            }
            Row::new().fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                let open = Button::new(row.title.clone())
                    .detail(about.join(" · "))
                    .align(HAlign::Start)
                    .variant(Variant::GHOST)
                    .selected(a.conversation_id() == Some(&row.id))
                    .enabled(!running)
                    .id_salt(&row.id);
                if open.show(ui).clicked() {
                    picked = Some(Pick::Open(row.id.clone()));
                }
                let trash = IconButton::new(IconId::new("trash")).label(tl!("Delete conversation")).enabled(!running).id_salt((&row.id, "delete"));
                if trash.show(ui).clicked() {
                    picked = Some(Pick::Ask(row.id.clone()));
                }
            });
            if a.confirm_delete.as_deref() == Some(&row.id) {
                Row::new().show(ui, |ui, _| {
                    if Button::new(tl!("Delete it")).variant(Variant::DANGER).show(ui).clicked() {
                        picked = Some(Pick::Delete(row.id.clone()));
                    }
                    if Button::new(tl!("Keep it")).variant(Variant::SECONDARY).show(ui).clicked() {
                        picked = Some(Pick::Keep);
                    }
                });
            }
        }
    });
    match picked {
        None => {}
        Some(Pick::Open(id)) => assistant::open(app, &id),
        Some(Pick::Ask(id)) => app.assistant.confirm_delete = Some(id),
        Some(Pick::Delete(id)) => assistant::delete(app, &id),
        Some(Pick::Keep) => app.assistant.confirm_delete = None,
    }
}
