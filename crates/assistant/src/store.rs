//! Past conversations, saved in PhotoCraft's settings folder (`assistant/conversations/<id>.json`).
//!
//! Each file holds what the panel shows (`messages`) and what the model needs to carry on
//! (`history`, the Responses API input items). Previews aren't kept: they are replaced by a
//! short note before saving (the next message attaches a fresh one), so files stay small and no
//! picture is written outside the document itself.
//!
//! Files are written atomically. A damaged or unreadable file is left alone and skipped by
//! [`Store::list`]; nothing here panics on what it reads.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// Format version of a conversation file.
pub const VERSION: u64 = 1;
/// Largest conversation file read (bigger ones are skipped as damaged).
pub const MAX_FILE: u64 = 32 * 1024 * 1024;
/// Most conversations listed (newest first).
pub const MAX_LISTED: usize = 500;

/// One saved conversation.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    /// Milliseconds since the Unix epoch.
    pub created: u64,
    pub updated: u64,
    /// The name of the document it was about.
    pub document: Option<String>,
    pub model: String,
    /// Estimated spend, US dollars.
    pub spent: f64,
    /// The panel's messages (opaque to the store).
    pub messages: Vec<Value>,
    /// Responses API input items.
    pub history: Vec<Value>,
}

/// A row of the history list (without the conversation itself).
#[derive(Clone, Debug, PartialEq)]
pub struct Summary {
    pub id: String,
    pub title: String,
    pub updated: u64,
    pub document: Option<String>,
    pub spent: f64,
    pub turns: usize,
}

pub fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// A new conversation id: the time it started, in milliseconds.
pub fn new_id() -> String {
    now_ms().to_string()
}

/// Ids are digits (plus `-` for uniqueness suffixes): never a path.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// A title from the first user message: its first line, at most 80 characters.
pub fn title_from(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("Conversation");
    if line.chars().count() <= 80 { line.to_string() } else { format!("{}…", line.chars().take(79).collect::<String>()) }
}

/// Replace every image part with a note (saved conversations keep no previews).
pub fn without_images(history: &[Value]) -> Vec<Value> {
    let mut h = history.to_vec();
    crate::agent::prune_images(&mut h, 0);
    h
}

impl Conversation {
    pub fn to_json(&self) -> Value {
        json!({
            "version": VERSION,
            "id": self.id,
            "title": self.title,
            "created": self.created,
            "updated": self.updated,
            "document": self.document,
            "model": self.model,
            "spent": self.spent,
            "messages": self.messages,
            "history": without_images(&self.history),
        })
    }

    pub fn from_json(v: &Value) -> Option<Conversation> {
        if v["version"].as_u64()? > VERSION {
            return None;
        }
        let id = v["id"].as_str().filter(|i| valid_id(i))?.to_string();
        Some(Conversation {
            id,
            title: v["title"].as_str().unwrap_or("Conversation").to_string(),
            created: v["created"].as_u64().unwrap_or(0),
            updated: v["updated"].as_u64().unwrap_or(0),
            document: v["document"].as_str().map(str::to_string),
            model: v["model"].as_str().unwrap_or(crate::DEFAULT_MODEL).to_string(),
            spent: v["spent"].as_f64().filter(|s| s.is_finite() && *s >= 0.0).unwrap_or(0.0),
            messages: v["messages"].as_array().cloned().unwrap_or_default(),
            history: v["history"].as_array().cloned().unwrap_or_default(),
        })
    }

    fn summary(&self) -> Summary {
        Summary {
            id: self.id.clone(),
            title: self.title.clone(),
            updated: self.updated,
            document: self.document.clone(),
            spent: self.spent,
            turns: self.messages.iter().filter(|m| m["role"] == "user").count(),
        }
    }
}

/// Write beside the file, then rename over it, so a crash never leaves half a file.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// The saved conversations.
#[derive(Clone, Debug, PartialEq)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    /// The store in PhotoCraft's settings folder.
    pub fn in_settings(settings: &Path) -> Store {
        Store { dir: settings.join("assistant").join("conversations") }
    }

    fn path(&self, id: &str) -> Option<PathBuf> {
        valid_id(id).then(|| self.dir.join(format!("{id}.json")))
    }

    pub fn save(&self, c: &Conversation) -> Result<(), String> {
        let path = self.path(&c.id).ok_or("bad conversation id")?;
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("couldn't create {}: {e}", self.dir.display()))?;
        let bytes = serde_json::to_vec(&c.to_json()).map_err(|e| e.to_string())?;
        write_atomic(&path, &bytes).map_err(|e| format!("couldn't save the conversation: {e}"))
    }

    pub fn load(&self, id: &str) -> Result<Conversation, String> {
        let path = self.path(id).ok_or("bad conversation id")?;
        let meta = std::fs::metadata(&path).map_err(|e| format!("couldn't open the conversation: {e}"))?;
        if meta.len() > MAX_FILE {
            return Err("the conversation file is too large".into());
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("couldn't open the conversation: {e}"))?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| "the conversation file is damaged".to_string())?;
        Conversation::from_json(&v).ok_or_else(|| "the conversation file is damaged or from a newer PhotoCraft".into())
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        let path = self.path(id).ok_or("bad conversation id")?;
        match std::fs::remove_file(&path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("couldn't delete the conversation: {e}")),
        }
    }

    /// Every readable conversation, newest first (damaged files are skipped).
    pub fn list(&self) -> Vec<Summary> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else { return Vec::new() };
        let mut out: Vec<Summary> = entries
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json").filter(|id| valid_id(id)).map(str::to_string))
            .take(MAX_LISTED * 4)
            .filter_map(|id| self.load(&id).ok())
            .map(|c| c.summary())
            .collect();
        out.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| b.id.cmp(&a.id)));
        out.truncate(MAX_LISTED);
        out
    }
}

/// "just now", "5 min ago", "3 h ago", "yesterday", "4 days ago", "6 weeks ago".
pub fn ago(then_ms: u64, now_ms: u64) -> String {
    let s = now_ms.saturating_sub(then_ms) / 1000;
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        86_400..172_800 => "yesterday".into(),
        172_800..1_209_600 => format!("{} days ago", s / 86_400),
        _ => format!("{} weeks ago", s / 604_800),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pc-assistant-store-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn conv(id: &str, updated: u64) -> Conversation {
        Conversation {
            id: id.into(),
            title: title_from("Darken the sky\nplease"),
            created: updated,
            updated,
            document: Some("_DSF0038.JPG".into()),
            model: "gpt-6.2-sol".into(),
            spent: 0.04,
            messages: vec![json!({"role": "user", "text": "Darken the sky"}), json!({"role": "assistant", "text": "Done."})],
            history: vec![
                json!({"role": "user", "content": [{"type": "input_text", "text": "Darken the sky"}, {"type": "input_image", "image_url": "data:image/jpeg;base64,AAAA"}]}),
                json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "e"}),
            ],
        }
    }

    #[test]
    fn saves_lists_loads_and_deletes() {
        let lib = tmp("roundtrip");
        let s = Store::in_settings(&lib);
        assert!(s.list().is_empty(), "no folder yet: an empty history");
        s.save(&conv("1000", 1000)).unwrap();
        s.save(&conv("2000", 3000)).unwrap();
        assert!(lib.join("assistant/conversations/2000.json").is_file());
        let l = s.list();
        assert_eq!(l.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["2000", "1000"], "newest first");
        assert_eq!(l[0].title, "Darken the sky");
        assert_eq!(l[0].turns, 1);
        let c = s.load("1000").unwrap();
        assert_eq!(c.document.as_deref(), Some("_DSF0038.JPG"));
        assert_eq!(c.messages.len(), 2);
        // previews aren't written; reasoning items are, unchanged
        assert!(!serde_json::to_string(&c.history).unwrap().contains("base64"));
        assert_eq!(c.history[1], json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "e"}));
        s.delete("1000").unwrap();
        s.delete("1000").unwrap();
        assert_eq!(s.list().len(), 1);
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[test]
    fn damaged_files_and_bad_ids_are_skipped_never_followed() {
        let lib = tmp("damaged");
        let s = Store::in_settings(&lib);
        s.save(&conv("5", 5)).unwrap();
        std::fs::write(s.dir.join("6.json"), b"{ not json").unwrap();
        std::fs::write(s.dir.join("7.json"), br#"{"version": 99, "id": "7"}"#).unwrap();
        std::fs::write(s.dir.join("notes.txt"), b"x").unwrap();
        assert_eq!(s.list().iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["5"]);
        assert!(s.load("6").is_err());
        for bad in ["../secret", "a/b", "", "5.json", "abc"] {
            assert!(s.load(bad).is_err() && s.delete(bad).is_err(), "{bad:?}");
        }
        let mut c = conv("8", 8);
        c.id = "../8".into();
        assert!(s.save(&c).is_err());
        let _ = std::fs::remove_dir_all(&lib);
    }

    #[test]
    fn titles_and_ages_read_well() {
        assert_eq!(title_from("  \n Make it pop  \nmore"), "Make it pop");
        assert_eq!(title_from(""), "Conversation");
        assert!(title_from(&"é".repeat(200)).chars().count() == 80);
        let now = 10_000_000_000;
        assert_eq!(ago(now - 5_000, now), "just now");
        assert_eq!(ago(now - 5 * 60_000, now), "5 min ago");
        assert_eq!(ago(now - 3 * 3_600_000, now), "3 h ago");
        assert_eq!(ago(now - 30 * 3_600_000, now), "yesterday");
        assert_eq!(ago(now - 4 * 86_400_000, now), "4 days ago");
        assert_eq!(ago(now + 1000, now), "just now", "a clock that went back");
        assert!(valid_id(&new_id()));
    }
}
