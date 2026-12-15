use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, Font, FontStyle, FontWeight, HighlightStyle,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString,
    StyledText, TextRun, UTF16Selection, Window, canvas, div, fill, point, prelude::*, px, size,
};
use jetdiff_theme::{JetBrainsDarkTheme, UI_FONT_FAMILY};

use crate::code_editor::{
    next_char_boundary, next_word_boundary, prev_char_boundary, prev_word_boundary,
    snap_char_boundary, utf8_to_utf16, utf16_to_utf8, word_range_at,
};

#[derive(Debug, Clone)]
pub enum TextInputEvent {
    Changed,
    Submit,
    Escape,
}

#[derive(Clone, Debug)]
struct InputSnapshot {
    content: String,
    cursor: usize,
    selection_anchor: Option<usize>,
}

/// Native GPUI text input for Commit Message, Search, and Log filters.
/// Supports macOS Chinese/CJK IME, click-to-caret, mouse drag selection, double-click word select,
/// Option+Left/Right word jumps, Copy/Cut/Paste, and full Undo/Redo (`Cmd+Z` / `Cmd+Shift+Z`).
pub struct TextInput {
    focus_handle: FocusHandle,
    content: String,
    placeholder: SharedString,
    multiline: bool,
    borderless: bool,
    cursor: usize,
    selection_anchor: Option<usize>,
    marked_range: Option<Range<usize>>,
    font_size: f32,
    dragging: bool,
    text_origin_x: Rc<Cell<f32>>,
    undo_stack: Vec<InputSnapshot>,
    redo_stack: Vec<InputSnapshot>,
}

impl EventEmitter<TextInputEvent> for TextInput {}

impl Focusable for TextInput {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TextInput {
    pub fn new(
        placeholder: impl Into<SharedString>,
        multiline: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: String::new(),
            placeholder: placeholder.into(),
            multiline,
            borderless: false,
            cursor: 0,
            selection_anchor: None,
            marked_range: None,
            font_size: 12.5,
            dragging: false,
            text_origin_x: Rc::new(Cell::new(0.0)),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn with_borderless(mut self, borderless: bool) -> Self {
        self.borderless = borderless;
        self
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn set_text(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.content = value.into();
        self.cursor = self.content.len();
        self.selection_anchor = None;
        self.marked_range = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.content.is_empty() {
            self.push_undo();
            self.content.clear();
            self.cursor = 0;
            self.selection_anchor = None;
            self.marked_range = None;
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    fn push_undo(&mut self) {
        if self.undo_stack.len() >= 80 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(InputSnapshot {
            content: self.content.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.redo_stack.clear();
    }

    pub fn undo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        if self.redo_stack.len() >= 80 {
            self.redo_stack.remove(0);
        }
        self.redo_stack.push(InputSnapshot {
            content: self.content.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.content = prev.content;
        self.cursor = snap_char_boundary(&self.content, prev.cursor);
        self.selection_anchor = prev
            .selection_anchor
            .map(|a| snap_char_boundary(&self.content, a));
        self.marked_range = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
        true
    }

    pub fn redo(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        if self.undo_stack.len() >= 80 {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(InputSnapshot {
            content: self.content.clone(),
            cursor: self.cursor,
            selection_anchor: self.selection_anchor,
        });
        self.content = next.content;
        self.cursor = snap_char_boundary(&self.content, next.cursor);
        self.selection_anchor = next
            .selection_anchor
            .map(|a| snap_char_boundary(&self.content, a));
        self.marked_range = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
        true
    }

    fn selected_range(&self) -> Range<usize> {
        let c = snap_char_boundary(&self.content, self.cursor);
        if let Some(anchor) = self.selection_anchor {
            let a = snap_char_boundary(&self.content, anchor);
            if a <= c { a..c } else { c..a }
        } else {
            c..c
        }
    }

    fn normalize_range(&self, r: Range<usize>) -> Range<usize> {
        let a = snap_char_boundary(&self.content, r.start);
        let b = snap_char_boundary(&self.content, r.end);
        a.min(b)..a.max(b)
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.push_undo();
        self.marked_range = None;
        let clean: String = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.replace(['\r', '\n'], " ")
        };
        let range = self.selected_range();
        self.content.replace_range(range.clone(), &clean);
        self.cursor = range.start + clean.len();
        self.selection_anchor = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_backward(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        let range = self.selected_range();
        if !range.is_empty() {
            self.push_undo();
            self.content.replace_range(range.clone(), "");
            self.cursor = range.start;
            self.selection_anchor = None;
        } else if self.cursor > 0 {
            self.push_undo();
            let prev = prev_char_boundary(&self.content, self.cursor);
            self.content.replace_range(prev..self.cursor, "");
            self.cursor = prev;
        } else {
            return;
        }
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_word_backward(&mut self, cx: &mut Context<Self>) {
        let range = self.selected_range();
        if !range.is_empty() {
            self.delete_backward(cx);
            return;
        }
        if self.cursor == 0 {
            return;
        }
        self.push_undo();
        self.marked_range = None;
        let prev = prev_word_boundary(&self.content, self.cursor);
        self.content.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_forward(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        let range = self.selected_range();
        if !range.is_empty() {
            self.push_undo();
            self.content.replace_range(range.clone(), "");
            self.cursor = range.start;
            self.selection_anchor = None;
        } else if self.cursor < self.content.len() {
            self.push_undo();
            let next = next_char_boundary(&self.content, self.cursor);
            self.content.replace_range(self.cursor..next, "");
        } else {
            return;
        }
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn ui_font() -> Font {
        Font {
            family: SharedString::from(UI_FONT_FAMILY),
            features: Default::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        }
    }

    fn index_for_window_x(&self, window: &Window, window_x: gpui::Pixels) -> usize {
        if self.content.is_empty() || self.multiline {
            // For multiline commit box, approximate or place at end if multi-line
            if self.content.contains('\n') {
                return self.content.len();
            }
        }
        let local_x = (f32::from(window_x) - self.text_origin_x.get()).max(0.0);
        let run = TextRun {
            len: self.content.len(),
            font: Self::ui_font(),
            color: gpui::white(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(self.content.clone()),
            px(self.font_size),
            &[run],
            None,
        );
        snap_char_boundary(&self.content, shaped.closest_index_for_x(px(local_x)))
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let cmd = mods.platform || mods.control;

        if key == "escape" {
            cx.emit(TextInputEvent::Escape);
            cx.stop_propagation();
            return;
        }

        if cmd {
            match key {
                "a" => {
                    self.selection_anchor = Some(0);
                    self.cursor = self.content.len();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    let r = self.selected_range();
                    if !r.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.content[r].to_string(),
                        ));
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    let r = self.selected_range();
                    if !r.is_empty() {
                        self.push_undo();
                        self.marked_range = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.content[r.clone()].to_string(),
                        ));
                        self.content.replace_range(r.clone(), "");
                        self.cursor = r.start;
                        self.selection_anchor = None;
                        cx.emit(TextInputEvent::Changed);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(txt) = item.text()
                    {
                        self.insert_text(&txt, cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" if mods.shift => {
                    self.redo(cx);
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    self.undo(cx);
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = 0;
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = self.content.len();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if self.cursor > 0 {
                        self.push_undo();
                        self.content.replace_range(0..self.cursor, "");
                        self.cursor = 0;
                        self.selection_anchor = None;
                        cx.emit(TextInputEvent::Changed);
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "enter" => {
                    cx.emit(TextInputEvent::Submit);
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        match key {
            "backspace" => {
                if mods.alt {
                    self.delete_word_backward(cx);
                } else {
                    self.delete_backward(cx);
                }
                cx.stop_propagation();
            }
            "delete" => {
                self.delete_forward(cx);
                cx.stop_propagation();
            }
            "enter" => {
                if self.multiline {
                    self.insert_text("\n", cx);
                } else {
                    cx.emit(TextInputEvent::Submit);
                }
                cx.stop_propagation();
            }
            "left" => {
                if !mods.shift && !self.selected_range().is_empty() {
                    self.cursor = self.selected_range().start;
                    self.selection_anchor = None;
                } else {
                    if mods.shift {
                        if self.selection_anchor.is_none() {
                            self.selection_anchor = Some(self.cursor);
                        }
                    } else {
                        self.selection_anchor = None;
                    }
                    self.cursor = if mods.alt {
                        prev_word_boundary(&self.content, self.cursor)
                    } else {
                        prev_char_boundary(&self.content, self.cursor)
                    };
                }
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                if !mods.shift && !self.selected_range().is_empty() {
                    self.cursor = self.selected_range().end;
                    self.selection_anchor = None;
                } else {
                    if mods.shift {
                        if self.selection_anchor.is_none() {
                            self.selection_anchor = Some(self.cursor);
                        }
                    } else {
                        self.selection_anchor = None;
                    }
                    self.cursor = if mods.alt {
                        next_word_boundary(&self.content, self.cursor)
                    } else {
                        next_char_boundary(&self.content, self.cursor)
                    };
                }
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                self.selection_anchor = if mods.shift {
                    self.selection_anchor.or(Some(self.cursor))
                } else {
                    None
                };
                self.cursor = 0;
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                self.selection_anchor = if mods.shift {
                    self.selection_anchor.or(Some(self.cursor))
                } else {
                    None
                };
                self.cursor = self.content.len();
                cx.notify();
                cx.stop_propagation();
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char
                    && !ch.is_empty()
                    && !ch.chars().all(|c| c.is_control())
                {
                    self.insert_text(ch, cx);
                    cx.stop_propagation();
                }
            }
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        let idx = self.index_for_window_x(window, event.position.x);
        if event.click_count >= 3 {
            self.selection_anchor = Some(0);
            self.cursor = self.content.len();
            self.dragging = false;
        } else if event.click_count == 2 {
            let r = word_range_at(&self.content, idx);
            self.selection_anchor = Some(r.start);
            self.cursor = r.end;
            self.dragging = false;
        } else {
            if event.modifiers.shift {
                if self.selection_anchor.is_none() {
                    self.selection_anchor = Some(self.cursor);
                }
            } else {
                self.selection_anchor = Some(idx);
            }
            self.cursor = idx;
            self.dragging = true;
        }
        cx.notify();
        cx.stop_propagation();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.dragging = false;
            return;
        }
        let idx = self.index_for_window_x(window, event.position.x);
        if idx != self.cursor {
            self.cursor = idx;
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            if self.selection_anchor == Some(self.cursor) {
                self.selection_anchor = None;
            }
            cx.notify();
        }
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let start = utf16_to_utf8(&self.content, range_utf16.start);
        let end = utf16_to_utf8(&self.content, range_utf16.end);
        let norm = self.normalize_range(start..end);
        *actual_range =
            Some(utf8_to_utf16(&self.content, norm.start)..utf8_to_utf16(&self.content, norm.end));
        Some(self.content[norm].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let r = self.selected_range();
        Some(UTF16Selection {
            range: utf8_to_utf16(&self.content, r.start)..utf8_to_utf16(&self.content, r.end),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|r| utf8_to_utf16(&self.content, r.start)..utf8_to_utf16(&self.content, r.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.push_undo();
        let marked = self.marked_range.take();
        let range = if let Some(r16) = range_utf16 {
            let s = utf16_to_utf8(&self.content, r16.start);
            let e = utf16_to_utf8(&self.content, r16.end);
            self.normalize_range(s..e)
        } else if let Some(m) = marked {
            self.normalize_range(m)
        } else {
            self.selected_range()
        };
        let clean = if self.multiline {
            new_text.replace("\r\n", "\n")
        } else {
            new_text.replace(['\r', '\n'], " ")
        };
        self.content.replace_range(range.clone(), &clean);
        self.cursor = range.start + clean.len();
        self.selection_anchor = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.marked_range.is_none() {
            self.push_undo();
        }
        let range = if let Some(r16) = range_utf16 {
            let s = utf16_to_utf8(&self.content, r16.start);
            let e = utf16_to_utf8(&self.content, r16.end);
            self.normalize_range(s..e)
        } else if let Some(marked) = self.marked_range.clone() {
            self.normalize_range(marked)
        } else {
            self.selected_range()
        };
        self.content.replace_range(range.clone(), new_text);
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        if let Some(sel) = new_selected_range_utf16 {
            let offset = utf8_to_utf16(&self.content, range.start);
            self.cursor = utf16_to_utf8(&self.content, offset + sel.end);
        } else {
            self.cursor = range.start + new_text.len();
        }
        self.selection_anchor = None;
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        bounds: Bounds<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<gpui::Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: gpui::Point<gpui::Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(utf8_to_utf16(&self.content, self.cursor))
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = JetBrainsDarkTheme::current();
        let focused = self.focus_handle.is_focused(window);
        let border_color = if focused {
            theme.border_focus
        } else {
            theme.border
        };

        let sel = self.selected_range();
        let origin_x_cell = self.text_origin_x.clone();
        let fh_for_ime = self.focus_handle.clone();
        let entity_for_ime = cx.entity().clone();
        let show_single_line_caret = focused && !self.multiline;
        let content_for_caret = self.content.clone();
        let cursor_for_caret = snap_char_boundary(&self.content, self.cursor);
        let font_size = self.font_size;
        let caret_color = theme.code_caret;

        let overlay_canvas = canvas(
            move |_bounds, _window, _cx| (),
            move |bounds, (), window, cx| {
                origin_x_cell.set(f32::from(bounds.origin.x));
                window.handle_input(
                    &fh_for_ime,
                    ElementInputHandler::new(bounds, entity_for_ime.clone()),
                    cx,
                );
                if show_single_line_caret {
                    let caret_x = if content_for_caret.is_empty() {
                        px(0.0)
                    } else {
                        let run = TextRun {
                            len: content_for_caret.len(),
                            font: Self::ui_font(),
                            color: gpui::white(),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(
                            SharedString::from(content_for_caret.clone()),
                            px(font_size),
                            &[run],
                            None,
                        );
                        shaped.x_for_index(cursor_for_caret)
                    };
                    let caret_bounds = Bounds::new(
                        point(bounds.origin.x + caret_x, bounds.origin.y + px(3.0)),
                        size(px(1.5), (bounds.size.height - px(6.0)).max(px(12.0))),
                    );
                    window.paint_quad(fill(caret_bounds, caret_color));
                }
            },
        )
        .absolute()
        .inset_0();

        let mut container = div()
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .cursor(CursorStyle::IBeam)
            .w_full()
            .font_family(UI_FONT_FAMILY)
            .text_size(px(self.font_size))
            .overflow_hidden();

        if self.borderless {
            container = container.px(px(10.0));
        } else {
            container = container
                .bg(theme.input_bg)
                .border_1()
                .border_color(border_color)
                .rounded(px(6.0))
                .px(px(8.0));
        }

        if self.multiline {
            container = container
                .min_h(px(66.0))
                .max_h(px(124.0))
                .py(px(8.0))
                .line_height(px(18.0));
        } else {
            container = container
                .h(px(26.0))
                .flex()
                .items_center()
                .whitespace_nowrap();
        }

        let inner_content = if self.content.is_empty() {
            let mut ph = div()
                .relative()
                .w_full()
                .h_full()
                .flex()
                .text_color(theme.text_muted);
            if self.multiline {
                ph = ph.items_start();
            } else {
                ph = ph.items_center();
            }
            ph.child(if self.multiline && focused {
                format!("│{}", self.placeholder)
            } else {
                self.placeholder.to_string()
            })
            .child(overlay_canvas)
            .into_any_element()
        } else if self.multiline {
            let c = snap_char_boundary(&self.content, self.cursor);
            let txt = if focused {
                format!("{}│{}", &self.content[..c], &self.content[c..])
            } else {
                self.content.clone()
            };
            let styled = if !sel.is_empty() && focused {
                let mut highlights = Vec::new();
                // Offset accounts for optional caret char in multiline fallback
                let hi_start = sel.start;
                let hi_end = sel.end.min(txt.len());
                if hi_start < hi_end && txt.is_char_boundary(hi_start) && txt.is_char_boundary(hi_end)
                {
                    highlights.push((
                        hi_start..hi_end,
                        HighlightStyle {
                            background_color: Some(theme.code_selection_bg),
                            ..Default::default()
                        },
                    ));
                }
                StyledText::new(txt).with_highlights(highlights)
            } else {
                StyledText::new(txt)
            };
            div()
                .relative()
                .w_full()
                .text_color(theme.text_primary)
                .child(styled)
                .child(overlay_canvas)
                .into_any_element()
        } else {
            let styled = if !sel.is_empty() && focused {
                StyledText::new(self.content.clone()).with_highlights(vec![(
                    sel,
                    HighlightStyle {
                        background_color: Some(theme.code_selection_bg),
                        ..Default::default()
                    },
                )])
            } else {
                StyledText::new(self.content.clone())
            };
            div()
                .relative()
                .w_full()
                .h_full()
                .flex()
                .items_center()
                .text_color(theme.text_primary)
                .child(styled)
                .child(overlay_canvas)
                .into_any_element()
        };

        container.child(inner_content)
    }
}
