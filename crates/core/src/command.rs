//! Commands: the only way to mutate a [`Document`].
//!
//! Modeled as a single serde-tagged enum rather than `Box<dyn Command>`. The
//! payoff: every command round-trips JSON ↔ struct for free, which is exactly
//! the surface the HTTP API, the CLI and the MCP tools all need. Adding a new
//! command = one enum variant + one match arm. The compiler enforces totality.
//!
//! Note: `undo`/`redo` are *not* commands (they mutate history, not the
//! document) and `render`/`export` are *not* commands (they are side-effect-free
//! queries). They live on [`crate::Engine`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::assets::AssetStore;
use crate::color::Rgba;
use crate::document::{
    BlendMode, Canvas, Document, Layer, LayerId, LayerKind, RasterData, Rect,
};
use crate::error::{EditError, Result};
use crate::layer_ref::LayerRef;
use crate::render::ResampleFilter;

/// Context made available to a command at apply time (things the document itself
/// does not own, like the asset store).
pub struct CommandCtx<'a> {
    pub assets: &'a AssetStore,
}

/// Result of applying a command, surfaced to the caller (and the agent).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandOutput {
    pub message: String,
    #[serde(default)]
    pub affected_layers: Vec<LayerId>,
    /// Whether the rendered output changed (front-ends may re-emit a preview).
    pub render_dirty: bool,
}

impl CommandOutput {
    fn new(message: impl Into<String>) -> Self {
        CommandOutput { message: message.into(), affected_layers: vec![], render_dirty: true }
    }
    fn with_layer(mut self, id: LayerId) -> Self {
        self.affected_layers.push(id);
        self
    }
    fn clean(mut self) -> Self {
        self.render_dirty = false;
        self
    }
}

/// Everything needed to revert a command. We snapshot state rather than compute
/// mathematical inverses, because pixel ops (crop, adjust) have no clean inverse.
#[derive(Debug, Clone)]
pub enum UndoRecord {
    Noop,
    /// Remove the current instance of `id`, then re-insert `layer` at `index`.
    /// Reverts property changes and reorders uniformly.
    RestoreLayer { index: usize, layer: Layer },
    /// Reverts an addition: remove the layer with this id.
    RemoveAdded { id: LayerId },
    /// Reverts a canvas-wide op (crop/resize): restore canvas + all layers.
    RestoreCanvas { canvas: Canvas, layers: Vec<Layer> },
    Composite(Vec<UndoRecord>),
}

impl UndoRecord {
    pub fn apply(self, doc: &mut Document) {
        match self {
            UndoRecord::Noop => {}
            UndoRecord::RestoreLayer { index, layer } => {
                if let Some(pos) = doc.index_of(layer.id) {
                    doc.layers.remove(pos);
                }
                let idx = index.min(doc.layers.len());
                doc.layers.insert(idx, layer);
            }
            UndoRecord::RemoveAdded { id } => {
                if let Some(pos) = doc.index_of(id) {
                    doc.layers.remove(pos);
                }
            }
            UndoRecord::RestoreCanvas { canvas, layers } => {
                doc.canvas = canvas;
                doc.layers = layers;
            }
            UndoRecord::Composite(records) => {
                for r in records.into_iter().rev() {
                    r.apply(doc);
                }
            }
        }
    }
}

/// Where a loaded image comes from. A `path` is normalized into an `asset`
/// (content digest) by the engine before the command enters history, so the
/// history stays reproducible.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ImageSource {
    Path { path: PathBuf },
    Asset { asset: String },
}

/// What kind of layer to create. A plain string so the agent writes
/// `"kind":"raster"` rather than a nested object.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LayerKindTag {
    #[default]
    Raster,
    Adjustment,
    Text,
}

/// A single adjustment, amount in -1.0..=1.0 (degrees for hue_rotate).
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(tag = "effect", content = "amount", rename_all = "snake_case")]
pub enum AdjustmentEffect {
    Brightness(f32),
    Contrast(f32),
    Saturation(f32),
    HueRotate(f32),
}

/// The command set. Tag is `op`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Command {
    LoadImage {
        #[serde(flatten)]
        source: ImageSource,
        name: String,
        #[serde(default)]
        index: Option<usize>,
    },
    AddLayer {
        name: String,
        #[serde(default)]
        kind: LayerKindTag,
        /// raster: solid fill color (default transparent).
        #[serde(default)]
        fill: Option<Rgba>,
        /// raster: size (defaults to canvas size).
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        /// text: the text content.
        #[serde(default)]
        content: Option<String>,
        /// adjustment: the effects this layer carries.
        #[serde(default)]
        effects: Vec<AdjustmentEffect>,
        #[serde(default)]
        index: Option<usize>,
    },
    RemoveLayer {
        target: LayerRef,
    },
    ReorderLayer {
        target: LayerRef,
        new_index: usize,
    },
    SetOpacity {
        target: LayerRef,
        opacity: f32,
    },
    SetBlendMode {
        target: LayerRef,
        mode: BlendMode,
    },
    SetVisible {
        target: LayerRef,
        visible: bool,
    },
    SetMetadata {
        target: LayerRef,
        key: String,
        value: String,
    },
    Crop {
        bounds: Rect,
    },
    Resize {
        width: u32,
        height: u32,
        #[serde(default)]
        filter: ResampleFilter,
    },
    Adjust {
        target: LayerRef,
        effects: Vec<AdjustmentEffect>,
    },
    DrawRect {
        target: LayerRef,
        rect: Rect,
        color: Rgba,
        #[serde(default = "default_true")]
        fill: bool,
    },
    Fill {
        target: LayerRef,
        color: Rgba,
    },
    /// Make the background transparent on a raster layer. Flood-fills from the
    /// edges, erasing pixels within `tolerance` of the background color (sampled
    /// from the corners unless `color` is given). Works well for solid/near-solid
    /// backgrounds; it keeps interior pixels even if similarly colored.
    RemoveBackground {
        target: LayerRef,
        /// Background color to key out. If omitted, sampled from the corners.
        #[serde(default)]
        color: Option<Rgba>,
        /// 0.0..=1.0 color distance threshold. Default 0.12.
        #[serde(default = "default_tolerance")]
        tolerance: f32,
    },
    /// Replace the effects on an *adjustment* layer (non-destructive; affects the
    /// stack below it at composite time). Reversible like any other property.
    SetAdjustments {
        target: LayerRef,
        effects: Vec<AdjustmentEffect>,
    },
    /// An atomic group of commands. All-or-nothing; one undo step.
    Batch {
        commands: Vec<Command>,
    },
}

fn default_true() -> bool {
    true
}

fn default_tolerance() -> f32 {
    0.12
}

impl Command {
    /// Short human/agent-readable description.
    pub fn describe(&self) -> String {
        match self {
            Command::LoadImage { name, .. } => format!("load_image → layer '{name}'"),
            Command::AddLayer { name, .. } => format!("add_layer '{name}'"),
            Command::RemoveLayer { target } => format!("remove_layer {target:?}"),
            Command::ReorderLayer { target, new_index } => {
                format!("reorder_layer {target:?} → {new_index}")
            }
            Command::SetOpacity { target, opacity } => {
                format!("set_opacity {target:?} = {opacity}")
            }
            Command::SetBlendMode { target, mode } => {
                format!("set_blend_mode {target:?} = {mode:?}")
            }
            Command::SetVisible { target, visible } => {
                format!("set_visible {target:?} = {visible}")
            }
            Command::SetMetadata { target, key, value } => {
                format!("set_metadata {target:?} {key}={value}")
            }
            Command::Crop { bounds } => format!("crop {bounds:?}"),
            Command::Resize { width, height, .. } => format!("resize {width}x{height}"),
            Command::Adjust { target, effects } => format!("adjust {target:?} {effects:?}"),
            Command::DrawRect { target, rect, fill, .. } => {
                format!("draw_rect {target:?} {rect:?} fill={fill}")
            }
            Command::Fill { target, color } => format!("fill {target:?} {color:?}"),
            Command::RemoveBackground { target, tolerance, .. } => {
                format!("remove_background {target:?} tol={tolerance}")
            }
            Command::SetAdjustments { target, effects } => {
                format!("set_adjustments {target:?} {effects:?}")
            }
            Command::Batch { commands } => format!("batch [{} commands]", commands.len()),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
    }

    /// Apply this command, mutating `doc` and returning an [`UndoRecord`].
    pub fn apply(
        &self,
        doc: &mut Document,
        ctx: &CommandCtx,
    ) -> Result<(CommandOutput, UndoRecord)> {
        match self {
            Command::LoadImage { source, name, index } => {
                let bytes = match source {
                    ImageSource::Asset { asset } => ctx.assets.get(asset)?,
                    ImageSource::Path { path } => std::fs::read(path)?,
                };
                let img = image::load_from_memory(&bytes)?.to_rgba8();
                let (w, h) = (img.width(), img.height());
                let layer = Layer {
                    id: Uuid::new_v4(),
                    name: name.clone(),
                    kind: LayerKind::Raster(RasterData::new(img)),
                    opacity: 1.0,
                    blend_mode: BlendMode::Normal,
                    bounds: Rect::at_origin(w, h),
                    visible: true,
                    metadata: Default::default(),
                };
                let id = layer.id;
                let idx = insert_index(doc, *index);
                doc.layers.insert(idx, layer);
                Ok((
                    CommandOutput::new(format!("loaded {w}x{h} image as layer '{name}'"))
                        .with_layer(id),
                    UndoRecord::RemoveAdded { id },
                ))
            }

            Command::AddLayer { name, kind, fill, width, height, content, effects, index } => {
                let layer = build_layer(doc, name, *kind, *fill, *width, *height, content, effects);
                let id = layer.id;
                let idx = insert_index(doc, *index);
                doc.layers.insert(idx, layer);
                Ok((
                    CommandOutput::new(format!("added layer '{name}' at index {idx}"))
                        .with_layer(id),
                    UndoRecord::RemoveAdded { id },
                ))
            }

            Command::RemoveLayer { target } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let layer = doc.layers.remove(index);
                let name = layer.name.clone();
                Ok((
                    CommandOutput::new(format!("removed layer '{name}'")),
                    UndoRecord::RestoreLayer { index, layer },
                ))
            }

            Command::ReorderLayer { target, new_index } => {
                let id = target.resolve(doc)?;
                let from = doc.index_of(id).unwrap();
                if *new_index >= doc.layers.len() {
                    return Err(EditError::IndexOutOfRange {
                        index: *new_index,
                        len: doc.layers.len(),
                    });
                }
                let snapshot = doc.layers[from].clone();
                let layer = doc.layers.remove(from);
                doc.layers.insert(*new_index, layer);
                Ok((
                    CommandOutput::new(format!("moved '{}' {from} → {new_index}", snapshot.name))
                        .with_layer(id),
                    UndoRecord::RestoreLayer { index: from, layer: snapshot },
                ))
            }

            Command::SetOpacity { target, opacity } => {
                if !(0.0..=1.0).contains(opacity) {
                    return Err(EditError::out_of_range("opacity", *opacity as f64, 0.0, 1.0));
                }
                mutate_layer(doc, target, |l| l.opacity = *opacity, |l| {
                    format!("set '{}' opacity = {}", l.name, opacity)
                })
            }

            Command::SetBlendMode { target, mode } => {
                mutate_layer(doc, target, |l| l.blend_mode = *mode, |l| {
                    format!("set '{}' blend = {:?}", l.name, mode)
                })
            }

            Command::SetVisible { target, visible } => {
                mutate_layer(doc, target, |l| l.visible = *visible, |l| {
                    format!("set '{}' visible = {}", l.name, visible)
                })
            }

            Command::SetMetadata { target, key, value } => {
                let (out, undo) = mutate_layer(
                    doc,
                    target,
                    |l| {
                        l.metadata.insert(key.clone(), value.clone());
                    },
                    |l| format!("annotated '{}' {}={}", l.name, key, value),
                )?;
                // metadata change does not affect pixels
                Ok((out.clean(), undo))
            }

            Command::Crop { bounds } => {
                let cw = doc.canvas.width;
                let ch = doc.canvas.height;
                if bounds.x < 0
                    || bounds.y < 0
                    || bounds.right() > cw as i64
                    || bounds.bottom() > ch as i64
                    || bounds.width == 0
                    || bounds.height == 0
                {
                    return Err(EditError::OutOfBounds { region: *bounds, canvas: (cw, ch) });
                }
                let undo = UndoRecord::RestoreCanvas {
                    canvas: doc.canvas.clone(),
                    layers: doc.layers.clone(),
                };
                doc.canvas.width = bounds.width;
                doc.canvas.height = bounds.height;
                for l in &mut doc.layers {
                    l.bounds.x -= bounds.x;
                    l.bounds.y -= bounds.y;
                }
                Ok((
                    CommandOutput::new(format!(
                        "cropped to {}x{} at ({},{})",
                        bounds.width, bounds.height, bounds.x, bounds.y
                    )),
                    undo,
                ))
            }

            Command::Resize { width, height, filter } => {
                if *width == 0 || *height == 0 {
                    return Err(EditError::invalid("resize dims must be > 0"));
                }
                let undo = UndoRecord::RestoreCanvas {
                    canvas: doc.canvas.clone(),
                    layers: doc.layers.clone(),
                };
                let sx = *width as f32 / doc.canvas.width.max(1) as f32;
                let sy = *height as f32 / doc.canvas.height.max(1) as f32;
                for l in &mut doc.layers {
                    if let LayerKind::Raster(data) = &mut l.kind {
                        let nw = ((data.image.width() as f32 * sx).round() as u32).max(1);
                        let nh = ((data.image.height() as f32 * sy).round() as u32).max(1);
                        data.image =
                            image::imageops::resize(&data.image, nw, nh, filter.to_image());
                    }
                    l.bounds.x = (l.bounds.x as f32 * sx).round() as i32;
                    l.bounds.y = (l.bounds.y as f32 * sy).round() as i32;
                    l.bounds.width = ((l.bounds.width as f32 * sx).round() as u32).max(1);
                    l.bounds.height = ((l.bounds.height as f32 * sy).round() as u32).max(1);
                }
                doc.canvas.width = *width;
                doc.canvas.height = *height;
                Ok((CommandOutput::new(format!("resized to {width}x{height}")), undo))
            }

            Command::Adjust { target, effects } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let layer = &mut doc.layers[index];
                let snapshot = layer.clone();
                let name = layer.name.clone();
                match &mut layer.kind {
                    LayerKind::Raster(data) => {
                        for e in effects {
                            crate::effects::apply_to_image(&mut data.image, *e);
                        }
                    }
                    other => {
                        return Err(EditError::NotRaster {
                            name,
                            actual: other.kind_name().to_string(),
                        });
                    }
                }
                Ok((
                    CommandOutput::new(format!("adjusted '{name}' ({} effects)", effects.len()))
                        .with_layer(id),
                    UndoRecord::RestoreLayer { index, layer: snapshot },
                ))
            }

            Command::DrawRect { target, rect, color, fill } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let layer = &mut doc.layers[index];
                let snapshot = layer.clone();
                let (name, ox, oy) = (layer.name.clone(), layer.bounds.x, layer.bounds.y);
                match &mut layer.kind {
                    LayerKind::Raster(data) => {
                        draw_rect(&mut data.image, *rect, *color, *fill, ox, oy);
                    }
                    other => {
                        return Err(EditError::NotRaster {
                            name,
                            actual: other.kind_name().to_string(),
                        });
                    }
                }
                Ok((
                    CommandOutput::new(format!("drew rect on '{name}'")).with_layer(id),
                    UndoRecord::RestoreLayer { index, layer: snapshot },
                ))
            }

            Command::Fill { target, color } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let layer = &mut doc.layers[index];
                let snapshot = layer.clone();
                let name = layer.name.clone();
                match &mut layer.kind {
                    LayerKind::Raster(data) => {
                        for p in data.image.pixels_mut() {
                            *p = color.to_image();
                        }
                    }
                    other => {
                        return Err(EditError::NotRaster {
                            name,
                            actual: other.kind_name().to_string(),
                        });
                    }
                }
                Ok((
                    CommandOutput::new(format!("filled '{name}'")).with_layer(id),
                    UndoRecord::RestoreLayer { index, layer: snapshot },
                ))
            }

            Command::RemoveBackground { target, color, tolerance } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let layer = &mut doc.layers[index];
                let snapshot = layer.clone();
                let name = layer.name.clone();
                let erased = match &mut layer.kind {
                    LayerKind::Raster(data) => {
                        remove_background(&mut data.image, color.map(|c| c.to_image()), *tolerance)
                    }
                    other => {
                        return Err(EditError::NotRaster {
                            name,
                            actual: other.kind_name().to_string(),
                        });
                    }
                };
                Ok((
                    CommandOutput::new(format!("removed background on '{name}' ({erased} px erased)"))
                        .with_layer(id),
                    UndoRecord::RestoreLayer { index, layer: snapshot },
                ))
            }

            Command::SetAdjustments { target, effects } => {
                let id = target.resolve(doc)?;
                let index = doc.index_of(id).unwrap();
                let snapshot = doc.layers[index].clone();
                let layer = &mut doc.layers[index];
                let name = layer.name.clone();
                match &mut layer.kind {
                    LayerKind::Adjustment { effects: e } => *e = effects.clone(),
                    other => {
                        return Err(EditError::invalid(format!(
                            "'{name}' is {}, not an adjustment layer",
                            other.kind_name()
                        )));
                    }
                }
                Ok((
                    CommandOutput::new(format!(
                        "set {} effect(s) on adjustment layer '{name}'",
                        effects.len()
                    ))
                    .with_layer(id),
                    UndoRecord::RestoreLayer { index, layer: snapshot },
                ))
            }

            Command::Batch { commands } => {
                let mut undos = Vec::new();
                let mut affected = Vec::new();
                let mut messages = Vec::new();
                for cmd in commands {
                    match cmd.apply(doc, ctx) {
                        Ok((out, undo)) => {
                            affected.extend(out.affected_layers);
                            messages.push(out.message);
                            undos.push(undo);
                        }
                        Err(e) => {
                            // Roll back what we applied so far, then propagate.
                            UndoRecord::Composite(undos).apply(doc);
                            return Err(e);
                        }
                    }
                }
                Ok((
                    CommandOutput {
                        message: format!("batch ok: {}", messages.join("; ")),
                        affected_layers: affected,
                        render_dirty: true,
                    },
                    UndoRecord::Composite(undos),
                ))
            }
        }
    }
}

// ---- helpers ---------------------------------------------------------------

fn insert_index(doc: &Document, index: Option<usize>) -> usize {
    match index {
        Some(i) => i.min(doc.layers.len()),
        None => doc.layers.len(),
    }
}

#[allow(clippy::too_many_arguments)]
fn build_layer(
    doc: &Document,
    name: &str,
    kind: LayerKindTag,
    fill: Option<Rgba>,
    width: Option<u32>,
    height: Option<u32>,
    content: &Option<String>,
    effects: &[AdjustmentEffect],
) -> Layer {
    let (layer_kind, bounds) = match kind {
        LayerKindTag::Raster => {
            let w = width.unwrap_or(doc.canvas.width).max(1);
            let h = height.unwrap_or(doc.canvas.height).max(1);
            let color = fill.unwrap_or(Rgba::TRANSPARENT);
            (LayerKind::Raster(RasterData::filled(w, h, color)), Rect::at_origin(w, h))
        }
        LayerKindTag::Adjustment => (
            LayerKind::Adjustment { effects: effects.to_vec() },
            Rect::at_origin(doc.canvas.width, doc.canvas.height),
        ),
        LayerKindTag::Text => (
            LayerKind::Text { content: content.clone().unwrap_or_default() },
            Rect::at_origin(doc.canvas.width, doc.canvas.height),
        ),
    };
    Layer {
        id: Uuid::new_v4(),
        name: name.to_string(),
        kind: layer_kind,
        opacity: 1.0,
        blend_mode: BlendMode::Normal,
        bounds,
        visible: true,
        metadata: Default::default(),
    }
}

/// Resolve a target, snapshot it, apply a mutation, and produce a restore record.
fn mutate_layer(
    doc: &mut Document,
    target: &LayerRef,
    mutate: impl FnOnce(&mut Layer),
    message: impl FnOnce(&Layer) -> String,
) -> Result<(CommandOutput, UndoRecord)> {
    let id = target.resolve(doc)?;
    let index = doc.index_of(id).unwrap();
    let snapshot = doc.layers[index].clone();
    let layer = &mut doc.layers[index];
    mutate(layer);
    let msg = message(layer);
    Ok((
        CommandOutput::new(msg).with_layer(id),
        UndoRecord::RestoreLayer { index, layer: snapshot },
    ))
}

fn draw_rect(img: &mut image::RgbaImage, rect: Rect, color: Rgba, fill: bool, ox: i32, oy: i32) {
    let c = color.to_image();
    let (iw, ih) = (img.width() as i64, img.height() as i64);
    // canvas-space rect → layer-local
    let lx = rect.x as i64 - ox as i64;
    let ly = rect.y as i64 - oy as i64;
    let x0 = lx;
    let y0 = ly;
    let x1 = lx + rect.width as i64 - 1;
    let y1 = ly + rect.height as i64 - 1;
    for y in y0..=y1 {
        if y < 0 || y >= ih {
            continue;
        }
        for x in x0..=x1 {
            if x < 0 || x >= iw {
                continue;
            }
            let on_border = x == x0 || x == x1 || y == y0 || y == y1;
            if fill || on_border {
                img.put_pixel(x as u32, y as u32, c);
            }
        }
    }
}

/// Erase the connected background by flood-filling from the edges, setting alpha
/// to 0 for pixels within `tolerance` of the background color. Returns how many
/// pixels were erased.
fn remove_background(img: &mut image::RgbaImage, key: Option<image::Rgba<u8>>, tolerance: f32) -> u64 {
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return 0;
    }
    // Seed color: provided key, else average of the four corners.
    let seed = match key {
        Some(c) => [c.0[0] as f32, c.0[1] as f32, c.0[2] as f32],
        None => {
            let corners = [
                img.get_pixel(0, 0),
                img.get_pixel(w - 1, 0),
                img.get_pixel(0, h - 1),
                img.get_pixel(w - 1, h - 1),
            ];
            let mut s = [0f32; 3];
            for p in corners {
                for i in 0..3 {
                    s[i] += p.0[i] as f32;
                }
            }
            [s[0] / 4.0, s[1] / 4.0, s[2] / 4.0]
        }
    };
    // Max RGB euclidean distance is sqrt(3 * 255^2) ≈ 441.67.
    let threshold = tolerance.clamp(0.0, 1.0) * 441.673;

    let mut visited = vec![false; (w as usize) * (h as usize)];
    let mut stack: Vec<(u32, u32)> = Vec::new();
    for x in 0..w {
        stack.push((x, 0));
        stack.push((x, h - 1));
    }
    for y in 0..h {
        stack.push((0, y));
        stack.push((w - 1, y));
    }

    let mut erased = 0u64;
    while let Some((x, y)) = stack.pop() {
        let idx = (y as usize) * (w as usize) + x as usize;
        if visited[idx] {
            continue;
        }
        visited[idx] = true;
        let p = img.get_pixel(x, y).0;
        let push_neighbors = |stack: &mut Vec<(u32, u32)>| {
            if x > 0 { stack.push((x - 1, y)); }
            if x + 1 < w { stack.push((x + 1, y)); }
            if y > 0 { stack.push((x, y - 1)); }
            if y + 1 < h { stack.push((x, y + 1)); }
        };
        if p[3] == 0 {
            // already transparent → traverse through it
            push_neighbors(&mut stack);
            continue;
        }
        let d = ((p[0] as f32 - seed[0]).powi(2)
            + (p[1] as f32 - seed[1]).powi(2)
            + (p[2] as f32 - seed[2]).powi(2))
        .sqrt();
        if d <= threshold {
            img.get_pixel_mut(x, y).0[3] = 0;
            erased += 1;
            push_neighbors(&mut stack);
        }
    }
    erased
}

