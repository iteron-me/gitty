use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Focusable, HighlightStyle, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, SharedString,
    StyledText, TextLayout, UTF16Selection, Window, canvas, div, fill, point, prelude::*, px, size,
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

/// Native GPUI single-line & multi-line text input for Commit Message, AI Review Notes, Search, and Log filters.
/// Powered by GPUI `TextLayout` for exact wrapped-line click/drag hit-testing, crisp GPU caret rendering,
/// Up/Down vertical cursor navigation with preferred X column, macOS CJK IME, smooth vertical scrolling,
/// edge auto-scroll during drag-selection, double/triple-click selection, and full Undo/Redo.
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
    preferred_x: Option<Pixels>,
    last_layout: Rc<RefCell<Option<TextLayout>>>,
    scroll_handle: ScrollHandle,
    pending_scroll_to_caret: Rc<Cell<bool>>,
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
            preferred_x: None,
            last_layout: Rc::new(RefCell::new(None)),
            scroll_handle: ScrollHandle::new(),
            pending_scroll_to_caret: Rc::new(Cell::new(false)),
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

    pub fn is_dragging(&self) -> bool {
        self.dragging
    }

    pub fn set_text(&mut self, value: impl Into<String>, cx: &mut Context<Self>) {
        self.content = value.into();
        self.cursor = self.content.len();
        self.selection_anchor = None;
        self.marked_range = None;
        self.preferred_x = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
        self.pending_scroll_to_caret.set(false);
        cx.notify();
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        if !self.content.is_empty() {
            self.selection_anchor = Some(0);
            self.cursor = self.content.len();
            self.marked_range = None;
            self.preferred_x = None;
            cx.notify();
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        if !self.content.is_empty() {
            self.push_undo();
            self.content.clear();
            self.cursor = 0;
            self.selection_anchor = None;
            self.marked_range = None;
            self.preferred_x = None;
            self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
            self.pending_scroll_to_caret.set(false);
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        }
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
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
        self.preferred_x = None;
        self.pending_scroll_to_caret.set(true);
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
        self.preferred_x = None;
        self.pending_scroll_to_caret.set(true);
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

    fn current_line_bounds(&self, idx: usize) -> Range<usize> {
        line_bounds_at(&self.content, idx)
    }

    fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.push_undo();
        self.marked_range = None;
        self.preferred_x = None;
        let clean: String = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.replace(['\r', '\n'], " ")
        };
        let range = self.selected_range();
        self.content.replace_range(range.clone(), &clean);
        self.cursor = range.start + clean.len();
        self.selection_anchor = None;
        self.pending_scroll_to_caret.set(true);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_backward(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.preferred_x = None;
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
        self.pending_scroll_to_caret.set(true);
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
        self.preferred_x = None;
        let prev = prev_word_boundary(&self.content, self.cursor);
        self.content.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        self.pending_scroll_to_caret.set(true);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn delete_forward(&mut self, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.preferred_x = None;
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
        self.pending_scroll_to_caret.set(true);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    /// Map a window-space point to the closest valid UTF-8 byte index in `self.content`,
    /// handling single-line text, explicit `\n` newlines, soft line wrapping, CJK, and scroll offset.
    fn closest_index_for_point(&self, pos: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }
        let guard = self.last_layout.borrow();
        let Some(layout) = guard.as_ref() else {
            return self.content.len();
        };
        if layout.len() != self.content.len() {
            return self.content.len();
        }
        let bounds = layout.bounds();
        if pos.y < bounds.top() {
            return 0;
        }
        let line_height = layout.line_height();
        let mut line_origin = bounds.origin;
        let mut line_start_ix = 0usize;

        for line in layout.line_layouts() {
            let line_h = line.size(line_height).height;
            let line_bottom = line_origin.y + line_h;
            if pos.y >= line_bottom {
                line_origin.y = line_bottom;
                line_start_ix += line.len() + 1;
            } else {
                let mut local = pos - line_origin;
                // Keep local.y strictly inside [0, line_h) so GPUI's wrapped_line_ix division never overflows
                let max_y = (line_h - px(0.01)).max(px(0.0));
                local.y = local.y.max(px(0.0)).min(max_y);
                let within = match line.closest_index_for_position(local, line_height) {
                    Ok(i) | Err(i) => i,
                };
                return snap_char_boundary(
                    &self.content,
                    (line_start_ix + within).min(self.content.len()),
                );
            }
        }
        self.content.len()
    }

    fn ensure_caret_visible(&self) {
        self.pending_scroll_to_caret.set(true);
        let guard = self.last_layout.borrow();
        let Some(layout) = guard.as_ref().filter(|l| l.len() == self.content.len()) else {
            return;
        };
        let cur = snap_char_boundary(&self.content, self.cursor);
        let Some(caret_pos) = layout.position_for_index(cur) else {
            return;
        };
        scroll_caret_into_viewport(
            &self.scroll_handle,
            caret_pos,
            layout.line_height(),
            self.multiline,
        );
    }

    fn move_vertical(&mut self, down: bool, shift: bool, cx: &mut Context<Self>) {
        if !self.multiline {
            return;
        }
        let next_idx = {
            let guard = self.last_layout.borrow();
            if let Some(layout) = guard.as_ref().filter(|l| l.len() == self.content.len()) {
                let lh = layout.line_height();
                let cur = snap_char_boundary(&self.content, self.cursor);
                if let Some(cur_pos) = layout.position_for_index(cur) {
                    let target_x = self.preferred_x.unwrap_or(cur_pos.x);
                    self.preferred_x = Some(target_x);
                    let target_y = if down {
                        cur_pos.y + lh * 1.5
                    } else {
                        cur_pos.y - lh * 0.5
                    };
                    drop(guard);
                    self.closest_index_for_point(point(target_x, target_y))
                } else {
                    cur
                }
            } else {
                self.cursor
            }
        };

        self.selection_anchor = if shift {
            self.selection_anchor.or(Some(self.cursor))
        } else {
            None
        };
        self.cursor = next_idx;
        self.ensure_caret_visible();
        cx.notify();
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
                    self.preferred_x = None;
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
                        self.preferred_x = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(
                            self.content[r.clone()].to_string(),
                        ));
                        self.content.replace_range(r.clone(), "");
                        self.cursor = r.start;
                        self.selection_anchor = None;
                        self.pending_scroll_to_caret.set(true);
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
                "y" => {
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
                    self.cursor = if cfg!(target_os = "macos") {
                        if self.multiline {
                            self.current_line_bounds(self.cursor).start
                        } else {
                            0
                        }
                    } else {
                        prev_word_boundary(&self.content, self.cursor)
                    };
                    self.preferred_x = None;
                    self.ensure_caret_visible();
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
                    self.cursor = if cfg!(target_os = "macos") {
                        if self.multiline {
                            self.current_line_bounds(self.cursor).end
                        } else {
                            self.content.len()
                        }
                    } else {
                        next_word_boundary(&self.content, self.cursor)
                    };
                    self.preferred_x = None;
                    self.ensure_caret_visible();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "home" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = 0;
                    self.preferred_x = None;
                    if self.multiline {
                        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "end" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = self.content.len();
                    self.preferred_x = None;
                    self.ensure_caret_visible();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = 0;
                    self.preferred_x = None;
                    if self.multiline {
                        self.scroll_handle.set_offset(point(px(0.0), px(0.0)));
                    }
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    self.selection_anchor = if mods.shift {
                        self.selection_anchor.or(Some(self.cursor))
                    } else {
                        None
                    };
                    self.cursor = self.content.len();
                    self.preferred_x = None;
                    self.ensure_caret_visible();
                    cx.notify();
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if cfg!(target_os = "macos") {
                        if !self.selected_range().is_empty() {
                            self.delete_backward(cx);
                        } else {
                            let target_start = if self.multiline {
                                self.current_line_bounds(self.cursor).start
                            } else {
                                0
                            };
                            if self.cursor > target_start {
                                self.push_undo();
                                self.content.replace_range(target_start..self.cursor, "");
                                self.cursor = target_start;
                                self.selection_anchor = None;
                                self.preferred_x = None;
                                self.pending_scroll_to_caret.set(true);
                                cx.emit(TextInputEvent::Changed);
                                cx.notify();
                            }
                        }
                    } else {
                        self.delete_word_backward(cx);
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
            "up" if self.multiline => {
                self.move_vertical(false, mods.shift, cx);
                cx.stop_propagation();
            }
            "down" if self.multiline => {
                self.move_vertical(true, mods.shift, cx);
                cx.stop_propagation();
            }
            "left" => {
                self.preferred_x = None;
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
                self.ensure_caret_visible();
                cx.notify();
                cx.stop_propagation();
            }
            "right" => {
                self.preferred_x = None;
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
                self.ensure_caret_visible();
                cx.notify();
                cx.stop_propagation();
            }
            "home" => {
                self.preferred_x = None;
                self.selection_anchor = if mods.shift {
                    self.selection_anchor.or(Some(self.cursor))
                } else {
                    None
                };
                self.cursor = if self.multiline {
                    self.current_line_bounds(self.cursor).start
                } else {
                    0
                };
                self.ensure_caret_visible();
                cx.notify();
                cx.stop_propagation();
            }
            "end" => {
                self.preferred_x = None;
                self.selection_anchor = if mods.shift {
                    self.selection_anchor.or(Some(self.cursor))
                } else {
                    None
                };
                self.cursor = if self.multiline {
                    self.current_line_bounds(self.cursor).end
                } else {
                    self.content.len()
                };
                self.ensure_caret_visible();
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
        self.preferred_x = None;
        let idx = self.closest_index_for_point(event.position);
        if event.click_count >= 3 {
            if self.multiline {
                let line_r = self.current_line_bounds(idx);
                self.selection_anchor = Some(line_r.start);
                self.cursor = line_r.end;
            } else {
                self.selection_anchor = Some(0);
                self.cursor = self.content.len();
            }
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

    pub fn handle_window_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if event.pressed_button != Some(MouseButton::Left) {
            self.handle_window_mouse_up(cx);
            return;
        }
        self.preferred_x = None;

        // Gentle auto-scroll when dragging past viewport edges (vertical for multiline, horizontal for single-line)
        let vp = self.scroll_handle.bounds();
        if self.multiline {
            if vp.size.height > px(0.0) {
                let cur_offset = self.scroll_handle.offset();
                let max_y: f32 = self.scroll_handle.max_offset().y.into();
                if event.position.y < vp.top() {
                    let overshoot: f32 = (vp.top() - event.position.y).into();
                    let delta = (overshoot * 0.35).clamp(4.0, 22.0);
                    let next_y = (f32::from(cur_offset.y) + delta).min(0.0);
                    self.scroll_handle.set_offset(point(cur_offset.x, px(next_y)));
                } else if event.position.y > vp.bottom() {
                    let overshoot: f32 = (event.position.y - vp.bottom()).into();
                    let delta = (overshoot * 0.35).clamp(4.0, 22.0);
                    let next_y = (f32::from(cur_offset.y) - delta).max(-max_y.max(0.0));
                    self.scroll_handle.set_offset(point(cur_offset.x, px(next_y)));
                }
            }
        } else if vp.size.width > px(0.0) {
            let cur_offset = self.scroll_handle.offset();
            let max_x: f32 = self.scroll_handle.max_offset().x.into();
            if event.position.x < vp.left() {
                let overshoot: f32 = (vp.left() - event.position.x).into();
                let delta = (overshoot * 0.35).clamp(4.0, 22.0);
                let next_x = (f32::from(cur_offset.x) + delta).min(0.0);
                self.scroll_handle.set_offset(point(px(next_x), cur_offset.y));
            } else if event.position.x > vp.right() {
                let overshoot: f32 = (event.position.x - vp.right()).into();
                let delta = (overshoot * 0.35).clamp(4.0, 22.0);
                let next_x = (f32::from(cur_offset.x) - delta).max(-max_x.max(0.0));
                self.scroll_handle.set_offset(point(px(next_x), cur_offset.y));
            }
        }

        let idx = self.closest_index_for_point(event.position);
        if idx != self.cursor {
            self.cursor = idx;
            cx.notify();
        }
    }

    pub fn handle_window_mouse_up(&mut self, cx: &mut Context<Self>) {
        if self.dragging {
            self.dragging = false;
            if self.selection_anchor == Some(self.cursor) {
                self.selection_anchor = None;
            }
            cx.notify();
        }
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.handle_window_mouse_move(event, cx);
    }

    fn on_mouse_up(&mut self, _event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<Self>) {
        self.handle_window_mouse_up(cx);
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
        self.preferred_x = None;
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
        self.pending_scroll_to_caret.set(true);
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
        self.preferred_x = None;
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
        self.pending_scroll_to_caret.set(true);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let idx = snap_char_boundary(&self.content, utf16_to_utf8(&self.content, range_utf16.start));
        let guard = self.last_layout.borrow();
        if let Some(layout) = guard.as_ref().filter(|l| l.len() == self.content.len())
            && let Some(pos) = layout.position_for_index(idx)
        {
            return Some(Bounds::new(pos, size(px(2.0), layout.line_height())));
        }
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let idx = self.closest_index_for_point(point);
        Some(utf8_to_utf16(&self.content, idx))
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
        let fh_for_ime = self.focus_handle.clone();
        let entity_for_ime = cx.entity().clone();
        let cursor_for_caret = snap_char_boundary(&self.content, self.cursor);
        let caret_color = theme.code_caret;
        let last_layout_cell = self.last_layout.clone();
        let is_multiline = self.multiline;
        let scroll_for_paint = self.scroll_handle.clone();
        let pending_scroll_for_paint = self.pending_scroll_to_caret.clone();

        let mut container = div()
            .id(SharedString::from(format!(
                "text-input-{}",
                cx.entity_id().as_u64()
            )))
            .relative()
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .cursor(CursorStyle::IBeam)
            .w_full()
            .font_family(UI_FONT_FAMILY)
            .text_size(px(self.font_size));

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
                .min_h(px(72.0))
                .max_h(px(152.0))
                .overflow_y_scroll()
                .track_scroll(&self.scroll_handle)
                .py(px(8.0))
                .line_height(px(18.0));
        } else {
            container = container
                .h(px(26.0))
                .overflow_x_scroll()
                .track_scroll(&self.scroll_handle)
                .flex()
                .items_center()
                .whitespace_nowrap();
        }

        let inner_content = if self.content.is_empty() {
            let empty_canvas = canvas(
                move |_bounds, _window, _cx| (),
                move |bounds, (), window, cx| {
                    *last_layout_cell.borrow_mut() = None;
                    window.handle_input(
                        &fh_for_ime,
                        ElementInputHandler::new(bounds, entity_for_ime.clone()),
                        cx,
                    );
                    if focused {
                        let caret_h = if is_multiline {
                            px(15.0)
                        } else {
                            (bounds.size.height - px(6.0)).max(px(12.0))
                        };
                        let caret_y = if is_multiline {
                            bounds.origin.y + px(1.5)
                        } else {
                            bounds.origin.y + ((bounds.size.height - caret_h) * 0.5).max(px(1.0))
                        };
                        window.paint_quad(fill(
                            Bounds::new(point(bounds.origin.x, caret_y), size(px(1.5), caret_h)),
                            caret_color,
                        ));
                    }
                },
            )
            .absolute()
            .inset_0();

            let mut ph = div()
                .relative()
                .w_full()
                .flex()
                .text_color(theme.text_muted);
            if self.multiline {
                ph = ph.min_h(px(18.0)).items_start();
            } else {
                ph = ph.h_full().items_center();
            }
            ph.child(self.placeholder.to_string())
                .child(empty_canvas)
                .into_any_element()
        } else {
            let mut highlights = Vec::new();
            if !sel.is_empty() && focused {
                highlights.push((
                    sel,
                    HighlightStyle {
                        background_color: Some(theme.code_selection_bg),
                        ..Default::default()
                    },
                ));
            }
            if let Some(ref mr) = self.marked_range
                && !mr.is_empty()
            {
                let norm = self.normalize_range(mr.clone());
                if !norm.is_empty() {
                    highlights.push((
                        norm,
                        HighlightStyle {
                            underline: Some(gpui::UnderlineStyle {
                                thickness: px(1.0),
                                color: Some(theme.text_primary),
                                wavy: false,
                            }),
                            ..Default::default()
                        },
                    ));
                }
            }

            let styled = if highlights.is_empty() {
                StyledText::new(self.content.clone())
            } else {
                StyledText::new(self.content.clone()).with_highlights(highlights)
            };
            let styled_layout = styled.layout().clone();

            let text_overlay_canvas = canvas(
                move |_bounds, _window, _cx| (),
                move |bounds, (), window, cx| {
                    *last_layout_cell.borrow_mut() = Some(styled_layout.clone());
                    window.handle_input(
                        &fh_for_ime,
                        ElementInputHandler::new(bounds, entity_for_ime.clone()),
                        cx,
                    );
                    if focused {
                        let lh = styled_layout.line_height();
                        let text_bounds = styled_layout.bounds();
                        let caret_pos = styled_layout
                            .position_for_index(cursor_for_caret)
                            .unwrap_or_else(|| {
                                point(
                                    text_bounds.origin.x,
                                    (text_bounds.bottom() - lh).max(text_bounds.top()),
                                )
                            });
                        if pending_scroll_for_paint.replace(false)
                            && scroll_caret_into_viewport(
                                &scroll_for_paint,
                                caret_pos,
                                lh,
                                is_multiline,
                            )
                        {
                            window.refresh();
                        }
                        let caret_h = (lh - px(3.0)).max(px(12.0));
                        let caret_y = caret_pos.y + ((lh - caret_h) * 0.5).max(px(0.5));
                        window.paint_quad(fill(
                            Bounds::new(point(caret_pos.x, caret_y), size(px(1.5), caret_h)),
                            caret_color,
                        ));
                    }
                },
            )
            .absolute()
            .inset_0();

            let mut wrap = div()
                .relative()
                .w_full()
                .min_w_0()
                .text_color(theme.text_primary);
            if !self.multiline {
                wrap = wrap.h_full().flex().items_center();
            }
            wrap.child(styled)
                .child(text_overlay_canvas)
                .into_any_element()
        };

        container.child(inner_content)
    }
}

fn line_bounds_at(content: &str, idx: usize) -> Range<usize> {
    let pos = snap_char_boundary(content, idx);
    let start = content[..pos].rfind('\n').map(|i| i + 1).unwrap_or(0);
    let end = content[pos..]
        .find('\n')
        .map(|i| pos + i)
        .unwrap_or(content.len());
    start..end
}

fn scroll_caret_into_viewport(
    scroll_handle: &ScrollHandle,
    caret_pos: Point<Pixels>,
    line_height: Pixels,
    multiline: bool,
) -> bool {
    let vp = scroll_handle.bounds();
    if multiline {
        if vp.size.height <= px(0.0) {
            return false;
        }
        let cur_offset = scroll_handle.offset();
        let max_y: f32 = scroll_handle.max_offset().y.into();
        let pad = px(6.0);
        let top_limit = vp.top() + pad;
        let bot_limit = vp.bottom() - pad;

        let next_y = if caret_pos.y < top_limit {
            let delta: f32 = (top_limit - caret_pos.y).into();
            (f32::from(cur_offset.y) + delta).min(0.0)
        } else if caret_pos.y + line_height > bot_limit {
            let delta: f32 = (caret_pos.y + line_height - bot_limit).into();
            (f32::from(cur_offset.y) - delta).max(-max_y.max(0.0))
        } else {
            return false;
        };

        if (next_y - f32::from(cur_offset.y)).abs() > 0.5 {
            scroll_handle.set_offset(point(cur_offset.x, px(next_y)));
            return true;
        }
        false
    } else {
        if vp.size.width <= px(0.0) {
            return false;
        }
        let cur_offset = scroll_handle.offset();
        let max_x: f32 = scroll_handle.max_offset().x.into();
        let left_limit = vp.left() + px(4.0);
        let right_limit = vp.right() - px(6.0);

        let next_x = if caret_pos.x < left_limit {
            let delta: f32 = (left_limit - caret_pos.x).into();
            (f32::from(cur_offset.x) + delta).min(0.0)
        } else if caret_pos.x > right_limit {
            let delta: f32 = (caret_pos.x - right_limit).into();
            (f32::from(cur_offset.x) - delta).max(-max_x.max(0.0))
        } else {
            return false;
        };

        if (next_x - f32::from(cur_offset.x)).abs() > 0.5 {
            scroll_handle.set_offset(point(px(next_x), cur_offset.y));
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_line_bounds_handle_ascii_cjk_and_trailing_newline() {
        let s = "feat: 优化输入框\n支持多行拖动选择\n";
        let first_end = "feat: 优化输入框".len();
        assert_eq!(line_bounds_at(s, 0), 0..first_end);
        assert_eq!(line_bounds_at(s, first_end), 0..first_end);

        let second_start = first_end + 1;
        let second_end = second_start + "支持多行拖动选择".len();
        assert_eq!(line_bounds_at(s, second_start), second_start..second_end);
        assert_eq!(line_bounds_at(s, second_end), second_start..second_end);

        // Trailing empty line after final '\n'
        assert_eq!(line_bounds_at(s, s.len()), s.len()..s.len());
    }
}
