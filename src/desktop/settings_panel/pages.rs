// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::*;
use crate::ai::Mode;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Page {
    General,
    Model,
    Persona,
    Memory,
    Privacy,
}

impl Page {
    fn label(self) -> &'static str {
        match self {
            Self::General => "通用",
            Self::Model => "云端",
            Self::Persona => "性格提示词",
            Self::Memory => "记忆",
            Self::Privacy => "日志与隐私",
        }
    }
}

pub(super) fn group(title: &'static str) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(10.))
        .p(px(16.))
        .rounded(px(12.))
        .bg(rgb(0x222e33))
        .child(div().text_size(px(16.)).child(title))
}

pub(super) fn status(label: &'static str, on: bool) -> gpui::Div {
    div()
        .text_size(px(13.))
        .text_color(rgb(if on { 0x95dfc6 } else { 0xb8c6c6 }))
        .child(label)
}

impl Panel {
    pub(super) fn switch(&mut self, next: Page, cx: &mut Context<Self>) {
        if next == self.page {
            return;
        }
        self.cancel(cx);
        self.key.reset();
        self.enrolling = false;
        self.persona_editor = None;
        if next == Page::Memory {
            self.journal
                .update(cx, |state, cx| state.apply(Change::Read, cx));
        }
        self.page = next;
        cx.notify();
    }

    fn general_page(&self, cx: &Context<Self>) -> gpui::Div {
        let quiet = self.preferences.read(cx).quiet;
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                group("主动搭话")
                    .child(
                        row()
                            .justify_between()
                            .child(status(
                                if quiet {
                                    "勿扰已开启"
                                } else {
                                    "允许主动搭话"
                                },
                                !quiet,
                            ))
                            .child(
                                button(
                                    ("quiet", 0),
                                    if quiet {
                                        "关闭勿扰"
                                    } else {
                                        "开启勿扰"
                                    },
                                )
                                .on_click(cx.listener(|s, _, _, cx| s.toggle_quiet(cx))),
                            ),
                    )
                    .child(note(
                        "勿扰只在本次运行有效。暂停随机搭话和回归问候，不影响手动聊天和已设置的提醒。",
                    )),
            )
            .child(
                group("桌宠操作")
                    .child(note("Shift + 左键轻点　打开聊天"))
                    .child(note("按住左键拖动　　　移动桌宠"))
                    .child(note("右键轻点　　　　　隐藏到托盘，左键单击托盘图标恢复")),
            )
    }

    pub(super) fn toggle_quiet(&self, cx: &mut Context<Self>) {
        if let Ok(pet) = self.pet.read(cx) {
            pet.tray.set_quiet(!pet.tray.quiet());
        }
    }

    fn privacy_page(&self, cx: &Context<Self>) -> gpui::Div {
        let (title, policy) = crate::diagnostics::policy();
        div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(
                group(title)
                    .child(note(policy))
                    .child(note(
                        "每个文件最多 1 MiB。启动或换文件时自动清理，日志不上传。",
                    ))
                    .child(
                        row().child(button(("logs", 0), "打开日志目录").on_click(cx.listener(
                            |s, _, _, cx| {
                                if let Some(dir) = s.preferences.read(cx).store.logs() {
                                    cx.open_with_system(&dir);
                                }
                            },
                        ))),
                    ),
            )
            .child(
                group("数据与隐私")
                    .child(note("API Key 在当前 Windows 用户下加密保存，不写入日志。"))
                    .child(note(
                        "截图需要先预览、再确认发送。图文整轮不记录正文，也不进入记忆。",
                    ))
                    .child(note(
                        "记忆库和导出的 JSON 为明文。清空记忆不会删除导出文件或日志。",
                    ))
                    .child(
                        row().child(
                            button(("manage", 0), "管理记忆")
                                .on_click(cx.listener(|s, _, _, cx| s.switch(Page::Memory, cx))),
                        ),
                    ),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let prefs = self.preferences.read(cx);
        let (label, on) = match prefs.mode {
            Mode::DeepSeek => ("●  DeepSeek", true),
            Mode::InvalidConfig => ("配置有误", false),
            _ => ("●  离线", false),
        };
        let mut tabs = row().gap(px(4.));
        for (i, page) in [
            Page::General,
            Page::Model,
            Page::Persona,
            Page::Memory,
            Page::Privacy,
        ]
        .into_iter()
        .enumerate()
        {
            let active = self.page == page;
            tabs = tabs.child(
                div()
                    .id(("tab", i))
                    .cursor_pointer()
                    .rounded(px(7.))
                    .px(px(12.))
                    .py(px(7.))
                    .text_size(px(14.))
                    .text_color(rgb(if active { 0xd5fff0 } else { 0xb8c6c6 }))
                    .when(active, |d| d.bg(rgb(0x30534b)))
                    .when(!active, |d| d.hover(|s| s.bg(rgb(0x29363a))))
                    .child(page.label())
                    .on_click(cx.listener(move |s, _, _, cx| s.switch(page, cx))),
            );
        }
        let header = row()
            .justify_between()
            .px(px(18.))
            .py(px(13.))
            .bg(rgb(0x1b262b))
            .border_b_1()
            .border_color(rgb(0x314047))
            .child(tabs)
            .child(status(label, on));
        let content = match self.page {
            Page::Memory => self.memory_page(cx).into_any_element(),
            page => div()
                .id(("page", page as usize))
                .size_full()
                .overflow_y_scroll()
                .p(px(18.))
                .child(match page {
                    Page::Model => self.model_page(window, cx),
                    Page::Persona => self.persona_page(cx),
                    Page::General => self.general_page(cx),
                    Page::Privacy => self.privacy_page(cx),
                    Page::Memory => unreachable!(),
                })
                .into_any_element(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(0x172025))
            .text_color(rgb(0xf3f7f6))
            .text_size(px(15.))
            .line_height(px(22.))
            .child(header)
            .child(div().flex_1().min_h(px(0.)).child(content))
    }
}
