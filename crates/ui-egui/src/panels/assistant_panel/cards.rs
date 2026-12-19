//! The cards above the conversation that wait for the person.

use craft::theme::variant::Tone;
use craft::ui::buttons::Button;
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Pad, Props as _, Show as _, ShowContainer as _, Sizing};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::pickers::Select;
use craft::ui::primitives::SubmitKey;
use craft::ui::runtime::env::Label;
use craft::ui::style::{SurfaceKind, TypeRole, Variant};
use craft::ui::text::TextField;
use photocraft_assistant::{Ask, keychain};

use crate::PhotocraftApp;
use crate::assistant::{self, Fill, Key, Question};

/// The AI Fill field's document key.
const FILL: craft::behavior::DocKey = craft::behavior::DocKey::new("photocraft.assistant-fill");

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    if app.assistant.key_open {
        key(app, ui);
    }
    if app.assistant.asking_consent {
        consent(app, ui);
    }
    question(app, ui);
    if app.assistant.fill_open && app.assistant.question.is_none() && !app.assistant.asking_consent {
        fill(app, ui);
    }
}

/// AI Fill: new pixels without a conversation.
fn fill(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let (open, selected) = app.session.active().map_or((false, false), |st| (true, st.doc.selection.is_some()));
    let ready = super::can_ask(app) && !app.assistant.tray.reading();
    let marked = !assistant::sketch::marks(app).is_empty();
    // Marks say where, so the selection has no say.
    let selected = selected && !marked;
    let fast = assistant::choices(app).fast_pictures;
    let (mut go, mut close, mut quality) = (false, false, None);
    card(ui, tl!("AI Fill"), |ui| {
        let a = &mut app.assistant;
        if selected {
            let ways = [
                Entry::new(Fill::Change, Label::from(tl!("Change"))),
                Entry::new(Fill::Replace, Label::from(tl!("Replace"))),
                Entry::new(Fill::Remove, Label::from(tl!("Remove"))),
            ];
            if let Some(how) = Segmented::new(tl!("What happens to the selection"), Bind::given(a.fill), &ways).show(ui).events.committed() {
                a.fill = *how;
            }
        }
        let why = match (open, selected, a.fill) {
            (false, ..) => tl!("Open an image to start"),
            _ if marked => tl!("Does what you say where you drew on the image, and changes nothing else."),
            (_, false, _) => {
                tl!("Nothing is selected, so this redraws the whole image on a new layer. Select an area or draw on the image to change only that.")
            }
            (.., Fill::Change) => tl!("Sees what is selected, and adds to it or changes it."),
            (.., Fill::Replace) => tl!("Paints something else where the selection is."),
            (.., Fill::Remove) => tl!("Takes away what is selected and makes up what was behind it."),
        };
        Text::new(why).shade(Shade::Muted).show(ui);
        let needs_words = !(selected && a.fill == Fill::Remove);
        if needs_words {
            let field = TextField::new(tl!("What you'd like to see"), Bind::bound(&mut a.fill_draft))
                .lines(2)
                .max_lines(5)
                .placeholder(tl!("A small red rowing boat…"))
                .submits()
                .submit_key(SubmitKey::Enter)
                .doc_key(FILL)
                .sizing(Sizing::FillWidth)
                .enabled(open)
                .show(ui);
            go |= field.submitted;
        }
        if needs_words && !a.tray.pictures.is_empty() {
            Text::new(tl!("Takes what you describe from the pictures attached below.")).shade(Shade::Muted).show(ui);
        }
        let kinds = [Entry::new(false, Label::from(tl!("Best quality"))), Entry::new(true, Label::from(tl!("Fast, lower cost")))];
        if let Some(v) = Select::new(tl!("Picture quality"), Bind::given(fast), &kinds).sizing(Sizing::FillWidth).show(ui).events.committed() {
            quality = Some(*v);
        }
        let can = ready && (!needs_words || !a.fill_draft.trim().is_empty());
        Row::new().show(ui, |ui, _| {
            go |= Button::new(tl!("Generate")).variant(Variant::PRIMARY).enabled(can).show(ui).clicked();
            close = Button::new(tl!("Close")).variant(Variant::SECONDARY).show(ui).clicked();
        });
        go &= can;
    });
    if app.assistant.focus_fill && crate::panel_docking::focus_panel_body(app, ui, assistant::PANEL, FILL) {
        app.assistant.focus_fill = false;
    }
    if let Some(fast) = quality {
        assistant::choose(app, |c| c.fast_pictures = fast);
    }
    if close {
        app.assistant.fill_open = false;
        assistant::changed(app, ui.ctx());
    } else if go {
        assistant::fill(app, ui.ctx());
    }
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
            "The assistant sends what you write, the names of your layers, small previews of the image (1024 pixels at most) and the pictures you attach to OpenAI. To make a picture it also sends that part of the image in more detail, after asking once. The file itself stays here."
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
                let (yes, no) = if *ask == Ask::Remember { (tl!("Remember"), tl!("Don't")) } else { (tl!("Allow"), tl!("Deny")) };
                answer = answer.or(choice(ui, yes, no));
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
        assistant::answer(app, yes);
        assistant::changed(app, ui.ctx());
    }
}

/// What the assistant wants to do, and why it asks.
fn words(ask: Ask) -> (&'static str, &'static str) {
    match ask {
        Ask::Paint => (
            tl!("Let OpenAI make pictures?"),
            tl!(
                "For this, the part of the image it works on goes to OpenAI in more detail, up to about 2560 × 1440 pixels. Each picture is charged to your OpenAI account, and costs more than chat. You won't be asked again."
            ),
        ),
        Ask::Remember => (tl!("Remember this?"), tl!("It is sent with every message from now on. You can change or delete it in the assistant's settings.")),
        Ask::Flatten => (tl!("Merge layers?"), tl!("The merged layers can't be edited on their own any more.")),
        Ask::Rasterize => (tl!("Turn this into pixels?"), tl!("Its text, shape or settings can't be edited any more.")),
        Ask::Delete => (tl!("Delete something you made?"), tl!("The assistant didn't make this, so it asks first.")),
        Ask::ResizeImage => (tl!("Change the image's size?"), tl!("This changes the whole document.")),
        Ask::ColorMode => (tl!("Change the color mode?"), tl!("This can change colors in the whole document.")),
    }
}
