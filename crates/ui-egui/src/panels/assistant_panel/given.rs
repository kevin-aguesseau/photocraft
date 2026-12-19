//! What goes along with a message: attached pictures, and marks drawn on the image.

use craft::behavior::IconId;
use craft::theme::variant::Tone;
use craft::ui::buttons::{Button, IconButton};
use craft::ui::choice::Segmented;
use craft::ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft::ui::display::{Picture, PictureSize, Shade, Text};
use craft::ui::layout::RowAlign;
use craft::ui::layout_components::{Row, Stack};
use craft::ui::list::ThumbSize;
use craft::ui::runtime::env::Label;
use craft::ui::style::Variant;
use photocraft_assistant::Ink;

use crate::PhotocraftApp;
use crate::assistant::{self, sketch};

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    marks(app, ui);
    pictures(app, ui);
    let idle = app.session.active().is_some() && !app.assistant.running();
    let room = idle && app.assistant.tray.room() > 0;
    let layer = app.session.active().is_some_and(|st| st.active_layer.is_some());
    let drawing = sketch::drawing(app);
    let (mut file, mut from_layer, mut draw) = (false, false, false);
    Row::new().label(tl!("Add to your message")).show(ui, |ui, _| {
        let button = |ui: &mut egui::Ui, icon: &'static str, name: &'static str, on: bool, enabled: bool| {
            IconButton::new(IconId::new(icon)).label(name).tooltip(name).selected(on).enabled(enabled).show(ui).clicked()
        };
        draw = button(ui, "pencil", tl!("Draw on the image to show what you mean"), drawing, idle);
        file = button(ui, "image", tl!("Attach pictures to take something from"), false, room);
        from_layer = button(ui, "layers", tl!("Attach the selected layer"), false, room && layer);
    });
    if draw {
        sketch::toggle(app);
        assistant::changed(app, ui.ctx());
    }
    if file && let Err(e) = assistant::choose_files(app) {
        app.assistant.tray.error = Some(e);
    }
    if from_layer {
        assistant::add_layer(app);
    }
}

/// The pencil's colors and what is drawn so far.
fn marks(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let (drawing, count) = (sketch::drawing(app), sketch::marks(app).len());
    // During a request the marks are in use, and there is nothing to do with them.
    if app.assistant.running() || (!drawing && count == 0) {
        return;
    }
    let hint = if drawing {
        tl!("Circle things or draw arrows on the image, then say below what to do there. The marks won't become part of the image.")
    } else {
        tl!("Your marks go along with the next message.")
    };
    Text::new(hint).shade(Shade::Muted).show(ui);
    let (mut undo, mut clear, mut done) = (false, false, false);
    if drawing {
        let inks = [(Ink::Red, tl!("Red")), (Ink::Blue, tl!("Blue")), (Ink::Green, tl!("Green"))].map(|(ink, name)| Entry::new(ink, Label::from(name)));
        if let Some(ink) = Segmented::new(tl!("Pencil color"), Bind::given(app.assistant.sketch.ink), &inks).show(ui).events.committed() {
            app.assistant.sketch.ink = *ink;
        }
    }
    Row::new().label(tl!("Marks")).show(ui, |ui, _| {
        let button = |ui: &mut egui::Ui, name: &'static str, about: &'static str, enabled: bool| {
            Button::new(name).tooltip(about).variant(Variant::SECONDARY).enabled(enabled).show(ui).clicked()
        };
        undo = button(ui, tl!("Undo"), tl!("Take the last mark back"), count > 0);
        clear = button(ui, tl!("Clear"), tl!("Take every mark away"), count > 0);
        done = drawing && button(ui, tl!("Done"), tl!("Stop drawing and keep the marks"), true);
    });
    let sketch = &mut app.assistant.sketch;
    if undo {
        sketch.undo();
    }
    if clear {
        sketch.clear();
    }
    if done {
        sketch.stop();
    }
    if undo || clear || done {
        assistant::changed(app, ui.ctx());
    }
}

fn pictures(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let tray = &mut app.assistant.tray;
    let mut gone = None;
    Stack::new().fill_width().label(tl!("Attached pictures")).show(ui, |ui, _| {
        for picture in &tray.pictures {
            Row::new().id_salt(picture.key).fill_width().align(RowAlign::SpaceBetween).show(ui, |ui, _| {
                Row::new().show(ui, |ui, _| {
                    let thumb = || picture.thumb.as_ref().clone();
                    Picture::new("", picture.key, thumb).id_salt(("attached", picture.key)).extent(PictureSize::Thumb(ThumbSize::Medium)).show(ui);
                    Text::new(picture.name.clone()).show(ui);
                });
                let name = format!("{} {}", tl!("Remove"), picture.name);
                if IconButton::new(IconId::new("x")).label(name.clone()).tooltip(name).show(ui).clicked() {
                    gone = Some(picture.key);
                }
            });
        }
    });
    if let Some(key) = gone {
        tray.pictures.retain(|p| p.key != key);
        tray.error = None;
    }
    if tray.reading() {
        Text::new(tl!("Reading the picture…")).shade(Shade::Muted).show(ui);
    }
    if let Some(e) = &tray.error {
        Text::new(e.clone()).tone(Tone::Bad).show(ui);
    }
}
