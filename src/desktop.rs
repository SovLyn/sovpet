// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::sync::Arc;

use anyhow::Result;
use gpui::{
    App, Context, MouseButton, RenderImage, TitlebarOptions, Window, WindowBackgroundAppearance,
    WindowBounds, WindowKind, WindowOptions, div, img, prelude::*, px, size,
};
use image::{Frame, ImageFormat};

use crate::platform;

const SIDE: i32 = 192;
const SPROUT: &[u8] = include_bytes!("../assets/sprout.png");

struct Pet {
    idle: Arc<RenderImage>,
}

fn load_image(png: &[u8]) -> Result<Arc<RenderImage>> {
    let mut pixels = image::load_from_memory_with_format(png, ImageFormat::Png)?.into_rgba8();
    // GPUI's RenderImage expects BGRA. Decode and convert once, never in render().
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(Arc::new(RenderImage::new([Frame::new(pixels)])))
}

pub fn open(cx: &mut App) -> Result<()> {
    let pet = Pet {
        idle: load_image(SPROUT)?,
    };
    let side = px(SIDE as f32);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(side, side), cx)),
        titlebar: Some(TitlebarOptions {
            title: Some("Sovpet".into()),
            ..Default::default()
        }),
        kind: WindowKind::PopUp,
        window_background: WindowBackgroundAppearance::Transparent,
        is_resizable: false,
        is_minimizable: false,
        focus: false,
        // GPUI 0.2.2 doesn't honor focus=false on Windows. Show only after native setup.
        show: false,
        ..Default::default()
    };
    cx.on_window_closed(|cx| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
    let handle = cx.open_window(options, |window, cx| {
        cx.new(|cx: &mut Context<Pet>| {
            let mut last_size = None;
            cx.observe_window_bounds(window, move |pet, window, _| {
                let size = window
                    .viewport_size()
                    .map(|v| (f32::from(v) * window.scale_factor()).round() as i32);
                if size.width <= 0 || size.height <= 0 || last_size == Some(size) {
                    return;
                }
                last_size = Some(size);
                if let Err(error) = platform::shape::apply(window, &pet.idle, size) {
                    platform::report_error(&format!("Sovpet 窗口轮廓设置失败：{error:#}"));
                    window.remove_window();
                }
            })
            .detach();
            pet
        })
    })?;
    // SetWindowPos delivers WM_SIZE synchronously. Run it outside the GPUI window
    // update so its resize callback can update the viewport and draw the first frame.
    cx.spawn(async move |cx| {
        if let Err(error) = platform::show_pet(handle.into(), cx, SIDE) {
            platform::report_error(&format!("Sovpet 显示失败：{error:#}"));
            let _ = cx.update(|cx| cx.quit());
        }
    })
    .detach();
    Ok(())
}

impl Render for Pet {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        // A hidden Win32 window initially reports CW_USEDEFAULT instead of a size.
        let viewport = window.viewport_size();
        if viewport.width <= px(0.) || viewport.height <= px(0.) {
            return div();
        }
        div()
            .size_full()
            .on_mouse_up(MouseButton::Right, |_, window, _| window.remove_window())
            .child(
                img(self.idle.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_pet_has_transparent_padding_and_an_opaque_center() {
        let image = load_image(SPROUT).unwrap();
        let pixels = image.as_bytes(0).unwrap();
        let width = SIDE as usize * 2;
        assert_eq!(pixels.len(), width * width * 4);
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[((width / 2) * width + width / 2) * 4 + 3], 255);
    }
}
