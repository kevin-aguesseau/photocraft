//! The conversation as the panel shows it, and as it is saved.

use photocraft_assistant::suggest::MAX_PILLS;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    User,
    Assistant,
    /// From the app, not the model.
    Note {
        error: bool,
    },
}

/// One thing the assistant did.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Chip {
    /// The tool's name; the panel words it.
    pub tool: String,
    /// What it worked on.
    pub detail: Option<String>,
    pub error: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Message {
    pub role: Role,
    pub text: String,
    /// What went along with it: the names of attached pictures, marks on the image.
    pub with: Option<String>,
    pub chips: Vec<Chip>,
    /// Next steps the reply ended with.
    pub suggestions: Vec<String>,
    /// The model's name and the reply's estimated cost in US dollars.
    pub cost: Option<(String, f64)>,
}

impl Message {
    pub fn new(role: Role, text: impl Into<String>) -> Message {
        Message { role, text: text.into(), with: None, chips: Vec::new(), suggestions: Vec::new(), cost: None }
    }

    pub fn to_json(&self) -> Value {
        let role = match self.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Note { error: true } => "error",
            Role::Note { error: false } => "note",
        };
        let chips: Vec<Value> = self.chips.iter().map(|c| json!({"tool": c.tool, "detail": c.detail, "error": c.error})).collect();
        json!({"role": role, "text": self.text, "with": self.with, "chips": chips, "suggestions": self.suggestions, "cost": self.cost})
    }

    /// From a saved conversation. What can't be read is left out.
    pub fn from_json(v: &Value) -> Option<Message> {
        let role = match v["role"].as_str()? {
            "user" => Role::User,
            "assistant" => Role::Assistant,
            "error" => Role::Note { error: true },
            "note" => Role::Note { error: false },
            _ => return None,
        };
        let text = |v: &Value| v.as_str().map(str::to_string);
        let rows = |v: &Value| v.as_array().cloned().unwrap_or_default();
        Some(Message {
            role,
            text: text(&v["text"]).unwrap_or_default(),
            with: text(&v["with"]),
            chips: rows(&v["chips"])
                .iter()
                .filter_map(|c| Some(Chip { tool: text(&c["tool"])?, detail: text(&c["detail"]), error: text(&c["error"]), done: true }))
                .collect(),
            suggestions: rows(&v["suggestions"]).iter().filter_map(text).take(MAX_PILLS).collect(),
            cost: text(&v["cost"][0]).zip(v["cost"][1].as_f64()),
        })
    }
}
