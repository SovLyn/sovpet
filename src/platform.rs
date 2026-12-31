// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Native Windows behavior for the GPUI-owned desktop window.

pub mod capture;
pub mod chat;
pub mod credentials;
pub mod session;
pub mod shape;
pub mod tray;

use anyhow::{Result, bail, ensure};
use gpui::{AnyWindowHandle, App, AsyncApp, Pixels, Point, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{GetLastError, HWND, POINT, RECT, SetLastError, WIN32_ERROR},
    Graphics::Gdi::{
        ClientToScreen, GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO,
        MonitorFromPoint, MonitorFromWindow,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetDesktopWindow, GetForegroundWindow,
            GetShellWindow, GetWindowLongW, GetWindowRect, HWND_TOPMOST, IsWindowVisible,
            SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos,
            WINDOW_LONG_PTR_INDEX, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

pub const PET_SIDE: i32 = 192;

pub(crate) fn hwnd(window: &Window) -> Result<HWND> {
    let RawWindowHandle::Win32(handle) = HasWindowHandle::window_handle(window)?.as_raw() else {
        bail!("expected a Win32 GPUI window");
    };
    Ok(HWND(handle.hwnd.get() as _))
}

fn set_style(hwnd: HWND, index: WINDOW_LONG_PTR_INDEX, style: u32) -> Result<()> {
    // A zero return can also mean that the previous style was zero.
    unsafe {
        SetLastError(WIN32_ERROR(0));
        if SetWindowLongW(hwnd, index, style as i32) == 0 {
            GetLastError().ok()?;
        }
    }
    Ok(())
}

pub(crate) fn focus_panel(window: &Window) {
    use windows::Win32::UI::WindowsAndMessaging::{
        IsIconic, SW_RESTORE, SetForegroundWindow, ShowWindow,
    };
    if let Ok(handle) = hwnd(window) {
        unsafe {
            if IsIconic(handle).as_bool() {
                let _ = ShowWindow(handle, SW_RESTORE);
            }
            let _ = SetForegroundWindow(handle);
        }
    }
}

pub fn show_pet(handle: AnyWindowHandle, cx: &mut AsyncApp) -> Result<()> {
    let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
    // The window belongs to GPUI on this thread. Preserve its composition flags.
    let extended = unsafe { GetWindowLongW(hwnd, GWL_EXSTYLE) } as u32;
    set_style(hwnd, GWL_STYLE, WS_POPUP.0)?;
    set_style(
        hwnd,
        GWL_EXSTYLE,
        extended | WS_EX_NOACTIVATE.0 | WS_EX_TOOLWINDOW.0,
    )?;

    let work = work_area(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let dpi = window_dpi(hwnd)?;
    let side = PET_SIDE * dpi / 96;
    let margin = 24 * dpi / 96;
    unsafe {
        SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            (work.right - side - margin).max(work.left),
            (work.bottom - side - margin).max(work.top),
            side,
            side,
            SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
        )?;
    }
    Ok(())
}

pub fn set_visible(handle: AnyWindowHandle, cx: &mut AsyncApp, visible: bool) -> Result<()> {
    let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
    if visible {
        // A hidden window can retain both the size and coordinates of a lost display.
        recover_bounds(hwnd)?;
    }
    let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOOWNERZORDER;
    unsafe {
        if visible {
            SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags | SWP_SHOWWINDOW)?;
        } else {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                flags | SWP_NOZORDER | SWP_HIDEWINDOW,
            )?;
        }
    }
    if visible {
        handle.update(cx, |_, window, _| window.refresh())?;
    }
    Ok(())
}

pub fn sync_display(handle: AnyWindowHandle, cx: &mut AsyncApp, visible: bool) -> Result<()> {
    let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
    // Hide before relocating; in the opposite direction set_visible fits before showing.
    if unsafe { IsWindowVisible(hwnd) }.as_bool() != visible {
        set_visible(handle, cx, visible)?;
        if visible {
            return Ok(());
        }
    }
    recover_bounds(hwnd)
}

fn work_area(monitor: HMONITOR) -> Result<RECT> {
    Ok(monitor_info(monitor)?.rcWork)
}

fn monitor_info(monitor: HMONITOR) -> Result<MONITORINFO> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
    Ok(info)
}

// Only check geometry for an upcoming aside or greeting. Client bounds exclude the
// invisible resize borders of ordinary maximized windows. Skip on uncertainty.
pub(crate) fn foreground_is_windowed() -> bool {
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_invalid() {
            return false;
        }
        if hwnd == GetShellWindow() || hwnd == GetDesktopWindow() {
            return true;
        }
        let Ok(info) = monitor_info(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)) else {
            return false;
        };
        let mut client = RECT::default();
        let mut origin = POINT::default();
        if GetClientRect(hwnd, &mut client).is_err() || !ClientToScreen(hwnd, &mut origin).as_bool()
        {
            return false;
        }
        !covers_monitor(origin, client, info.rcMonitor)
    }
}

fn covers_monitor(origin: POINT, client: RECT, screen: RECT) -> bool {
    origin.x <= screen.left
        && origin.y <= screen.top
        && origin.x + client.right >= screen.right
        && origin.y + client.bottom >= screen.bottom
}

fn fit(origin: i32, extent: i32, start: i32, end: i32) -> i32 {
    origin.clamp(start, (end - extent).max(start))
}

fn window_dpi(hwnd: HWND) -> Result<i32> {
    let dpi = unsafe { GetDpiForWindow(hwnd) as i32 };
    ensure!(dpi > 0, "cannot determine window DPI");
    Ok(dpi)
}

fn window_rect(hwnd: HWND) -> Result<RECT> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut rect)? };
    Ok(rect)
}

fn anchored(cursor: POINT, grab: Point<Pixels>, dpi: i32) -> POINT {
    let physical = |value: Pixels| (f32::from(value) * dpi as f32 / 96.).round() as i32;
    POINT {
        x: cursor.x - physical(grab.x),
        y: cursor.y - physical(grab.y),
    }
}

fn place(hwnd: HWND, origin: POINT, dpi: i32, work: Option<RECT>) -> Result<()> {
    let side = PET_SIDE * dpi / 96;
    let (x, y) = match work {
        Some(work) => (
            fit(origin.x, side, work.left, work.right),
            fit(origin.y, side, work.top, work.bottom),
        ),
        None => (origin.x, origin.y),
    };
    let rect = window_rect(hwnd)?;
    if (rect.left, rect.top, rect.right, rect.bottom) != (x, y, x + side, y + side) {
        unsafe {
            SetWindowPos(hwnd, None, x, y, side, side, SWP_NOACTIVATE | SWP_NOZORDER)?;
        }
    }
    Ok(())
}

fn recover_bounds(hwnd: HWND) -> Result<()> {
    let rect = window_rect(hwnd)?;
    let origin = POINT {
        x: rect.left,
        y: rect.top,
    };
    let work = work_area(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    position_pet(hwnd, Some(work), |_| origin)
}

fn drag_to(hwnd: HWND, cursor: POINT, grab: Point<Pixels>, drop: bool) -> Result<()> {
    // Only confine the whole pet on release. While dragging, its silhouette
    // can straddle a seam even if the cursor is still on the first display.
    let work = drop
        .then(|| work_area(unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) }))
        .transpose()?;
    position_pet(hwnd, work, |dpi| anchored(cursor, grab, dpi))
}

fn position_pet(hwnd: HWND, work: Option<RECT>, origin: impl Fn(i32) -> POINT) -> Result<()> {
    let dpi = window_dpi(hwnd)?;
    place(hwnd, origin(dpi), dpi, work)?;
    // WM_DPICHANGED is synchronous. GPUI accepts Windows' suggested rect,
    // which need not preserve the logical grab point or the design size.
    let new_dpi = window_dpi(hwnd)?;
    if new_dpi != dpi {
        place(hwnd, origin(new_dpi), new_dpi, work)?;
    }
    Ok(())
}

pub fn move_pet(
    window: &Window,
    cx: &App,
    grab: Point<Pixels>,
    pointer: Point<Pixels>,
    drop: bool,
    pane: Option<chat::Pane>,
) -> Result<()> {
    let rect = window_rect(hwnd(window)?)?;
    let physical = |value: Pixels| (f32::from(value) * window.scale_factor()).round() as i32;
    let cursor = POINT {
        x: rect.left + physical(pointer.x),
        y: rect.top + physical(pointer.y),
    };
    // Run outside GPUI's input listener so synchronous resize callbacks can run.
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let Ok(Ok(hwnd)) = handle.update(cx, |_, window, _| hwnd(window)) else {
            return;
        };
        if let Err(error) = drag_to(hwnd, cursor, grab, drop) {
            diag!(
                Warn,
                "pet.position_failed",
                code = crate::diagnostics::error_code(&error)
            );
        } else if drop
            && let Some(pane) = pane
            && let Err(error) = pane.follow(handle, cx)
        {
            diag!(
                Warn,
                "pane.drop_follow_failed",
                code = crate::diagnostics::error_code(&error)
            );
        }
    })
    .detach();
    Ok(())
}

pub fn report_error(message: &str) {
    eprintln!("{message}");
    #[cfg(not(debug_assertions))]
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        use windows::core::{HSTRING, w};
        let _ = MessageBoxW(
            None,
            &HSTRING::from(message),
            w!("Sovpet"),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::{POINT, RECT, anchored, covers_monitor, fit};
    use gpui::{point, px};

    #[test]
    fn mixed_dpi_preserves_an_off_center_grab_on_a_negative_monitor() {
        let cursor = POINT { x: -13, y: -20 };
        let grab = point(px(48.), px(120.));
        for (dpi, x, y) in [(144, -85, -200), (96, -61, -140), (120, -73, -170)] {
            assert_eq!(anchored(cursor, grab, dpi), POINT { x, y });
        }
    }

    #[test]
    fn fullscreen_uses_the_whole_monitor_not_the_work_area() {
        let screen = RECT {
            left: -1920,
            top: -100,
            right: 0,
            bottom: 980,
        };
        let origin = POINT { x: -1920, y: -100 };
        let client = RECT {
            right: 1920,
            bottom: 1080,
            ..RECT::default()
        };
        assert!(covers_monitor(origin, client, screen));
        assert!(!covers_monitor(
            origin,
            RECT {
                bottom: 1040,
                ..client
            },
            screen
        ));
        assert!(!covers_monitor(
            POINT { x: -1900, ..origin },
            client,
            screen
        ));
    }

    #[test]
    fn fit_respects_negative_monitors_and_small_work_areas() {
        assert_eq!(fit(-1200, 288, -1920, 0), -1200);
        assert_eq!(fit(-20, 288, -1920, 0), -288);
        assert_eq!(fit(-2000, 288, -1920, 0), -1920);
        assert_eq!(fit(120, 288, 50, 250), 50);
    }
}
