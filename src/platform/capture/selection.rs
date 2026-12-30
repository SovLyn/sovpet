// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Temporary, live dimmer on the GPUI thread. No screen pixels are read here.

use std::cell::Cell;

use anyhow::{Result, ensure};
use async_channel::{Receiver, Sender};
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BLACK_BRUSH, BeginPaint, ClientToScreen, DT_CENTER, DT_SINGLELINE, DT_VCENTER,
            DrawTextW, EndPaint, FillRect, FrameRect, GetStockObject, HBRUSH, InvalidateRect,
            MONITOR_DEFAULTTONULL, MonitorFromPoint, PAINTSTRUCT, ScreenToClient, SetBkMode,
            SetTextColor, TRANSPARENT, WHITE_BRUSH,
        },
        UI::{
            Input::KeyboardAndMouse::{
                GetCapture, GetFocus, ReleaseCapture, SetCapture, SetFocus, VK_ESCAPE,
            },
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, GetClientRect, GetForegroundWindow,
                GetSystemMetrics, HTCLIENT, HWND_TOPMOST, IDC_CROSS, LWA_ALPHA, LoadCursorW,
                SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN,
                SWP_SHOWWINDOW, SetCursor, SetForegroundWindow, SetLayeredWindowAttributes,
                SetWindowPos, WA_INACTIVE, WM_ACTIVATE, WM_CANCELMODE, WM_CAPTURECHANGED, WM_CLOSE,
                WM_DISPLAYCHANGE, WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP,
                WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONDOWN, WM_SETCURSOR, WS_EX_LAYERED,
                WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::w,
};

use crate::platform::monitor_info;

#[derive(Clone, Copy)]
pub(crate) struct Selection {
    pub(super) rect: RECT,
    pub(super) monitor: RECT,
}

fn monitor_at(pt: POINT) -> Result<RECT> {
    Ok(monitor_info(unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONULL) })?.rcMonitor)
}

#[derive(Clone, Copy)]
struct Drag {
    start: POINT,
    monitor: RECT,
}

impl Drag {
    fn select(self, pt: POINT) -> Option<Selection> {
        let Self { start, monitor } = self;
        let x = pt.x.clamp(monitor.left, monitor.right);
        let y = pt.y.clamp(monitor.top, monitor.bottom);
        let rect = RECT {
            left: x.min(start.x),
            top: y.min(start.y),
            right: x.max(start.x),
            bottom: y.max(start.y),
        };
        (rect.left < rect.right && rect.top < rect.bottom).then_some(Selection { rect, monitor })
    }
}

struct State {
    drag: Cell<Option<Drag>>,
    outline: Cell<Option<RECT>>,
    result: Sender<Option<Selection>>,
}

impl State {
    fn finish(&self, value: Option<Selection>) {
        // Only the first terminal message counts, including nested capture loss.
        let _ = self.result.try_send(value);
        self.result.close();
    }
}

pub(crate) struct Picker {
    hwnd: HWND,
    // Stable address for the subclass. No GPUI calls or mutable borrows across Win32 calls.
    state: Box<State>,
}

impl Picker {
    pub(crate) fn open() -> Result<(Self, Receiver<Option<Selection>>)> {
        let (tx, rx) = async_channel::bounded(1);
        unsafe {
            let left = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let top = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let width = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let height = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            // WM_MOUSE* carries signed 16-bit client coordinates.
            ensure!((1..=32767).contains(&width) && (1..=32767).contains(&height));
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                w!("STATIC"),
                w!("Sovpet · 框选截图"),
                WS_POPUP,
                left,
                top,
                width,
                height,
                None,
                None,
                None,
                None,
            )?;
            let picker = Self {
                hwnd,
                state: Box::new(State {
                    drag: Cell::new(None),
                    outline: Cell::new(None),
                    result: tx,
                }),
            };
            let data = std::ptr::from_ref(&*picker.state) as usize;
            SetWindowSubclass(hwnd, Some(on_message), 1, data).ok()?;
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 100, LWA_ALPHA)?;
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                left,
                top,
                width,
                height,
                SWP_SHOWWINDOW,
            )?;
            let _ = SetForegroundWindow(hwnd);
            ensure!(GetForegroundWindow() == hwnd);
            let _ = SetFocus(Some(hwnd));
            ensure!(GetFocus() == hwnd);
            Ok((picker, rx))
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    pub(super) fn clear_overlay(&self, selected: &Selection) -> Result<()> {
        let rect = selected.rect;
        ensure!(
            monitor_at(POINT {
                x: rect.left,
                y: rect.top
            })? == selected.monitor
        );
        unsafe {
            ensure!(GetForegroundWindow() == self.hwnd);
            // Don't activate another window or change the scene just before the copy.
            SetLayeredWindowAttributes(self.hwnd, COLORREF(0), 0, LWA_ALPHA)?;
            windows::Win32::Graphics::Dwm::DwmFlush()?;
            ensure!(GetForegroundWindow() == self.hwnd);
        }
        Ok(())
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe {
            let _ = RemoveWindowSubclass(self.hwnd, Some(on_message), 1);
            if GetCapture() == self.hwnd {
                let _ = ReleaseCapture();
            }
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn screen_point(hwnd: HWND, param: LPARAM) -> Option<POINT> {
    let mut point = POINT {
        x: param.0 as i16 as i32,
        y: (param.0 >> 16) as i16 as i32,
    };
    unsafe { ClientToScreen(hwnd, &mut point) }
        .as_bool()
        .then_some(point)
}

unsafe extern "system" fn on_message(
    hwnd: HWND,
    msg: u32,
    w: WPARAM,
    l: LPARAM,
    _: usize,
    data: usize,
) -> LRESULT {
    // Picker owns the box until the subclass is removed on this same thread.
    let state = unsafe { &*(data as *const State) };
    match msg {
        WM_NCHITTEST => return LRESULT(HTCLIENT as isize),
        WM_SETCURSOR => unsafe {
            if let Ok(cursor) = LoadCursorW(None, IDC_CROSS) {
                SetCursor(Some(cursor));
            }
            return LRESULT(1);
        },
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => paint(hwnd, state.outline.get()),
        WM_LBUTTONDOWN if !state.result.is_closed() => {
            let start = screen_point(hwnd, l);
            if let Some(start) = start
                && let Ok(monitor) = monitor_at(start)
            {
                state.drag.set(Some(Drag { start, monitor }));
                unsafe { SetCapture(hwnd) };
            }
            if unsafe { GetCapture() } != hwnd {
                state.finish(None);
            }
        }
        WM_MOUSEMOVE if state.drag.get().is_some() => {
            let selected = state
                .drag
                .get()
                .and_then(|drag| drag.select(screen_point(hwnd, l)?));
            state.outline.set(selected.map(|s| s.rect));
            let _ = unsafe { InvalidateRect(Some(hwnd), None, false) };
        }
        WM_LBUTTONUP => {
            if let Some(drag) = state.drag.take() {
                state.finish(screen_point(hwnd, l).and_then(|pt| drag.select(pt)));
                let _ = unsafe { ReleaseCapture() };
            }
        }
        WM_KEYDOWN if w.0 == VK_ESCAPE.0 as usize => state.finish(None),
        WM_ACTIVATE if w.0 as u16 == WA_INACTIVE as u16 => state.finish(None),
        WM_CAPTURECHANGED | WM_CANCELMODE | WM_CLOSE | WM_DISPLAYCHANGE | WM_RBUTTONDOWN => {
            state.finish(None);
        }
        _ => return unsafe { DefSubclassProc(hwnd, msg, w, l) },
    }
    LRESULT(0)
}

fn paint(hwnd: HWND, outline: Option<RECT>) {
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut ps);
        let white = HBRUSH(GetStockObject(WHITE_BRUSH).0);
        FillRect(dc, &ps.rcPaint, HBRUSH(GetStockObject(BLACK_BRUSH).0));
        if let Some(mut rect) = outline {
            let mut origin = POINT::default();
            let _ = ScreenToClient(hwnd, &mut origin);
            rect.left += origin.x;
            rect.right += origin.x;
            rect.top += origin.y;
            rect.bottom += origin.y;
            for _ in 0..3 {
                FrameRect(dc, &rect, white);
                rect.left -= 1;
                rect.top -= 1;
                rect.right += 1;
                rect.bottom += 1;
            }
        } else {
            let mut client = RECT::default();
            let _ = GetClientRect(hwnd, &mut client);
            SetTextColor(dc, COLORREF(0xffffff));
            SetBkMode(dc, TRANSPARENT);
            let mut hint: Vec<u16> = "拖动框选 · 松开后预览 · Esc 取消".encode_utf16().collect();
            DrawTextW(
                dc,
                &mut hint,
                &mut client,
                DT_CENTER | DT_VCENTER | DT_SINGLELINE,
            );
        }
        let _ = EndPaint(hwnd, &ps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_drag_directions_stop_at_the_original_monitor() {
        let monitor = RECT {
            left: -1920,
            top: -300,
            right: 0,
            bottom: 780,
        };
        let drag = Drag {
            start: POINT { x: -33, y: 20 },
            monitor,
        };
        assert_eq!(
            drag.select(POINT { x: 600, y: -450 }).unwrap().rect,
            RECT {
                left: -33,
                top: -300,
                right: 0,
                bottom: 20
            }
        );
        assert_eq!(
            drag.select(POINT { x: -2400, y: 800 }).unwrap().rect,
            RECT {
                left: -1920,
                top: 20,
                right: -33,
                bottom: 780
            }
        );
        assert!(drag.select(drag.start).is_none());
        assert!(drag.select(POINT { x: -33, y: 45 }).is_none());
    }

    #[test]
    fn cancelled_drag_cannot_later_complete() {
        let (tx, rx) = async_channel::bounded(1);
        let state = State {
            drag: Cell::new(None),
            outline: Cell::new(None),
            result: tx,
        };
        state.finish(None);
        assert!(rx.try_recv().unwrap().is_none());
        state.finish(Some(Selection {
            rect: RECT::default(),
            monitor: RECT::default(),
        }));
        assert!(rx.try_recv().is_err());
    }
}
