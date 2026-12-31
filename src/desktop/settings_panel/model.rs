// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use gpui::{FocusHandle, KeyDownEvent, MouseButton};
use zeroize::{Zeroize, Zeroizing};

use super::{
    pages::{group, status},
    *,
};
use crate::{
    ai::Mode,
    settings::{self, Change as Update, Store},
};

// Owned by the pet so a completed write still takes effect if the window closes.
pub(in crate::desktop) struct Preferences {
    pub(in crate::desktop) mode: Mode,
    pub(in crate::desktop) quiet: bool,
    pub(in crate::desktop) busy: bool,
    pub(super) store: Store,
    pub(super) saved: bool,
    pub(in crate::desktop) persona: settings::Persona,
    pub(super) persona_notice: &'static str,
    notice: &'static str,
}

impl Preferences {
    pub(in crate::desktop) fn new(store: Store, mode: Mode) -> Self {
        Self {
            mode,
            saved: store.has_key(),
            persona: store.persona(),
            persona_notice: "",
            store,
            quiet: false,
            busy: false,
            notice: "",
        }
    }

    pub(super) fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let mut new_persona = None;
        let message = match &update {
            Update::Persona(value) => {
                new_persona = Some(value.clone());
                if value.text().is_some() {
                    "性格已保存，下次云端请求生效。"
                } else {
                    "已恢复默认性格。"
                }
            }
            Update::Activate(_) => "已保存并开启云端，未发送测试请求。",
            Update::Save(_) => "密钥已替换，未发送测试请求。",
            Update::Delete => "已删除，云端已关闭。",
            Update::Enable(true) => "云端已开启，聊天和回归问候将使用 DeepSeek。",
            Update::Enable(false) => "已切换到离线。",
        };
        self.busy = true;
        cx.notify();
        let store = self.store.clone();
        cx.spawn(async move |this, cx| {
            let (result, mode, saved) = cx
                .background_executor()
                .spawn(async move {
                    let result = store.apply(update);
                    (result, store.mode(), store.has_key())
                })
                .await;
            let _ = this.update(cx, |prefs, cx| {
                prefs.busy = false;
                let ok = result.is_ok();
                let notice = match result {
                    Ok(()) => {
                        diag!(Info, "settings.saved", cloud = mode == Mode::DeepSeek);
                        message
                    }
                    Err(error) => {
                        diag!(
                            Warn,
                            "settings.failed",
                            code = crate::diagnostics::error_code(&error)
                        );
                        "保存失败，请检查配置文件和本机目录权限后重试。"
                    }
                };
                if let Some(persona) = new_persona {
                    if ok {
                        prefs.persona = persona;
                    }
                    prefs.persona_notice = notice;
                } else {
                    prefs.mode = mode;
                    prefs.saved = saved;
                    prefs.notice = notice;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Prompt {
    Enable,
    Delete,
    Replace,
}

// This is deliberately not a chat Composer. Only bullets enter text shaping;
// no copy, undo buffer, IME surrounding text, history, or send event exists.
pub(super) struct KeyEditor {
    pub(super) focus: FocusHandle,
    input: Zeroizing<String>,
    selected: bool,
    error: Option<&'static str>,
    pub(super) prompt: Option<Prompt>,
}

impl KeyEditor {
    pub(super) fn new(cx: &Context<Panel>) -> Self {
        Self {
            focus: cx.focus_handle(),
            input: Zeroizing::new(String::with_capacity(settings::MAX_KEY)),
            selected: false,
            error: None,
            prompt: None,
        }
    }

    pub(super) fn reset(&mut self) {
        self.input.zeroize();
        self.selected = false;
        self.error = None;
        self.prompt = None;
    }

    pub(super) fn insert(&mut self, value: &str) {
        if self.selected {
            self.reset();
        }
        if !settings::valid_key(value) || self.input.len() + value.len() > settings::MAX_KEY {
            self.reset();
            self.error = Some("请输入 1–512 个可见 ASCII 字符，不含空格、换行或 Bearer 前缀。");
            return;
        }
        self.error = None;
        self.input.push_str(value);
    }

    fn paste(&mut self, cx: &mut Context<Panel>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = Zeroizing::new(text);
            self.selected = true;
            self.insert(text.trim());
        } else {
            self.reset();
            self.error = Some("剪贴板里没有可粘贴的文字。");
        }
        cx.notify();
    }
}

impl Panel {
    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let stroke = &event.keystroke;
        if self.page != Page::Model || self.preferences.read(cx).busy || self.key.prompt.is_some() {
            return;
        }
        if stroke.modifiers.control {
            match stroke.key.as_str() {
                "v" => self.key.paste(cx),
                "a" => self.key.selected = true,
                _ => return,
            }
        } else if !stroke.modifiers.alt && !stroke.modifiers.platform {
            match stroke.key.as_str() {
                "backspace" if !self.key.selected => {
                    self.key.error = None;
                    self.key.input.pop();
                }
                "escape" | "delete" | "backspace" => self.key.reset(),
                "enter" => self.save_key(cx),
                "space" => self.key.insert(" "),
                _ => {
                    if let Some(ch) = &stroke.key_char {
                        self.key.insert(ch);
                    } else {
                        return;
                    }
                }
            }
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn save_key(&mut self, cx: &mut Context<Self>) {
        let prefs = self.preferences.read(cx);
        if prefs.busy || (!self.enrolling && prefs.mode != Mode::DeepSeek) {
            return;
        }
        if !settings::valid_key(&self.key.input) {
            self.key.error = Some("请先输入或粘贴 API Key。");
        } else if self.preferences.read(cx).saved {
            self.key.prompt = Some(Prompt::Replace);
        } else {
            self.write_key(cx);
        }
        cx.notify();
    }

    fn write_key(&mut self, cx: &mut Context<Self>) {
        let key = std::mem::replace(
            &mut self.key.input,
            Zeroizing::new(String::with_capacity(settings::MAX_KEY)),
        );
        let update = if self.enrolling {
            Update::Activate(key)
        } else {
            Update::Save(key)
        };
        self.update_model(update, cx);
    }

    fn update_model(&mut self, update: Update, cx: &mut Context<Self>) {
        self.enrolling = false;
        self.key.reset();
        self.preferences
            .update(cx, |prefs, cx| prefs.apply(update, cx));
        cx.notify();
    }

    pub(super) fn confirm_model(&mut self, cx: &mut Context<Self>) {
        match self.key.prompt.take() {
            Some(Prompt::Delete) => self.update_model(Update::Delete, cx),
            Some(Prompt::Enable) if !self.preferences.read(cx).saved => {
                self.enrolling = true;
                cx.notify();
            }
            Some(Prompt::Enable) => self.update_model(Update::Enable(true), cx),
            Some(Prompt::Replace) => self.write_key(cx),
            None => {}
        }
    }

    pub(super) fn switch_cloud(&mut self, cx: &mut Context<Self>) {
        if self.enrolling {
            self.enrolling = false;
            self.key.reset();
            cx.notify();
        } else if self.preferences.read(cx).mode == Mode::DeepSeek {
            self.update_model(Update::Enable(false), cx);
        } else {
            self.key.reset();
            self.key.prompt = Some(Prompt::Enable);
            cx.notify();
        }
    }

    pub(super) fn model_page(&self, window: &Window, cx: &Context<Self>) -> gpui::Div {
        let prefs = self.preferences.read(cx);
        let enabled = prefs.mode == Mode::DeepSeek;
        let saved = prefs.saved;
        let root = div().flex().flex_col().gap(px(14.));
        if prefs.busy {
            return root.child(note("正在保存…"));
        }
        if let Some(prompt) = self.key.prompt {
            let (title, info, label) = match prompt {
                Prompt::Enable => (
                    "确认开启 DeepSeek？",
                    "手动聊天、确认发送的截图和自动回归问候都会发送性格提示词，可能计费，没有每日上限。纯文字查时间可额外请求一次，发送本地日期、星期和时间（到秒）。提醒到点不联网。",
                    if saved {
                        "确认开启"
                    } else {
                        "同意并继续配置"
                    },
                ),
                Prompt::Delete => (
                    "删除本机 API Key？",
                    "将关闭云端并移除 Sovpet 保存的密钥。此操作不能撤销，不会吊销服务商那边的密钥。",
                    "确认删除",
                ),
                Prompt::Replace => (
                    "替换已保存的 API Key？",
                    "旧密钥会被覆盖，云端开关保持不变。不会发送测试请求。",
                    "确认替换",
                ),
            };
            return root.child(
                group(title).child(note(info)).child(
                    row()
                        .child(button(("model-cancel", 0), "取消").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.key.reset();
                                cx.notify();
                            },
                        )))
                        .child(
                            button(("model-confirm", 0), label)
                                .on_click(cx.listener(|s, _, _, cx| s.confirm_model(cx))),
                        ),
                ),
            );
        }
        if !enabled && !self.enrolling {
            let invalid = prefs.mode == Mode::InvalidConfig;
            let message = if invalid {
                "config.toml 无法读取，请检查配置。云端请求已停用。"
            } else {
                prefs.notice
            };
            return root
                .child(
                    group("DeepSeek Flash")
                        .child(
                            row()
                                .justify_between()
                                .child(status("云端已关闭", false))
                                .when(!invalid, |r| {
                                    r.child(
                                        button(("cloud", 0), "开启云端")
                                            .bg(rgb(0x19705f))
                                            .on_click(
                                                cx.listener(|s, _, _, cx| s.switch_cloud(cx)),
                                            ),
                                    )
                                }),
                        )
                        .child(note(
                            "目前只会收到本地固定回复。开启后可聊天、看图，并在你回来时主动问候。",
                        )),
                )
                .when(!message.is_empty(), |r| r.child(note(message)));
        }
        let focused = self.key.focus.is_focused(window);
        let empty = self.key.input.is_empty();
        let mask = if empty {
            if saved {
                "输入新密钥以替换"
            } else {
                "输入或粘贴 API Key"
            }
            .to_owned()
        } else {
            format!(
                "{}   {} 位",
                "•".repeat(self.key.input.len().min(15)),
                self.key.input.len()
            )
        };
        let field = div()
            .id("api-key")
            .track_focus(&self.key.focus)
            .cursor_text()
            .flex_1()
            .min_w(px(0.))
            .overflow_hidden()
            .whitespace_nowrap()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(7.))
            .border_1()
            .border_color(rgb(if focused { 0x83d5b7 } else { 0x45565a }))
            .bg(rgb(if self.key.selected && !empty {
                0x336459
            } else {
                0x162025
            }))
            .text_color(rgb(if empty { 0xa3b4b7 } else { 0xf0fbf7 }))
            .child(mask)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| {
                    s.key.focus.focus(w);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::key_down));
        let keys = group("API Key")
            .child(
                row()
                    .child(field)
                    .child(
                        button(("paste-key", 0), "粘贴").on_click(cx.listener(|s, _, w, cx| {
                            s.key.focus.focus(w);
                            s.key.paste(cx);
                        })),
                    )
                    .child(
                        button(("save-key", 0), if saved { "替换" } else { "保存并启用" })
                            .when(!empty, |b| b.bg(rgb(0x19705f)))
                            .on_click(cx.listener(|s, _, _, cx| s.save_key(cx))),
                    ),
            )
            .child(
                row()
                    .justify_between()
                    .child(status(
                        if saved {
                            "已保存 · 不回显旧密钥"
                        } else {
                            "尚未保存"
                        },
                        saved,
                    ))
                    .when(saved, |r| {
                        r.child(
                            button(("remove-key", 0), "删除")
                                .bg(rgb(0x583c3d))
                                .on_click(cx.listener(|s, _, _, cx| {
                                    s.key.reset();
                                    s.key.prompt = Some(Prompt::Delete);
                                    cx.notify();
                                })),
                        )
                    }),
            )
            .child(note(if empty {
                "仅在本机加密保存，不加 Bearer 前缀。保存不发测试请求。"
            } else {
                "Enter 确认 · Esc 清空 · 切换页面或窗口会丢弃未保存的密钥。"
            }));
        let cloud = group("DeepSeek Flash")
            .child(
                row()
                    .justify_between()
                    .child(status(
                        if enabled {
                            "云端已开启"
                        } else {
                            "等待配置 · 保存后启用"
                        },
                        enabled,
                    ))
                    .child(
                        button(
                            ("cloud", 0),
                            if enabled {
                                "关闭云端"
                            } else {
                                "取消开启"
                            },
                        )
                        .on_click(cx.listener(|s, _, _, cx| s.switch_cloud(cx))),
                    ),
            )
            .child(note(if enabled {
                "聊天与自动回归问候可能计费。查时间会多发一次本地日期和时间（到秒）。到点提醒只在本机显示。关闭云端保留密钥。"
            } else {
                "保存前仍为离线。保存后聊天和自动回归问候将使用 DeepSeek，可能计费。"
            }));
        let message = self
            .key
            .error
            .unwrap_or(if empty && enabled { prefs.notice } else { "" });
        root.child(keys)
            .when(!message.is_empty(), |r| r.child(note(message)))
            .child(cloud)
    }
}
