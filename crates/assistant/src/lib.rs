//! The AI assistant: a chat agent that sees the open document and edits it by running
//! PhotoCraft's own commands.
//!
//! Each turn sends the conversation, the document's layers and a small preview, and a set of tools
//! to the OpenAI Responses API. Tool calls become engine commands through [`Host`], which the
//! desktop app implements, so the assistant edits exactly as a person does, and leaves layers.
//!
//! - [`agent`]: the turn loop (model → tools → model…), round cap, Stop.
//! - [`toolbox`]: runs the tools and keeps the original pixels safe.
//! - [`policy`]: what it may run, what it asks about, what it never does.
//! - [`tools`] and [`prompt`]: what the model is told.
//! - [`document`]: the document as the model reads it.
//! - [`openai`] and [`sse`]: the request, the streamed reply and its errors ([`Transport`] is a
//!   trait, so tests run without a network).
//! - [`painter`]: the image API that makes new pixels.
//! - [`keychain`]: the API key in the macOS Keychain.
//! - [`store`]: past conversations. [`kept`]: preferences and saved looks. [`suggest`]: the next steps offered under a reply.
//!
//! Native only: on wasm32 this crate is empty. See docs/assistant.md.

#![cfg(not(target_arch = "wasm32"))]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unreachable))]

pub mod agent;
pub mod document;
pub mod kept;
pub mod keychain;
pub mod marks;
pub mod openai;
pub mod painter;
pub mod policy;
pub mod prompt;
pub mod sse;
pub mod store;
pub mod suggest;
pub mod toolbox;
pub mod tools;

pub use agent::{Event, Given, Hooks, Outcome, Turn, run_tool, run_turn};
pub use marks::{Ink, Mark};
pub use openai::{ApiError, HttpTransport, Transport, Usage};
pub use painter::{Painter, Quality};
pub use policy::Ask;
pub use toolbox::{Area, CommandInfo, Finished, Host, Memory, Picture, Scene, Stage, View};

/// A model the user can pick in the Assistant panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    /// USD per million tokens: input, cached input, output.
    pub price: (f64, f64, f64),
}

const SOL: Model = Model { id: "gpt-6.2-sol", label: "GPT-6.2 Sol", price: (2.0, 0.10, 10.0) };

/// The models offered in the picker; the first is the default.
pub const MODELS: &[Model] = &[
    SOL,
    Model { id: "gpt-6.3-astra", label: "GPT-6.3 Astra", price: (8.0, 0.40, 40.0) },
    Model { id: "gpt-6-luna", label: "GPT-6 Luna", price: (0.10, 0.01, 0.50) },
];

/// The default model id.
pub const DEFAULT_MODEL: &str = SOL.id;

/// The picker entry for `id`, or the default one for an unknown id (such as a model saved in the
/// settings by an earlier version and no longer offered).
pub fn model(id: &str) -> Model {
    MODELS.iter().copied().find(|m| m.id == id).unwrap_or(SOL)
}

/// Estimated cost in US dollars of `usage` on `model` (cache writes not included).
pub fn cost(model: &Model, usage: &Usage) -> f64 {
    let uncached = usage.input.saturating_sub(usage.cached) as f64;
    (uncached * model.price.0 + usage.cached as f64 * model.price.1 + usage.output as f64 * model.price.2) / 1_000_000.0
}
