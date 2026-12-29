// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! A small internal lift and sway. No movement of the native window or its region.

use std::sync::Arc;

use gpui::RenderImage;
use image::{RgbaImage, imageops::interpolate_bilinear};

use super::render_image;

pub(super) struct Breath {
    pub middle: Arc<RenderImage>,
    pub left: Arc<RenderImage>,
    pub right: Arc<RenderImage>,
}

impl Breath {
    pub fn from_idle(idle: &RgbaImage) -> Self {
        // One intermediate image for both directions and both halves of the breath.
        Self {
            middle: render_image(lift(idle, 0., 1.5)),
            left: render_image(lift(idle, -2., 3.)),
            right: render_image(lift(idle, 2., 3.)),
        }
    }
}

fn lift(idle: &RgbaImage, sway: f32, rise: f32) -> RgbaImage {
    let (width, height) = idle.dimensions();
    let weight = |p: u32, length: u32| {
        let t = p as f32 / (length - 1) as f32;
        4. * t * (1. - t)
    };
    RgbaImage::from_fn(width, height, |x, y| {
        let original = idle[(x, y)];
        if original[3] != 255 {
            return original;
        }
        // Ease to zero at the canvas edges, keeping the feet anchored. Never
        // pull a translucent edge or empty space into the drawing.
        let amount = (weight(x, width) * weight(y, height)).powi(2);
        interpolate_bilinear(idle, x as f32 - sway * amount, y as f32 + rise * amount)
            .filter(|p| p[3] == 255)
            .unwrap_or(original)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skin::Skin;

    #[test]
    fn breathing_preserves_all_alpha_and_translucent_edge_colors() {
        let idle = Skin::embedded().unwrap().idle;
        let frames = Breath::from_idle(&idle);
        let idle = render_image(idle);
        let base = idle.as_bytes(0).unwrap();
        for frame in [&frames.middle, &frames.left, &frames.right] {
            let pixels = frame.as_bytes(0).unwrap();
            assert_eq!(pixels.len(), base.len());
            assert!(pixels != base);
            for (a, b) in base.chunks_exact(4).zip(pixels.chunks_exact(4)) {
                assert_eq!(a[3], b[3]);
                if a[3] < 255 {
                    assert_eq!(a, b);
                }
            }
        }
        assert!(frames.left.as_bytes(0) != frames.right.as_bytes(0));
    }
}
