// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: TDM reserved under EU 2019/790 Art. 4(3), subject to LICENSE

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, GlobalElementId,
    InspectorElementId, KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels,
    Point, ScrollWheelEvent, ShapedLine, Style, TextRun, UTF16Selection, Window, div, fill, point,
    prelude::*, px, relative, rgb, size,
};

use super::attachment::{Attachment, Prepared, Turn};
use crate::{
    ai::INPUT_LIMIT as LIMIT,
    platform::chat::{CHAT_LINE_HEIGHT, COMPOSER_MAX_ROWS, Kind, PREVIEW_HEIGHT},
};

const KEY_CONTEXT: &str = "SovpetChatComposer";
const LINE_HEIGHT: f32 = CHAT_LINE_HEIGHT as f32;

#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = sovpet_chat, no_json, no_register)]
pub(super) enum Edit {
    Send,
    NewLine,
    Cancel,
    Left(bool),
    Right(bool),
    Up(bool),
    Down(bool),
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
            ("ctrl-enter", Edit::NewLine),
            ("escape", Edit::Cancel),
            ("left", Edit::Left(false)),
            ("right", Edit::Right(false)),
            ("shift-left", Edit::Left(true)),
            ("shift-right", Edit::Right(true)),
            ("up", Edit::Up(false)),
            ("down", Edit::Down(false)),
            ("shift-up", Edit::Up(true)),
            ("shift-down", Edit::Down(true)),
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
    Capture,
    Sent(Turn),
    Cancelled,
}

#[derive(PartialEq, Eq)]
enum Field {
    Chat,
    Correction,
    Persona,
}

pub(super) struct Composer {
    focus: FocusHandle,
    cloud: bool,
    with_memory: bool,
    field: Field,
    attachment: Attachment,
    submitted: bool,
    text: String,
    // Byte offsets, always on scalar boundaries. Keep the anchor fixed on shift/drag.
    anchor: usize,
    caret: usize,
    marked: Option<Range<usize>>,
    before_mark: Option<(String, usize, usize)>,
    over_limit: bool,
    dragging: bool,
    layout: Option<EditorGeometry>,
    preferred_x: Option<Pixels>,
    wheel_y: Option<Pixels>,
}

impl EventEmitter<ComposerEvent> for Composer {}

impl Composer {
    pub(super) fn new(cloud: bool, with_memory: bool, cx: &mut Context<Self>) -> Self {
        cx.on_release(|this, cx| this.attachment.clear(None, cx))
            .detach();
        Self {
            focus: cx.focus_handle(),
            cloud,
            with_memory,
            field: Field::Chat,
            attachment: Attachment::Empty,
            submitted: false,
            text: String::new(),
            anchor: 0,
            caret: 0,
            marked: None,
            before_mark: None,
            over_limit: false,
            dragging: false,
            layout: None,
            preferred_x: None,
            wheel_y: None,
        }
    }

    pub(super) fn correction(text: String, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(false, false, cx);
        editor.field = Field::Correction;
        editor.commit(0..0, &text);
        editor
    }

    pub(super) fn persona(text: String, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(false, false, cx);
        editor.field = Field::Persona;
        editor.commit(0..0, &text);
        editor
    }

    pub(super) fn prompt_text(&self) -> Option<String> {
        if self.over_limit {
            None
        } else {
            self.corrected()
        }
    }

    pub(super) fn corrected(&self) -> Option<String> {
        self.marked.is_none().then(|| self.text.trim().to_owned())
    }

    pub(super) fn focus(&self, window: &mut Window, _cx: &mut App) {
        self.focus.focus(window);
    }

    pub(super) fn kind(&self) -> Kind {
        let rows = self.visible_rows();
        if self.attachment.has_preview() {
            Kind::Preview { rows }
        } else {
            Kind::Composer { rows }
        }
    }

    #[cfg(test)]
    pub(super) fn preview_ready(&self) -> bool {
        self.attachment.turn(None).is_some()
    }

    fn visible_rows(&self) -> usize {
        if self.field == Field::Persona {
            8
        } else {
            logical_lines(&self.text).take(COMPOSER_MAX_ROWS).count()
        }
    }

    fn selection(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn move_caret(&mut self, index: usize, extend: bool) {
        self.preferred_x = None;
        self.wheel_y = None;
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
        self.wheel_y = None;
        let selection = self.selection();
        match *action {
            Edit::Send if self.field == Field::Persona => self.commit(selection, "\n"),
            Edit::Send => self.send(cx),
            Edit::NewLine => self.commit(selection, "\n"),
            Edit::Cancel => self.cancel(cx),
            Edit::Left(false) if !selection.is_empty() => self.move_caret(selection.start, false),
            Edit::Right(false) if !selection.is_empty() => self.move_caret(selection.end, false),
            Edit::Left(extend) => self.move_caret(self.previous_scalar(), extend),
            Edit::Right(extend) => self.move_caret(self.next_scalar(), extend),
            Edit::Up(extend) => self.move_vertical(-1, extend),
            Edit::Down(extend) => self.move_vertical(1, extend),
            Edit::Home(extend) => {
                let start = self.text[..self.caret].rfind('\n').map_or(0, |i| i + 1);
                self.move_caret(start, extend);
            }
            Edit::End(extend) => {
                let end = self.text[self.caret..]
                    .find('\n')
                    .map_or(self.text.len(), |i| self.caret + i);
                self.move_caret(end, extend);
            }
            Edit::SelectAll => {
                self.anchor = 0;
                self.move_caret(self.text.len(), true);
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

    fn send(&mut self, cx: &mut Context<Self>) {
        if !self.submitted
            && self.marked.is_none()
            && let Some(turn) = self.attachment.turn(sendable(&self.text))
        {
            self.submitted = self.field == Field::Chat;
            cx.emit(ComposerEvent::Sent(turn));
        }
    }

    fn capture(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.cloud
            && self.marked.is_none()
            && !self.submitted
            && !matches!(self.attachment, Attachment::Pending)
        {
            diag!(
                Debug,
                "capture.start",
                retake = self.attachment.has_preview()
            );
            self.attachment.clear(Some(window), cx);
            self.attachment = Attachment::Pending;
            self.dragging = false;
            cx.notify();
            cx.emit(ComposerEvent::Capture);
        }
    }

    pub(super) fn captured(
        &mut self,
        result: Result<Option<Prepared>, ()>,
        cx: &mut Context<Self>,
    ) {
        match &result {
            Ok(Some(_)) => diag!(Debug, "capture.preview"),
            Ok(None) => diag!(Debug, "capture.cancelled"),
            Err(_) => diag!(Warn, "capture.failed"),
        }
        self.attachment.complete(result);
        cx.notify();
    }

    pub(super) fn discard_on_blur(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !window.is_window_active() && self.attachment.has_preview() {
            diag!(Debug, "capture.remove", reason = "blur");
            self.attachment.clear(Some(window), cx);
            cx.notify();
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

    fn wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(layout) = self.layout.as_ref().filter(|_| self.marked.is_none()) else {
            return;
        };
        let max = layout.rows.len().saturating_sub(layout.visible);
        let delta = event.delta.pixel_delta(px(LINE_HEIGHT)).y;
        if max > 0 && delta != px(0.) {
            let y = self
                .wheel_y
                .unwrap_or(px(layout.first as f32 * LINE_HEIGHT));
            self.wheel_y = Some((y - delta).clamp(px(0.), px(max as f32 * LINE_HEIGHT)));
            cx.notify();
        }
    }

    fn mouse_index(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        (layout.text == self.text).then(|| layout.index_at(position))
    }

    fn move_vertical(&mut self, direction: isize, extend: bool) {
        let Some(layout) = self
            .layout
            .as_ref()
            .filter(|layout| layout.text == self.text)
        else {
            return;
        };
        let row = layout.row_at(self.caret);
        let Some(target) = row
            .checked_add_signed(direction)
            .and_then(|row| layout.rows.get(row))
        else {
            return;
        };
        let x = self
            .preferred_x
            .unwrap_or_else(|| layout.rows[row].x(self.caret));
        self.move_caret(target.index_at(x), extend);
        self.preferred_x = Some(x);
    }

    fn target(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        range_utf16
            .map(|range| from_utf16(&self.text, range))
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection())
    }

    fn commit(&mut self, range: Range<usize>, text: &str) {
        self.wheel_y = None;
        let text = normalize(text, false);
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
    (!text.trim().is_empty())
        .then(|| text.trim_matches(|ch: char| ch != '\n' && ch.is_whitespace()))
}

fn logical_lines(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    text.split('\n').scan(0, |start, line| {
        let range = *start..*start + line.len();
        *start = range.end + 1;
        Some(range)
    })
}

fn normalize(text: &str, preserve_offsets: bool) -> String {
    let mut chars = text.chars().peekable();
    let mut line = String::new();
    while let Some(ch) = chars.next() {
        if !preserve_offsets && ch == '\r' && chars.peek() == Some(&'\n') {
            chars.next();
        }
        // Preedit is inline and substitutes one UTF-16 unit per control.
        line.push(match ch {
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                if preserve_offsets {
                    ' '
                } else {
                    '\n'
                }
            }
            ch if ch.is_control() => ' ',
            ch => ch,
        });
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
        let text = normalize(text, true);
        self.preferred_x = None;
        self.wheel_y = None;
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
        if layout.text != self.text {
            return Some(bounds);
        }
        let row = layout.row_at(range.start);
        let x = |index| {
            layout
                .screen_x(row, index)
                .clamp(bounds.left(), bounds.right())
        };
        let first = x(range.start);
        let last = x(range.end);
        let top = layout
            .top(row)
            .clamp(bounds.top(), bounds.bottom() - px(LINE_HEIGHT));
        Some(Bounds::from_corners(
            point(first.min(last), top),
            point(first.max(last), top + px(LINE_HEIGHT)),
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

struct Row {
    range: Range<usize>,
    line: ShapedLine,
}

impl Row {
    fn x(&self, index: usize) -> Pixels {
        self.line
            .x_for_index(index.clamp(self.range.start, self.range.end) - self.range.start)
    }

    fn index_at(&self, x: Pixels) -> usize {
        self.range.start
            + self
                .line
                .text
                .floor_char_boundary(self.line.closest_index_for_x(x).min(self.range.len()))
    }
}

struct EditorGeometry {
    text: String,
    rows: Vec<Row>,
    bounds: Bounds<Pixels>,
    first: usize,
    visible: usize,
    active: usize,
    scroll_x: Pixels,
}

impl EditorGeometry {
    fn row_at(&self, index: usize) -> usize {
        self.rows.partition_point(|row| row.range.start <= index) - 1
    }

    fn top(&self, row: usize) -> Pixels {
        self.bounds.top() + px((row as f32 - self.first as f32) * LINE_HEIGHT)
    }

    fn scroll(&self, row: usize) -> Pixels {
        if row == self.active {
            self.scroll_x
        } else {
            px(0.)
        }
    }

    fn screen_x(&self, row: usize, index: usize) -> Pixels {
        self.bounds.left() + self.rows[row].x(index) - self.scroll(row)
    }

    fn index_at(&self, position: Point<Pixels>) -> usize {
        let count = self.visible;
        let offset = (f32::from(position.y - self.bounds.top()) / LINE_HEIGHT) as usize;
        let row = self.first + offset.min(count - 1);
        self.rows[row].index_at(position.x - self.bounds.left() + self.scroll(row))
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
    type PrepaintState = Option<EditorGeometry>;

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
        style.size.height = px(LINE_HEIGHT * self.0.read(cx).visible_rows() as f32).into();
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
        let font = window.text_style().font();
        let mut rows = Vec::new();
        for range in logical_lines(&editor.text) {
            let text = if placeholder {
                if editor.attachment.has_preview() {
                    "选填问题，也可只发图…"
                } else if editor.field == Field::Persona {
                    "例如：叫我船长，简短回答，偶尔开个玩笑。"
                } else if editor.field == Field::Correction {
                    "输入纠正后的记忆…"
                } else if editor.cloud && editor.with_memory {
                    "发送给 DeepSeek · 含记忆…"
                } else if editor.cloud {
                    "发送给 DeepSeek…"
                } else {
                    "输入点什么…"
                }
            } else {
                &editor.text[range.clone()]
            };
            let shape = |text: &str| {
                window.text_system().shape_line(
                    text.to_owned().into(),
                    px(15.),
                    &[TextRun {
                        len: text.len(),
                        font: font.clone(),
                        color: rgb(if placeholder { 0xc2c8d1 } else { 0xf3f6f5 }).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    }],
                    None,
                )
            };
            let line = shape(text);
            let width = (bounds.size.width - px(2.)).max(px(1.));
            if editor.field != Field::Persona || placeholder || line.width <= width {
                rows.push(Row { range, line });
                continue;
            }
            // Wrap the settings editor without adding newlines to the saved prompt.
            let mut start = 0;
            while start < text.len() {
                let next = line
                    .index_for_x(line.x_for_index(start) + width)
                    .unwrap_or(text.len());
                let end = text
                    .floor_char_boundary(next)
                    .max(text.ceil_char_boundary(start + 1));
                rows.push(Row {
                    range: range.start + start..range.start + end,
                    line: shape(&text[start..end]),
                });
                start = end;
            }
        }
        let count = editor.visible_rows().min(rows.len());
        let mut layout = EditorGeometry {
            text: editor.text.clone(),
            rows,
            bounds,
            first: 0,
            visible: count,
            active: 0,
            scroll_x: px(0.),
        };
        let active = layout.row_at(editor.caret);
        let previous = editor.layout.as_ref();
        layout.first = previous.map_or(0, |old| old.first).clamp(
            (active + 1).saturating_sub(count),
            active.min(layout.rows.len() - count),
        );
        if let Some(y) = editor.wheel_y {
            layout.first =
                ((f32::from(y) / LINE_HEIGHT).round() as usize).min(layout.rows.len() - count);
        }
        layout.active = active;
        let row = &layout.rows[active];
        let caret = row.x(editor.caret);
        let available = (bounds.size.width - px(2.)).max(px(0.));
        let previous_x = previous
            .filter(|old| old.active == active)
            .map_or(px(0.), |old| old.scroll_x);
        layout.scroll_x = previous_x
            .min((row.line.width - available).max(px(0.)))
            .clamp((caret - available).max(px(0.)), caret);
        Some(layout)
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

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let end = (layout.first + layout.visible).min(layout.rows.len());
            for index in layout.first..end {
                let row = &layout.rows[index];
                let top = layout.top(index);
                let x = |offset| layout.screen_x(index, offset);
                let line_end = layout
                    .rows
                    .get(index + 1)
                    .map_or(row.range.end, |next| next.range.start);
                if !selection.is_empty()
                    && selection.start < line_end
                    && selection.end > row.range.start
                {
                    let (a, b) = (x(selection.start), x(selection.end));
                    // Give a selected newline a visible cell even on an empty row.
                    let newline = if selection.end >= line_end && line_end > row.range.end {
                        px(5.)
                    } else {
                        px(0.)
                    };
                    window.paint_quad(fill(
                        Bounds::from_corners(
                            point(a.min(b), top + px(2.)),
                            point(a.max(b) + newline, top + px(LINE_HEIGHT - 2.)),
                        ),
                        rgb(0x395c54),
                    ));
                }
                let _ = row.line.paint(
                    point(bounds.left() - layout.scroll(index), top),
                    px(LINE_HEIGHT),
                    window,
                    cx,
                );
                if let Some(range) = &marked
                    && range.start < row.range.end
                    && range.end > row.range.start
                {
                    let (a, b) = (x(range.start), x(range.end));
                    window.paint_quad(fill(
                        Bounds::new(
                            point(a.min(b), top + px(LINE_HEIGHT - 2.)),
                            size((a - b).abs(), px(1.)),
                        ),
                        rgb(0xa1d8c3),
                    ));
                }
                if index == layout.active && selection.is_empty() && focus.is_focused(window) {
                    window.paint_quad(fill(
                        Bounds::new(
                            point(x(caret), top + px(3.)),
                            size(px(1.), px(LINE_HEIGHT - 6.)),
                        ),
                        rgb(0xe6f5ee),
                    ));
                }
            }
        });
        self.0.update(cx, |editor, _| editor.layout = Some(layout));
    }
}

fn button(text: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(text)
        .cursor_pointer()
        .flex_shrink_0()
        .rounded(px(6.))
        .px(px(7.))
        .py(px(4.))
        .text_size(px(13.))
        .line_height(px(18.))
        .text_color(rgb(0xffffff))
        .bg(rgb(0x375451))
        .hover(|style| style.bg(rgb(0x456b65)))
        .child(text)
}

impl Render for Composer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let preview = self.attachment.has_preview();
        let editor = div()
            .flex_1()
            .min_w(px(0.))
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_scroll_wheel(cx.listener(Self::wheel))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = false),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.dragging = false),
            )
            .child(EditorLine(cx.entity()));
        let row = div()
            .flex()
            .flex_1()
            .w_full()
            .items_center()
            .gap(px(6.))
            .child(editor)
            .when(self.over_limit, |row| {
                row.child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.))
                        .text_color(rgb(0xffbcab))
                        .child(format!("最多 {LIMIT} 字")),
                )
            })
            .when(matches!(self.attachment, Attachment::Failed), |row| {
                row.child(
                    div()
                        .text_size(px(12.))
                        .text_color(rgb(0xffbcab))
                        .child("截图失败，请重试"),
                )
            })
            .when(preview, |row| {
                row.child(button("移除").on_click(cx.listener(|this, _, window, cx| {
                    diag!(Debug, "capture.remove", reason = "manual");
                    this.attachment.clear(Some(window), cx);
                    this.focus(window, cx);
                    cx.notify();
                })))
            })
            .when(self.cloud, |row| {
                if matches!(self.attachment, Attachment::Pending) {
                    row.child(
                        div()
                            .text_size(px(12.))
                            .text_color(rgb(0xd2ddd9))
                            .child("准备预览…"),
                    )
                } else {
                    row.child(
                        button(if preview { "重截" } else { "截图" })
                            .on_click(cx.listener(|this, _, window, cx| this.capture(window, cx))),
                    )
                }
            });
        div()
            .relative()
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::edit))
            .size_full()
            .flex()
            .flex_col()
            .child(super::chat_frame::background(self.over_limit))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    .px(px(12.))
                    .when(preview, |root| {
                        root.child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_shrink_0()
                                .w_full()
                                .h(px(PREVIEW_HEIGHT as f32))
                                .pt(px(10.))
                                .gap(px(8.))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(104.))
                                        .bg(rgb(0x15191e))
                                        .rounded(px(6.))
                                        .child(self.attachment.thumbnail(self.kind())),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .text_size(px(12.))
                                        .text_color(rgb(0xf4f5ef))
                                        .child("发送给 DeepSeek · 可能计费")
                                        .child(
                                            button("发送图文").on_click(
                                                cx.listener(|this, _, _, cx| this.send(cx)),
                                            ),
                                        ),
                                ),
                        )
                    })
                    .child(row),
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
            normalize("你\r\n好\t😀\u{2028}a\u{2029}b\0", false),
            "你\n好 😀\na\nb "
        );
        let preedit = "😀\r\n词";
        let normalized = normalize(preedit, true);
        assert_eq!(normalized, "😀  词");
        assert_eq!(
            preedit.encode_utf16().count(),
            normalized.encode_utf16().count()
        );
        assert_eq!(&normalized[from_utf16(&normalized, 4..5)], "词");
    }

    #[test]
    fn logical_rows_include_empty_and_trailing_lines() {
        let text = "猫\n\n😀\n";
        let lines: Vec<_> = logical_lines(text).map(|range| &text[range]).collect();
        assert_eq!(lines, ["猫", "", "😀", ""]);
        assert_eq!(logical_lines("").count(), 1);
        assert_eq!(logical_lines(text).take(COMPOSER_MAX_ROWS).count(), 3);
    }

    #[test]
    fn whitespace_does_not_send_and_limit_counts_scalars_not_bytes() {
        assert_eq!(sendable(" \t\u{3000}"), None);
        assert_eq!(sendable(" 你好 😀 "), Some("你好 😀"));
        assert_eq!(sendable(" \n你好\n 😀\n "), Some("\n你好\n 😀\n"));
        assert_eq!(sendable("\n \n"), None);
        let body = "猫".repeat(LIMIT);
        assert!(!fits(&body, &(0..0), "😀"));
        assert!(fits(&body, &(0..3), "😀"));
        assert!(!fits(&body, &(0..3), "e\u{0301}"));
    }
}
