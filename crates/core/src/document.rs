//! The document model: a canvas plus an ordered stack of semantic layers.
//!
//! This is the heart of the project. Every front-end manipulates a [`Document`]
//! exclusively through [`crate::Command`]s, and the agent perceives it through
//! the [`crate::descriptor`] projection — never raw pixels.

use std::collections::HashMap;
use std::io::Cursor;

use base64::Engine as _;
use image::RgbaImage;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use uuid::Uuid;

use crate::color::Rgba;

pub type LayerId = Uuid;

/// A document = canvas + ordered list of layers (index 0 = bottom/background).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Document {
    pub id: Uuid,
    pub name: String,
    pub canvas: Canvas,
    /// Composition order: index 0 is composited first (bottom), last is on top.
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub metadata: HashMap<String, String>,
}

impl Document {
    pub fn new(name: impl Into<String>, width: u32, height: u32) -> Self {
        Document {
            id: Uuid::new_v4(),
            name: name.into(),
            canvas: Canvas { width, height, background: Rgba::TRANSPARENT },
            layers: Vec::new(),
            metadata: HashMap::new(),
        }
    }

    /// Find a layer index by its stable id.
    pub fn index_of(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub background: Rgba,
}

/// A single layer. The id is stable and never reused; the `name` is the
/// *semantic* handle the agent uses (e.g. "character_shadow").
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub kind: LayerKind,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub blend_mode: BlendMode,
    pub bounds: Rect,
    #[serde(default = "default_true")]
    pub visible: bool,
    /// Free-form key/value annotations so the agent can record *intent*.
    #[serde(default)]
    pub metadata: HashMap<String, String>,
}

fn default_opacity() -> f32 {
    1.0
}
fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum LayerKind {
    Raster(RasterData),
    /// Adjustment layers are part of the model for extensibility. In the MVP the
    /// `adjust` command bakes effects directly into a raster layer, so these are
    /// carried as metadata only and are skipped by the compositor.
    Adjustment { effects: Vec<crate::command::AdjustmentEffect> },
    Text { content: String },
}

impl LayerKind {
    pub fn kind_name(&self) -> &'static str {
        match self {
            LayerKind::Raster(_) => "raster",
            LayerKind::Adjustment { .. } => "adjustment",
            LayerKind::Text { .. } => "text",
        }
    }
}

/// Pixel container for raster layers. Serializes as a base64 PNG so a document
/// can be persisted as a single self-contained JSON file.
#[derive(Debug, Clone)]
pub struct RasterData {
    pub image: RgbaImage,
}

impl RasterData {
    pub fn new(image: RgbaImage) -> Self {
        RasterData { image }
    }

    pub fn filled(width: u32, height: u32, color: Rgba) -> Self {
        let img = RgbaImage::from_pixel(width.max(1), height.max(1), color.to_image());
        RasterData { image: img }
    }

    /// Stable content digest, exposed to the agent so it can tell whether pixel
    /// data changed without ever seeing the pixels.
    pub fn digest(&self) -> String {
        let hash = blake3::hash(self.image.as_raw());
        format!("blake3:{}", &hash.to_hex()[..16])
    }
}

#[derive(Serialize, Deserialize)]
struct RasterWire {
    width: u32,
    height: u32,
    /// base64-encoded PNG
    png: String,
}

impl Serialize for RasterData {
    fn serialize<S: Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        let mut buf = Vec::new();
        {
            let dynimg = image::DynamicImage::ImageRgba8(self.image.clone());
            dynimg
                .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)
                .map_err(serde::ser::Error::custom)?;
        }
        let wire = RasterWire {
            width: self.image.width(),
            height: self.image.height(),
            png: base64::engine::general_purpose::STANDARD.encode(&buf),
        };
        wire.serialize(s)
    }
}

impl<'de> Deserialize<'de> for RasterData {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let wire = RasterWire::deserialize(d)?;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(wire.png.as_bytes())
            .map_err(serde::de::Error::custom)?;
        let img = image::load_from_memory(&bytes).map_err(serde::de::Error::custom)?;
        Ok(RasterData { image: img.to_rgba8() })
    }
}

/// An axis-aligned rectangle in canvas pixel space. Origin is top-left, +x
/// right, +y down. Layers may extend outside the canvas (negative x/y allowed).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    pub fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Rect { x, y, width, height }
    }

    pub fn at_origin(width: u32, height: u32) -> Self {
        Rect { x: 0, y: 0, width, height }
    }

    pub fn right(&self) -> i64 {
        self.x as i64 + self.width as i64
    }
    pub fn bottom(&self) -> i64 {
        self.y as i64 + self.height as i64
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    SoftLight,
    HardLight,
    Darken,
    Lighten,
}
