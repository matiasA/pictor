//! Structured, machine-actionable errors.
//!
//! An agent never sees a UI — when a command fails it sees *this*, and must
//! recover on its own. So errors carry the data needed to retry: e.g. a missing
//! layer error includes the list of layer names that *do* exist.

use serde::Serialize;

use crate::document::Rect;

pub type Result<T> = std::result::Result<T, EditError>;

#[derive(Debug, Clone, Serialize, thiserror::Error)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum EditError {
    #[error("layer not found: '{reference}' (available: {})", .available.join(", "))]
    LayerNotFound { reference: String, available: Vec<String> },

    #[error("ambiguous layer reference '{name}': {count} layers match")]
    AmbiguousLayer { name: String, count: usize },

    #[error("index {index} out of range (layer count: {len})")]
    IndexOutOfRange { index: usize, len: usize },

    #[error("value '{field}' = {value} out of range [{min}, {max}]")]
    OutOfRange { field: String, value: f64, min: f64, max: f64 },

    #[error("region {region:?} lies outside canvas {canvas:?}")]
    OutOfBounds { region: Rect, canvas: (u32, u32) },

    #[error("operation requires a raster layer, but '{name}' is {actual}")]
    NotRaster { name: String, actual: String },

    #[error("nothing to undo")]
    NothingToUndo,

    #[error("nothing to redo")]
    NothingToRedo,

    #[error("asset not found: {id}")]
    AssetNotFound { id: String },

    #[error("invalid argument: {message}")]
    InvalidArgument { message: String },

    #[error("io error: {message}")]
    Io { message: String },

    #[error("image error: {message}")]
    Image { message: String },
}

impl EditError {
    pub fn invalid(message: impl Into<String>) -> Self {
        EditError::InvalidArgument { message: message.into() }
    }
    pub fn io(message: impl Into<String>) -> Self {
        EditError::Io { message: message.into() }
    }
    pub fn asset_not_found(id: impl Into<String>) -> Self {
        EditError::AssetNotFound { id: id.into() }
    }
}

impl EditError {
    pub fn out_of_range(field: &str, value: f64, min: f64, max: f64) -> Self {
        EditError::OutOfRange { field: field.to_string(), value, min, max }
    }

    /// Render the error as a JSON value (for API/MCP transports).
    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_else(|_| {
            serde_json::json!({ "error": "serialization_failed", "message": self.to_string() })
        })
    }
}

impl From<std::io::Error> for EditError {
    fn from(e: std::io::Error) -> Self {
        EditError::Io { message: e.to_string() }
    }
}

impl From<image::ImageError> for EditError {
    fn from(e: image::ImageError) -> Self {
        EditError::Image { message: e.to_string() }
    }
}
