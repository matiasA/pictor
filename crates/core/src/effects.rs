//! Pixel-level adjustment math, shared by two callers:
//!   - the `adjust` command, which *bakes* effects into a raster layer, and
//!   - the compositor, which applies an **adjustment layer**'s effects
//!     non-destructively to the backdrop below it.
//!
//! Amounts are -1.0..=1.0 (degrees for hue_rotate). RGB only; alpha untouched.

use image::RgbaImage;

use crate::command::AdjustmentEffect;

/// Apply an effect to every pixel of `img` in place.
pub fn apply_to_image(img: &mut RgbaImage, effect: AdjustmentEffect) {
    match effect {
        AdjustmentEffect::Brightness(amount) => {
            let a = amount.clamp(-1.0, 1.0);
            for p in img.pixels_mut() {
                for i in 0..3 {
                    let c = p.0[i] as f32 / 255.0;
                    p.0[i] = ((c + a).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
        AdjustmentEffect::Contrast(amount) => {
            let a = amount.clamp(-1.0, 1.0);
            let f = 1.0 + a;
            for p in img.pixels_mut() {
                for i in 0..3 {
                    let c = p.0[i] as f32 / 255.0;
                    p.0[i] = (((c - 0.5) * f + 0.5).clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        }
        AdjustmentEffect::Saturation(amount) => {
            let a = amount.clamp(-1.0, 1.0);
            let f = 1.0 + a;
            for p in img.pixels_mut() {
                let r = p.0[0] as f32 / 255.0;
                let g = p.0[1] as f32 / 255.0;
                let b = p.0[2] as f32 / 255.0;
                let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
                let nr = l + (r - l) * f;
                let ng = l + (g - l) * f;
                let nb = l + (b - l) * f;
                p.0[0] = (nr.clamp(0.0, 1.0) * 255.0).round() as u8;
                p.0[1] = (ng.clamp(0.0, 1.0) * 255.0).round() as u8;
                p.0[2] = (nb.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        AdjustmentEffect::HueRotate(degrees) => {
            let theta = degrees.to_radians();
            let (cos, sin) = (theta.cos(), theta.sin());
            // Standard hue-rotation matrix (luminance-preserving).
            let m = [
                [
                    0.213 + cos * 0.787 - sin * 0.213,
                    0.715 - cos * 0.715 - sin * 0.715,
                    0.072 - cos * 0.072 + sin * 0.928,
                ],
                [
                    0.213 - cos * 0.213 + sin * 0.143,
                    0.715 + cos * 0.285 + sin * 0.140,
                    0.072 - cos * 0.072 - sin * 0.283,
                ],
                [
                    0.213 - cos * 0.213 - sin * 0.787,
                    0.715 - cos * 0.715 + sin * 0.715,
                    0.072 + cos * 0.928 + sin * 0.072,
                ],
            ];
            for p in img.pixels_mut() {
                let r = p.0[0] as f32;
                let g = p.0[1] as f32;
                let b = p.0[2] as f32;
                let nr = m[0][0] * r + m[0][1] * g + m[0][2] * b;
                let ng = m[1][0] * r + m[1][1] * g + m[1][2] * b;
                let nb = m[2][0] * r + m[2][1] * g + m[2][2] * b;
                p.0[0] = nr.clamp(0.0, 255.0).round() as u8;
                p.0[1] = ng.clamp(0.0, 255.0).round() as u8;
                p.0[2] = nb.clamp(0.0, 255.0).round() as u8;
            }
        }
    }
}
