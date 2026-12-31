// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use super::{pages::group, *};
use crate::{
    ai::DEFAULT_PERSONA,
    settings::{Change as Update, Persona},
};

impl Panel {
    pub(super) fn edit_persona(
        &mut self,
        reset: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let stored = self.preferences.read(cx).persona.text();
        let text = if reset {
            DEFAULT_PERSONA
        } else {
            stored.unwrap_or(DEFAULT_PERSONA)
        }
        .to_owned();
        let editor = cx.new(|cx| Composer::persona(text, cx));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        self.persona_editor = Some(editor);
        self.error = None;
        cx.notify();
    }

    pub(super) fn save_persona(&mut self, cx: &mut Context<Self>) {
        if self.preferences.read(cx).busy {
            return;
        }
        let Some(input) = &self.persona_editor else {
            return;
        };
        let Some(text) = input.read(cx).prompt_text() else {
            self.error = Some("请完成输入法选词，并检查是否超过 2,000 字。");
            cx.notify();
            return;
        };
        let value = if text == DEFAULT_PERSONA {
            Persona::default()
        } else if let Some(custom) = Persona::custom(&text) {
            custom
        } else {
            self.error = Some("请填写性格提示词，或选择恢复默认。");
            cx.notify();
            return;
        };
        self.persona_editor = None;
        self.error = None;
        self.preferences
            .update(cx, |prefs, cx| prefs.apply(Update::Persona(value), cx));
        cx.notify();
    }

    pub(super) fn persona_page(&self, cx: &Context<Self>) -> gpui::Div {
        let prefs = self.preferences.read(cx);
        let custom = prefs.persona.text();
        let root = div().flex().flex_col().gap(px(12.));
        if prefs.busy {
            return root.child(note("正在保存…"));
        }
        let mut card = group("性格提示词")
            .child(note("设定称呼、语气和相处方式。性格会随文字聊天、确认发送的截图和自动回归问候发给 DeepSeek，计入用量。本机明文保存，请勿填写密钥或隐私。"));
        let reset = button(("persona-reset", 0), "恢复默认")
            .on_click(cx.listener(|s, _, w, cx| s.edit_persona(true, w, cx)));
        if let Some(input) = &self.persona_editor {
            card = card
                .child(div().w_full().h(px(188.)).child(input.clone()))
                .child(note(self.error.unwrap_or(
                    "最多 2,000 字 · Enter 换行 · 恢复默认后需保存 · 换页丢弃草稿",
                )))
                .child(
                    row()
                        .child(
                            button(("persona-save", 0), "保存")
                                .bg(rgb(0x19705f))
                                .on_click(cx.listener(|s, _, _, cx| s.save_persona(cx))),
                        )
                        .child(button(("persona-cancel", 0), "取消").on_click(cx.listener(
                            |s, _, _, cx| {
                                s.persona_editor = None;
                                s.error = None;
                                cx.notify();
                            },
                        )))
                        .child(reset),
                );
        } else {
            card = card
                .child(
                    row()
                        .justify_between()
                        .child(pages::status(
                            if custom.is_some() {
                                "自定义"
                            } else {
                                "内置默认"
                            },
                            custom.is_some(),
                        ))
                        .child(
                            row().when(custom.is_some(), |r| r.child(reset)).child(
                                button(("persona-edit", 0), "编辑").on_click(
                                    cx.listener(|s, _, w, cx| s.edit_persona(false, w, cx)),
                                ),
                            ),
                        ),
                )
                .when(!prefs.persona_notice.is_empty(), |r| {
                    r.child(note(prefs.persona_notice))
                })
                .child(div().child(custom.unwrap_or(DEFAULT_PERSONA).to_owned()));
        }
        root.child(card).child(note(
            "只改变说话风格，不改变工具权限、记忆规则或截图范围。离线回复和随机搭话不受影响。",
        ))
    }
}
