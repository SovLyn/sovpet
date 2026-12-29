// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Native Windows behavior for the GPUI-owned desktop window.

pub mod shape;

use anyhow::{Result, bail, ensure};
use gpui::{AnyWindowHandle, AsyncApp, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::{
    Foundation::{GetLastError, HWND, SetLastError, WIN32_ERROR},
    Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
    UI::{
        HiDpi::GetDpiForWindow,
        WindowsAndMessaging::{
            GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, HWND_TOPMOST, SWP_FRAMECHANGED, SWP_NOACTIVATE,
            SWP_NOOWNERZORDER, SWP_SHOWWINDOW, SetWindowLongW, SetWindowPos, WINDOW_LONG_PTR_INDEX,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP,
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

    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let dpi = unsafe {
        let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        GetMonitorInfoW(monitor, &mut info).ok()?;
        GetDpiForWindow(hwnd) as i32
    };
    ensure!(dpi > 0, "cannot determine window DPI");
    let side = logical_side * dpi / 96;
    let margin = 24 * dpi / 96;
    let work = info.rcWork;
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
