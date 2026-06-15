//! agent-editor-core
//!
//! Core library for an agent-native layered image editor.
//!
//! The design principle: an AI agent is the primary operator. It does not reason
//! about pixels, it reasons about *semantic layers*. Everything here is built so
//! that the machine-facing representation (the [`descriptor::DocumentDescriptor`])
//! is the contract, and every mutation is a serializable, reversible [`Command`].
//!
//! The three front-ends (HTTP API, CLI, MCP server) are thin wrappers over
//! [`Engine`]. The core knows nothing about how it is invoked.

pub mod assets;
pub mod color;
pub mod command;
pub mod descriptor;
pub mod document;
pub mod effects;
pub mod engine;
pub mod error;
pub mod history;
pub mod layer_ref;
pub mod render;

pub use assets::AssetStore;
pub use color::Rgba;
pub use command::{AdjustmentEffect, Command, CommandOutput, LayerKindTag, UndoRecord};
pub use descriptor::DocumentDescriptor;
pub use document::{BlendMode, Canvas, Document, Layer, LayerId, LayerKind, Rect};
pub use engine::Engine;
pub use error::{EditError, Result};
pub use layer_ref::LayerRef;
pub use render::{RenderOpts, ResampleFilter};
