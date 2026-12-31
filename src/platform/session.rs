// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Desktop and session notifications on GPUI's existing UI thread.

use std::time::Duration;

use anyhow::Result;
use async_channel::{Receiver, Sender};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, WPARAM},
        System::{
            RemoteDesktop::{
                NOTIFY_FOR_THIS_SESSION, WTS_CURRENT_SESSION, WTS_SESSIONSTATE_UNLOCK,
                WTSFreeMemory, WTSINFOEXW, WTSQuerySessionInformationW,
                WTSRegisterSessionNotification, WTSSessionInfoEx, WTSUnRegisterSessionNotification,
            },
            SystemInformation::{GetLocalTime, GetTickCount64},
        },
        UI::{
            Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
            WindowsAndMessaging::{
                PBT_APMRESUMEAUTOMATIC, PBT_APMRESUMESUSPEND, PBT_APMSUSPEND, SPI_SETWORKAREA,
                WM_DISPLAYCHANGE, WM_DPICHANGED, WM_NCDESTROY, WM_POWERBROADCAST, WM_SETTINGCHANGE,
                WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, WTS_SESSION_UNLOCK,
            },
        },
    },
    core::PWSTR,
};

#[derive(Debug, PartialEq)]
pub enum Event {
    Initial(bool),
    Session(Change, Duration),
    DisplayChanged,
    DpiChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Lock,
    Unlock,
    Suspend,
    ResumeAutomatic,
    ResumeActivity,
}

// Unlike wall time, uptime includes sleep without jumping on timezone or clock edits.
pub(crate) fn uptime() -> Duration {
    Duration::from_millis(unsafe { GetTickCount64() })
}

pub(crate) fn local_hour() -> u16 {
    unsafe { GetLocalTime().wHour }
}

pub(crate) fn local_datetime() -> String {
    // Read once so date, weekday and time agree across midnight. No zone or location.
    let t = unsafe { GetLocalTime() };
    let day = ["日", "一", "二", "三", "四", "五", "六"][t.wDayOfWeek as usize];
    format!(
        "{:04}-{:02}-{:02} 星期{day} {:02}:{:02}:{:02}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    )
}

pub(crate) fn is_unlocked() -> bool {
    let mut data = PWSTR::null();
    let mut bytes = 0;
    // Subscribe before querying so we cannot miss a transition at startup.
    unsafe {
        if WTSQuerySessionInformationW(
            None,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut data,
            &mut bytes,
        )
        .is_err()
        {
            return false;
        }
        let info = data.0.cast::<WTSINFOEXW>();
        let unlocked = !info.is_null()
            && bytes as usize >= size_of::<WTSINFOEXW>()
            && (*info).Level == 1
            && (*info).Data.WTSInfoExLevel1.SessionFlags as u32 == WTS_SESSIONSTATE_UNLOCK;
        WTSFreeMemory(data.0.cast());
        unlocked
    }
}

pub fn watch(window: &gpui::Window) -> Result<Receiver<Event>> {
    subscribe(super::hwnd(window)?)
}

fn subscribe(hwnd: HWND) -> Result<Receiver<Event>> {
    let (tx, rx) = async_channel::unbounded();
    // Each subclass owns one sender until WM_NCDESTROY. No GPUI calls from
    // the native callback: a message can arrive during a window update.
    unsafe {
        let sender = Box::into_raw(Box::new(tx.clone()));
        if let Err(error) = SetWindowSubclass(hwnd, Some(on_message), 1, sender as usize).ok() {
            drop(Box::from_raw(sender));
            return Err(error.into());
        }
        // Display recovery must work even when session notifications are unavailable.
        match WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
            Ok(()) => {
                let _ = tx.try_send(Event::Initial(is_unlocked()));
            }
            Err(error) => diag!(Warn, "session.subscribe_failed", code = error.code().0),
        }
    }
    Ok(rx)
}

unsafe extern "system" fn on_message(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    id: usize,
    data: usize,
) -> LRESULT {
    let sender = data as *mut Sender<Event>;
    match message {
        WM_DISPLAYCHANGE => {
            let _ = unsafe { &*sender }.try_send(Event::DisplayChanged);
            // GPUI 0.2.2 calls ShowWindow(SW_SHOWNORMAL) when a monitor
            // disappears. A tray-hidden, non-activating popup must not do that.
            return LRESULT(0);
        }
        WM_SETTINGCHANGE if wparam.0 == SPI_SETWORKAREA.0 as usize => {
            let _ = unsafe { &*sender }.try_send(Event::DisplayChanged);
        }
        WM_DPICHANGED => {
            // Let GPUI update its scale, renderer and viewport synchronously first.
            let _ = unsafe { &*sender }.try_send(Event::DpiChanged);
        }
        WM_WTSSESSION_CHANGE | WM_POWERBROADCAST => {
            let change = match (message, wparam.0 as u32) {
                (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK) => Some(Change::Lock),
                (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK) => Some(Change::Unlock),
                (WM_POWERBROADCAST, PBT_APMSUSPEND) => Some(Change::Suspend),
                (WM_POWERBROADCAST, PBT_APMRESUMEAUTOMATIC) => Some(Change::ResumeAutomatic),
                (WM_POWERBROADCAST, PBT_APMRESUMESUSPEND) => Some(Change::ResumeActivity),
                _ => None,
            };
            if let Some(change) = change {
                // The UI task may not get to run until *after* the machine wakes.
                let _ = unsafe { &*sender }.try_send(Event::Session(change, uptime()));
            }
        }
        WM_NCDESTROY => unsafe {
            let _ = WTSUnRegisterSessionNotification(hwnd);
            let _ = RemoveWindowSubclass(hwnd, Some(on_message), id);
            drop(Box::from_raw(sender));
        },
        _ => {}
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

#[cfg(test)]
#[test]
#[ignore = "requires an unlocked Windows session with WTS notifications"]
fn lock_events_on_a_private_window_stop_at_destruction() {
    use windows::{
        Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, SendMessageW, WS_POPUP},
        core::w,
    };
    // No actual lock, input, or messages to other processes.
    let window = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            w!(""),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            None,
            None,
        )
        .unwrap()
    };
    let states = subscribe(window).unwrap();
    assert_eq!(states.try_recv().unwrap(), Event::Initial(true));
    for (message, event, expected) in [
        (WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK, Change::Lock),
        (WM_POWERBROADCAST, PBT_APMSUSPEND, Change::Suspend),
        (
            WM_POWERBROADCAST,
            PBT_APMRESUMEAUTOMATIC,
            Change::ResumeAutomatic,
        ),
        (
            WM_POWERBROADCAST,
            PBT_APMRESUMESUSPEND,
            Change::ResumeActivity,
        ),
        (WM_WTSSESSION_CHANGE, WTS_SESSION_UNLOCK, Change::Unlock),
    ] {
        let before = uptime();
        unsafe { SendMessageW(window, message, Some(WPARAM(event as usize)), None) };
        assert!(matches!(states.try_recv(), Ok(Event::Session(change, at))
            if change == expected && (before..=uptime()).contains(&at)));
    }
    unsafe { DestroyWindow(window).unwrap() };
    assert!(states.is_closed());
}
