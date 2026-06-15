//! The agent's view of the document.
//!
//! This is what the agent *sees* — a compact, semantic graph of layers, never
//! pixels. Raster layers expose a content digest so the agent can detect change
//! without inspecting pixels. Returned by `GET /document`, `cli describe`, and
//! the MCP `describe_document` tool.

use std::collections::HashMap;

use serde::Serialize;
use uuid::Uuid;

use crate::document::{Document, LayerId, LayerKind};

#[derive(Debug, Clone, Serialize)]
pub struct DocumentDescriptor {
    pub id: Uuid,
    pub name: String,
    pub canvas: CanvasDesc,
    /// In composition order (index 0 = bottom).
    pub layers: Vec<LayerDesc>,
    pub history_len: usize,
    pub undo_available: bool,
    pub redo_available: bool,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub metadata: HashMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CanvasDesc {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct RectDesc {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct LayerDesc {
    pub id: LayerId,
    pub name: String,
    pub kind: &'static str,
    pub opacity: f32,
    pub blend_mode: String,
    pub visible: bool,
    pub bounds: RectDesc,
    /// Present only for raster layers: a stable content digest.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_digest: Option<String>,
    /// Present only for adjustment layers: the effects it applies to the backdrop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effects: Option<Vec<crate::command::AdjustmentEffect>>,
    #[serde(skip_serializing_if = "HashMap::is_empty")]
    pub metadata: HashMap<String, String>,
}

impl DocumentDescriptor {
    pub fn build(
        doc: &Document,
        history_len: usize,
        undo_available: bool,
        redo_available: bool,
    ) -> Self {
        let layers = doc
            .layers
            .iter()
            .map(|l| LayerDesc {
                id: l.id,
                name: l.name.clone(),
                kind: l.kind.kind_name(),
                opacity: l.opacity,
                blend_mode: format!("{:?}", l.blend_mode).to_lowercase(),
                visible: l.visible,
                bounds: RectDesc {
                    x: l.bounds.x,
                    y: l.bounds.y,
                    width: l.bounds.width,
                    height: l.bounds.height,
                },
                content_digest: match &l.kind {
                    LayerKind::Raster(d) => Some(d.digest()),
                    _ => None,
                },
                effects: match &l.kind {
                    LayerKind::Adjustment { effects } => Some(effects.clone()),
                    _ => None,
                },
                metadata: l.metadata.clone(),
            })
            .collect();
        DocumentDescriptor {
            id: doc.id,
            name: doc.name.clone(),
            canvas: CanvasDesc { width: doc.canvas.width, height: doc.canvas.height },
            layers,
            history_len,
            undo_available,
            redo_available,
            metadata: doc.metadata.clone(),
        }
    }

    /// A compact, human/agent-readable plain-text summary.
    pub fn to_text(&self) -> String {
        let mut s = format!(
            "Document '{}' [{}]  canvas {}x{}  ({} layers, history {})\n",
            self.name,
            short(&self.id),
            self.canvas.width,
            self.canvas.height,
            self.layers.len(),
            self.history_len,
        );
        // Show top layer first (humans read stacks top-down).
        for (i, l) in self.layers.iter().enumerate().rev() {
            s.push_str(&format!(
                "  [{i}] {:<20} {:<10} op={:.2} blend={:<8} {}{}\n",
                l.name,
                l.kind,
                l.opacity,
                l.blend_mode,
                if l.visible { "" } else { "(hidden) " },
                if l.metadata.is_empty() {
                    String::new()
                } else {
                    format!("meta={:?}", l.metadata)
                },
            ));
        }
        s
    }
}

fn short(id: &Uuid) -> String {
    id.to_string()[..8].to_string()
}
