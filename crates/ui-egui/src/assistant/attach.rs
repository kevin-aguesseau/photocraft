//! Pictures the person attaches for the image model to take something from: a product, a piece of
//! clothing, a style. They are kept with the open conversation and never written to disk.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::ColorImage;
use photocraft_assistant::Picture;
use photocraft_assistant::toolbox::MAX_REFERENCES;
use photocraft_doc::{Document, LayerId};
use serde_json::Value;

use super::picture;
use crate::PhotocraftApp;
use crate::file_dialog::PickedFile;

/// Longest side of the picture shown in the panel.
const THUMB: u32 = 96;

/// A picture that goes along with the next message.
#[derive(Clone)]
pub(crate) struct Attached {
    /// What the person knows it by. It stays in the panel: a file's name isn't sent.
    pub name: String,
    pub picture: Picture,
    pub thumb: Arc<ColorImage>,
    /// Tells one from another, for the panel.
    pub key: u64,
}

/// What is attached to the next message, and what is being read.
#[derive(Default)]
pub(crate) struct Tray {
    pub pictures: Vec<Attached>,
    reading: Vec<Receiver<Result<Attached, String>>>,
    pub error: Option<String>,
    made: u64,
}

impl Tray {
    /// How many more there is room for.
    pub fn room(&self) -> usize {
        MAX_REFERENCES.saturating_sub(self.pictures.len() + self.reading.len())
    }

    pub fn reading(&self) -> bool {
        !self.reading.is_empty()
    }

    /// Read a picture on a thread of its own.
    fn read(&mut self, ctx: &egui::Context, read: impl FnOnce() -> Result<(String, Picture, ColorImage), String> + Send + 'static) {
        self.made += 1;
        let key = self.made;
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        let work = move || {
            let read = read().map(|(name, picture, thumb)| Attached { name, picture, thumb: Arc::new(thumb), key });
            // Nobody waits any more when this fails.
            let _ = tx.send(read);
            ctx.request_repaint();
        };
        match std::thread::Builder::new().name("assistant-attach".into()).spawn(work) {
            Ok(_) => self.reading.push(rx),
            Err(e) => self.error = Some(e.to_string()),
        }
    }

    /// Every frame: take in what was read. Whether there is something new to show.
    pub(super) fn arrived(&mut self) -> bool {
        let mut new = false;
        // In the order they were chosen: the first one still being read holds back the rest.
        while let Some(rx) = self.reading.first() {
            let read = match rx.try_recv() {
                Ok(read) => read,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => Err(tl!("That picture couldn't be read.").to_string()),
            };
            self.reading.remove(0);
            match read {
                Ok(picture) => self.pictures.push(picture),
                Err(e) => self.error = Some(e),
            }
            new = true;
        }
        new
    }
}

fn read(doc: &Document, layer: Option<LayerId>, name: String) -> Result<(String, Picture, ColorImage), String> {
    let image = picture::pixels(doc, layer)?;
    Ok((name, picture::encoded(&image)?, picture::shrunk(&image, THUMB)))
}

/// Choose picture files to attach.
pub(crate) fn choose_files(app: &mut PhotocraftApp) -> Result<(), String> {
    let title = tl!("Attach Pictures").to_string();
    app.pick_files_bytes(Some(title), |app, files| {
        add_files(app, files);
        Ok(Value::Null)
    })
    .map(|_| ())
}

pub(super) fn add_files(app: &mut PhotocraftApp, files: Vec<PickedFile>) {
    let ctx = app.ctx().clone();
    let tray = &mut app.assistant.tray;
    let (room, count) = (tray.room(), files.len());
    tray.error = (count > room).then(|| format!("{} {MAX_REFERENCES}.", tl!("The most pictures at a time:")));
    for file in files.into_iter().take(room) {
        tray.read(&ctx, move || {
            let (path, bytes) = file.read()?;
            let name = std::path::Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
            let doc = photocraft_engine::smart_cmds::decode_source(&name, &bytes).map_err(|e| format!("{name}: {e}"))?;
            read(&doc, None, name)
        });
    }
    super::changed(app, &ctx);
}

/// Attach the selected layer, cut out on its own.
pub(crate) fn add_layer(app: &mut PhotocraftApp) {
    let Some(st) = app.session.active() else { return };
    let Some(layer) = st.active_layer.and_then(|id| st.doc.layer(id)) else { return };
    // "Background" says nothing about a photo opened on its own.
    let name = if st.doc.layers.len() == 1 { &st.doc.name } else { &layer.name };
    let (doc, id, name) = (Arc::clone(&st.doc), layer.id, name.clone());
    let ctx = app.ctx().clone();
    let tray = &mut app.assistant.tray;
    tray.error = None;
    if tray.room() > 0 {
        tray.read(&ctx, move || read(&doc, Some(id), name));
    }
    super::changed(app, &ctx);
}
