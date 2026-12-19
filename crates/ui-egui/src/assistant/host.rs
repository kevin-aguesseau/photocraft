//! The worker thread's side: the app as a turn reaches it.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;

use craft::automation::control::ControlRequest;
use photocraft_assistant::{Ask, CommandInfo, Event, Finished, Hooks, Host, Mark, Picture, Scene, Stage, View};
use photocraft_doc::{Document, LayerId};
use photocraft_engine::generative_cmds::pixels::Reference;
use serde_json::{Value, json};

use super::Question;

/// How often a waiting worker looks whether Stop was pressed.
const POLL: Duration = Duration::from_millis(100);

/// What the worker tells the UI thread.
pub(super) enum News {
    Event(Event),
    Question(Question),
    /// Wants the document as it is now.
    Document(Sender<Result<Arc<Document>, String>>),
    Done(Box<super::turn::Finished>),
}

/// One end of the worker's line to the UI thread.
#[derive(Clone)]
pub(super) struct Line {
    pub news: Sender<News>,
    pub requests: Sender<ControlRequest>,
    pub cancel: Arc<AtomicBool>,
    pub ctx: egui::Context,
    /// The person agreed to pictures being made, for good.
    pub paints: bool,
    /// What the latest picture sent is matched with when its result comes.
    pub reference: Option<Reference>,
}

impl Line {
    pub fn tell(&self, news: News) -> Result<(), String> {
        self.news.send(news).map_err(|_| "the app closed".to_string())?;
        self.ctx.request_repaint();
        Ok(())
    }

    /// The answer, or an error once Stop is pressed or the app is gone.
    fn wait<T>(&self, answer: &Receiver<T>) -> Result<T, String> {
        loop {
            match answer.recv_timeout(POLL) {
                Ok(v) => return Ok(v),
                Err(RecvTimeoutError::Disconnected) => return Err("the app closed".into()),
                Err(RecvTimeoutError::Timeout) if self.cancel.load(Ordering::Relaxed) => return Err("stopped by the person".into()),
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    fn document(&self) -> Result<Arc<Document>, String> {
        let (tx, rx) = channel();
        self.tell(News::Document(tx))?;
        self.wait(&rx)?
    }

    fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (request, answer) = ControlRequest::new(method, params);
        self.requests.send(request).map_err(|_| "the app closed".to_string())?;
        self.ctx.request_repaint();
        let mut reply = self.wait(&answer)?;
        if reply["ok"] == true { Ok(reply["result"].take()) } else { Err(reply["error"].as_str().unwrap_or("it failed").to_string()) }
    }
}

impl Host for Line {
    fn run(&mut self, command: &str, params: Value) -> Result<Value, String> {
        self.call("engine.execute", json!({"command": command, "params": params}))
    }

    fn commands(&mut self) -> Result<Vec<CommandInfo>, String> {
        let rows = self.call("engine.commands", json!({}))?;
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        Ok(rows
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| CommandInfo { id: text(&c["id"]), label: text(&c["label"]), menu: text(&c["menu"]), params: text(&c["params"]) })
            .collect())
    }

    fn look(&mut self, view: View, max_side: u32) -> Result<Picture, String> {
        super::picture::render(self.document()?.as_ref(), view, max_side)
    }

    fn look_marked(&mut self, marks: &[Mark], max_side: u32) -> Result<Picture, String> {
        super::picture::marked(self.document()?.as_ref(), marks, max_side)
    }

    fn reference(&mut self, layer: u64) -> Result<Picture, String> {
        super::picture::reference(self.document()?.as_ref(), LayerId(layer))
    }

    fn stage(&mut self, scene: &Scene) -> Result<Stage, String> {
        let (stage, reference) = super::scene::stage(self.document()?.as_ref(), scene)?;
        self.reference = Some(reference);
        Ok(stage)
    }

    fn finish(&mut self, picture: &str, joins: bool) -> Result<Finished, String> {
        super::scene::finish(picture, &self.reference.take().ok_or("no picture was being made")?, joins)
    }
}

impl Hooks for Line {
    fn event(&mut self, e: Event) {
        // With the app gone there is nobody to tell; the next call to it ends the turn.
        let _ = self.tell(News::Event(e));
    }

    fn approve(&mut self, ask: Ask, what: &str) -> bool {
        if ask == Ask::Paint && self.paints {
            return true;
        }
        let (answer, rx) = channel();
        self.tell(News::Question(Question::Allow { ask, what: what.to_string(), answer })).and_then(|()| self.wait(&rx)).unwrap_or(false)
    }

    fn plan(&mut self, title: &str, steps: &[String]) -> bool {
        let (answer, rx) = channel();
        let plan = Question::Plan { title: title.to_string(), steps: steps.to_vec(), answer };
        self.tell(News::Question(plan)).and_then(|()| self.wait(&rx)).unwrap_or(false)
    }

    fn cancel(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.cancel)
    }
}
