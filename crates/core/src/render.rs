//! The compositor: flattens the layer stack into a single RGBA image.
//!
//! Implements the W3C separable blend modes over Porter-Duff source-over with
//! per-layer opacity. `Preview` renders a downscaled image for live supervision
//! (cheap); `Full` renders at native resolution for export.

use std::io::Cursor;

use image::RgbaImage;

use crate::command::AdjustmentEffect;
use crate::document::{BlendMode, Document, Layer, LayerKind};
use crate::error::Result;

#[derive(Debug, Clone, Copy)]
pub enum RenderOpts {
    /// Downscale so the longest side is at most `max_dim`. For live preview.
    Preview { max_dim: u32 },
    /// Native resolution. For export.
    Full,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts::Full
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResampleFilter {
    Nearest,
    Triangle,
    #[default]
    CatmullRom,
    Lanczos3,
}

impl ResampleFilter {
    pub fn to_image(self) -> image::imageops::FilterType {
        use image::imageops::FilterType::*;
        match self {
            ResampleFilter::Nearest => Nearest,
            ResampleFilter::Triangle => Triangle,
            ResampleFilter::CatmullRom => CatmullRom,
            ResampleFilter::Lanczos3 => Lanczos3,
        }
    }
}

/// Flatten the document to an RGBA image at the requested fidelity.
pub fn render(doc: &Document, opts: RenderOpts) -> RgbaImage {
    let w = doc.canvas.width.max(1);
    let h = doc.canvas.height.max(1);
    let mut acc = RgbaImage::from_pixel(w, h, doc.canvas.background.to_image());

    for layer in &doc.layers {
        if !layer.visible || layer.opacity <= 0.0 {
            continue;
        }
        match &layer.kind {
            LayerKind::Raster(data) => composite_raster(&mut acc, layer, &data.image),
            // Adjustment layers re-process the backdrop below them, in place,
            // within their bounds, modulated by opacity. Non-destructive: the
            // source layers are never modified.
            LayerKind::Adjustment { effects } => apply_adjustment(&mut acc, layer, effects),
            // Text layer rendering is not implemented in the MVP.
            LayerKind::Text { .. } => {}
        }
    }

    match opts {
        RenderOpts::Full => acc,
        RenderOpts::Preview { max_dim } => {
            let longest = w.max(h);
            if longest <= max_dim {
                acc
            } else {
                let scale = max_dim as f32 / longest as f32;
                let nw = ((w as f32 * scale).round() as u32).max(1);
                let nh = ((h as f32 * scale).round() as u32).max(1);
                image::imageops::resize(&acc, nw, nh, image::imageops::FilterType::Triangle)
            }
        }
    }
}

/// Encode a rendered image to PNG bytes.
pub fn to_png(img: &RgbaImage) -> Result<Vec<u8>> {
    let mut buf = Vec::new();
    image::DynamicImage::ImageRgba8(img.clone())
        .write_to(&mut Cursor::new(&mut buf), image::ImageFormat::Png)?;
    Ok(buf)
}

/// Apply an adjustment layer's effects to the backdrop, within `layer.bounds`,
/// blended toward the adjusted result by `layer.opacity` (opacity = strength).
fn apply_adjustment(acc: &mut RgbaImage, layer: &Layer, effects: &[AdjustmentEffect]) {
    if effects.is_empty() {
        return;
    }
    let (cw, ch) = (acc.width() as i64, acc.height() as i64);
    let x0 = layer.bounds.x as i64;
    let y0 = layer.bounds.y as i64;
    let x1 = (x0 + layer.bounds.width as i64).min(cw);
    let y1 = (y0 + layer.bounds.height as i64).min(ch);
    let x0 = x0.max(0);
    let y0 = y0.max(0);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let (rw, rh) = ((x1 - x0) as u32, (y1 - y0) as u32);

    // Copy the affected region, adjust it, then blend back by opacity.
    let mut region = RgbaImage::new(rw, rh);
    for j in 0..rh {
        for i in 0..rw {
            let p = *acc.get_pixel(x0 as u32 + i, y0 as u32 + j);
            region.put_pixel(i, j, p);
        }
    }
    for e in effects {
        crate::effects::apply_to_image(&mut region, *e);
    }
    let t = layer.opacity.clamp(0.0, 1.0);
    for j in 0..rh {
        for i in 0..rw {
            let dst = acc.get_pixel_mut(x0 as u32 + i, y0 as u32 + j);
            let adj = region.get_pixel(i, j);
            for k in 0..3 {
                let o = dst.0[k] as f32;
                let a = adj.0[k] as f32;
                dst.0[k] = (o + (a - o) * t).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

fn composite_raster(acc: &mut RgbaImage, layer: &Layer, src: &RgbaImage) {
    let (cw, ch) = (acc.width() as i64, acc.height() as i64);
    let ox = layer.bounds.x as i64;
    let oy = layer.bounds.y as i64;
    let opacity = layer.opacity.clamp(0.0, 1.0);
    let mode = layer.blend_mode;

    for sy in 0..src.height() as i64 {
        let dy = oy + sy;
        if dy < 0 || dy >= ch {
            continue;
        }
        for sx in 0..src.width() as i64 {
            let dx = ox + sx;
            if dx < 0 || dx >= cw {
                continue;
            }
            let s = src.get_pixel(sx as u32, sy as u32).0;
            let s_a = (s[3] as f32 / 255.0) * opacity;
            if s_a <= 0.0 {
                continue;
            }
            let d = acc.get_pixel_mut(dx as u32, dy as u32);
            let out = blend_over(mode, d.0, [s[0], s[1], s[2]], s_a);
            d.0 = out;
        }
    }
}

/// Composite a source color (with effective alpha `s_a`) over a backdrop pixel.
fn blend_over(mode: BlendMode, backdrop: [u8; 4], src_rgb: [u8; 3], s_a: f32) -> [u8; 4] {
    let cb = [
        backdrop[0] as f32 / 255.0,
        backdrop[1] as f32 / 255.0,
        backdrop[2] as f32 / 255.0,
    ];
    let ab = backdrop[3] as f32 / 255.0;
    let cs = [
        src_rgb[0] as f32 / 255.0,
        src_rgb[1] as f32 / 255.0,
        src_rgb[2] as f32 / 255.0,
    ];

    let ao = s_a + ab * (1.0 - s_a);
    let mut out = [0u8; 4];
    if ao <= 0.0 {
        return [0, 0, 0, 0];
    }
    for i in 0..3 {
        let blended = blend_channel(mode, cb[i], cs[i]);
        // Mix the pure source with the blended-source by backdrop alpha (W3C).
        let cs_mixed = (1.0 - ab) * cs[i] + ab * blended;
        let co = (s_a * cs_mixed + ab * (1.0 - s_a) * cb[i]) / ao;
        out[i] = (co.clamp(0.0, 1.0) * 255.0).round() as u8;
    }
    out[3] = (ao.clamp(0.0, 1.0) * 255.0).round() as u8;
    out
}

fn blend_channel(mode: BlendMode, cb: f32, cs: f32) -> f32 {
    match mode {
        BlendMode::Normal => cs,
        BlendMode::Multiply => cb * cs,
        BlendMode::Screen => cb + cs - cb * cs,
        BlendMode::Darken => cb.min(cs),
        BlendMode::Lighten => cb.max(cs),
        BlendMode::Overlay => hard_light(cs, cb),
        BlendMode::HardLight => hard_light(cb, cs),
        BlendMode::SoftLight => soft_light(cb, cs),
    }
}

fn hard_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb * (2.0 * cs)
    } else {
        cb + (2.0 * cs - 1.0) - cb * (2.0 * cs - 1.0)
    }
}

fn soft_light(cb: f32, cs: f32) -> f32 {
    if cs <= 0.5 {
        cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
    } else {
        let d = if cb <= 0.25 {
            ((16.0 * cb - 12.0) * cb + 4.0) * cb
        } else {
            cb.sqrt()
        };
        cb + (2.0 * cs - 1.0) * (d - cb)
    }
}
