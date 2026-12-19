//! Select › By Description…: say what to select and the model on this computer finds it
//! (`photocraft_engine::named_cmds`). Also what the window says when a selection that was looked
//! for in the background is there, or isn't: Subject and Sky too.

use craft::ui::patterns::form_dialogs::{Param, ParamKind};
use craft::ui::runtime::env::Label;
use photocraft_engine::named_cmds::CMD;
use serde_json::{Map, Value};

use crate::PhotocraftApp;

pub(super) const COMMAND: &str = CMD;

/// What to select, how it joins a selection there is, and where the looking happens. The other
/// parameters are for scripts: a place is part of the description here.
pub(super) fn rows(app: &PhotocraftApp, params: &mut Vec<Param>) {
    let modes = [
        ("replace", tl!("New Selection")),
        ("add", tl!("Add to Selection")),
        ("subtract", tl!("Subtract from Selection")),
        ("intersect", tl!("Intersect with Selection")),
    ];
    *params = vec![Param::new("name", tl!("Select:"), ParamKind::text("")).not_remembered()];
    if app.session.active().is_some_and(|st| st.doc.selection.is_some()) {
        let options = modes.into_iter().map(|(id, label)| (id.to_owned(), Label::from(label))).collect();
        params.push(Param::new("mode", tl!("Operation:"), ParamKind::choice(options, Some("replace".into()))).not_remembered());
    }
    params.push(Param::read_only_text(
        "__hint",
        "",
        tl!("A few English words, such as “her hair”, “the red car” or “the tree on the right”. This runs on your computer: nothing is uploaded."),
    ));
}

/// Nothing written: OK waits.
pub(super) fn check(command: &str, fields: &Map<String, Value>) -> Result<(), Label> {
    let blank = fields.get("name").and_then(Value::as_str).is_none_or(|n| n.trim().is_empty());
    if command == COMMAND && blank { Err(Label::from(tl!("Say what to select."))) } else { Ok(()) }
}

/// Says in the status bar how looking for a selection ended. `false`: `command` doesn't look.
pub(crate) fn landed(app: &mut PhotocraftApp, command: &str, label: &str, result: &Value) -> bool {
    let nothing = match command {
        CMD => crate::i18n::fmt(tl!("Nothing in the picture looks like “{name}”"), &[("name", result["name"].as_str().unwrap_or_default())]),
        "select.subject" => tl!("No subject found — try Object Selection or the Lasso").into(),
        "select.sky" => tl!("No sky was detected").into(),
        _ => return false,
    };
    app.sync_views();
    let found = result["changed"] == true;
    // As for an inline selection command: a new selection shows its outline.
    if found && result["selected"] == true {
        app.ui.view.extras = true;
    }
    app.ui.status = if found { label.into() } else { nothing };
    app.ui.status_error = false;
    true
}
