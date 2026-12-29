// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! A real window region excludes transparent pixels even for other processes.
//! Returning HTTRANSPARENT alone would only pass hits along the same UI thread.

use anyhow::{Context, Result, ensure};
use gpui::{RenderImage, Size, Window};
use windows::{
    Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, HRGN, RGN_ERROR, RGN_OR, SetRectRgn, SetWindowRgn,
    },
    core::Owned,
};

fn empty_region() -> Result<Owned<HRGN>> {
    let region = unsafe { CreateRectRgn(0, 0, 0, 0) };
    ensure!(!region.is_invalid(), "CreateRectRgn failed");
    // This is a new GDI resource. Owned calls DeleteObject on all error paths.
    Ok(unsafe { Owned::new(region) })
}

fn silhouette(image: &RenderImage, target: Size<i32>) -> Result<Owned<HRGN>> {
    let pixels = image.as_bytes(0).context("missing silhouette frame")?;
    let source = image.size(0).map(usize::from);
    ensure!(source.width > 0 && source.height > 0, "empty image");
    ensure!(target.width > 0 && target.height > 0, "empty window");
    let region = empty_region()?;
    let strip = empty_region()?;
    // Sample the center of each output pixel. Add contiguous runs, not a bounding
    // box: the space between the tail and the body must also pass clicks through.
    let sample =
        |p: i32, length: i32, src: usize| (2 * p as usize + 1) * src / (2 * length as usize);
    for y in 0..target.height {
        let row = sample(y, target.height, source.height) * source.width;
        let opaque = |x| {
            let column = sample(x, target.width, source.width);
            pixels[4 * (row + column) + 3] > 0
        };
        let mut x = 0;
        while x < target.width {
            if !opaque(x) {
                x += 1;
                continue;
            }
            let start = x;
            while x < target.width && opaque(x) {
                x += 1;
            }
            // Both handles are owned here; CombineRgn permits in-place union.
            unsafe {
                SetRectRgn(*strip, start, y, x, y + 1).ok()?;
                ensure!(
                    CombineRgn(Some(*region), Some(*region), Some(*strip), RGN_OR) != RGN_ERROR,
                    "CombineRgn failed"
                );
            }
        }
    }
    Ok(region)
}

pub fn apply(window: &Window, image: &RenderImage, target: Size<i32>) -> Result<()> {
    let hwnd = super::hwnd(window)?;
    let region = silhouette(image, target)?;
    ensure!(
        unsafe { SetWindowRgn(hwnd, Some(*region), true) } != 0,
        "SetWindowRgn failed"
    );
    // On success Windows owns this HRGN and frees it on replacement/destruction.
    std::mem::forget(region);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;
    use image::{Frame, Rgba, RgbaImage};
    use windows::Win32::Graphics::Gdi::PtInRegion;

    #[test]
    fn scaled_region_preserves_holes_and_the_last_pixel_of_each_run() {
        let mut pixels = RgbaImage::new(4, 2);
        for x in [0, 1, 3] {
            pixels.put_pixel(x, 1, Rgba([0, 0, 0, 255]));
        }
        let image = RenderImage::new([Frame::new(pixels)]);
        for scale in [1, 2, 3] {
            let region = silhouette(&image, size(4 * scale, 2 * scale)).unwrap();
            for y in 0..2 * scale {
                for x in 0..4 * scale {
                    let hit = unsafe { PtInRegion(*region, x, y).as_bool() };
                    assert_eq!(hit, y >= scale && x / scale != 2);
                }
            }
        }
        assert!(silhouette(&image, size(0, 0)).is_err());
    }
}
