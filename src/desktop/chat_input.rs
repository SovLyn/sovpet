// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, GlobalElementId,
    InspectorElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ShapedLine, Style, TextRun, UTF16Selection, Window, div, fill, point, prelude::*, px,
    relative, rgb, size,
};

const KEY_CONTEXT: &str = "SovpetChatComposer";
const LIMIT: usize = 256;
const LINE_HEIGHT: f32 = 22.;

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = sovpet_chat, no_json, no_register)]
enum Edit {
    Send,
    Cancel,
    Left(bool),
    Right(bool),
    Home(bool),
    End(bool),
    Backspace,
    Delete,
    SelectAll,
    Copy,
    Cut,
    Paste,
}

pub(super) fn bind_keys(cx: &mut App) {
    cx.bind_keys(
        [
            ("enter", Edit::Send),
            ("escape", Edit::Cancel),
            ("left", Edit::Left(false)),
            ("right", Edit::Right(false)),
            ("shift-left", Edit::Left(true)),
            ("shift-right", Edit::Right(true)),
            ("home", Edit::Home(false)),
            ("end", Edit::End(false)),
            ("shift-home", Edit::Home(true)),
            ("shift-end", Edit::End(true)),
            ("backspace", Edit::Backspace),
            ("delete", Edit::Delete),
            ("ctrl-a", Edit::SelectAll),
            ("ctrl-c", Edit::Copy),
            ("ctrl-x", Edit::Cut),
            ("ctrl-v", Edit::Paste),
        ]
        .map(|(key, action)| KeyBinding::new(key, action, Some(KEY_CONTEXT))),
    );
}

pub(super) enum ComposerEvent {
    Sent(String),
    Cancelled,
}

pub(super) struct Composer {
    focus: FocusHandle,
    text: String,
    // Byte offsets, always on scalar boundaries. Keep the anchor fixed on shift/drag.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    before_mark: Option<(String, usize, usize)>,
    over_limit: bool,
    dragging: bool,
    layout: Option<LineGeometry>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub(super) fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            text: String::new(),
            anchor: 0,
            caret: 0,
            marked: None,
            before_mark: None,
            over_limit: false,
            dragging: false,
            layout: None,
        }
    }

    pub(super) fn focus(&self, window: &mut Window, _cx: &mut App) {
        self.focus.focus(window);
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn move_caret(&mut self, index: usize, extend: bool) {
        self.caret = index;
        if !extend {
            self.anchor = index;
        }
    }

    fn edit(&mut self, action: &Edit, _: &mut Window, cx: &mut Context<Self>) {
        // The Windows backend also leaves key-down handling to the IME while marked.
        if self.marked.is_some() {
            cx.propagate();
            return;
        }
        let selection = self.selection();
        match *action {
            Edit::Send => self.send(cx),
            Edit::Cancel => self.cancel(cx),
            Edit::Left(false) if !selection.is_empty() => self.move_caret(selection.start, false),
            Edit::Right(false) if !selection.is_empty() => self.move_caret(selection.end, false),
            Edit::Left(extend) => self.move_caret(self.previous_scalar(), extend),
            Edit::Right(extend) => self.move_caret(self.next_scalar(), extend),
            Edit::Home(extend) => self.move_caret(0, extend),
            Edit::End(extend) => self.move_caret(self.text.len(), extend),
            Edit::SelectAll => {
                self.anchor = 0;
                self.caret = self.text.len();
            }
            Edit::Backspace | Edit::Delete => {
                let range = if !selection.is_empty() {
                    selection
                } else if *action == Edit::Backspace {
                    self.previous_scalar()..self.caret
                } else {
                    self.caret..self.next_scalar()
                };
                self.commit(range, "");
            }
            Edit::Copy | Edit::Cut if !selection.is_empty() => {
                cx.write_to_clipboard(ClipboardItem::new_string(
                    self.text[selection.clone()].into(),
                ));
                if *action == Edit::Cut {
                    self.commit(selection, "");
                }
            }
            Edit::Paste => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.commit(selection, &text);
                }
            }
            Edit::Copy | Edit::Cut => {}
        }
        cx.notify();
    }

    fn send(&self, cx: &mut Context<Self>) {
        if self.marked.is_none()
            && let Some(message) = sendable(&self.text)
        {
            cx.emit(ComposerEvent::Sent(message.to_owned()));
        }
    }

    fn cancel(&self, cx: &mut Context<Self>) {
        if self.marked.is_none() {
            cx.emit(ComposerEvent::Cancelled);
        }
    }

    fn previous_scalar(&self) -> usize {
        self.text[..self.caret]
            .char_indices()
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_scalar(&self) -> usize {
        self.text[self.caret..]
            .chars()
            .next()
            .map_or(self.caret, |ch| self.caret + ch.len_utf8())
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window);
        if self.marked.is_none()
            && let Some(index) = self.mouse_index(event.position)
        {
            self.dragging = true;
            self.move_caret(index, event.modifiers.shift);
            cx.notify();
        }
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        if self.dragging
            && self.marked.is_none()
            && let Some(index) = self.mouse_index(event.position)
        {
            self.move_caret(index, true);
            cx.notify();
        }
    }

    fn mouse_index(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        if self.text.is_empty() {
            return Some(0);
        }
        (layout.line.text.as_ref() == self.text)
            .then(|| self.text.floor_char_boundary(layout.index_at(position.x)))
    }

    fn target(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .map(|range| from_utf16(&self.text, range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }

    fn commit(&mut self, range: Range<usize>, text: &str) {
        let text = single_line(text, false);
        self.over_limit = !fits(&self.text, &range, &text);
        let cancelling_mark = text.is_empty() && self.marked.as_ref() == Some(&range);
        if self.over_limit || cancelling_mark {
            self.restore_before_mark();
        } else {
            let caret = range.start + text.len();
            self.text.replace_range(range, &text);
            self.move_caret(caret, false);
        }
        self.marked = None;
        self.before_mark = None;
    }

    fn restore_before_mark(&mut self) {
        if let Some((text, anchor, caret)) = self.before_mark.take() {
            self.text = text;
            self.anchor = anchor;
            self.caret = caret;
        }
    }
}

fn sendable(text: &str) -> Option<&str> {
    let text = text.trim();
    (!text.is_empty()).then_some(text)
}

fn single_line(text: &str, preserve_offsets: bool) -> String {
    let mut chars = text.chars().peekable();
    let mut line = String::new();
    while let Some(ch) = chars.next() {
        if !preserve_offsets && ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        // These substitutions are all one UTF-16 unit, so marked-text offsets stay valid.
        line.push(
            if ch.is_control() || matches!(ch, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                ch
            },
        );
    }
    line
}

fn fits(text: &str, replaced: &Range<usize>, inserted: &str) -> bool {
    text[..replaced.start]
        .chars()
        .chain(text[replaced.end..].chars())
        .chain(inserted.chars())
        .take(LIMIT + 1)
        .count()
        <= LIMIT
}

fn from_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    // A caret inside a surrogate pair rounds down; a nonempty range covers the full scalar.
    fn offset(text: &str, target: usize, round_up: bool) -> usize {
        let mut units = 0;
        for (byte, ch) in text.char_indices() {
            let next = units + ch.len_utf16();
            if target < next {
                return if round_up && target > units {
                    byte + ch.len_utf8()
                } else {
                    byte
                };
            }
            units = next;
        }
        text.len()
    }
    let start = offset(text, range.start, false);
    let end = if range.start < range.end {
        offset(text, range.end, true)
    } else {
        start
    };
    start..end
}

fn to_utf16(text: &str, range: Range<usize>) -> Range<usize> {
    let start = text[..range.start].encode_utf16().count();
    start..start + text[range].encode_utf16().count()
}

impl EntityInputHandler for Composer {
    fn text_for_range(
        &mut self,
        requested: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = from_utf16(&self.text, requested);
        *actual_range = Some(to_utf16(&self.text, range.clone()));
        Some(self.text[range].to_owned())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: to_utf16(&self.text, self.selection()),
            reversed: self.caret < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.clone().map(|range| to_utf16(&self.text, range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.over_limit = self.text.chars().take(LIMIT + 1).count() > LIMIT;
        if self.over_limit {
            self.restore_before_mark();
        }
        self.before_mark = None;
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit(self.target(range_utf16), text);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let replaced = self.target(range_utf16);
        if text.is_empty() && self.marked.as_ref() == Some(&replaced) {
            self.commit(replaced, "");
            cx.notify();
            return;
        }
        if self.before_mark.is_none() && !text.is_empty() {
            self.before_mark = Some((self.text.clone(), self.anchor, self.caret));
        }
        self.over_limit = false;
        // Let the IME keep its entire preedit, even if the eventual commit will not fit.
        let text = single_line(text, true);
        let start = replaced.start;
        let end = start + text.len();
        let selection =
            selected_utf16.map_or(text.len()..text.len(), |range| from_utf16(&text, range));
        self.text.replace_range(replaced, &text);
        self.marked = (!text.is_empty()).then_some(start..end);
        self.anchor = start + selection.start;
        self.caret = start + selection.end;
        self.dragging = false;
        if self.marked.is_none() {
            self.before_mark = None;
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // GPUI Windows uses this in client coordinates and applies its own DPI scaling.
        let range = from_utf16(&self.text, range_utf16);
        let layout = self.layout.as_ref()?;
        let x =
            |index| (bounds.left() + layout.local_x(index)).clamp(bounds.left(), bounds.right());
        let (first, last) = (x(range.start), x(range.end));
        Some(Bounds::from_corners(
            point(first.min(last), bounds.top()),
            point(first.max(last), bounds.bottom()),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.layout.as_ref()?.bounds.localize(&position)?;
        let index = self.mouse_index(position)?;
        Some(self.text[..index].encode_utf16().count())
    }
}

struct LineGeometry {
    line: ShapedLine,
    bounds: Bounds<Pixels>,
    scroll: Pixels,
    placeholder: bool,
}

impl LineGeometry {
    fn local_x(&self, index: usize) -> Pixels {
        if self.placeholder {
            px(0.)
        } else {
            self.line.x_for_index(index) - self.scroll
        }
    }

    fn index_at(&self, x: Pixels) -> usize {
        self.line
            .closest_index_for_x(x - self.bounds.left() + self.scroll)
    }
}

struct EditorLine(Entity<Composer>);

impl IntoElement for EditorLine {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for EditorLine {
    type RequestLayoutState = ();
    type PrepaintState = Option<LineGeometry>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(LINE_HEIGHT).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let editor = self.0.read(cx);
        let placeholder = editor.text.is_empty();
        let text = if placeholder {
            "说点什么…"
        } else {
            &editor.text
        };
        let line = window.text_system().shape_line(
            text.to_owned().into(),
            px(15.),
            &[TextRun {
                len: text.len(),
                font: window.text_style().font(),
                color: rgb(if placeholder { 0x697568 } else { 0x202d24 }).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let caret = if placeholder {
            px(0.)
        } else {
            line.x_for_index(editor.caret)
        };
        let visible = (bounds.size.width - px(2.)).max(px(0.));
        let previous = editor
            .layout
            .as_ref()
            .map_or(px(0.), |layout| layout.scroll);
        let scroll = previous
            .min((line.width - visible).max(px(0.)))
            .clamp((caret - visible).max(px(0.)), caret);
        Some(LineGeometry {
            line,
            bounds,
            scroll,
            placeholder,
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(layout) = prepaint.take() else {
            return;
        };
        let editor = self.0.read(cx);
        let focus = editor.focus.clone();
        let selection = editor.selection();
        let marked = editor.marked.clone();
        let caret = editor.caret;
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);

        let x = |index| bounds.left() + layout.local_x(index);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            if !selection.is_empty() {
                let (a, b) = (x(selection.start), x(selection.end));
                window.paint_quad(fill(
                    Bounds::from_corners(
                        point(a.min(b), bounds.top() + px(2.)),
                        point(a.max(b), bounds.bottom() - px(2.)),
                    ),
                    rgb(0xcce8d5),
                ));
            }
            let _ = layout.line.paint(
                point(bounds.left() - layout.scroll, bounds.top()),
                px(LINE_HEIGHT),
                window,
                cx,
            );
            if let Some(range) = marked {
                let (a, b) = (x(range.start), x(range.end));
                window.paint_quad(fill(
                    Bounds::new(
                        point(a.min(b), bounds.bottom() - px(2.)),
                        size((a - b).abs(), px(1.)),
                    ),
                    rgb(0x276348),
                ));
            }
            if selection.is_empty() && focus.is_focused(window) {
                window.paint_quad(fill(
                    Bounds::new(
                        point(x(caret), bounds.top() + px(3.)),
                        size(px(1.), px(16.)),
                    ),
                    rgb(0x276348),
                ));
            }
        });
        self.0.update(cx, |editor, _| editor.layout = Some(layout));
    }
}

impl Render for Composer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let composing = self.marked.is_some();
        let can_send = !composing && sendable(&self.text).is_some();
        let (status, status_color) = if composing {
            ("正在选字…", 0x276348)
        } else if self.over_limit {
            ("最多 256 个字符", 0x994518)
        } else {
            ("Enter 发送 · Esc 取消", 0x687568)
        };
        div()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::edit))
            .size_full()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(8.))
            .px(px(12.))
            .bg(rgb(0xf5f8f4))
            .text_color(rgb(0x202d24))
            .child(
                div()
                    .text_size(px(13.))
                    .line_height(px(16.))
                    .child("和桌宠说句话"),
            )
            .child(
                div()
                    .w_full()
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(if self.focus.is_focused(window) {
                        0x54876a
                    } else {
                        0xc5cfc4
                    }))
                    .bg(rgb(0xffffff))
                    .cursor(CursorStyle::IBeam)
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
                    .on_mouse_move(cx.listener(Self::mouse_move))
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.dragging = false),
                    )
                    .on_mouse_up_out(
                        MouseButton::Left,
                        cx.listener(|this, _, _, _| this.dragging = false),
                    )
                    .child(EditorLine(cx.entity())),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(rgb(status_color))
                            .child(status),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(
                                div()
                                    .id("sovpet-chat-cancel")
                                    .h(px(28.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .text_size(px(13.))
                                    .text_color(rgb(if composing { 0x788678 } else { 0x314437 }))
                                    .bg(rgb(0xe7eee6))
                                    .when(!composing, |button| {
                                        button.cursor_pointer().hover(|s| s.bg(rgb(0xdce9de)))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx)))
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .id("sovpet-chat-send")
                                    .h(px(28.))
                                    .px(px(12.))
                                    .flex()
                                    .items_center()
                                    .rounded(px(5.))
                                    .text_size(px(13.))
                                    .text_color(rgb(if can_send { 0xffffff } else { 0x586d5d }))
                                    .bg(rgb(if can_send { 0x276348 } else { 0xdce9de }))
                                    .when(can_send, |button| {
                                        button.cursor_pointer().hover(|s| s.bg(rgb(0x1e513a)))
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.send(cx)))
                                    .child("发送"),
                            ),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_ranges_never_split_a_surrogate_pair() {
        let text = "你😀e\u{0301}";
        assert_eq!(from_utf16(text, 2..2), 3..3);
        assert_eq!(&text[from_utf16(text, 2..3)], "😀");
        assert_eq!(&text[from_utf16(text, 1..2)], "😀");
        assert_eq!(from_utf16(text, 9..99), text.len()..text.len());
        assert_eq!(to_utf16(text, 3..7), 1..3);
    }

    #[test]
    fn line_breaks_and_controls_are_normalized() {
        assert_eq!(
            single_line("你\r\n好\t😀\u{2028}a\u{2029}b\0", false),
            "你 好 😀 a b "
        );
        let preedit = "😀\r\n词";
        let normalized = single_line(preedit, true);
        assert_eq!(
            preedit.encode_utf16().count(),
            normalized.encode_utf16().count()
        );
        assert_eq!(&normalized[from_utf16(&normalized, 4..5)], "词");
    }

    #[test]
    fn whitespace_does_not_send_and_limit_counts_scalars_not_bytes() {
        assert_eq!(sendable(" \t\u{3000}"), None);
        assert_eq!(sendable(" 你好 😀 "), Some("你好 😀"));
        let body = "猫".repeat(LIMIT);
        assert!(!fits(&body, &(0..0), "😀"));
        assert!(fits(&body, &(0..3), "😀"));
        assert!(!fits(&body, &(0..3), "e\u{0301}"));
    }
}
