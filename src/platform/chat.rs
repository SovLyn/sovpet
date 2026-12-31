// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Place the small GPUI chat windows without changing the pet's hit region.

use anyhow::{Result, ensure};
use gpui::{AnyWindowHandle, AsyncApp};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{
            CreateRoundRectRgn, MONITOR_DEFAULTTONEAREST, MonitorFromWindow, SetWindowRgn,
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                GWL_EXSTYLE, GWL_STYLE, GetForegroundWindow, GetWindowLongW, HWND_TOPMOST,
                SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SWP_NOZORDER, SWP_SHOWWINDOW,
                SetForegroundWindow, SetWindowPos, WM_DISPLAYCHANGE, WM_NCDESTROY,
                WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
            },
        },
    },
    core::Owned,
};

use super::{fit, hwnd, set_style, window_dpi, window_rect, work_area};

pub(crate) const CHAT_RADIUS: i32 = 12;
pub(crate) const CHAT_LINE_HEIGHT: i32 = 22;
pub(crate) const COMPOSER_MAX_ROWS: usize = 3;
pub(crate) const PREVIEW_HEIGHT: i32 = 148;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Composer { rows: usize },
    Preview { rows: usize },
    Aside,
    Reminder,
    Reply,
    ExpandedReply { rows: usize },
}

impl Kind {
    pub(crate) fn is_composer(self) -> bool {
        matches!(self, Self::Composer { .. } | Self::Preview { .. })
    }

    pub(crate) fn passive(self) -> bool {
        matches!(self, Self::Aside | Self::Reminder)
    }

    pub(crate) fn size(self) -> (i32, i32) {
        match self {
            Self::Composer { rows } => {
                let extra = rows.clamp(1, COMPOSER_MAX_ROWS) as i32 - 1;
                (300, 46 + extra * CHAT_LINE_HEIGHT)
            }
            Self::Preview { rows } => {
                let (width, height) = Self::Composer { rows }.size();
                (width, height + PREVIEW_HEIGHT)
            }
            Self::Aside | Self::Reminder => (300, 44),
            Self::Reply => (200, 44),
            Self::ExpandedReply { rows } => {
                (300, 44 + (rows.clamp(1, 5) as i32 - 1) * CHAT_LINE_HEIGHT)
            }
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
        debug_assert!(self.kind.is_composer() || self.kind.passive());
        let native = self.window.update(cx, |_, window, _| hwnd(window))??;
        let mut extended =
            unsafe { GetWindowLongW(native, GWL_EXSTYLE) } as u32 | WS_EX_TOOLWINDOW.0;
        if self.kind.passive() {
            extended |= WS_EX_NOACTIVATE.0;
        }
        set_style(native, GWL_STYLE, WS_POPUP.0)?;
        set_style(native, GWL_EXSTYLE, extended)?;
        unsafe { SetWindowSubclass(native, Some(on_message), 1, 0).ok()? };
        self.reveal(pet, cx, !self.kind.passive())
    }

    pub(crate) fn reveal(self, pet: AnyWindowHandle, cx: &mut AsyncApp, focus: bool) -> Result<()> {
        let native = self.window.update(cx, |_, window, _| hwnd(window))??;
        self.position(native, pet, cx, true)?;
        if focus {
            // GPUI 0.2.2's activate_window injects a global Alt keystroke; don't use it.
            // If Windows denies activation, clicking the composer still focuses it.
            let _ = unsafe { SetForegroundWindow(native) };
        }
        Ok(())
    }

    pub(crate) fn focus_composer(self, cx: &mut AsyncApp) -> Result<()> {
        debug_assert!(self.kind.is_composer());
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
            (None, flags | SWP_NOZORDER)
        };
        // The first move to another monitor can synchronously trigger GPUI's
        // DPI handler, which applies Windows' suggested rect. Reapply our fit.
        for attempt in 0..2 {
            if (!show || attempt != 0) && window_rect(native)? == pos {
                break;
            }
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
        }
        // Neither surface should intercept clicks in its transparent corners.
        round_pane(native)?;
        self.window.update(cx, |_, window, _| window.refresh())?;
        Ok(())
    }
}

// WM_ACTIVATE is forwarded asynchronously by GPUI. Immediately after showing a
// previously hidden composer its GPUI activation flag may still be false.
pub(crate) fn is_foreground(window: &gpui::Window) -> bool {
    hwnd(window).is_ok_and(|native| native == unsafe { GetForegroundWindow() })
}

fn round_pane(hwnd: HWND) -> Result<()> {
    let rect = window_rect(hwnd)?;
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    let diameter = ((2 * CHAT_RADIUS * window_dpi(hwnd)? + 48) / 96)
        .min(width)
        .min(height);
    let region = unsafe { CreateRoundRectRgn(0, 0, width, height, diameter, diameter) };
    ensure!(!region.is_invalid(), "CreateRoundRectRgn failed");
    let region = unsafe { Owned::new(region) };
    ensure!(
        unsafe { SetWindowRgn(hwnd, Some(*region), true) } != 0,
        "SetWindowRgn failed"
    );
    // Windows owns the region once installed.
    std::mem::forget(region);
    Ok(())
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
    _data: usize,
) -> LRESULT {
    match message {
        // The pet's display listener repositions both windows. Suppress GPUI's
        // ShowWindow(SW_SHOWNORMAL) path, which may activate a moved popup.
        WM_DISPLAYCHANGE => return LRESULT(0),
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
        let size = Kind::Composer { rows: 1 }.size();
        assert_eq!(
            anchored_rect(rect(-300, 480, -12, 768), work, size, 144),
            rect(-450, 399, 0, 468)
        );
        assert_eq!(
            anchored_rect(rect(-1920, -300, -1632, -12), work, size, 144),
            rect(-1920, 0, -1470, 69)
        );
    }

    #[test]
    fn uses_side_space_or_fits_small_work_areas() {
        let work = rect(0, 0, 600, 200);
        assert_eq!(
            anchored_rect(rect(400, 20, 592, 212), work, Kind::Reply.size(), 96),
            rect(192, 94, 392, 138)
        );
        let work = rect(800, 15, 950, 150);
        assert_eq!(
            anchored_rect(work, work, Kind::Composer { rows: 3 }.size(), 144),
            work
        );
    }

    #[test]
    fn long_replies_are_limited_to_five_visible_rows() {
        assert_eq!(Kind::Reply.size(), (200, 44));
        for (rows, height) in [(1, 44), (2, 66), (5, 132), (100, 132)] {
            assert_eq!(Kind::ExpandedReply { rows }.size(), (300, height));
        }
    }

    #[test]
    fn composer_grows_by_one_row_up_to_three() {
        for (rows, height) in [(0, 46), (1, 46), (2, 68), (3, 90), (4, 90)] {
            assert_eq!(Kind::Composer { rows }.size(), (300, height));
            assert_eq!(
                Kind::Preview { rows }.size(),
                (300, height + PREVIEW_HEIGHT)
            );
            assert!(Kind::Preview { rows }.is_composer());
        }
    }
}
