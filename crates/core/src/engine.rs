//! The unified entry point used by all three front-ends (HTTP, CLI, MCP).
//!
//! The engine owns a [`Document`], its [`History`], and an [`AssetStore`]. It
//! distinguishes mutations (which enter history) from queries (`describe`,
//! `render`) and from history control (`undo`/`redo`).

use serde::{Deserialize, Serialize};

use crate::assets::AssetStore;
use crate::command::{Command, CommandCtx, CommandOutput, ImageSource};
use crate::descriptor::DocumentDescriptor;
use crate::document::Document;
use crate::error::{EditError, Result};
use crate::history::History;
use crate::render::{self, RenderOpts};

pub struct Engine {
    pub document: Document,
    pub history: History,
    pub assets: AssetStore,
}

/// A snapshot of an engine for persistence (document + reproducible script).
#[derive(Serialize, Deserialize)]
pub struct EngineSnapshot {
    pub document: Document,
    /// The reproducible command script (applied commands in order).
    pub script: Vec<Command>,
}

impl Engine {
    pub fn new(name: impl Into<String>, width: u32, height: u32) -> Self {
        Engine {
            document: Document::new(name, width, height),
            history: History::default(),
            assets: AssetStore::in_memory(),
        }
    }

    pub fn with_assets(mut self, assets: AssetStore) -> Self {
        self.assets = assets;
        self
    }

    pub fn from_document(document: Document) -> Self {
        Engine { document, history: History::default(), assets: AssetStore::in_memory() }
    }

    // ---- mutations (enter history) ----------------------------------------

    /// Apply a single command. On success it is recorded in history.
    pub fn execute(&mut self, command: Command) -> Result<CommandOutput> {
        let command = self.normalize(command)?;
        let ctx = CommandCtx { assets: &self.assets };
        let (output, undo) = command.apply(&mut self.document, &ctx)?;
        self.history.record(command, output.clone(), undo);
        Ok(output)
    }

    /// Apply several commands atomically. If any fails, all are rolled back and
    /// the document is left untouched. Recorded as a single undoable step.
    pub fn execute_batch(&mut self, commands: Vec<Command>) -> Result<CommandOutput> {
        if commands.is_empty() {
            return Ok(CommandOutput {
                message: "empty batch".into(),
                affected_layers: vec![],
                render_dirty: false,
            });
        }
        self.execute(Command::Batch { commands })
    }

    // ---- history control (not commands) -----------------------------------

    pub fn undo(&mut self) -> Result<CommandOutput> {
        let undo = self.history.take_undo().ok_or(EditError::NothingToUndo)?;
        undo.apply(&mut self.document);
        Ok(CommandOutput {
            message: "undo".into(),
            affected_layers: vec![],
            render_dirty: true,
        })
    }

    pub fn redo(&mut self) -> Result<CommandOutput> {
        let command = self.history.take_redo().ok_or(EditError::NothingToRedo)?;
        let ctx = CommandCtx { assets: &self.assets };
        let (output, undo) = command.apply(&mut self.document, &ctx)?;
        // Re-record without clearing the redo stack (further redos remain valid).
        self.history.reapply(command, output.clone(), undo);
        Ok(output)
    }

    // ---- queries (side-effect free) ---------------------------------------

    pub fn describe(&self) -> DocumentDescriptor {
        DocumentDescriptor::build(
            &self.document,
            self.history.len(),
            self.history.can_undo(),
            self.history.can_redo(),
        )
    }

    pub fn render(&self, opts: RenderOpts) -> image::RgbaImage {
        render::render(&self.document, opts)
    }

    pub fn render_png(&self, opts: RenderOpts) -> Result<Vec<u8>> {
        render::to_png(&self.render(opts))
    }

    /// Write the flattened document to a file (format inferred from extension).
    pub fn export(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        let img = self.render(RenderOpts::Full);
        img.save(path.as_ref())?;
        Ok(())
    }

    pub fn history_json(&self) -> serde_json::Value {
        self.history.to_json()
    }

    pub fn script(&self) -> serde_json::Value {
        self.history.script()
    }

    // ---- persistence ------------------------------------------------------

    pub fn snapshot(&self) -> EngineSnapshot {
        let script: Vec<Command> = serde_json::from_value(self.history.script()).unwrap_or_default();
        EngineSnapshot { document: self.document.clone(), script }
    }

    pub fn save(&self, path: impl AsRef<std::path::Path>) -> Result<()> {
        let json = serde_json::to_vec_pretty(&self.snapshot())
            .map_err(|e| EditError::io(e.to_string()))?;
        std::fs::write(path, json)?;
        Ok(())
    }

    pub fn load(path: impl AsRef<std::path::Path>) -> Result<Self> {
        let bytes = std::fs::read(path)?;
        let snap: EngineSnapshot =
            serde_json::from_slice(&bytes).map_err(|e| EditError::io(e.to_string()))?;
        Ok(Engine::from_document(snap.document))
    }

    /// Normalize a command before it enters history. Currently: rewrite a
    /// `LoadImage { path }` into `LoadImage { asset }` (content digest) so the
    /// history replays reproducibly regardless of the filesystem.
    fn normalize(&self, command: Command) -> Result<Command> {
        match command {
            Command::LoadImage { source: ImageSource::Path { path }, name, index } => {
                let asset = self.assets.put_path(&path)?;
                Ok(Command::LoadImage { source: ImageSource::Asset { asset }, name, index })
            }
            Command::Batch { commands } => {
                let normalized = commands
                    .into_iter()
                    .map(|c| self.normalize(c))
                    .collect::<Result<Vec<_>>>()?;
                Ok(Command::Batch { commands: normalized })
            }
            other => Ok(other),
        }
    }
}
