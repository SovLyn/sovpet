// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

//! One settings window, including the original memory manager.

mod model;
mod pages;
mod persona;
#[cfg(test)]
mod tests;

use model::KeyEditor;
pub(super) use model::Preferences;
use pages::Page;

use anyhow::Result;
use gpui::{
    AsyncApp, Context, Entity, SharedString, Subscription, TitlebarOptions, Window, WindowBounds,
    WindowHandle, WindowOptions, div, prelude::*, px, rgb, size,
};

use super::{
    Pet,
    chat_input::{Composer, ComposerEvent},
    journal::Journal,
};
use crate::memory::{self, Change, Fact};

pub(super) fn open(pet: WindowHandle<Pet>, memory: bool, cx: &mut AsyncApp) -> Result<()> {
    let (existing, journal, preferences) = pet.read_with(cx, |p, _| {
        (p.settings_panel, p.journal.clone(), p.preferences.clone())
    })?;
    if let Some(window) = existing
        && window
            .update(cx, |panel, w, cx| {
                if memory {
                    panel.switch(Page::Memory, cx);
                }
                crate::platform::focus_panel(w);
            })
            .is_ok()
    {
        return Ok(());
    }
    pet.update(cx, |p, _, cx| {
        p.dismiss_aside(cx);
        p.dismiss_chat(cx);
    })?;
    let panel = cx.update(|cx| {
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions {
                title: Some("Sovpet · 设置".into()),
                ..Default::default()
            }),
            window_bounds: Some(WindowBounds::centered(size(px(636.), px(570.)), cx)),
            window_min_size: Some(size(px(548.), px(444.))),
            ..Default::default()
        };
        cx.open_window(options, |window, cx| {
            cx.new(|cx: &mut Context<Panel>| {
                cx.observe(&journal, |_, _, cx| cx.notify()).detach();
                cx.observe(&preferences, |_, _, cx| cx.notify()).detach();
                cx.observe_window_activation(window, |panel, w, cx| {
                    if !w.is_window_active() {
                        panel.key.reset();
                        cx.notify();
                    }
                })
                .detach();
                if memory {
                    journal.update(cx, |j, cx| j.apply(Change::Read, cx));
                }
                Panel {
                    pet,
                    preferences,
                    page: if memory { Page::Memory } else { Page::Model },
                    key: KeyEditor::new(cx),
                    enrolling: false,
                    persona_editor: None,
                    journal,
                    editor: None,
                    confirm: None,
                    error: None,
                }
            })
        })
    })??;
    pet.update(cx, |p, _, cx| {
        diag!(Debug, "settings.open", memory = memory);
        p.settings_panel = Some(panel);
        p.sync_asides(pet, cx);
    })
}

pub(super) struct Panel {
    pet: WindowHandle<Pet>,
    preferences: Entity<Preferences>,
    page: Page,
    key: KeyEditor,
    enrolling: bool,
    persona_editor: Option<Entity<Composer>>,
    journal: Entity<Journal>,
    editor: Option<Editor>,
    confirm: Option<Confirm>,
    error: Option<&'static str>,
}

struct Editor {
    topic: String,
    input: Entity<Composer>,
    _events: Subscription,
}

pub(super) enum Confirm {
    Enable,
    Clear,
    Export,
    Delete(String),
}

impl Confirm {
    fn prompt(&self) -> String {
        match self {
            Self::Enable => "允许在手动纯文字聊天中发送最近对话与相关记忆，并把模型从本人原话选出的事实保存在本机？这会增加用量。".into(),
            Self::Clear => "清空全部长期记忆、待确认项和当前对话？保留开关，不删除已导出的文件。".into(),
            Self::Export => "将长期记忆和待确认项导出为本机明文 JSON？文件另存于 %LOCALAPPDATA%\\Sovpet，需自行删除。".into(),
            Self::Delete(topic) => format!("删除「{topic}」及其待确认项？同时清空当前对话。"),
        }
    }
}

fn button(id: (&'static str, usize), label: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_shrink_0()
        .cursor_pointer()
        .rounded(px(6.))
        .bg(rgb(0x365550))
        .hover(|s| s.bg(rgb(0x46716a)))
        .px(px(10.))
        .py(px(5.))
        .text_size(px(13.))
        .line_height(px(20.))
        .text_color(rgb(0xf8fcfc))
        .child(label)
}

fn row() -> gpui::Div {
    div().flex().items_center().gap(px(8.)).flex_shrink_0()
}

fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .text_color(rgb(0xb8c6c6))
        .text_size(px(13.))
        .line_height(px(20.))
        .child(text.into())
}

impl Panel {
    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.editor = None;
        self.confirm = None;
        self.error = None;
        cx.notify();
    }

    pub(super) fn ask(&mut self, choice: Confirm, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.confirm = Some(choice);
    }

    fn apply(&mut self, change: Change, cx: &mut Context<Self>) {
        self.cancel(cx);
        self.journal.update(cx, |j, cx| j.apply(change, cx));
    }

    pub(super) fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(choice) = self.confirm.take() else {
            return;
        };
        self.apply(
            match choice {
                Confirm::Clear => Change::Clear,
                Confirm::Enable => Change::Enable(true),
                Confirm::Export => Change::Export,
                Confirm::Delete(topic) => Change::Delete(topic),
            },
            cx,
        );
    }

    pub(super) fn edit(
        &mut self,
        topic: String,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.cancel(cx);
        let input = cx.new(|cx| Composer::correction(text, cx));
        let events = cx.subscribe(&input, |this, _, event, cx| match event {
            ComposerEvent::Sent(turn) => this.save(turn.text.trim().to_owned(), cx),
            ComposerEvent::Cancelled => this.cancel(cx),
            ComposerEvent::Capture => {}
        });
        input.update(cx, |editor, cx| editor.focus(window, cx));
        self.editor = Some(Editor {
            topic,
            input,
            _events: events,
        });
    }

    fn save(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        if !memory::valid_text(&text) {
            self.error = Some("请用 1–80 字单行文字，不含敏感信息或指令。");
            cx.notify();
            return;
        }
        self.apply(Change::Edit(editor.topic.clone(), text), cx);
    }

    fn card(&self, i: usize, fact: &Fact, cx: &Context<Self>) -> gpui::Div {
        let topic = fact.topic.clone();
        let text = fact.text.clone();
        let delete = topic.clone();
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(12.))
            .rounded(px(10.))
            .flex_shrink_0()
            .bg(rgb(0x252f34))
            .child(note(format!(
                "{} · {}　{}　{}",
                fact.kind.label(),
                topic,
                fact.source,
                fact.local_time
            )))
            .child(text.clone());
        let mut actions = row();
        if let Some(pending) = &fact.pending {
            let accept = topic.clone();
            let reject = topic.clone();
            card = card.child(
                div()
                    .text_color(rgb(0xffd5a3))
                    .child(format!("待确认 · 本人新原话：{pending}")),
            );
            actions = actions
                .child(button(("accept", i), "用新说法").on_click(cx.listener(
                    move |s, _, _, cx| s.apply(Change::Resolve(accept.clone(), true), cx),
                )))
                .child(button(("reject", i), "保留原话").on_click(cx.listener(
                    move |s, _, _, cx| s.apply(Change::Resolve(reject.clone(), false), cx),
                )));
        }
        card.child(
            actions
                .child(button(("edit", i), "纠正").on_click(
                    cx.listener(move |s, _, w, cx| s.edit(topic.clone(), text.clone(), w, cx)),
                ))
                .child(button(("delete", i), "删除").on_click(
                    cx.listener(move |s, _, _, cx| s.ask(Confirm::Delete(delete.clone()), cx)),
                )),
        )
    }
}

impl Panel {
    fn memory_page(&self, cx: &Context<Self>) -> gpui::Div {
        let state = self.journal.read(cx);
        let on = state.enabled();
        let count = state.book.facts.len();
        let switch = if on { "已开启" } else { "未开启" };
        let info = "开启后，仅手动纯文字聊天会向 DeepSeek 附带最近 6 轮（共 4,000 字内）和最多 5 条相关记忆，可能增加费用。每轮最多提取 2 条，本机明文保存。项目 90 天未更新过期，其余保留至删除。";
        let mut root = div()
            .size_full()
            .min_h(px(0.))
            .bg(rgb(0x172025))
            .text_color(rgb(0xf3f7f6))
            .text_size(px(15.))
            .line_height(px(22.))
            .p(px(18.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                row()
                    .justify_between()
                    .child(div().text_size(px(21.)).child("记忆"))
                    .child(note(format!("{switch} · {count} / {} 条", memory::LIMIT))),
            )
            .child(note(info));
        if state.busy {
            return root.child(note("正在更新…"));
        }
        if state.failed {
            return root.child(note(state.status.clone())).child(
                button(("retry", 0), "重新加载")
                    .on_click(cx.listener(|s, _, _, cx| s.apply(Change::Read, cx))),
            );
        }
        if let Some(confirm) = &self.confirm {
            return root.child(confirm.prompt()).child(
                row()
                    .child(
                        button(("cancel", 0), "取消")
                            .on_click(cx.listener(|s, _, _, cx| s.cancel(cx))),
                    )
                    .child(
                        button(("confirm", 0), "确认")
                            .on_click(cx.listener(|s, _, _, cx| s.confirm(cx))),
                    ),
            );
        }
        if let Some(editor) = &self.editor {
            return root
                .child(format!("纠正「{}」 · 保存后会清除当前对话", editor.topic))
                .child(div().w_full().h(px(84.)).child(editor.input.clone()))
                .child(note(
                    self.error.unwrap_or("最多 80 字，Enter 保存，Esc 取消。"),
                ))
                .child(
                    row()
                        .child(
                            button(("cancel", 0), "取消")
                                .on_click(cx.listener(|s, _, _, cx| s.cancel(cx))),
                        )
                        .child(
                            button(("save", 0), "保存").on_click(cx.listener(|s, _, _, cx| {
                                if let Some(text) =
                                    s.editor.as_ref().and_then(|e| e.input.read(cx).corrected())
                                {
                                    s.save(text, cx);
                                }
                            })),
                        ),
                );
        }
        root = root.child(
            row()
                .child(
                    button(("toggle", 0), if on { "关闭记忆" } else { "开启记忆" }).on_click(
                        cx.listener(move |s, _, _, cx| {
                            if on {
                                s.apply(Change::Enable(false), cx)
                            } else {
                                s.ask(Confirm::Enable, cx)
                            }
                        }),
                    ),
                )
                .child(
                    button(("new", 0), "新对话").on_click(cx.listener(|s, _, _, cx| {
                        let _ = s
                            .pet
                            .update(cx, |pet, _, cx| pet.new_conversation(s.pet, cx));
                    })),
                )
                .when(count > 0, |bar| {
                    bar.child(
                        button(("export", 0), "导出")
                            .on_click(cx.listener(|s, _, _, cx| s.ask(Confirm::Export, cx))),
                    )
                    .child(
                        button(("clear", 0), "清空")
                            .on_click(cx.listener(|s, _, _, cx| s.ask(Confirm::Clear, cx))),
                    )
                }),
        );
        if !state.status.is_empty() {
            root = root.child(note(state.status.clone()));
        }
        if count == 0 {
            return root.child(note(
                "还没有长期记忆。新对话会清除当前上下文和待提醒事项，不删除长期记忆。",
            ));
        }
        if count == memory::LIMIT {
            root = root.child(note("已达上限，新主题不会自动替换旧记忆。"));
        }
        let facts = state.book.facts.clone();
        root.child(
            div()
                .id("facts")
                .flex()
                .flex_col()
                .gap(px(10.))
                .flex_1()
                .min_h(px(0.))
                .overflow_y_scroll()
                .children(facts.iter().enumerate().map(|(i, f)| self.card(i, f, cx))),
        )
    }
}
