//! How the agent addresses a layer.
//!
//! UUIDs are stable but miserable for an LLM to copy around a conversation. The
//! layer name is already the semantic handle — so we let the agent address by
//! name, by positional index, or by the raw id, and resolve to a stable
//! [`LayerId`] (with a structured error if a name is ambiguous).

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::document::{Document, LayerId};
use crate::error::{EditError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LayerRef {
    /// Stable id (what the machine round-trips).
    Id(Uuid),
    /// A scoped index reference, e.g. `{ "index": 0 }`.
    Index { index: usize },
    /// Semantic name (what the agent and human use), e.g. "character_shadow".
    Name(String),
}

impl LayerRef {
    pub fn resolve(&self, doc: &Document) -> Result<LayerId> {
        match self {
            LayerRef::Id(id) => {
                if doc.layer(*id).is_some() {
                    Ok(*id)
                } else {
                    Err(EditError::LayerNotFound {
                        reference: id.to_string(),
                        available: layer_names(doc),
                    })
                }
            }
            LayerRef::Index { index } => doc
                .layers
                .get(*index)
                .map(|l| l.id)
                .ok_or(EditError::IndexOutOfRange { index: *index, len: doc.layers.len() }),
            LayerRef::Name(name) => {
                let matches: Vec<&LayerId> = doc
                    .layers
                    .iter()
                    .filter(|l| &l.name == name)
                    .map(|l| &l.id)
                    .collect();
                match matches.len() {
                    0 => Err(EditError::LayerNotFound {
                        reference: name.clone(),
                        available: layer_names(doc),
                    }),
                    1 => Ok(*matches[0]),
                    n => Err(EditError::AmbiguousLayer { name: name.clone(), count: n }),
                }
            }
        }
    }
}

impl From<Uuid> for LayerRef {
    fn from(id: Uuid) -> Self {
        LayerRef::Id(id)
    }
}

impl From<&str> for LayerRef {
    fn from(s: &str) -> Self {
        // A valid UUID string resolves as an id; otherwise treat it as a name.
        match Uuid::parse_str(s) {
            Ok(id) => LayerRef::Id(id),
            Err(_) => LayerRef::Name(s.to_string()),
        }
    }
}

fn layer_names(doc: &Document) -> Vec<String> {
    doc.layers.iter().map(|l| l.name.clone()).collect()
}
