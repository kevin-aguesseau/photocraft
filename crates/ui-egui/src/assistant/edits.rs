//! What the person can do with the latest edit: dial its strength, compare with before, undo it.

use std::sync::Arc;

use photocraft_doc::{DocId, Document, LayerId};
use photocraft_engine::HistoryMark;
use serde_json::json;

use crate::PhotocraftApp;

/// Preview keys (`canvas::display_doc`) are this plus the document's revision.
const BASE: u64 = 1 << 43;

/// The latest edit, for as long as nothing else has changed the document.
pub(crate) struct LastEdit {
    document: DocId,
    /// Where the history stood before it.
    mark: HistoryMark,
    label: String,
    /// The document's revision it left.
    revision: u64,
    /// The layers that carry it, with their opacity at full strength.
    faders: Vec<(LayerId, f32)>,
    /// Percent.
    pub strength: f64,
    /// The frame Compare was last held in.
    held: Option<u64>,
}

impl LastEdit {
    pub(super) fn new(app: &PhotocraftApp, mark: HistoryMark, label: String, faders: &[u64]) -> Option<LastEdit> {
        let st = app.session.documents().iter().find(|st| st.doc.id == mark.document())?;
        let faders = faders.iter().filter_map(|id| st.doc.layer(LayerId(*id)).map(|l| (l.id, l.opacity))).collect();
        Some(LastEdit { document: st.doc.id, mark, label, revision: st.revision, faders, strength: 100.0, held: None })
    }

    pub fn can_fade(&self) -> bool {
        !self.faders.is_empty()
    }
}

/// The latest edit while the active document still shows it as it was left.
pub(crate) fn last_edit(app: &PhotocraftApp) -> Option<&LastEdit> {
    let st = app.session.active()?;
    app.assistant.last.as_ref().filter(|l| l.document == st.doc.id && l.revision == st.revision)
}

/// Set how strong the latest edit shows, `percent` of what the assistant chose. It stays one undo step.
pub(crate) fn set_strength(app: &mut PhotocraftApp, percent: f64) {
    let Some(edit) = last_edit(app) else { return };
    let percent = percent.clamp(0.0, 100.0);
    if (edit.strength - percent).abs() < f64::EPSILON {
        return;
    }
    let steps: Vec<_> = edit.faders.iter().map(|(id, full)| json!({"layer": id.0, "opacity": f64::from(*full) * percent / 100.0})).collect();
    for step in steps {
        if let Err(e) = app.run("layer.setProps", step) {
            app.ui.status = e;
        }
    }
    let Some(mut edit) = app.assistant.last.take() else { return };
    app.session.fold_history(&edit.mark, &edit.label);
    edit.strength = percent;
    if let Some(st) = app.session.active() {
        edit.revision = st.revision;
    }
    app.assistant.last = Some(edit);
}

/// Take the latest edit back.
pub(crate) fn undo(app: &mut PhotocraftApp) {
    if last_edit(app).is_some()
        && let Err(e) = app.run("edit.undo", json!({}))
    {
        app.ui.status = e;
    }
}

// ---- compare ----

/// Whether the image from before can stand in for the one now: a crop or a new size can't.
pub(crate) fn can_compare(app: &PhotocraftApp) -> bool {
    let now = app.session.active().map(|st| st.doc.size);
    last_edit(app).is_some_and(|l| Some(l.mark.before().size) == now)
}

/// Show the image from before the edit while `held`; the panel calls it in every frame it draws the button in.
pub(crate) fn hold_compare(app: &mut PhotocraftApp, held: bool) {
    let frame = app.frame;
    if let Some(last) = &mut app.assistant.last {
        last.held = held.then_some(frame);
    }
}

fn held(app: &PhotocraftApp) -> Option<&LastEdit> {
    last_edit(app).filter(|l| l.held.is_some_and(|f| f + 1 >= app.frame))
}

/// The document to show while Compare is held in document `idx` (`canvas::display_doc`).
pub(crate) fn display_doc(app: &PhotocraftApp, idx: usize) -> Option<(Arc<Document>, u64)> {
    let last = held(app).filter(|_| app.session.active_index() == Some(idx))?;
    let before = last.mark.before();
    // Duotone documents show through their inks.
    let shown = photocraft_engine::mode_cmds::display_document(before).map_or_else(|| before.clone(), Arc::new);
    Some((shown, BASE | (last.revision & (BASE - 1))))
}

/// What the canvas shows of it (`region_versions::canvas`).
pub(crate) fn canvas_key(app: &PhotocraftApp) -> Option<u64> {
    held(app).map(|l| l.revision)
}
