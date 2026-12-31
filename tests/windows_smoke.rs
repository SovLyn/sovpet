// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Explicitly opt in on an interactive Windows desktop. No screenshots, global
//! input injection or cursor movement. Only send messages to our own child.
//! Leave Shift released. GPUI reads Shift via GetKeyState(VK_SHIFT), not the
//! mouse message flags. Manually verify Shift-click (including reuse and drag
//! rejection), Esc/Cancel, hide/lock with chat open, no reopen on unlock, and
//! opening chat from the tray context menu while the pet is hidden.
#![cfg(windows)]

use std::{
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromRect,
            MonitorFromWindow,
        },
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForMonitor, GetDpiForWindow,
                MDT_EFFECTIVE_DPI, SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

// tray-icon 0.29.0's private callback message; review when upgrading it.
const TRAY_CALLBACK: u32 = 6002;

struct PetProcess(Child);

impl Drop for PetProcess {
    fn drop(&mut self) {
        // Also clean up a failed test. Never terminate by executable name or PID.
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

fn pid(hwnd: HWND) -> u32 {
    let mut id = 0;
    unsafe { GetWindowThreadProcessId(hwnd, Some(&mut id)) };
    id
}

impl PetProcess {
    fn find(&self, class: PCWSTR, title: PCWSTR) -> Option<HWND> {
        let mut previous = None;
        while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, title) } {
            if pid(hwnd) == self.0.id() {
                return Some(hwnd);
            }
            previous = Some(hwnd);
        }
        None
    }

    fn post(&self, hwnd: HWND, message: u32, keys: usize, data: isize) {
        assert_eq!(pid(hwnd), self.0.id());
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(keys), LPARAM(data)).unwrap() };
    }

    fn send(&self, hwnd: HWND, message: u32, keys: usize, data: isize) {
        assert_eq!(pid(hwnd), self.0.id());
        assert_ne!(
            unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    message,
                    WPARAM(keys),
                    LPARAM(data),
                    SMTO_ABORTIFHUNG,
                    3000,
                    None,
                )
            }
            .0,
            0,
            "child did not process message {message:#x}"
        );
    }

    fn assert_no_chat(&self, after: &str) {
        for (title, label) in [
            (w!("Sovpet · 聊一聊"), "composer"),
            (w!("Sovpet · 回复"), "bubble"),
        ] {
            assert!(
                self.find(w!("Zed::Window"), title).is_none(),
                "unexpected {label} after {after}"
            );
        }
    }
}

fn wait_for<T>(description: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(value) = check() {
            return value;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "timeout: {description}"
        );
        sleep(Duration::from_millis(25));
    }
}

fn rect(hwnd: HWND) -> RECT {
    let mut area = RECT::default();
    unsafe { GetWindowRect(hwnd, &mut area).unwrap() };
    area
}

fn visible(hwnd: HWND) -> bool {
    unsafe { IsWindowVisible(hwnd).as_bool() }
}

fn coords(x: i32, y: i32) -> isize {
    ((y as isize & 0xffff) << 16) | (x as isize & 0xffff)
}

fn physical_side(dpi: u32) -> i32 {
    192 * dpi as i32 / 96
}

#[test]
#[ignore = "opens a real topmost window; requires an unlocked desktop and Explorer tray"]
fn drag_hide_and_restore() {
    // This test runs in its own thread; use the same physical coordinates as the pet.
    let previous =
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    assert!(!previous.is_invalid());
    // Run sequentially: two topmost pets would obscure one another's hit tests.
    exercise_pet(false);
    exercise_pet(true);
    unsafe { SetThreadDpiAwarenessContext(previous) };
}

fn exercise_pet(snowcap: bool) {
    // Never load the developer's DeepSeek switch or personal memory database.
    let local = tempfile::tempdir().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_sovpet"));
    command.env("LOCALAPPDATA", local.path());
    if snowcap {
        command.args(["--skin", "assets/snowcap"]);
    } else {
        // Local installations may have a private default next to the executable.
        command.arg("--builtin");
    }
    let mut pet = PetProcess(command.spawn().unwrap());
    let window = wait_for("visible pet", || {
        pet.find(w!("Zed::Window"), w!("Sovpet"))
            .filter(|&h| visible(h))
    });
    let tray = wait_for("tray callback window", || {
        pet.find(w!("tray_icon_app"), PCWSTR::null())
    });
    let area = rect(window);
    let side = physical_side(unsafe { GetDpiForWindow(window) });
    assert_eq!(
        (area.right - area.left, area.bottom - area.top),
        (side, side)
    );
    let required = WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TOOLWINDOW;
    let style = unsafe { GetWindowLongW(window, GWL_EXSTYLE) } as u32;
    assert_eq!(style & required.0, required.0);
    assert_ne!(unsafe { GetForegroundWindow() }, window);

    let center = side / 2;
    let hits = |x, y| unsafe {
        WindowFromPoint(POINT {
            x: area.left + x,
            y: area.top + y,
        }) == window
    };
    wait_for("center hit and transparent corners", || {
        (hits(center, center)
            && !hits(0, 0)
            && !hits(side - 1, 0)
            && !hits(0, side - 1)
            && !hits(side - 1, side - 1))
        .then_some(())
    });
    // The cat's striped tail and the penguin's hat occupy opposite holes.
    // Checking both catches a stale built-in window region on same-size skins.
    let artwork_hit = |x, y| hits(x * side / 384, y * side / 384);
    assert_eq!(artwork_hit(340, 158), !snowcap, "tail, snowcap={snowcap}");
    assert_eq!(artwork_hit(295, 96), snowcap, "hat, snowcap={snowcap}");
    let at_center = coords(center, center);
    pet.assert_no_chat("startup");
    // Wait for the click handlers themselves, not merely for the messages to
    // be queued. Check before hiding so hide cannot mask a spurious chat open.
    pet.send(window, WM_MOUSEMOVE, 0, at_center);
    pet.send(window, WM_LBUTTONDOWN, 1, at_center);
    pet.send(window, WM_LBUTTONUP, 0, at_center);
    pet.assert_no_chat("ordinary click");
    assert_eq!(rect(window), area);
    assert!(visible(window));

    pet.post(window, WM_MOUSEMOVE, 0, at_center);
    pet.post(window, WM_LBUTTONDOWN, 1, at_center);
    pet.post(window, WM_MOUSEMOVE, 1, coords(center - 24, center - 12));
    let moved = wait_for("drag", || {
        let moved = rect(window);
        (moved.left == area.left - 24 && moved.top == area.top - 12).then_some(moved)
    });
    pet.send(window, WM_LBUTTONUP, 0, at_center);
    pet.assert_no_chat("ordinary drag");
    pet.post(window, WM_RBUTTONDOWN, 2, at_center);
    pet.post(window, WM_RBUTTONUP, 0, at_center);
    wait_for("hidden pet", || (!visible(window)).then_some(()));
    pet.assert_no_chat("hide without chat");

    pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
    wait_for("restored pet", || visible(window).then_some(()));
    pet.assert_no_chat("tray restore without chat");
    assert_eq!(rect(window), moved);
    assert_ne!(unsafe { GetForegroundWindow() }, window);
    if !snowcap {
        // Simulate stale native bounds and a show flag that disagrees with the
        // tray. The first click must still restore, at the design size.
        pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
        wait_for("tray hidden", || (!visible(window)).then_some(()));
        assert_eq!(pid(window), pet.0.id());
        unsafe {
            SetWindowPos(
                window,
                None,
                0,
                0,
                128,
                128,
                SWP_NOMOVE | SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW,
            )
            .unwrap();
        }
        assert!(visible(window));
        assert_eq!(rect(window).right - moved.left, 128);
        pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
        wait_for("single-click size recovery", || {
            (visible(window) && rect(window) == moved).then_some(())
        });
        assert_ne!(unsafe { GetForegroundWindow() }, window);
        display_recovery(&pet, window, tray);
        drag_across_seam(&pet, window);
    }
    pet.post(window, WM_CLOSE, 0, 0);
    assert!(wait_for("graceful exit", || pet.0.try_wait().unwrap()).success());
    // Graceful shutdown must drain only this child's isolated profile log.
    let debug = cfg!(debug_assertions);
    let profile = if debug { "debug" } else { "release" };
    let mut log = String::new();
    for file in std::fs::read_dir(local.path().join("Sovpet/logs").join(profile)).unwrap() {
        log.push_str(&std::fs::read_to_string(file.unwrap().path()).unwrap());
    }
    assert!(log.contains("app.start") && log.contains("pet.ready") && log.contains("app.stop"));
    assert_eq!(log.contains("pet.drag_start"), debug);
    assert_eq!(log.contains("tray.command"), debug);
    assert!(!log.contains("request.start"));
}

fn work_and_dpi(monitor: HMONITOR) -> (RECT, u32) {
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let (mut x, mut y) = (0, 0);
    unsafe {
        GetMonitorInfoW(monitor, &mut info).ok().unwrap();
        GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut x, &mut y).unwrap();
    }
    (info.rcWork, x)
}

fn display_recovery(pet: &PetProcess, window: HWND, tray: HWND) {
    let (work, dpi) = work_and_dpi(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) });
    let side = physical_side(dpi);
    let expected = RECT {
        left: work.right - side,
        top: work.bottom - side,
        right: work.right,
        bottom: work.bottom,
    };
    // Only disturb our child's window, never change real display settings.
    for (message, visible_before, force_show) in [
        (WM_DISPLAYCHANGE, true, false),
        (WM_SETTINGCHANGE, false, false),
        (WM_DISPLAYCHANGE, false, true),
    ] {
        if !visible_before && visible(window) {
            pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
            wait_for("hide before display change", || {
                (!visible(window)).then_some(())
            });
        }
        let mut flags = SWP_NOACTIVATE | SWP_NOZORDER;
        if force_show {
            flags |= SWP_SHOWWINDOW;
        }
        assert_eq!(pid(window), pet.0.id());
        unsafe {
            SetWindowPos(
                window,
                None,
                work.right - 128,
                work.bottom - 128,
                128,
                128,
                flags,
            )
            .unwrap();
        }
        assert_ne!(rect(window), expected);
        let param = if message == WM_SETTINGCHANGE {
            SPI_SETWORKAREA.0 as usize
        } else {
            32
        };
        // WM_SETTINGCHANGE is synchronous-only, even with a null lParam.
        pet.send(window, message, param, 0);
        wait_for("display work area + DPI + visibility", || {
            (visible(window) == visible_before && rect(window) == expected).then_some(())
        });
    }
    pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
    wait_for("restore after display change", || {
        (visible(window) && rect(window) == expected).then_some(())
    });
    assert_ne!(unsafe { GetForegroundWindow() }, window);
}

fn drag_across_seam(pet: &PetProcess, window: HWND) {
    let (work, dpi) = work_and_dpi(unsafe { MonitorFromWindow(window, MONITOR_DEFAULTTONULL) });
    // Probe the full height of each edge, even if the monitors are offset vertically.
    let path = [work.right, work.left - 1].into_iter().find_map(|x| {
        let strip = RECT {
            left: x,
            right: x + 1,
            ..work
        };
        let monitor = unsafe { MonitorFromRect(&strip, MONITOR_DEFAULTTONULL) };
        if monitor.is_invalid() {
            return None;
        }
        let (other, other_dpi) = work_and_dpi(monitor);
        let top = work.top.max(other.top);
        let bottom = work.bottom.min(other.bottom);
        let span = physical_side(dpi.max(other_dpi));
        let width = (work.right - work.left).min(other.right - other.left);
        if bottom - top < span || width < span + span / 2 {
            return None;
        }
        let (seam, offset) = if work.right == other.left {
            (work.right, span)
        } else if work.left == other.right {
            (work.left, -span)
        } else {
            return None;
        };
        Some((seam - offset, seam + offset, (top + bottom) / 2, other_dpi))
    });
    let Some((home, away, y, away_dpi)) = path else {
        eprintln!("skipping cross-screen drag: no adjacent left/right work areas with enough room");
        return;
    };

    // Stage only on the starting monitor. All crossings use mouse messages.
    let half = physical_side(dpi) / 2;
    assert_eq!(pid(window), pet.0.id());
    unsafe {
        SetWindowPos(
            window,
            None,
            home - half,
            y - half,
            0,
            0,
            SWP_ASYNCWINDOWPOS | SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOZORDER,
        )
        .unwrap();
    }
    let centered = |x: i32| {
        let r = rect(window);
        ((r.left + r.right - 2 * x).abs() <= 2 && (r.top + r.bottom - 2 * y).abs() <= 2)
            .then_some(r)
    };
    wait_for("seam starting position", || centered(home));
    let post = |message, keys, x| {
        // The pointer stays on the same screen row; both client offsets change with DPI.
        let r = rect(window);
        pet.post(window, message, keys, coords(x - r.left, y - r.top));
    };
    // Odd step count avoids a monitor tie. One step lands outside the old window.
    for steps in [25, 1] {
        for (from, to, target_dpi) in [(home, away, away_dpi), (away, home, dpi)] {
            post(WM_MOUSEMOVE, 0, from);
            post(WM_LBUTTONDOWN, 1, from);
            for step in 1..=steps {
                let x = from + (to - from) * step / steps;
                post(WM_MOUSEMOVE, 1, x);
                let label = format!("drag {from} -> {to}, step {step}/{steps}, center ({x}, {y})");
                wait_for(&label, || centered(x));
            }
            post(WM_LBUTTONUP, 0, to);
            // Don't accept a single pre-release sample while GPUI is still resizing.
            let side = physical_side(target_dpi);
            let label = format!("drop at ({to}, {y}), {target_dpi} DPI, {side}x{side}");
            let mut stable = 0;
            wait_for(&label, || {
                let matches = centered(to).is_some_and(|r| {
                    r.right - r.left == side
                        && r.bottom - r.top == side
                        && unsafe { GetDpiForWindow(window) } == target_dpi
                });
                stable = if matches { stable + 1 } else { 0 };
                (stable == 3).then_some(())
            });
        }
    }
}
