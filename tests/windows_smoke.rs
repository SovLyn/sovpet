// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Explicitly opt in on an interactive Windows desktop. No screenshots, global
//! input injection or cursor movement. Only send messages to our own child.
#![cfg(windows)]

use std::{
    process::{Child, Command},
    thread::sleep,
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        UI::{
            HiDpi::{
                DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow,
                SetThreadDpiAwarenessContext,
            },
            WindowsAndMessaging::*,
        },
    },
    core::{PCWSTR, w},
};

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
    fn find(&self, class: PCWSTR) -> Option<HWND> {
        let mut previous = None;
        while let Ok(hwnd) = unsafe { FindWindowExW(None, previous, class, PCWSTR::null()) } {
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
    let mut command = Command::new(env!("CARGO_BIN_EXE_sovpet"));
    if snowcap {
        command.args(["--skin", "assets/snowcap"]);
    }
    let mut pet = PetProcess(command.spawn().unwrap());
    let window = wait_for("visible pet", || {
        pet.find(w!("Zed::Window")).filter(|&h| visible(h))
    });
    let tray = wait_for("tray callback window", || pet.find(w!("tray_icon_app")));
    let area = rect(window);
    let side = 192 * unsafe { GetDpiForWindow(window) } as i32 / 96;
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
    let coords = |x: i32, y: i32| ((y as isize) << 16) | (x as isize & 0xffff);
    let at_center = coords(center, center);
    pet.post(window, WM_MOUSEMOVE, 0, at_center);
    pet.post(window, WM_LBUTTONDOWN, 1, at_center);
    pet.post(window, WM_MOUSEMOVE, 1, coords(center - 24, center - 12));
    let moved = wait_for("drag", || {
        let moved = rect(window);
        (moved.left == area.left - 24 && moved.top == area.top - 12).then_some(moved)
    });
    pet.post(window, WM_LBUTTONUP, 0, at_center);
    pet.post(window, WM_RBUTTONDOWN, 2, at_center);
    pet.post(window, WM_RBUTTONUP, 0, at_center);
    wait_for("hidden pet", || (!visible(window)).then_some(()));

    // tray-icon 0.29.0's private callback message; review when upgrading it.
    const TRAY_CALLBACK: u32 = 6002;
    pet.post(tray, TRAY_CALLBACK, 0, WM_LBUTTONUP as isize);
    wait_for("restored pet", || visible(window).then_some(()));
    assert_eq!(rect(window), moved);
    assert_ne!(unsafe { GetForegroundWindow() }, window);
    pet.post(window, WM_CLOSE, 0, 0);
    assert!(wait_for("graceful exit", || pet.0.try_wait().unwrap()).success());
}
