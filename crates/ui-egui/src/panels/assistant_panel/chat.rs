//! The conversation.

use craft::behavior::IconId;
use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::contract::{Pad, Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Spinner, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::primitives::HAlign;
use craft::ui::style::{SurfaceKind, Variant};
use photocraft_assistant::suggest;

use super::{ask, can_ask, recipes};
use crate::PhotocraftApp;
use crate::assistant::{self, Chip, Message, Role, View};

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let running = app.assistant.running();
    let enabled = can_ask(app);
    let mut picked = None;
    let mut guide = false;
    let ideas = if app.assistant.messages.is_empty() { assistant::opening(app, ui.ctx()) } else { Vec::new() };
    Stack::new().fill().scroll(Scroll::vertical().anchored_end()).label(tl!("Conversation")).show(ui, |ui, _| {
        let messages = &app.assistant.messages;
        if messages.is_empty() {
            picked = picked.take().or_else(|| welcome(ui, &ideas, enabled, &mut guide));
        }
        let last = messages.len().saturating_sub(1);
        for (i, message) in messages.iter().enumerate() {
            match message.role {
                Role::User => {
                    Stack::new().fill_width().surface(SurfaceKind::Raised).pad(Pad::Control).show(ui, |ui, _| {
                        Text::new(message.text.clone()).show(ui);
                        if let Some(with) = &message.with {
                            Text::new(with.clone()).shade(Shade::Faint).show(ui);
                        }
                    });
                }
                Role::Note { error } => {
                    let text = Text::new(message.text.clone());
                    if error { text.tone(Tone::Bad) } else { text.shade(Shade::Muted) }.show(ui);
                }
                Role::Assistant => {
                    let latest = i == last;
                    reply(ui, message, running && latest);
                    if latest && !running {
                        for pill in &message.suggestions {
                            if suggestion(ui, pill, enabled) {
                                picked = Some(pill.clone());
                            }
                        }
                    }
                }
            }
        }
    });
    if guide {
        app.assistant.view = View::Guide;
    }
    if let Some(text) = picked {
        ask(app, ui, &text);
    }
}

fn welcome(ui: &mut egui::Ui, ideas: &[&'static str], enabled: bool, guide: &mut bool) -> Option<String> {
    let mut picked = None;
    Text::new(tl!("Tell me what you'd like to change. Your original pixels stay as they are, and one Undo takes a whole request back."))
        .shade(Shade::Muted)
        .show(ui);
    *guide |= Button::new(tl!("How it works")).icon(IconId::new("info")).variant(Variant::GHOST).show(ui).clicked();
    for text in ideas {
        if suggestion(ui, text, enabled) {
            picked = Some((*text).to_string());
        }
    }
    Text::new(tl!("Recipes")).shade(Shade::Muted).show(ui);
    for (name, _, request) in recipes() {
        if suggestion(ui, name, enabled) {
            picked = Some(request.to_string());
        }
    }
    picked
}

/// A request sent with one click.
fn suggestion(ui: &mut egui::Ui, text: &str, enabled: bool) -> bool {
    Button::new(text.to_owned()).variant(Variant::SECONDARY).align(HAlign::Start).enabled(enabled).show(ui).clicked()
}

fn reply(ui: &mut egui::Ui, message: &Message, working: bool) {
    Stack::new().fill_width().show(ui, |ui, _| {
        for chip in &message.chips {
            step(ui, chip);
        }
        let text = suggest::visible(&message.text).replace("**", "");
        if !text.trim().is_empty() {
            Text::new(text.trim().to_owned()).show(ui);
        }
        if working {
            Row::new().show(ui, |ui, _| {
                Spinner::new().label(tl!("Working")).show(ui);
                let painting = message.chips.last().is_some_and(|c| !c.done && c.tool.starts_with("ai_"));
                let what = if painting { tl!("Making a picture. This can take two minutes…") } else { tl!("Working…") };
                Text::new(what).shade(Shade::Muted).show(ui);
            });
        }
        if let Some((model, cost)) = &message.cost {
            Text::new(format!("{model} · {}", dollars(*cost))).shade(Shade::Faint).show(ui);
        }
    });
}

/// One thing the assistant did. A failed one says so in words, not only in color.
fn step(ui: &mut egui::Ui, chip: &Chip) {
    let mut words = tool_name(&chip.tool).to_string();
    if let Some(detail) = &chip.detail {
        words = format!("{words}: {detail}");
    }
    let text = match (&chip.error, chip.done) {
        (Some(_), _) => format!("✕ {words} ({})", tl!("didn't work")),
        (None, true) => format!("✓ {words}"),
        (None, false) => format!("… {words}"),
    };
    let row = Text::new(text).shade(Shade::Muted);
    if let Some(error) = &chip.error { row.tooltip(error.clone()) } else { row }.show(ui);
}

/// What a tool does, in the person's words.
fn tool_name(tool: &str) -> &'static str {
    match tool {
        "look" => tl!("Looked at the image"),
        "read_document" => tl!("Read the layers"),
        "find_faces" => tl!("Looked for faces"),
        "find_command" => tl!("Looked up a command"),
        "select" => tl!("Selected"),
        "adjust" => tl!("Adjusted"),
        "effect" => tl!("Added an effect"),
        "change_layer" => tl!("Changed a layer"),
        "remove_selected" => tl!("Removed the selection"),
        "heal_spots" => tl!("Healed spots"),
        "clean_skin" => tl!("Cleaned up the skin"),
        "relight" => tl!("Changed the light"),
        "change_photo_text" => tl!("Changed words in the photo"),
        "cut_out" => tl!("Cut out"),
        "add_text" => tl!("Added text"),
        "change_text" => tl!("Changed text"),
        "place_layer" => tl!("Placed a layer"),
        "crop" => tl!("Cropped"),
        "resize_image" => tl!("Resized the image"),
        "make_sizes" => tl!("Made sizes"),
        "arrange_layers" => tl!("Arranged layers"),
        "layer_style" => tl!("Styled a layer"),
        "mask" => tl!("Masked a layer"),
        "undo_last" => tl!("Took a step back"),
        "ai_fill" => tl!("Painted"),
        "ai_remove" => tl!("Removed and filled"),
        "ai_background" => tl!("Replaced the background"),
        "ai_expand" => tl!("Expanded the image"),
        "ai_change_picture" => tl!("Redrew the image"),
        "ai_new_layer" => tl!("Made a new layer"),
        "ai_marks" => tl!("Did what you drew"),
        "ai_blend" => tl!("Blended into the scene"),
        "ai_variation" => tl!("Changed the variation"),
        "show_plan" => tl!("Made a plan"),
        "remember" => tl!("Remembered"),
        "save_look" => tl!("Saved a look"),
        "use_look" => tl!("Used a look"),
        _ => tl!("Ran a command"),
    }
}

/// An estimated cost, to the cent it makes sense at.
pub(super) fn dollars(cost: f64) -> String {
    if cost < 0.01 { tl!("under $0.01").to_string() } else { format!("${cost:.2}") }
}
