// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Place the small GPUI chat windows without changing the pet's hit region.

use anyhow::Result;
use gpui::{AnyWindowHandle, AsyncApp};
use windows::Win32::{
    Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, HWND_TOPMOST, MA_NOACTIVATE, SWP_FRAMECHANGED,
            SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SWP_SHOWWINDOW, SetForegroundWindow,
            SetWindowPos, WM_DISPLAYCHANGE, WM_MOUSEACTIVATE, WM_NCDESTROY, WS_EX_NOACTIVATE,
            WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

use super::{fit, hwnd, set_style, window_dpi, window_rect, work_area};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Composer,
    Reply,
}

impl Kind {
    pub(crate) fn size(self) -> (i32, i32) {
        match self {
            Self::Composer => (360, 124),
            Self::Reply => (280, 86),
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Pane {
    pub(crate) window: AnyWindowHandle,
    pub(crate) kind: Kind,
}

impl Pane {
    pub(crate) fn show(self, pet: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
        let native = self.window.update(cx, |_, window, _| hwnd(window))??;
        let extended = unsafe { GetWindowLongW(native, GWL_EXSTYLE) } as u32;
        let no_activate = self.kind == Kind::Reply;
        set_style(native, GWL_STYLE, WS_POPUP.0)?;
        set_style(
            native,
            GWL_EXSTYLE,
            extended | WS_EX_TOOLWINDOW.0 | if no_activate { WS_EX_NOACTIVATE.0 } else { 0 },
        )?;
        unsafe { SetWindowSubclass(native, Some(on_message), 1, usize::from(no_activate)).ok()? };
        self.position(native, pet, cx, true)?;
        if !no_activate {
            // This is called only after an explicit click. GPUI 0.2.2's
            // activate_window injects a global Alt keystroke; don't use it.
            // If Windows denies activation, clicking the composer still focuses it.
            let _ = unsafe { SetForegroundWindow(native) };
        }
        Ok(())
    }

    pub(crate) fn focus_composer(self, cx: &mut AsyncApp) -> Result<()> {
        debug_assert!(self.kind == Kind::Composer);
        let native = self.window.update(cx, |_, window, _| hwnd(window))??;
        let _ = unsafe { SetForegroundWindow(native) };
        Ok(())
    }

    pub(crate) fn follow(self, pet: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
        let Ok(native) = self.window.update(cx, |_, window, _| hwnd(window)) else {
            return Ok(()); // The user may close the pane before a queued drop.
        };
        self.position(native?, pet, cx, false)
    }

    fn position(
        self,
        native: HWND,
        pet: AnyWindowHandle,
        cx: &mut AsyncApp,
        show: bool,
    ) -> Result<()> {
        let pet = pet.update(cx, |_, window, _| hwnd(window))??;
        let work = work_area(unsafe { MonitorFromWindow(pet, MONITOR_DEFAULTTONEAREST) })?;
        let dpi = window_dpi(pet)?;
        let pos = anchored_rect(window_rect(pet)?, work, self.kind.size(), dpi);
        let flags = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        let (above, flags) = if show {
            (
                Some(HWND_TOPMOST),
                flags | SWP_FRAMECHANGED | SWP_SHOWWINDOW,
            )
        } else {
            if window_rect(native)? == pos {
                return Ok(());
            }
            (None, flags | SWP_NOZORDER)
        };
        // The first move to another monitor can synchronously trigger GPUI's
        // DPI handler, which applies Windows' suggested rect. Reapply our fit.
        for _ in 0..2 {
            unsafe {
                SetWindowPos(
                    native,
                    above,
                    pos.left,
                    pos.top,
                    pos.right - pos.left,
                    pos.bottom - pos.top,
                    flags,
                )?;
            }
            if window_rect(native)? == pos {
                break;
            }
        }
        self.window.update(cx, |_, window, _| window.refresh())?;
        Ok(())
    }
}

fn anchored_rect(pet: RECT, work: RECT, (width, height): (i32, i32), dpi: i32) -> RECT {
    let physical = |logical: i32| (logical * dpi + 48) / 96;
    let width = physical(width).min(work.right - work.left);
    let height = physical(height).min(work.bottom - work.top);
    let gap = physical(8);
    let x = pet.left + (pet.right - pet.left - width) / 2;
    let above = pet.top - gap - height;
    let below = pet.bottom + gap;
    let left = pet.left - gap - width;
    let right = pet.right + gap;
    let y = pet.top + (pet.bottom - pet.top - height) / 2;
    let (x, y) = if above >= work.top {
        (x, above)
    } else if below + height <= work.bottom {
        (x, below)
    } else if left >= work.left {
        (left, y)
    } else if right + width <= work.right {
        (right, y)
    } else {
        (x, above)
    };
    let left = fit(x, width, work.left, work.right);
    let top = fit(y, height, work.top, work.bottom);
    RECT {
        left,
        top,
        right: left + width,
        bottom: top + height,
    }
}

unsafe extern "system" fn on_message(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    no_activate: usize,
) -> LRESULT {
    match message {
        // The pet's display listener repositions both windows. Suppress GPUI's
        // ShowWindow(SW_SHOWNORMAL) path, which may activate a moved popup.
        WM_DISPLAYCHANGE => return LRESULT(0),
        WM_MOUSEACTIVATE if no_activate != 0 => return LRESULT(MA_NOACTIVATE as isize),
        WM_NCDESTROY => unsafe {
            let _ = RemoveWindowSubclass(window, Some(on_message), id);
        },
        _ => {}
    }
    unsafe { DefSubclassProc(window, message, wparam, lparam) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }

    #[test]
    fn prefers_above_then_below_and_stays_inside_a_negative_monitor() {
        let work = rect(-1920, -300, 0, 780);
        let size = Kind::Composer.size();
        assert_eq!(
            anchored_rect(rect(-300, 480, -12, 768), work, size, 144),
            rect(-540, 282, 0, 468)
        );
        assert_eq!(
            anchored_rect(rect(-1920, -300, -1632, -12), work, size, 144),
            rect(-1920, 0, -1380, 186)
        );
    }

    #[test]
    fn uses_side_space_or_fits_small_work_areas() {
        let work = rect(0, 0, 600, 200);
        assert_eq!(
            anchored_rect(rect(400, 20, 592, 212), work, Kind::Reply.size(), 96),
            rect(112, 73, 392, 159)
        );
        let work = rect(800, 15, 950, 150);
        assert_eq!(anchored_rect(work, work, Kind::Composer.size(), 144), work);
    }
}
