// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Local diagnostics only. Never install a global logger for HTTP/GPUI dependencies.

mod files;

use std::{
    fmt::Display,
    io::Write,
    path::PathBuf,
    sync::{
        OnceLock,
        atomic::{AtomicU64, Ordering},
    },
    thread,
};

use async_channel::Sender;
use windows::Win32::System::SystemInformation::GetSystemTime;

static QUEUE: OnceLock<Sender<Record>> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);

pub(crate) fn policy() -> (&'static str, &'static str) {
    #[cfg(debug_assertions)]
    {
        let detail = if record_dialogue() {
            "会将手动纯文字问答写入本机明文日志。设置 SOVPET_LOG_CHAT=0 后启动可关闭正文记录。"
        } else {
            "已关闭正文记录，保留详细的请求流程和系统状态变化。"
        };
        ("Debug 日志 · 3 天 / 16 MiB", detail)
    }
    #[cfg(not(debug_assertions))]
    (
        "Release 日志 · 14 天 / 8 MiB",
        "只保留请求摘要、启停和异常，不记录对话正文。",
    )
}

pub(crate) fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Warn => "WARN",
            Self::Error => "ERROR",
        }
    }
}

// A dynamic string (including a credential, URL, error, path or JSON) cannot be
// used as a diagnostic field. Dialogue has a separate Debug-only entry point.
pub(crate) trait Field: Display {}
impl Field for &'static str {}
impl Field for bool {}
impl Field for i32 {}
impl Field for u16 {}
impl Field for u32 {}
impl Field for u64 {}
impl Field for u128 {}
impl Field for usize {}

pub(crate) fn field(value: impl Field) -> impl Display {
    value
}

macro_rules! diag {
    ($level:ident, $event:literal $(, $key:ident = $value:expr)* $(,)?) => {{
        use $crate::diagnostics::{self, Level};
        if diagnostics::enabled(Level::$level) {
            diagnostics::emit(
                Level::$level,
                concat!(module_path!(), ":", line!()),
                format!(concat!($event, $(" ", stringify!($key), "={}"),*), $(diagnostics::field($value)),*),
            );
        }
    }};
}

pub(crate) fn enabled(level: Level) -> bool {
    (cfg!(debug_assertions) || level != Level::Debug)
        && QUEUE.get().is_some_and(|queue| !queue.is_closed())
}

pub(crate) fn error_code(error: &anyhow::Error) -> i32 {
    if let Some(e) = error.downcast_ref::<windows::core::Error>() {
        return e.code().0;
    }
    if let Some(e) = error
        .downcast_ref::<rusqlite::Error>()
        .and_then(|e| e.sqlite_error())
    {
        return e.extended_code.get();
    }
    error
        .downcast_ref::<std::io::Error>()
        .and_then(|e| e.raw_os_error())
        .unwrap_or(0)
}

struct Record {
    day: u32,
    line: String,
}

pub(crate) fn emit(level: Level, site: &'static str, message: String) {
    let Some(queue) = QUEUE.get() else { return };
    let t = unsafe { GetSystemTime() };
    let day = u32::from(t.wYear) * 10000 + u32::from(t.wMonth) * 100 + u32::from(t.wDay);
    let mut line = format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z {} pid={} ",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        level.label(),
        std::process::id(),
    );
    if cfg!(debug_assertions) {
        use std::fmt::Write;
        let _ = write!(line, "{:?} {site} ", thread::current().id());
    }
    let dropped = DROPPED.swap(0, Ordering::Relaxed);
    if dropped != 0 {
        line.push_str(&format!("dropped={dropped} "));
    }
    line.push_str(&message);
    line.push('\n');
    if queue.try_send(Record { day, line }).is_err() {
        DROPPED.fetch_add(dropped + 1, Ordering::Relaxed);
    }
}

#[cfg(debug_assertions)]
fn record_dialogue() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| std::env::var_os("SOVPET_LOG_CHAT").as_deref() != Some("0".as_ref()))
}

#[cfg(debug_assertions)]
pub(crate) fn dialogue(id: u64, role: &'static str, text: &str) {
    if !enabled(Level::Debug) || !record_dialogue() {
        return;
    }
    // Omit the whole message rather than guessing where a pasted key ends.
    let lower = text.to_ascii_lowercase();
    let suspect = crate::memory::sensitive(text)
        || [
            "authorization",
            "api-key",
            "base64",
            "data:image",
            "cookie",
            "凭据",
            "口令",
        ]
        .iter()
        .any(|s| lower.contains(s))
        || text
            .split(|c: char| !c.is_ascii_graphic())
            .any(|s| s.len() >= 24);
    let text = if suspect { "[redacted]" } else { text };
    // Rust string escaping keeps CR/LF, terminal controls and bidi marks inert.
    emit(
        Level::Debug,
        module_path!(),
        format!("chat.body id={id} role={role} text={text:?}"),
    );
}

pub(crate) struct Guard(Option<thread::JoinHandle<()>>);

impl Drop for Guard {
    fn drop(&mut self) {
        if let Some(queue) = QUEUE.get() {
            queue.close();
        }
        // The writer exits after draining the closed queue, even on early startup errors.
        if let Some(writer) = self.0.take() {
            let _ = writer.join();
        }
    }
}

pub(crate) fn start() -> Option<Guard> {
    let root = PathBuf::from(std::env::var_os("LOCALAPPDATA")?);
    let guard = start_in(root)?;
    #[cfg(debug_assertions)]
    if record_dialogue() {
        let _ = writeln!(
            std::io::stderr(),
            "Sovpet Debug：手动纯文字问答会写入本机明文日志。设置 SOVPET_LOG_CHAT=0 后启动可关闭正文记录。"
        );
    }
    Some(guard)
}

pub(crate) fn start_in(root: PathBuf) -> Option<Guard> {
    if !root.is_absolute() {
        return None;
    }
    let (tx, rx) = async_channel::bounded::<Record>(256);
    let writer = thread::Builder::new()
        .name("sovpet-log".into())
        .spawn(move || {
            let mut files = files::Files::new(root);
            while let Ok(record) = rx.recv_blocking() {
                if let Err(error) = files.append(record.day, &record.line) {
                    let _ = writeln!(
                        std::io::stderr(),
                        "Sovpet: logging disabled ({:?})",
                        error.kind()
                    );
                    break;
                }
            }
        })
        .ok()?;
    QUEUE.set(tx).ok()?;
    Some(Guard(Some(writer)))
}
