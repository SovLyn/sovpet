// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Native Windows behavior for the GPUI-owned desktop window.

pub mod session;
pub mod shape;
pub mod tray;

use anyhow::{Result, bail, ensure};
use gpui::{AnyWindowHandle, App, AsyncApp, Pixels, Point, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{GetLastError, HWND, POINT, RECT, SetLastError, WIN32_ERROR},
    Graphics::Gdi::{
        GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
        MonitorFromWindow,
    },
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowRect, HWND_TOPMOST, IsWindowVisible,
            SWP_FRAMECHANGED, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER,
            SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos,
            WINDOW_LONG_PTR_INDEX, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
        },
    },
};

fn hwnd(window: &Window) -> Result<HWND> {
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

pub fn show_pet(handle: AnyWindowHandle, cx: &mut AsyncApp, logical_side: i32) -> Result<()> {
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
    let dpi = unsafe { GetDpiForWindow(hwnd) as i32 };
    ensure!(dpi > 0, "cannot determine window DPI");
    let side = logical_side * dpi / 96;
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

pub fn change_visibility(
    handle: AnyWindowHandle,
    cx: &mut AsyncApp,
    command: tray::Command,
) -> Result<bool> {
    let hwnd = handle.update(cx, |_, window, _| hwnd(window))??;
    let flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOOWNERZORDER;
    if matches!(command, tray::Command::Toggle) && !unsafe { IsWindowVisible(hwnd) }.as_bool() {
        // A monitor may have been disconnected while the pet was hidden.
        let work = work_area(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
        let mut rect = RECT::default();
        unsafe {
            GetWindowRect(hwnd, &mut rect)?;
            SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                fit(rect.left, rect.right - rect.left, work.left, work.right),
                fit(rect.top, rect.bottom - rect.top, work.top, work.bottom),
                0,
                0,
                flags | SWP_SHOWWINDOW,
            )?;
        }
        handle.update(cx, |_, window, _| window.refresh())?;
        Ok(true)
    } else {
        unsafe {
            SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                flags | SWP_NOZORDER | SWP_NOMOVE | SWP_HIDEWINDOW,
            )?
        };
        Ok(false)
    }
}

fn work_area(monitor: HMONITOR) -> Result<RECT> {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    unsafe { GetMonitorInfoW(monitor, &mut info).ok()? };
    Ok(info.rcWork)
}

fn fit(origin: i32, extent: i32, start: i32, end: i32) -> i32 {
    origin.clamp(start, (end - extent).max(start))
}

pub fn move_pet(
    window: &Window,
    cx: &App,
    delta: Point<Pixels>,
    pointer: Point<Pixels>,
) -> Result<()> {
    let mut rect = RECT::default();
    unsafe { GetWindowRect(hwnd(window)?, &mut rect)? };
    let physical = |value: Pixels| (f32::from(value) * window.scale_factor()).round() as i32;
    let cursor = POINT {
        x: rect.left + physical(pointer.x),
        y: rect.top + physical(pointer.y),
    };
    let work = work_area(unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) })?;
    let x = fit(
        rect.left + physical(delta.x),
        rect.right - rect.left,
        work.left,
        work.right,
    );
    let y = fit(
        rect.top + physical(delta.y),
        rect.bottom - rect.top,
        work.top,
        work.bottom,
    );
    if (x, y) != (rect.left, rect.top) {
        // Moving may synchronously trigger a DPI change. Reacquire the live handle
        // and let GPUI process those callbacks outside the input listener.
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            if let Ok(Ok(hwnd)) = handle.update(cx, |_, window, _| hwnd(window))
                && let Err(error) = unsafe {
                    SetWindowPos(
                        hwnd,
                        None,
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                    )
                }
            {
                eprintln!("SetWindowPos failed: {error}");
            }
        })
        .detach();
    }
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
    use super::fit;

    #[test]
    fn fit_respects_negative_monitors_and_small_work_areas() {
        assert_eq!(fit(-1200, 288, -1920, 0), -1200);
        assert_eq!(fit(-20, 288, -1920, 0), -288);
        assert_eq!(fit(-2000, 288, -1920, 0), -1920);
        assert_eq!(fit(120, 288, 50, 250), 50);
    }
}
