//! How to use the assistant, in the panel itself.

use craft::behavior::IconId;
use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Scroll, Show as _, ShowContainer as _};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::Stack;
use craft::ui::style::{TypeRole, Variant};

use crate::PhotocraftApp;
use crate::assistant::View;

/// A title and what it explains.
fn chapters() -> [(&'static str, &'static str); 12] {
    [
        (
            tl!("Ask in your own words"),
            tl!("Say what you want, like “warmer”, “darken the sky” or “put the title at the bottom”. Ask “What would you improve here?” if you aren't sure."),
        ),
        (
            tl!("Point at things"),
            tl!(
                "Name the thing (“the red car”, “her hair”), or select it yourself first and say “this”. If the wrong one changes, say where it is: “the one on the left”."
            ),
        ),
        (
            tl!("Nothing is lost"),
            tl!(
                "Changes go on new layers and your photo keeps its own pixels. Under the chat, Strength fades the latest change, Hold to compare shows the image before it, and Undo edit takes the whole request back."
            ),
        ),
        (tl!("Do it or Show me"), tl!("Do it makes the change. Show me explains how to do it yourself, with the menus to use, and changes nothing.")),
        (
            tl!("New pictures cost more"),
            tl!(
                "Adding, replacing or extending things, and new backgrounds, use OpenAI's image model. Each picture is charged to your OpenAI account and the cost shows under the reply. Select the area first for the best result. Another makes one more variation."
            ),
        ),
        (
            tl!("Draw what you mean"),
            tl!(
                "Press the pencil above the message box, circle something or draw an arrow on the image, then say what to do there. Use two colors to say two things: “make the red circle blue, remove what's in the green one”. The marks never become part of your image. Escape ends drawing and Delete takes the last mark back."
            ),
        ),
        (
            tl!("Show it a picture"),
            tl!(
                "Attach up to four pictures, or the selected layer, and say what to take from them: “put this lamp on the table”, “use this fabric on the sofa”. You can go on talking about them later in the same conversation."
            ),
        ),
        (
            tl!("Make something fit in"),
            tl!(
                "Paste or place something over a photo, put it where it belongs, then choose AI Blend into Scene in the Layer menu. It matches the light and adds a shadow on a new layer, and your own layer stays as it was. Small details and text can shift: lower Strength or try Another if they do."
            ),
        ),
        (
            tl!("Save a look"),
            tl!(
                "Happy with the colors? Open Recipes and looks (the magic wand) and save them under a name. Use it on any other image with one click, without sending anything to OpenAI. A look holds the changes that cover the whole image."
            ),
        ),
        (
            tl!("Tell it what you always want"),
            tl!(
                "Say “remember to keep my edits subtle”. It asks before it saves that. Read, change or delete what it remembers in the assistant's settings (the gear)."
            ),
        ),
        (
            tl!("What it asks first, and never does"),
            tl!(
                "It asks before it merges layers, deletes your own layers or resizes the image. It can't open, save or delete files, or touch other open images."
            ),
        ),
        (
            tl!("What is sent to OpenAI"),
            tl!(
                "Your message, the names and texts of your layers, what it remembers, the names of your looks, a small preview, and the pictures you attach or marks you draw. For a new picture, the area around it in more detail. Never the file itself."
            ),
        ),
    ]
}

pub(super) fn show(app: &mut PhotocraftApp, ui: &mut egui::Ui) {
    let mut back = false;
    Stack::new().fill().scroll(Scroll::vertical()).label(tl!("How it works")).show(ui, |ui, _| {
        back = Button::new(tl!("Back to the chat")).icon(IconId::new("chevron_left")).variant(Variant::SECONDARY).show(ui).clicked();
        for (title, text) in chapters() {
            Stack::new().fill_width().show(ui, |ui, _| {
                Text::new(title).role(TypeRole::BodyStrong).show(ui);
                Text::new(text).shade(Shade::Muted).show(ui);
            });
        }
    });
    if back {
        app.assistant.view = View::Chat;
    }
}
