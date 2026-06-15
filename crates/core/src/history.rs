//! Command history with undo/redo and a fully serializable, reproducible script.
//!
//! Redo re-executes the *original command* (kept typed and serializable) rather
//! than trying to invert the undo — this guarantees the history JSON replays to
//! a bit-identical document.

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::command::{Command, CommandOutput, UndoRecord};

#[derive(Debug, Clone)]
pub struct HistoryEntry {
    pub timestamp: DateTime<Utc>,
    pub command: Command,
    pub output: CommandOutput,
    pub undo: UndoRecord,
}

#[derive(Debug, Clone, Serialize)]
pub struct HistoryEntryView {
    pub timestamp: DateTime<Utc>,
    pub command: Command,
    pub message: String,
}

#[derive(Debug)]
pub struct History {
    applied: Vec<HistoryEntry>,
    redo_stack: Vec<Command>,
    max: usize,
}

impl Default for History {
    fn default() -> Self {
        History { applied: Vec::new(), redo_stack: Vec::new(), max: 100 }
    }
}

impl History {
    pub fn with_capacity(max: usize) -> Self {
        History { applied: Vec::new(), redo_stack: Vec::new(), max: max.max(1) }
    }

    /// Record a freshly-applied command. Clears the redo stack (a new branch).
    pub fn record(&mut self, command: Command, output: CommandOutput, undo: UndoRecord) {
        self.redo_stack.clear();
        self.applied.push(HistoryEntry {
            timestamp: Utc::now(),
            command,
            output,
            undo,
        });
        // Cap depth: drop the oldest entry (its undo becomes unavailable, the
        // document state is unaffected).
        while self.applied.len() > self.max {
            self.applied.remove(0);
        }
    }

    /// Re-record a command that was just *redone*. Unlike [`Self::record`], this
    /// does not clear the redo stack (the remaining redo entries are still valid).
    pub fn reapply(&mut self, command: Command, output: CommandOutput, undo: UndoRecord) {
        self.applied.push(HistoryEntry { timestamp: Utc::now(), command, output, undo });
        while self.applied.len() > self.max {
            self.applied.remove(0);
        }
    }

    /// Pop the last entry, returning its undo record and the command (which is
    /// pushed onto the redo stack so it can be re-applied).
    pub fn take_undo(&mut self) -> Option<UndoRecord> {
        let entry = self.applied.pop()?;
        self.redo_stack.push(entry.command);
        Some(entry.undo)
    }

    /// Pop the next command to redo.
    pub fn take_redo(&mut self) -> Option<Command> {
        self.redo_stack.pop()
    }

    pub fn can_undo(&self) -> bool {
        !self.applied.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn len(&self) -> usize {
        self.applied.len()
    }

    pub fn is_empty(&self) -> bool {
        self.applied.is_empty()
    }

    /// The reproducible script: the ordered list of applied commands as JSON.
    pub fn script(&self) -> serde_json::Value {
        serde_json::Value::Array(self.applied.iter().map(|e| e.command.to_json()).collect())
    }

    /// Full history view (timestamps + messages + commands) for inspection.
    pub fn to_json(&self) -> serde_json::Value {
        let entries: Vec<HistoryEntryView> = self
            .applied
            .iter()
            .map(|e| HistoryEntryView {
                timestamp: e.timestamp,
                command: e.command.clone(),
                message: e.output.message.clone(),
            })
            .collect();
        serde_json::json!({
            "length": self.applied.len(),
            "can_undo": self.can_undo(),
            "can_redo": self.can_redo(),
            "entries": entries,
        })
    }
}
