// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! Per-process conversation. The pet owns this even when all chat windows are closed.

use gpui::{App, Context, Entity, prelude::*};

use crate::{
    ai::Remembered,
    memory::{self, Book, Change, History, Store},
};

pub(super) struct Journal {
    store: Store,
    history: History,
    pub book: Book,
    pub busy: bool,
    pub failed: bool,
    pub status: String,
}

impl Journal {
    pub(super) fn open(store: Store, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut journal = Self {
                store,
                history: History::default(),
                book: Book::default(),
                busy: false,
                failed: false,
                status: String::new(),
            };
            journal.apply(Change::Read, cx);
            journal
        })
    }

    pub(super) fn enabled(&self) -> bool {
        self.book.enabled && !self.failed
    }

    pub(super) fn request(&self, input: &str) -> Option<memory::Context> {
        self.enabled().then(|| memory::Context {
            history: self.history.snapshot(&self.book),
            facts: self.book.recall(input, memory::now()),
            revision: self.book.revision,
            store: self.store.clone(),
        })
    }

    pub(super) fn complete(&mut self, turn: Remembered, reply: String, cx: &mut Context<Self>) {
        if !self.enabled() || self.busy || self.book.revision != turn.revision {
            diag!(
                Debug,
                "memory.turn_skipped",
                busy = self.busy,
                enabled = self.enabled()
            );
            return;
        }
        self.history.push(turn.input, reply);
        diag!(
            Debug,
            "memory.history",
            turns = self.history.turns().len(),
            candidates = turn.candidates.len()
        );
        if !turn.candidates.is_empty() {
            self.apply(Change::Learn(turn.candidates), cx);
        }
    }

    pub(super) fn reset(&mut self, cx: &mut Context<Self>) {
        diag!(Debug, "memory.new_conversation");
        self.history = History::default();
        if !self.failed {
            self.status = "已开始新对话，长期记忆未变。".into();
        }
        cx.notify();
    }

    pub(super) fn apply(&mut self, change: Change, cx: &mut Context<Self>) {
        let operation = match &change {
            Change::Read => "read",
            Change::Enable(true) => "enable",
            Change::Enable(false) => "disable",
            Change::Learn(_) => "learn",
            Change::Edit(..) => "edit",
            Change::Resolve(..) => "resolve",
            Change::Delete(_) => "delete",
            Change::Clear => "clear",
            Change::Export => "export",
        };
        if self.busy || (self.failed && !matches!(change, Change::Read)) {
            diag!(
                Debug,
                "memory.skipped",
                op = operation,
                busy = self.busy,
                failed = self.failed
            );
            return;
        }
        let started = std::time::Instant::now();
        diag!(Debug, "memory.start", op = operation);
        let at = memory::now();
        let reading = matches!(change, Change::Read);
        let exporting = matches!(change, Change::Export);
        let message = match &change {
            Change::Read | Change::Learn(_) => String::new(),
            Change::Export => format!("已导出到 %LOCALAPPDATA%\\Sovpet\\memory-export-{at}.json"),
            Change::Enable(true) => "已开启。仅启用 DeepSeek 后的纯文字聊天使用记忆。".into(),
            Change::Enable(false) => "已关闭并清空本次上下文，长期记忆仍在本机。".into(),
            _ => "已更新，并清除本次上下文以免旧内容再次出现。".into(),
        };
        // A manual correction or deletion must also discard the oldest possible
        // source of the same fact. No disk history exists to re-extract it from.
        if !matches!(change, Change::Learn(_) | Change::Read | Change::Export) {
            self.history = History::default();
        }
        if matches!(change, Change::Enable(false)) {
            self.book.enabled = false;
        }
        self.busy = true;
        cx.notify();
        let store = self.store.clone();
        let revision = self.book.revision;
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { store.apply(revision, change, at) })
                .await;
            match &result {
                Ok(book) => diag!(
                    Debug,
                    "memory.end",
                    op = operation,
                    enabled = book.enabled,
                    facts = book.facts.len(),
                    pending = book
                        .facts
                        .iter()
                        .filter(|fact| fact.pending.is_some())
                        .count(),
                    elapsed_ms = started.elapsed().as_millis()
                ),
                Err(error) => diag!(
                    Warn,
                    "memory.failed",
                    op = operation,
                    code = crate::diagnostics::error_code(error),
                    elapsed_ms = started.elapsed().as_millis()
                ),
            }
            let _ = this.update(cx, |state, cx| {
                state.busy = false;
                match result {
                    Ok(book) => {
                        if !book.enabled || (reading && book.revision != revision) {
                            state.history = History::default();
                        }
                        state.book = book;
                        state.failed = false;
                        state.status = message;
                    }
                    Err(_) if exporting => state.status = "导出失败，请检查本机存储后重试。".into(),
                    Err(_) => {
                        state.history = History::default();
                        state.failed = true;
                        state.status =
                            "记忆读写失败，操作未确认。本次暂停使用，请重新加载核对。".into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}
