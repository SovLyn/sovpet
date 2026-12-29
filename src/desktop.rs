// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

mod breath;
#[cfg(test)]
mod manual_lock;
mod motion;

use std::sync::Arc;

use anyhow::Result;
use breath::Breath;
use gpui::{
    App, Context, MouseButton, MouseMoveEvent, Pixels, Point, RenderImage, Task, Timer,
    TitlebarOptions, Window, WindowBackgroundAppearance, WindowBounds, WindowKind, WindowOptions,
    canvas, div, img, prelude::*, px, size,
};
use image::{Frame, RgbaImage};
use motion::{Motion, Pose};

use crate::{
    platform::{
        self, PET_SIDE as SIDE,
        tray::{Command, Tray},
    },
    skin::{Blink, Skin},
};

struct Press {
    grab: Point<Pixels>,
    dragged: bool,
}

impl Press {
    fn motion(&mut self, position: Point<Pixels>) -> bool {
        // Client coordinates move with the window: always keep the grab point fixed.
        let delta = position - self.grab;
        self.dragged |= f32::from(delta.x).hypot(f32::from(delta.y)) >= 4.0;
        self.dragged
    }
}

struct Pet {
    idle: Arc<RenderImage>,
    happy: Option<Arc<RenderImage>>,
    drag: Option<Arc<RenderImage>>,
    blink: Option<Blink<Arc<RenderImage>>>,
    breath: Option<Breath>,
    press: Option<Press>,
    motion: Motion,
    timer: Option<Task<()>>,
    tray: Tray,
}

impl Pet {
    fn mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = &mut self.press else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.end_press(None, cx);
            return;
        }
        if !press.motion(event.position) {
            return;
        }
        if let Err(error) = platform::move_pet(window, cx, press.grab, event.position, false) {
            self.end_press(None, cx);
            eprintln!("Could not move Sovpet: {error:#}");
        } else if self.motion.pose != Pose::Dragging {
            self.set_pose(Pose::Dragging, cx);
        }
    }

    fn mouse_up(
        &mut self,
        event: &gpui::MouseUpEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(press) = &self.press
            && press.dragged
            && let Err(error) = platform::move_pet(window, cx, press.grab, event.position, true)
        {
            eprintln!("Could not drop Sovpet: {error:#}");
        }
        self.end_press(Some(event.position), cx);
    }

    fn end_press(&mut self, release: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let Some(mut press) = self.press.take() else {
            return;
        };
        if self.motion.pose == Pose::Dragging {
            // A completed drop blinks once. Cancellation just resets the pose.
            let blink = release.is_some() && self.blink.is_some();
            self.set_pose(if blink { Pose::Closing } else { Pose::Idle }, cx);
        } else if let Some(position) = release
            && !press.motion(position)
            && self.happy.is_some()
        {
            self.set_pose(Pose::Happy, cx);
        }
    }

    fn watch_desktop(window: &Window, cx: &mut Context<Self>) -> Result<()> {
        use platform::session::Event;
        let events = platform::session::watch(window)?;
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            while let Ok(event) = events.recv().await {
                let Ok(recover) = this.update(cx, |pet, cx| match event {
                    Event::Unlocked(unlocked) => {
                        if pet.motion.unlocked != unlocked {
                            pet.motion.unlocked = unlocked;
                            pet.reset_motion(cx);
                        }
                        None
                    }
                    // The active drag owns the anchor and may straddle the seam.
                    Event::DpiChanged if pet.press.as_ref().is_some_and(|p| p.dragged) => None,
                    Event::DpiChanged | Event::DisplayChanged => {
                        pet.end_press(None, cx);
                        Some(pet.motion.visible)
                    }
                }) else {
                    break;
                };
                if let Some(visible) = recover
                    && let Err(error) = platform::sync_display(handle, cx, visible)
                {
                    eprintln!("Sovpet 工作区恢复失败：{error:#}");
                }
            }
        })
        .detach();
        Ok(())
    }

    fn reset_motion(&mut self, cx: &mut Context<Self>) {
        self.press = None;
        self.set_pose(Pose::Idle, cx);
    }

    fn set_pose(&mut self, pose: Pose, cx: &mut Context<Self>) {
        let step = self.blink.as_ref().map(|b| b.frame_time);
        // Replacing this single task cancels an interrupted blink or reaction.
        let next = self.motion.enter(pose, step, self.breath.is_some());
        self.timer = next.map(|(delay, next)| {
            cx.spawn(async move |this, cx| {
                Timer::after(delay).await;
                let _ = this.update(cx, |pet, cx| pet.set_pose(next, cx));
            })
        });
        if self.motion.visible && self.motion.unlocked {
            cx.notify();
        }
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
        breath: skin.breathe.then(|| Breath::from_idle(&skin.idle)),
        idle: render_image(skin.idle),
        happy: skin.happy.map(render_image),
        drag: skin.drag.map(render_image),
        blink: skin.blink.map(|blink| Blink {
            half: render_image(blink.half),
            closed: render_image(blink.closed),
            frame_time: blink.frame_time,
        }),
        press: None,
        motion: Motion::default(),
        timer: None,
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
            if let Err(error) = Pet::watch_desktop(window, cx) {
                eprintln!("Sovpet 无法监听显示器和锁屏变化，已暂停动画：{error:#}");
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
        if let Err(error) = platform::show_pet(handle.into(), cx) {
            platform::report_error(&format!("Sovpet 显示失败：{error:#}"));
            let _ = cx.update(|cx| cx.quit());
            return;
        }
        let _ = handle.update(cx, |pet, _, cx| {
            pet.motion.visible = true;
            pet.reset_motion(cx);
        });
        while let Ok(command) = events.recv().await {
            // The tray reflects the user's intent, not a native show flag that
            // Windows or the framework may change while replacing a display.
            let visible = match command {
                Command::Quit => {
                    let _ = handle.update(cx, |_, window, _| window.remove_window());
                    break;
                }
                Command::Hide => false,
                Command::Toggle => {
                    let Ok(previous) = handle.read_with(cx, |pet, _| pet.motion.visible) else {
                        break;
                    };
                    !previous
                }
            };
            match platform::set_visible(handle.into(), cx, visible) {
                Ok(()) => {
                    if handle
                        .update(cx, |pet, _, cx| {
                            pet.motion.visible = visible;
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
        let image = match self.motion.pose {
            Pose::Rising | Pose::Falling => self.breath.as_ref().map(|b| &b.middle),
            Pose::LeanLeft => self.breath.as_ref().map(|b| &b.left),
            Pose::LeanRight => self.breath.as_ref().map(|b| &b.right),
            Pose::Closing | Pose::Opening => self.blink.as_ref().map(|b| &b.half),
            Pose::Closed => self.blink.as_ref().map(|b| &b.closed),
            Pose::Happy => self.happy.as_ref(),
            Pose::Dragging => self.drag.as_ref(),
            Pose::Idle | Pose::Rest => None,
        }
        .unwrap_or(&self.idle);
        let mouse_move = cx.listener(Self::mouse_move);
        div()
            .size_full()
            .cursor_pointer()
            // GPUI captures the mouse on button down, but div.on_mouse_move
            // filters out captured moves that have left the old hitbox.
            .child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, _| {
                        window.on_mouse_event(move |event, phase, window, cx| {
                            if phase.bubble() {
                                mouse_move(event, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|pet, event: &gpui::MouseDownEvent, _, cx| {
                    pet.end_press(None, cx);
                    pet.press = Some(Press {
                        grab: event.position,
                        dragged: false,
                    });
                }),
            )
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pet, event, window, cx| {
                    if pet.press.as_ref().is_some_and(|p| p.dragged) {
                        pet.mouse_up(event, window, cx);
                    } else {
                        pet.end_press(None, cx);
                    }
                }),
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
        assert!(!press.motion(gpui::point(px(51.), px(58.))));
        assert!(press.motion(gpui::point(px(50.), px(56.))));
        assert!(press.motion(grab));
    }

    #[test]
    #[ignore = "opens a real GPUI pet; requires an unlocked desktop and Explorer tray"]
    fn blink_then_hide_on_the_gpui_event_loop() {
        use std::{cell::RefCell, rc::Rc, time::Duration};
        let observed = Rc::new(RefCell::new(Vec::new()));
        let poses = observed.clone();
        let outcome = Rc::new(std::cell::Cell::new(None));
        let result = outcome.clone();
        gpui::Application::new().run(move |cx| {
            // This is a real window. Isolate the idle sequence from any click
            // during the observation period, which would preempt the blink.
            let mut skin = Skin::embedded().unwrap();
            skin.happy = None;
            open(cx, skin).unwrap();
            let handle = cx
                .windows()
                .into_iter()
                .find_map(|w| w.downcast::<Pet>())
                .unwrap();
            cx.observe(&handle.entity(cx).unwrap(), move |entity, cx| {
                let pet = entity.read(cx);
                let mut poses = poses.borrow_mut();
                if !poses.ends_with(&[Pose::Opening, Pose::Idle])
                    && poses.last() != Some(&pet.motion.pose)
                {
                    poses.push(pet.motion.pose);
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                Timer::after(Duration::from_secs(5)).await;
                let check: Result<()> = async {
                    if std::env::var("SOVPET_VERIFY_LOCK").as_deref() == Ok("1") {
                        manual_lock::observe_lock_cycle(handle, cx).await?;
                    }
                    handle.read_with(cx, |pet, _| pet.tray.hide_pet())?;
                    Timer::after(Duration::from_secs(1)).await;
                    anyhow::ensure!(
                        handle
                            .read_with(cx, |pet, _| !pet.motion.visible && pet.timer.is_none())?,
                        "隐藏后仍有动画任务"
                    );
                    Ok(())
                }
                .await;
                result.set(Some(check));
                let _ = handle.update(cx, |_, window, _| window.remove_window());
            })
            .detach();
        });
        assert_eq!(
            observed.borrow().as_slice(),
            &[
                Pose::Idle,
                Pose::Rising,
                Pose::LeanLeft,
                Pose::Falling,
                Pose::Rest,
                Pose::Closing,
                Pose::Closed,
                Pose::Opening,
                Pose::Idle
            ]
        );
        outcome.take().expect("桌宠提前退出").unwrap();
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
