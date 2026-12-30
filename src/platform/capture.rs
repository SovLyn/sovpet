// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Copy just the selected rectangle, once, before restoring the chat windows.

mod selection;

use anyhow::{Result, ensure};
use image::RgbaImage;
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, GdiFlush, GetDC, HDC, ReleaseDC, SRCCOPY,
            SelectObject,
        },
    },
    core::Owned,
};

pub(crate) use selection::{Picker, Selection};

// Bound peak allocations before asking GDI to allocate even a single bitmap.
fn dimensions(rect: RECT) -> Option<(i32, i32)> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    ((1..=8192).contains(&width) && (1..=8192).contains(&height) && width * height <= 4096 * 2304)
        .then_some((width, height))
}

impl Picker {
    pub(crate) fn capture(&self, selection: Selection) -> Result<RgbaImage> {
        let rect = selection.rect;
        self.clear_overlay(&selection)?;
        ensure!(super::session::is_unlocked() && self.is_active());
        let screen = unsafe { GetDC(None) };
        ensure!(!screen.is_invalid());
        let result = copy_region(screen, rect);
        unsafe { ReleaseDC(None, screen) };
        result
    }
}

fn copy_region(screen: HDC, rect: RECT) -> Result<RgbaImage> {
    let (width, height) = dimensions(rect).ok_or_else(|| anyhow::anyhow!("invalid size"))?;
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down, 32 bpp makes each row DWORD-aligned
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    unsafe {
        let bitmap = Owned::new(CreateDIBSection(
            Some(screen),
            &info,
            DIB_RGB_COLORS,
            &mut bits,
            None,
            0,
        )?);
        ensure!(!bits.is_null());
        // Initialize even unused padding/alpha bytes before reading the DIB as a slice.
        let len = (width * height * 4) as usize;
        bits.cast::<u8>().write_bytes(0, len);
        let memory = CreateCompatibleDC(Some(screen));
        ensure!(!memory.is_invalid());
        let old = SelectObject(memory, (*bitmap).into());
        let copied = !old.is_invalid()
            && BitBlt(
                memory,
                0,
                0,
                width,
                height,
                Some(screen),
                rect.left,
                rect.top,
                SRCCOPY | CAPTUREBLT,
            )
            .is_ok()
            && GdiFlush().as_bool();
        if !old.is_invalid() {
            SelectObject(memory, old);
        }
        let _ = DeleteDC(memory);
        ensure!(copied);
        // The DIB remains owned until its entire initialized pixel region is copied.
        let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), len);
        rgba(width as u32, height as u32, pixels.to_vec())
    }
}

fn rgba(width: u32, height: u32, mut bgrx: Vec<u8>) -> Result<RgbaImage> {
    for pixel in bgrx.chunks_exact_mut(4) {
        pixel.swap(0, 2);
        pixel[3] = 255; // the fourth byte in a BI_RGB DIB isn't alpha
    }
    RgbaImage::from_raw(width, height, bgrx).ok_or_else(|| anyhow::anyhow!("invalid bitmap"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_empty_overflowing_or_excessive_regions_before_allocation() {
        let size = |right, bottom| {
            dimensions(RECT {
                right,
                bottom,
                ..Default::default()
            })
        };
        assert_eq!(size(3840, 2160), Some((3840, 2160)));
        assert_eq!(size(8192, 100), Some((8192, 100)));
        assert_eq!(size(8193, 100), None);
        assert_eq!(size(8192, 8192), None);
        assert_eq!(size(0, 120), None);
        assert_eq!(
            dimensions(RECT {
                left: i32::MIN,
                right: i32::MAX,
                bottom: 10,
                top: 0
            }),
            None
        );
    }

    #[test]
    fn gdi_copies_only_the_requested_part_of_a_synthetic_memory_bitmap() {
        use windows::Win32::{
            Foundation::COLORREF,
            Graphics::Gdi::{CreateBitmap, SetPixelV},
        };
        // A private memory DC containing a known pattern, not GetDC(NULL).
        let copied = unsafe {
            let src = CreateCompatibleDC(None);
            assert!(!src.is_invalid());
            let bitmap = Owned::new(CreateBitmap(6, 5, 1, 32, None));
            let old = SelectObject(src, (*bitmap).into());
            assert!(!old.is_invalid());
            for y in 0..5 {
                for x in 0..6 {
                    SetPixelV(src, x, y, COLORREF((x | (y << 8)) as u32))
                        .ok()
                        .unwrap();
                }
            }
            let rect = RECT {
                left: 2,
                top: 1,
                right: 5,
                bottom: 3,
            };
            let result = copy_region(src, rect);
            SelectObject(src, old);
            DeleteDC(src).ok().unwrap();
            result.unwrap()
        };
        assert_eq!(copied.dimensions(), (3, 2));
        for (x, y, pixel) in copied.enumerate_pixels() {
            assert_eq!(pixel.0, [x as u8 + 2, y as u8 + 1, 0, 255]);
        }
    }

    #[test]
    fn synthetic_dib_uses_opaque_rgb_in_row_order() {
        let pixels = rgba(1, 2, vec![1, 2, 3, 0, 5, 6, 7, 12]).unwrap();
        assert_eq!(pixels.as_raw(), &[3, 2, 1, 255, 7, 6, 5, 255]);
    }
}
