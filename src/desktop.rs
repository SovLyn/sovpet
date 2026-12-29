// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::{sync::Arc, time::Duration};

use anyhow::Result;
use gpui::{
    App, Context, MouseButton, MouseMoveEvent, Pixels, Point, RenderImage, Task, Timer,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    div, img, prelude::*, px, size,
};
use image::{Frame, RgbaImage};

use crate::{
    platform::{
        self,
        tray::{Command, Tray},
    },
    skin::Skin,
};

const SIDE: i32 = 192;

struct Press {
    grab: Point<Pixels>,
    dragged: bool,
}

impl Press {
    fn motion(&mut self, position: Point<Pixels>) -> Option<Point<Pixels>> {
        // Client coordinates move with the window: always keep the grab point fixed.
        let delta = position - self.grab;
        self.dragged |= f32::from(delta.x).hypot(f32::from(delta.y)) >= 4.0;
        self.dragged.then_some(delta)
    }
}

struct Pet {
    idle: Arc<RenderImage>,
    happy: Option<Arc<RenderImage>>,
    press: Option<Press>,
    visible: bool,
    unlocked: bool,
    reaction: Option<Task<()>>,
    tray: Tray,
}

impl Pet {
    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.press = None;
            return;
        }
        if let Some(press) = &mut self.press
            && let Some(delta) = press.motion(event.position)
            && let Err(error) = platform::move_pet(window, cx, delta, event.position)
        {
            self.press = None;
            eprintln!("Could not move Sovpet: {error:#}");
        }
    }

    fn watch_session(window: &Window, cx: &mut Context<Self>) -> Result<()> {
        let states = platform::session::watch(window)?;
        cx.spawn(async move |this, cx| {
            while let Ok(unlocked) = states.recv().await {
                let updated = this.update(cx, |pet, cx| {
                    if pet.unlocked != unlocked {
                        pet.unlocked = unlocked;
                        pet.reset_motion(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Ok(())
    }

    fn reset_motion(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        self.reaction = None;
        if self.visible && self.unlocked {
            cx.notify();
        }
    }

    fn react(&mut self, cx: &mut Context<Self>) {
        if !self.visible || !self.unlocked || self.happy.is_none() {
            return;
        }
        // Replacing the task cancels the previous timeout. No idle animation loop.
        self.reaction = Some(cx.spawn(async |this, cx| {
            Timer::after(Duration::from_millis(900)).await;
            let _ = this.update(cx, |pet, cx| {
                pet.reaction = None;
                cx.notify();
            });
        }));
        cx.notify();
    }
}

fn render_image(mut pixels: RgbaImage) -> Arc<RenderImage> {
    // GPUI's RenderImage expects BGRA. Decode and convert once, never in render().
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new([Frame::new(pixels)]))
}

pub fn open(cx: &mut App, skin: Skin) -> Result<()> {
    let (tray, events) = Tray::install(&skin.idle)?;
    let pet = Pet {
        tray,
        idle: render_image(skin.idle),
        happy: skin.happy.map(render_image),
        press: None,
        visible: false,
        unlocked: false,
        reaction: None,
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
            if let Err(error) = Pet::watch_session(window, cx) {
                eprintln!("Sovpet 无法监听锁屏，已暂停动画：{error:#}");
            }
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
            return;
        }
        let _ = handle.update(cx, |pet, _, cx| {
            pet.visible = true;
            pet.reset_motion(cx);
        });
        while let Ok(command) = events.recv().await {
            if matches!(command, Command::Quit) {
                let _ = handle.update(cx, |_, window, _| window.remove_window());
                break;
            }
            match platform::change_visibility(handle.into(), cx, command) {
                Ok(visible) => {
                    if handle
                        .update(cx, |pet, _, cx| {
                            pet.visible = visible;
                            pet.reset_motion(cx);
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(error) => platform::report_error(&format!("Sovpet 显示切换失败：{error:#}")),
            }
        }
    })
    .detach();
    Ok(())
}

impl Render for Pet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A hidden Win32 window initially reports CW_USEDEFAULT instead of a size.
        let viewport = window.viewport_size();
        if viewport.width <= px(0.) || viewport.height <= px(0.) {
            return div();
        }
        let image = self
            .reaction
            .as_ref()
            .and(self.happy.as_ref())
            .unwrap_or(&self.idle);
        div()
            .size_full()
            .cursor_pointer()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pet, event: &gpui::MouseDownEvent, _, _| {
                    pet.press = Some(Press {
                        grab: event.position,
                        dragged: false,
                    });
                }),
            )
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pet, event: &gpui::MouseUpEvent, _, cx| {
                    if let Some(mut press) = pet.press.take()
                        && press.motion(event.position).is_none()
                    {
                        pet.react(cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pet, _, _, _| pet.press = None),
            )
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|pet, _, _, _| pet.tray.hide_pet()),
            )
            .child(
                img(image.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Fill),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_never_becomes_a_click_when_the_pet_catches_up() {
        let grab = gpui::point(px(50.), px(60.));
        let mut press = Press {
            grab,
            dragged: false,
        };
        assert_eq!(press.motion(gpui::point(px(51.), px(58.))), None);
        assert_eq!(
            press.motion(gpui::point(px(50.), px(56.))),
            Some(gpui::point(px(0.), px(-4.)))
        );
        assert!(press.motion(grab).is_some());
    }

    #[test]
    fn expressions_share_one_hit_region() {
        let skin = Skin::embedded().unwrap();
        let idle = render_image(skin.idle);
        let happy = render_image(skin.happy.unwrap());
        assert_eq!(idle.size(0), happy.size(0));
        let a = idle.as_bytes(0).unwrap();
        let b = happy.as_bytes(0).unwrap();
        assert!(
            a.chunks_exact(4)
                .zip(b.chunks_exact(4))
                .all(|(x, y)| x[3] == y[3])
        );
        assert!(a != b);
    }

    #[test]
    fn embedded_pet_has_transparent_padding_and_an_opaque_center() {
        let image = render_image(Skin::embedded().unwrap().idle);
        let pixels = image.as_bytes(0).unwrap();
        let width = SIDE as usize * 2;
        assert_eq!(pixels.len(), width * width * 4);
        assert_eq!(pixels[3], 0);
        assert_eq!(pixels[((width / 2) * width + width / 2) * 4 + 3], 255);
    }
}
