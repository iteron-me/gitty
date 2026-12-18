use std::cell::Cell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, FocusHandle, FontStyle, FontWeight, HitboxBehavior, KeyDownEvent,
    MouseButton, Pixels, SharedString, StyledText, TextRun, UniformListScrollHandle, Window,
    canvas, div, fill, point, prelude::*, px, size, svg, uniform_list,
};
use jetdiff_diff_engine::{
    ConflictResolution, GutterSideAction, Merge3Document, MergeCell, MergeCellStyle, MergeChunk,
    MergeDisplayRow, compute_merge3,
};
use jetdiff_git_core::MergeStages;
use jetdiff_syntax::{FileHighlights, highlight_file};
use jetdiff_theme::{JetBrainsDarkTheme, icons, metrics};

use crate::code_editor::{next_char_boundary, prev_char_boundary, snap_char_boundary, utf8_to_utf16, utf16_to_utf8};
use crate::diff_pane::{
    HScrollCaptureSpec, ScrollAxisLock, ensure_h_scroll_col_visible,
    estimate_max_line_display_cols_single, max_h_scroll_px, register_pane_h_scroll_capture,
    render_h_scroll_indicator,
};
use crate::ui_helpers::{build_code_runs, code_font, file_type_icon, icon_button};

const GUTTER_ACTION_COL_W: f32 = 36.0;
const LINE_NO_COL_W: f32 = 28.0;
const CODE_PAD_X: f32 = 6.0;
const MAX_MERGE_UNDO: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct MergeCaret {
    pub chunk_index: usize,
    pub line_in_chunk: usize,
    pub col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeSideSelection {
    /// `true` = Left (Local/Ours), `false` = Right (Incoming/Theirs).
    pub is_left: bool,
    pub anchor_line: usize,
    pub anchor_col: usize,
    pub head_line: usize,
    pub head_col: usize,
}

impl MergeSideSelection {
    pub fn ordered(&self) -> ((usize, usize), (usize, usize)) {
        let a = (self.anchor_line, self.anchor_col);
        let h = (self.head_line, self.head_col);
        if a <= h { (a, h) } else { (h, a) }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor_line == self.head_line && self.anchor_col == self.head_col
    }

    pub fn line_highlight(&self, line_index: usize, line: &str) -> (Option<Range<usize>>, bool) {
        if self.is_empty() {
            return (None, false);
        }
        let ((s_line, s_col), (e_line, e_col)) = self.ordered();
        if line_index < s_line || line_index > e_line {
            return (None, false);
        }
        if s_line == e_line {
            let a = snap_char_boundary(line, s_col);
            let b = snap_char_boundary(line, e_col);
            ((a < b).then_some(a..b), false)
        } else if line_index == s_line {
            let a = snap_char_boundary(line, s_col);
            let len = line.len();
            ((a < len).then_some(a..len), true)
        } else if line_index == e_line {
            let b = snap_char_boundary(line, e_col);
            ((b > 0).then_some(0..b), false)
        } else {
            let len = line.len();
            ((len > 0).then_some(0..len), true)
        }
    }

    pub fn extract_text(&self, full_text: &str) -> String {
        if self.is_empty() {
            return String::new();
        }
        let ((s_line, s_col), (e_line, e_col)) = self.ordered();
        let lines: Vec<&str> = full_text.split('\n').collect();
        if s_line >= lines.len() {
            return String::new();
        }
        let e_line = e_line.min(lines.len() - 1);
        let mut out = Vec::with_capacity(e_line - s_line + 1);
        for (lidx, line) in lines.iter().enumerate().take(e_line + 1).skip(s_line) {
            let a = if lidx == s_line {
                snap_char_boundary(line, s_col)
            } else {
                0
            };
            let b = if lidx == e_line {
                snap_char_boundary(line, e_col)
            } else {
                line.len()
            };
            out.push(line[a.min(b)..a.max(b)].to_string());
        }
        out.join("\n")
    }
}

#[derive(Clone)]
pub struct MergePaneLayoutCache {
    left_h_scroll_x: Rc<Cell<f32>>,
    center_h_scroll_x: Rc<Cell<f32>>,
    right_h_scroll_x: Rc<Cell<f32>>,
    left_h_dragging: Rc<Cell<bool>>,
    center_h_dragging: Rc<Cell<bool>>,
    right_h_dragging: Rc<Cell<bool>>,
    left_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    center_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    right_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    col_width: Rc<Cell<f32>>,
}

impl Default for MergePaneLayoutCache {
    fn default() -> Self {
        Self {
            left_h_scroll_x: Rc::new(Cell::new(0.0)),
            center_h_scroll_x: Rc::new(Cell::new(0.0)),
            right_h_scroll_x: Rc::new(Cell::new(0.0)),
            left_h_dragging: Rc::new(Cell::new(false)),
            center_h_dragging: Rc::new(Cell::new(false)),
            right_h_dragging: Rc::new(Cell::new(false)),
            left_scroll_axis: Rc::new(Cell::new(ScrollAxisLock::default())),
            center_scroll_axis: Rc::new(Cell::new(ScrollAxisLock::default())),
            right_scroll_axis: Rc::new(Cell::new(ScrollAxisLock::default())),
            col_width: Rc::new(Cell::new(360.0)),
        }
    }
}

impl MergePaneLayoutCache {
    pub fn reset_h_scroll(&self) {
        self.left_h_scroll_x.set(0.0);
        self.center_h_scroll_x.set(0.0);
        self.right_h_scroll_x.set(0.0);
        self.left_h_dragging.set(false);
        self.center_h_dragging.set(false);
        self.right_h_dragging.set(false);
        self.left_scroll_axis.set(ScrollAxisLock::default());
        self.center_scroll_axis.set(ScrollAxisLock::default());
        self.right_scroll_axis.set(ScrollAxisLock::default());
    }

    pub fn ensure_center_caret_visible(&self, merge: &LoadedMerge3, font_size: f32) {
        let Some(caret) = merge.caret else {
            return;
        };
        let Some(line_text) = merge.current_line_text() else {
            return;
        };
        let inset = LINE_NO_COL_W + CODE_PAD_X * 2.0;
        ensure_h_scroll_col_visible(
            &self.center_h_scroll_x,
            &line_text,
            caret.col,
            font_size,
            self.col_width.get().max(240.0),
            inset,
            merge.center_max_line_cols,
        );
    }
}

#[derive(Clone)]
pub struct LoadedMerge3 {
    pub repo_root: PathBuf,
    pub repo_rel: String,
    pub file_key: String,
    pub stages: MergeStages,
    pub doc: Merge3Document,
    pub rows: Arc<Vec<MergeDisplayRow>>,
    pub ours_highlights: Arc<FileHighlights>,
    pub center_highlights: Arc<FileHighlights>,
    pub theirs_highlights: Arc<FileHighlights>,
    pub active_conflict: usize,
    pub applying: bool,
    pub ai_resolving_all: bool,
    pub caret: Option<MergeCaret>,
    pub anchor: Option<MergeCaret>,
    pub side_selection: Option<MergeSideSelection>,
    pub marked_range: Option<(usize, usize, Range<usize>)>,
    pub undo_stack: Vec<(Vec<MergeChunk>, Option<MergeCaret>)>,
    pub redo_stack: Vec<(Vec<MergeChunk>, Option<MergeCaret>)>,
    pub left_max_line_cols: usize,
    pub center_max_line_cols: usize,
    pub right_max_line_cols: usize,
}

impl LoadedMerge3 {
    pub fn from_stages(
        repo_root: PathBuf,
        repo_rel: String,
        file_key: String,
        stages: MergeStages,
    ) -> Self {
        let doc = if stages.is_binary {
            compute_merge3("", "", "", "")
        } else {
            compute_merge3(
                &stages.base_text,
                &stages.ours_text,
                &stages.theirs_text,
                &stages.working_text,
            )
        };
        let (rows, center_text) = doc.build_display_rows();
        let path = stages.path.clone();
        let (left_max_line_cols, center_max_line_cols, right_max_line_cols) = if stages.is_binary {
            (0, 0, 0)
        } else {
            (
                estimate_max_line_display_cols_single(&doc.ours_full_text),
                estimate_max_line_display_cols_single(&center_text),
                estimate_max_line_display_cols_single(&doc.theirs_full_text),
            )
        };
        let (ours_hl, center_hl, theirs_hl) = if stages.is_binary {
            (Vec::new(), Vec::new(), Vec::new())
        } else {
            std::thread::scope(|s| {
                let h_o = s.spawn(|| highlight_file(&path, &doc.ours_full_text));
                let h_c = s.spawn(|| highlight_file(&path, &center_text));
                let h_t = s.spawn(|| highlight_file(&path, &doc.theirs_full_text));
                (
                    h_o.join().unwrap_or_default(),
                    h_c.join().unwrap_or_default(),
                    h_t.join().unwrap_or_default(),
                )
            })
        };

        Self {
            repo_root,
            repo_rel,
            file_key,
            stages,
            doc,
            rows: Arc::new(rows),
            ours_highlights: Arc::new(ours_hl),
            center_highlights: Arc::new(center_hl),
            theirs_highlights: Arc::new(theirs_hl),
            active_conflict: 0,
            applying: false,
            ai_resolving_all: false,
            caret: None,
            anchor: None,
            side_selection: None,
            marked_range: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            left_max_line_cols,
            center_max_line_cols,
            right_max_line_cols,
        }
    }

    pub fn rebuild_rows_and_center_highlights(&mut self) {
        let (rows, center_text) = self.doc.build_display_rows();
        self.rows = Arc::new(rows);
        if !self.stages.is_binary {
            self.center_max_line_cols = estimate_max_line_display_cols_single(&center_text);
            self.center_highlights = Arc::new(highlight_file(&self.stages.path, &center_text));
        }
        self.clamp_caret();
    }

    pub fn push_undo_snapshot(&mut self) {
        self.undo_stack.push((self.doc.chunks.clone(), self.caret));
        if self.undo_stack.len() > MAX_MERGE_UNDO {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some((prev_chunks, prev_caret)) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push((self.doc.chunks.clone(), self.caret));
        self.doc.chunks = prev_chunks;
        self.caret = prev_caret;
        self.anchor = prev_caret;
        self.marked_range = None;
        self.rebuild_rows_and_center_highlights();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some((next_chunks, next_caret)) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push((self.doc.chunks.clone(), self.caret));
        self.doc.chunks = next_chunks;
        self.caret = next_caret;
        self.anchor = next_caret;
        self.marked_range = None;
        self.rebuild_rows_and_center_highlights();
        true
    }

    pub fn row_index_for_conflict(&self, target_id: usize) -> Option<usize> {
        self.rows.iter().position(|r| {
            matches!(
                r,
                MergeDisplayRow::ConflictHeader { conflict_id, .. } if *conflict_id == target_id
            )
        })
    }

    pub fn row_index_for_caret(&self) -> Option<usize> {
        let c = self.caret?;
        self.rows.iter().position(|r| {
            matches!(
                r,
                MergeDisplayRow::Code {
                    chunk_index,
                    center_chunk_line: Some(line_idx),
                    ..
                } if *chunk_index == c.chunk_index && *line_idx == c.line_in_chunk
            )
        })
    }

    /// Editable lines for a chunk (always at least 1 empty line so clicking an empty conflict lets you type).
    pub fn editable_lines_of_chunk(&self, chunk_index: usize) -> Vec<String> {
        let Some(chunk) = self.doc.chunks.get(chunk_index) else {
            return Vec::new();
        };
        let lines = chunk.result_lines();
        if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        }
    }

    pub fn clamp_pos(&self, mut pos: MergeCaret) -> Option<MergeCaret> {
        if self.doc.chunks.is_empty() {
            return None;
        }
        pos.chunk_index = pos.chunk_index.min(self.doc.chunks.len() - 1);
        let lines = self.editable_lines_of_chunk(pos.chunk_index);
        if lines.is_empty() {
            pos.line_in_chunk = 0;
            pos.col = 0;
            return Some(pos);
        }
        pos.line_in_chunk = pos.line_in_chunk.min(lines.len() - 1);
        pos.col = snap_char_boundary(&lines[pos.line_in_chunk], pos.col);
        Some(pos)
    }

    fn clamp_caret(&mut self) {
        self.caret = self.caret.and_then(|c| self.clamp_pos(c));
        self.anchor = self.anchor.and_then(|a| self.clamp_pos(a));
    }

    pub fn has_selection(&self) -> bool {
        matches!((self.caret, self.anchor), (Some(c), Some(a)) if c != a)
    }

    pub fn ordered_selection(&self) -> Option<(MergeCaret, MergeCaret)> {
        let c = self.caret?;
        let a = self.anchor?;
        if c == a {
            return None;
        }
        if a < c {
            Some((a, c))
        } else {
            Some((c, a))
        }
    }

    pub fn clear_selection(&mut self) {
        self.anchor = self.caret;
    }

    pub fn current_line_text(&self) -> Option<String> {
        let c = self.caret?;
        let lines = self.editable_lines_of_chunk(c.chunk_index);
        lines.get(c.line_in_chunk).cloned()
    }

    pub fn set_caret(&mut self, pos: MergeCaret, extend_selection: bool) {
        let Some(clamped) = self.clamp_pos(pos) else {
            return;
        };
        if !extend_selection || self.anchor.is_none() {
            self.anchor = Some(clamped);
        }
        self.caret = Some(clamped);
        self.side_selection = None;
        self.marked_range = None;
    }

    pub fn start_side_selection(
        &mut self,
        is_left: bool,
        line_index: usize,
        col: usize,
        click_count: usize,
        shift: bool,
    ) {
        self.clear_selection();
        let src = if is_left {
            &self.doc.ours_full_text
        } else {
            &self.doc.theirs_full_text
        };
        let line = src.split('\n').nth(line_index).unwrap_or("");
        let col = snap_char_boundary(line, col);

        if click_count >= 3 {
            self.side_selection = Some(MergeSideSelection {
                is_left,
                anchor_line: line_index,
                anchor_col: 0,
                head_line: line_index,
                head_col: line.len(),
            });
        } else if click_count == 2 {
            let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
            let mut s = col;
            while s > 0 {
                let p = prev_char_boundary(line, s);
                if line[p..s].chars().next().is_some_and(is_word) {
                    s = p;
                } else {
                    break;
                }
            }
            let mut e = col;
            while e < line.len() {
                let n = next_char_boundary(line, e);
                if line[e..n].chars().next().is_some_and(is_word) {
                    e = n;
                } else {
                    break;
                }
            }
            self.side_selection = Some(MergeSideSelection {
                is_left,
                anchor_line: line_index,
                anchor_col: s,
                head_line: line_index,
                head_col: e,
            });
        } else if shift
            && let Some(prev) = self.side_selection
            && prev.is_left == is_left
        {
            self.side_selection = Some(MergeSideSelection {
                head_line: line_index,
                head_col: col,
                ..prev
            });
        } else {
            self.side_selection = Some(MergeSideSelection {
                is_left,
                anchor_line: line_index,
                anchor_col: col,
                head_line: line_index,
                head_col: col,
            });
        }
    }

    pub fn extend_side_selection(&mut self, is_left: bool, line_index: usize, col: usize) {
        let src = if is_left {
            &self.doc.ours_full_text
        } else {
            &self.doc.theirs_full_text
        };
        let line = src.split('\n').nth(line_index).unwrap_or("");
        let col = snap_char_boundary(line, col);
        if let Some(prev) = self.side_selection
            && prev.is_left == is_left
        {
            self.side_selection = Some(MergeSideSelection {
                head_line: line_index,
                head_col: col,
                ..prev
            });
        } else {
            self.side_selection = Some(MergeSideSelection {
                is_left,
                anchor_line: line_index,
                anchor_col: col,
                head_line: line_index,
                head_col: col,
            });
        }
    }

    pub fn copy_side_selection(&self) -> String {
        let Some(sel) = self.side_selection else {
            return String::new();
        };
        let src = if sel.is_left {
            &self.doc.ours_full_text
        } else {
            &self.doc.theirs_full_text
        };
        sel.extract_text(src)
    }

    pub fn select_word_at(&mut self, pos: MergeCaret) {
        let Some(clamped) = self.clamp_pos(pos) else {
            return;
        };
        let lines = self.editable_lines_of_chunk(clamped.chunk_index);
        let Some(line) = lines.get(clamped.line_in_chunk) else {
            return;
        };
        let is_word = |ch: char| ch.is_alphanumeric() || ch == '_';
        let mut s = clamped.col;
        while s > 0 {
            let p = prev_char_boundary(line, s);
            if line[p..s].chars().next().is_some_and(is_word) {
                s = p;
            } else {
                break;
            }
        }
        let mut e = clamped.col;
        while e < line.len() {
            let n = next_char_boundary(line, e);
            if line[e..n].chars().next().is_some_and(is_word) {
                e = n;
            } else {
                break;
            }
        }
        self.anchor = Some(MergeCaret { col: s, ..clamped });
        self.caret = Some(MergeCaret { col: e, ..clamped });
        self.side_selection = None;
        self.marked_range = None;
    }

    pub fn select_line_at(&mut self, pos: MergeCaret) {
        let Some(clamped) = self.clamp_pos(pos) else {
            return;
        };
        let lines = self.editable_lines_of_chunk(clamped.chunk_index);
        let len = lines.get(clamped.line_in_chunk).map_or(0, String::len);
        self.anchor = Some(MergeCaret { col: 0, ..clamped });
        self.caret = Some(MergeCaret {
            col: len,
            ..clamped
        });
        self.side_selection = None;
        self.marked_range = None;
    }

    pub fn select_all(&mut self) {
        let spots = self.all_editable_positions();
        let (Some(&first), Some(&last)) = (spots.first(), spots.last()) else {
            return;
        };
        let last_len = self
            .editable_lines_of_chunk(last.0)
            .get(last.1)
            .map_or(0, String::len);
        self.anchor = Some(MergeCaret {
            chunk_index: first.0,
            line_in_chunk: first.1,
            col: 0,
        });
        self.caret = Some(MergeCaret {
            chunk_index: last.0,
            line_in_chunk: last.1,
            col: last_len,
        });
        self.side_selection = None;
        self.marked_range = None;
    }

    fn all_editable_positions(&self) -> Vec<(usize, usize)> {
        self.rows
            .iter()
            .filter_map(|r| match r {
                MergeDisplayRow::Code {
                    chunk_index,
                    center_chunk_line: Some(line_idx),
                    ..
                } => Some((*chunk_index, *line_idx)),
                _ => None,
            })
            .collect()
    }

    pub fn copy_selected_text(&self) -> String {
        let Some((start, end)) = self.ordered_selection() else {
            return String::new();
        };
        let spots = self.all_editable_positions();
        let mut out = Vec::new();
        let mut started = false;
        for (cidx, lidx) in spots {
            if (cidx, lidx) == (start.chunk_index, start.line_in_chunk) {
                started = true;
            }
            if !started {
                continue;
            }
            let lines = self.editable_lines_of_chunk(cidx);
            let line = lines.get(lidx).map(String::as_str).unwrap_or("");
            let s_col = if (cidx, lidx) == (start.chunk_index, start.line_in_chunk) {
                snap_char_boundary(line, start.col)
            } else {
                0
            };
            let e_col = if (cidx, lidx) == (end.chunk_index, end.line_in_chunk) {
                snap_char_boundary(line, end.col)
            } else {
                line.len()
            };
            out.push(line[s_col.min(e_col)..e_col.max(s_col)].to_string());
            if (cidx, lidx) == (end.chunk_index, end.line_in_chunk) {
                break;
            }
        }
        out.join("\n")
    }

    fn delete_selection_no_undo(&mut self) -> bool {
        let Some((start, end)) = self.ordered_selection() else {
            return false;
        };
        if start.chunk_index == end.chunk_index {
            let mut lines = self.editable_lines_of_chunk(start.chunk_index);
            if lines.is_empty() {
                return false;
            }
            let s_l = start.line_in_chunk.min(lines.len() - 1);
            let e_l = end.line_in_chunk.min(lines.len() - 1);
            let s_c = snap_char_boundary(&lines[s_l], start.col);
            let e_c = snap_char_boundary(&lines[e_l], end.col);
            let prefix = lines[s_l][..s_c].to_string();
            let suffix = lines[e_l][e_c..].to_string();
            lines[s_l] = format!("{prefix}{suffix}");
            if e_l > s_l {
                lines.drain((s_l + 1)..=e_l);
            }
            self.doc.set_chunk_manual_lines(start.chunk_index, lines);
            let next = MergeCaret {
                chunk_index: start.chunk_index,
                line_in_chunk: s_l,
                col: prefix.len(),
            };
            self.caret = Some(next);
            self.anchor = Some(next);
            self.marked_range = None;
            return true;
        }

        // Cross-chunk selection: clear selected ranges inside each touched chunk cleanly.
        for cidx in start.chunk_index..=end.chunk_index {
            if cidx >= self.doc.chunks.len() {
                break;
            }
            let mut lines = self.editable_lines_of_chunk(cidx);
            if lines.is_empty() {
                continue;
            }
            if cidx == start.chunk_index {
                let s_l = start.line_in_chunk.min(lines.len() - 1);
                let s_c = snap_char_boundary(&lines[s_l], start.col);
                lines[s_l].truncate(s_c);
                lines.truncate(s_l + 1);
                self.doc.set_chunk_manual_lines(cidx, lines);
            } else if cidx == end.chunk_index {
                let e_l = end.line_in_chunk.min(lines.len() - 1);
                let e_c = snap_char_boundary(&lines[e_l], end.col);
                let tail = lines[e_l][e_c..].to_string();
                let mut rest = vec![tail];
                if e_l + 1 < lines.len() {
                    rest.extend(lines.drain((e_l + 1)..));
                }
                if rest.len() == 1 && rest[0].is_empty() {
                    self.doc.set_chunk_manual_lines(cidx, Vec::new());
                } else {
                    self.doc.set_chunk_manual_lines(cidx, rest);
                }
            } else {
                self.doc.set_chunk_manual_lines(cidx, Vec::new());
            }
        }
        let next = MergeCaret {
            chunk_index: start.chunk_index,
            line_in_chunk: start.line_in_chunk,
            col: start.col,
        };
        self.caret = Some(next);
        self.anchor = Some(next);
        self.marked_range = None;
        true
    }

    pub fn insert_text(&mut self, text: &str) -> bool {
        let Some(mut cur) = self.caret else {
            return false;
        };
        if text.is_empty() && !self.has_selection() {
            return false;
        }
        self.push_undo_snapshot();
        if self.has_selection() {
            self.delete_selection_no_undo();
            if let Some(c) = self.caret {
                cur = c;
            }
        }
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines = self.editable_lines_of_chunk(cur.chunk_index);
        if lines.is_empty() {
            lines.push(String::new());
        }
        let lidx = cur.line_in_chunk.min(lines.len() - 1);
        let col = snap_char_boundary(&lines[lidx], cur.col);
        let prefix = lines[lidx][..col].to_string();
        let suffix = lines[lidx][col..].to_string();

        let parts: Vec<&str> = normalized.split('\n').collect();
        let new_caret = if parts.len() == 1 {
            lines[lidx] = format!("{prefix}{}{suffix}", parts[0]);
            MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: lidx,
                col: prefix.len() + parts[0].len(),
            }
        } else {
            lines[lidx] = format!("{prefix}{}", parts[0]);
            let last_part = *parts.last().unwrap_or(&"");
            for (offset, mid) in parts[1..parts.len() - 1].iter().enumerate() {
                lines.insert(lidx + 1 + offset, (*mid).to_string());
            }
            let final_lidx = lidx + parts.len() - 1;
            lines.insert(final_lidx, format!("{last_part}{suffix}"));
            MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: final_lidx,
                col: last_part.len(),
            }
        };

        self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
        self.caret = Some(new_caret);
        self.anchor = Some(new_caret);
        self.marked_range = None;
        self.rebuild_rows_and_center_highlights();
        true
    }

    pub fn insert_newline_auto_indent(&mut self) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        let indent: String = self
            .editable_lines_of_chunk(cur.chunk_index)
            .get(cur.line_in_chunk)
            .map(|line| {
                let col = snap_char_boundary(line, cur.col);
                line[..col]
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect()
            })
            .unwrap_or_default();
        self.insert_text(&format!("\n{indent}"))
    }

    pub fn backspace(&mut self) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        if self.has_selection() {
            self.push_undo_snapshot();
            self.delete_selection_no_undo();
            self.rebuild_rows_and_center_highlights();
            return true;
        }
        let mut lines = self.editable_lines_of_chunk(cur.chunk_index);
        if lines.is_empty() {
            return false;
        }
        let lidx = cur.line_in_chunk.min(lines.len() - 1);
        let col = snap_char_boundary(&lines[lidx], cur.col);
        if col > 0 {
            self.push_undo_snapshot();
            let prev = prev_char_boundary(&lines[lidx], col);
            lines[lidx].replace_range(prev..col, "");
            self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
            let next = MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: lidx,
                col: prev,
            };
            self.caret = Some(next);
            self.anchor = Some(next);
            self.marked_range = None;
            self.rebuild_rows_and_center_highlights();
            true
        } else if lidx > 0 {
            self.push_undo_snapshot();
            let removed = lines.remove(lidx);
            let join_col = lines[lidx - 1].len();
            lines[lidx - 1].push_str(&removed);
            self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
            let next = MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: lidx - 1,
                col: join_col,
            };
            self.caret = Some(next);
            self.anchor = Some(next);
            self.marked_range = None;
            self.rebuild_rows_and_center_highlights();
            true
        } else {
            // At chunk boundary (0, 0): preserve chunk structure instead of corrupting adjacent chunks.
            false
        }
    }

    pub fn delete_forward(&mut self) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        if self.has_selection() {
            self.push_undo_snapshot();
            self.delete_selection_no_undo();
            self.rebuild_rows_and_center_highlights();
            return true;
        }
        let mut lines = self.editable_lines_of_chunk(cur.chunk_index);
        if lines.is_empty() {
            return false;
        }
        let lidx = cur.line_in_chunk.min(lines.len() - 1);
        let col = snap_char_boundary(&lines[lidx], cur.col);
        if col < lines[lidx].len() {
            self.push_undo_snapshot();
            let next = next_char_boundary(&lines[lidx], col);
            lines[lidx].replace_range(col..next, "");
            self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
            let c = MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: lidx,
                col,
            };
            self.caret = Some(c);
            self.anchor = Some(c);
            self.marked_range = None;
            self.rebuild_rows_and_center_highlights();
            true
        } else if lidx + 1 < lines.len() {
            self.push_undo_snapshot();
            let next_line = lines.remove(lidx + 1);
            lines[lidx].push_str(&next_line);
            self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
            let c = MergeCaret {
                chunk_index: cur.chunk_index,
                line_in_chunk: lidx,
                col,
            };
            self.caret = Some(c);
            self.anchor = Some(c);
            self.marked_range = None;
            self.rebuild_rows_and_center_highlights();
            true
        } else {
            false
        }
    }

    pub fn delete_to_line_start(&mut self) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        if self.has_selection() {
            return self.backspace();
        }
        if cur.col == 0 {
            return false;
        }
        self.anchor = Some(MergeCaret { col: 0, ..cur });
        self.backspace()
    }

    pub fn cut_selected_text(&mut self) -> Option<String> {
        let txt = self.copy_selected_text();
        if txt.is_empty() {
            return None;
        }
        self.push_undo_snapshot();
        self.delete_selection_no_undo();
        self.rebuild_rows_and_center_highlights();
        Some(txt)
    }

    pub fn move_left(&mut self, shift: bool) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        if !shift && let Some((s, _)) = self.ordered_selection() {
            self.set_caret(s, false);
            return true;
        }
        let lines = self.editable_lines_of_chunk(cur.chunk_index);
        if let Some(line) = lines.get(cur.line_in_chunk)
            && cur.col > 0
        {
            let prev = prev_char_boundary(line, cur.col);
            self.set_caret(MergeCaret { col: prev, ..cur }, shift);
            return true;
        }
        // Step to end of previous editable row across chunks
        let spots = self.all_editable_positions();
        if let Some(idx) = spots
            .iter()
            .position(|&p| p == (cur.chunk_index, cur.line_in_chunk))
            && idx > 0
        {
            let (pc, pl) = spots[idx - 1];
            let plen = self
                .editable_lines_of_chunk(pc)
                .get(pl)
                .map_or(0, String::len);
            self.set_caret(
                MergeCaret {
                    chunk_index: pc,
                    line_in_chunk: pl,
                    col: plen,
                },
                shift,
            );
            return true;
        }
        false
    }

    pub fn move_right(&mut self, shift: bool) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        if !shift && let Some((_, e)) = self.ordered_selection() {
            self.set_caret(e, false);
            return true;
        }
        let lines = self.editable_lines_of_chunk(cur.chunk_index);
        if let Some(line) = lines.get(cur.line_in_chunk)
            && cur.col < line.len()
        {
            let next = next_char_boundary(line, cur.col);
            self.set_caret(MergeCaret { col: next, ..cur }, shift);
            return true;
        }
        let spots = self.all_editable_positions();
        if let Some(idx) = spots
            .iter()
            .position(|&p| p == (cur.chunk_index, cur.line_in_chunk))
            && idx + 1 < spots.len()
        {
            let (nc, nl) = spots[idx + 1];
            self.set_caret(
                MergeCaret {
                    chunk_index: nc,
                    line_in_chunk: nl,
                    col: 0,
                },
                shift,
            );
            return true;
        }
        false
    }

    pub fn move_vertical(&mut self, delta: isize, shift: bool) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        let spots = self.all_editable_positions();
        let Some(idx) = spots
            .iter()
            .position(|&p| p == (cur.chunk_index, cur.line_in_chunk))
        else {
            return false;
        };
        let target_idx = (idx as isize + delta).clamp(0, spots.len().saturating_sub(1) as isize) as usize;
        if target_idx == idx {
            return false;
        }
        let (tc, tl) = spots[target_idx];
        let tline = self.editable_lines_of_chunk(tc);
        let col = tline
            .get(tl)
            .map_or(0, |l| snap_char_boundary(l, cur.col.min(l.len())));
        self.set_caret(
            MergeCaret {
                chunk_index: tc,
                line_in_chunk: tl,
                col,
            },
            shift,
        );
        true
    }

    pub fn move_line_start(&mut self, shift: bool) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        self.set_caret(MergeCaret { col: 0, ..cur }, shift);
        true
    }

    pub fn move_line_end(&mut self, shift: bool) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        let len = self
            .editable_lines_of_chunk(cur.chunk_index)
            .get(cur.line_in_chunk)
            .map_or(0, String::len);
        self.set_caret(MergeCaret { col: len, ..cur }, shift);
        true
    }

    pub fn ime_replace_current_line(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        mark: bool,
        new_selected_range_utf16: Option<Range<usize>>,
    ) -> bool {
        let Some(cur) = self.caret else {
            return false;
        };
        let mut lines = self.editable_lines_of_chunk(cur.chunk_index);
        if lines.is_empty() {
            lines.push(String::new());
        }
        let lidx = cur.line_in_chunk.min(lines.len() - 1);

        let replace_range = if let Some(r16) = range_utf16 {
            let line = &lines[lidx];
            let s = utf16_to_utf8(line, r16.start);
            let e = utf16_to_utf8(line, r16.end);
            s.min(e)..s.max(e)
        } else if let Some((mc, ml, ref mr)) = self.marked_range
            && mc == cur.chunk_index
            && ml == lidx
        {
            let line = &lines[lidx];
            let s = snap_char_boundary(line, mr.start);
            let e = snap_char_boundary(line, mr.end);
            s.min(e)..s.max(e)
        } else if let Some((s, e)) = self.ordered_selection()
            && s.chunk_index == cur.chunk_index
            && e.chunk_index == cur.chunk_index
            && s.line_in_chunk == lidx
            && e.line_in_chunk == lidx
        {
            let line = &lines[lidx];
            let a = snap_char_boundary(line, s.col);
            let b = snap_char_boundary(line, e.col);
            a.min(b)..a.max(b)
        } else {
            let c = snap_char_boundary(&lines[lidx], cur.col);
            c..c
        };

        if !mark {
            self.push_undo_snapshot();
        }
        let clean = new_text.replace("\r\n", "\n").replace('\r', "\n");
        let insert_start = replace_range.start;
        lines[lidx].replace_range(replace_range, &clean);
        let insert_end = insert_start + clean.len();

        let next_col = if let Some(sel16) = new_selected_range_utf16 {
            let sub_offset = utf16_to_utf8(&clean, sel16.end);
            snap_char_boundary(&lines[lidx], insert_start + sub_offset)
        } else {
            snap_char_boundary(&lines[lidx], insert_end)
        };

        self.doc.set_chunk_manual_lines(cur.chunk_index, lines);
        let next = MergeCaret {
            chunk_index: cur.chunk_index,
            line_in_chunk: lidx,
            col: next_col,
        };
        self.caret = Some(next);
        self.anchor = Some(next);
        self.marked_range = if mark && !clean.is_empty() {
            Some((cur.chunk_index, lidx, insert_start..insert_end))
        } else {
            None
        };
        self.rebuild_rows_and_center_highlights();
        true
    }

    pub fn selected_utf16_range_on_current_line(&self) -> Option<Range<usize>> {
        let cur = self.caret?;
        let line = self.current_line_text()?;
        let (s, e) = if let Some((st, en)) = self.ordered_selection()
            && st.chunk_index == cur.chunk_index
            && en.chunk_index == cur.chunk_index
            && st.line_in_chunk == cur.line_in_chunk
            && en.line_in_chunk == cur.line_in_chunk
        {
            (st.col, en.col)
        } else {
            (cur.col, cur.col)
        };
        Some(utf8_to_utf16(&line, s)..utf8_to_utf16(&line, e))
    }

    pub fn marked_utf16_range_on_current_line(&self) -> Option<Range<usize>> {
        let cur = self.caret?;
        let (mc, ml, mr) = self.marked_range.as_ref()?;
        if *mc != cur.chunk_index || *ml != cur.line_in_chunk {
            return None;
        }
        let line = self.current_line_text()?;
        Some(utf8_to_utf16(&line, mr.start)..utf8_to_utf16(&line, mr.end))
    }
}

type ConflictActionCb = Arc<dyn Fn(usize, ConflictResolution, &mut Window, &mut App) + Send + Sync>;
type ChunkIdxCb = Arc<dyn Fn(usize, &mut Window, &mut App) + Send + Sync>;
type VoidCb = Arc<dyn Fn(&mut Window, &mut App) + Send + Sync>;
type CenterMouseDownCb =
    Arc<dyn Fn(usize, usize, usize, usize, bool, &mut Window, &mut App) + Send + Sync>;
type CenterMouseDragCb = Arc<dyn Fn(usize, usize, usize, &mut Window, &mut App) + Send + Sync>;
type SideMouseDownCb =
    Arc<dyn Fn(bool, usize, usize, usize, bool, &mut Window, &mut App) + Send + Sync>;
type SideMouseDragCb = Arc<dyn Fn(bool, usize, usize, &mut Window, &mut App) + Send + Sync>;
type CenterKeyDownCb = Arc<dyn Fn(&KeyDownEvent, &mut Window, &mut App) + Send + Sync>;
type RegisterImeCb = Arc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App) + Send + Sync>;

pub struct MergePaneCallbacks {
    pub on_apply_left_chunk: ChunkIdxCb,
    pub on_ignore_left_chunk: ChunkIdxCb,
    pub on_apply_right_chunk: ChunkIdxCb,
    pub on_ignore_right_chunk: ChunkIdxCb,
    pub on_resolve_conflict: ConflictActionCb,
    pub on_ai_resolve_all: VoidCb,
    pub on_apply_all_non_conflicting: VoidCb,
    pub on_apply_all_non_conflicting_ours: VoidCb,
    pub on_apply_all_non_conflicting_theirs: VoidCb,
    pub on_binary_keep_ours: VoidCb,
    pub on_binary_keep_theirs: VoidCb,
    pub on_prev_conflict: VoidCb,
    pub on_next_conflict: VoidCb,
    pub on_apply_resolved: VoidCb,
    pub on_accept_delete: VoidCb,
    pub on_toggle_raw_diff: VoidCb,
    pub on_center_mouse_down: CenterMouseDownCb,
    pub on_center_mouse_drag: CenterMouseDragCb,
    pub on_side_mouse_down: SideMouseDownCb,
    pub on_side_mouse_drag: SideMouseDragCb,
    pub on_center_key_down: CenterKeyDownCb,
    pub on_register_center_ime: RegisterImeCb,
}

pub struct MergePaneProps<'a> {
    pub merge: &'a LoadedMerge3,
    pub scroll: &'a UniformListScrollHandle,
    pub layout_cache: &'a MergePaneLayoutCache,
    pub center_focus: &'a FocusHandle,
    pub center_focused: bool,
    pub code_font_size: f32,
    pub theme: &'a JetBrainsDarkTheme,
    pub callbacks: MergePaneCallbacks,
}

fn cell_bg(style: MergeCellStyle, theme: &JetBrainsDarkTheme) -> gpui::Hsla {
    match style {
        MergeCellStyle::Common => gpui::transparent_black(),
        MergeCellStyle::OursChange => {
            if theme.is_dark {
                gpui::rgba(0x28497a46).into()
            } else {
                gpui::rgba(0x3b82f61c).into()
            }
        }
        MergeCellStyle::TheirsChange => {
            if theme.is_dark {
                gpui::rgba(0x5b3b7a48).into()
            } else {
                gpui::rgba(0x8b5cf61c).into()
            }
        }
        MergeCellStyle::ConflictUnresolved => {
            if theme.is_dark {
                gpui::rgba(0x7a283254).into()
            } else {
                gpui::rgba(0xef444420).into()
            }
        }
        MergeCellStyle::ConflictResolved => {
            if theme.is_dark {
                gpui::rgba(0x23593a48).into()
            } else {
                gpui::rgba(0x10b9811e).into()
            }
        }
        MergeCellStyle::Empty => {
            if theme.is_dark {
                gpui::rgba(0xffffff05).into()
            } else {
                gpui::rgba(0x00000006).into()
            }
        }
    }
}

fn compute_col_for_local_x(line: &str, local_x: f32, font_size: f32, window: &Window) -> usize {
    if line.is_empty() || local_x <= 0.0 {
        return 0;
    }
    let run = TextRun {
        len: line.len(),
        font: code_font(FontWeight::NORMAL, FontStyle::Normal),
        color: gpui::white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(line.to_string()),
        px(font_size),
        &[run],
        None,
    );
    snap_char_boundary(line, shaped.closest_index_for_x(px(local_x)))
}

/// Left / Right read-only code cell with full drag-selection, double/triple-click, and `⌘C` copy support.
#[allow(clippy::too_many_arguments)]
fn render_side_readonly_cell(
    is_left: bool,
    cell: &MergeCell,
    highlights: &FileHighlights,
    sel_range: Option<Range<usize>>,
    extends_eol: bool,
    line_height: f32,
    font_size: f32,
    h_scroll_x: f32,
    h_scroll_cell: &Rc<Cell<f32>>,
    theme: &JetBrainsDarkTheme,
    on_mouse_down: SideMouseDownCb,
    on_mouse_drag: SideMouseDragCb,
) -> AnyElement {
    let bg = cell_bg(cell.style, theme);
    let gutter_text = cell.line_no.map(|n| n.to_string()).unwrap_or_default();
    let shift_x = h_scroll_x.max(0.0);

    let mut code_box = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .px(px(CODE_PAD_X))
        .flex()
        .items_center()
        .overflow_hidden();

    let mut shifted = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .ml(px(-shift_x));

    if !cell.text.is_empty() {
        let spans = cell
            .line_index
            .and_then(|idx| highlights.get(idx))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        let runs = build_code_runs(
            &cell.text,
            spans,
            &[],
            None,
            &[],
            None,
            sel_range.as_ref(),
            theme,
        );
        let styled = StyledText::new(SharedString::from(cell.text.clone())).with_runs(runs);
        shifted = shifted.child(
            div()
                .flex_shrink_0()
                .whitespace_nowrap()
                .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                .text_size(px(font_size))
                .line_height(px(line_height))
                .child(styled),
        );
    }

    if extends_eol {
        shifted = shifted.child(
            div()
                .h(px(line_height))
                .w(px(if cell.text.is_empty() { 10.0 } else { 8.0 }))
                .flex_shrink_0()
                .bg(theme.code_selection_bg),
        );
    }
    code_box = code_box.child(shifted);

    let origin_x_cell = Rc::new(Cell::new(0.0f32));
    let origin_x_capture = origin_x_cell.clone();
    let tracker = canvas(
        move |bounds, _window, _cx| {
            origin_x_capture.set(f32::from(bounds.origin.x));
        },
        move |_bounds, (), _window, _cx| {},
    )
    .absolute()
    .inset_0();
    code_box = code_box.child(tracker);

    let mut row = div()
        .size_full()
        .h(px(line_height))
        .bg(bg)
        .flex()
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .w(px(LINE_NO_COL_W))
                .h_full()
                .flex_shrink_0()
                .pr(px(5.0))
                .bg(theme.panel_bg)
                .border_r_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .justify_end()
                .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                .text_size(px((font_size - 1.5).max(10.0)))
                .text_color(theme.line_number)
                .child(gutter_text),
        )
        .child(code_box);

    if let Some(lidx) = cell.line_index {
        let txt_down = cell.text.clone();
        let ox_down = origin_x_cell.clone();
        let hx_down = h_scroll_cell.clone();
        let txt_drag = cell.text.clone();
        let ox_drag = origin_x_cell;
        let hx_drag = h_scroll_cell.clone();
        row = row
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                let local_x =
                    f32::from(ev.position.x) - ox_down.get() - CODE_PAD_X + hx_down.get().max(0.0);
                let col = compute_col_for_local_x(&txt_down, local_x, font_size, window);
                on_mouse_down(
                    is_left,
                    lidx,
                    col,
                    ev.click_count,
                    ev.modifiers.shift,
                    window,
                    cx,
                );
            })
            .on_mouse_move(move |ev, window, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    let local_x = f32::from(ev.position.x) - ox_drag.get() - CODE_PAD_X
                        + hx_drag.get().max(0.0);
                    let col = compute_col_for_local_x(&txt_drag, local_x, font_size, window);
                    on_mouse_drag(is_left, lidx, col, window, cx);
                }
            });
    }

    row.into_any_element()
}

/// Center Result cell — ALWAYS directly editable in-place (JetBrains 3-Way Merge style).
#[allow(clippy::too_many_arguments)]
fn render_center_editable_cell(
    chunk_index: usize,
    center_chunk_line: Option<usize>,
    cell: &MergeCell,
    highlights: &FileHighlights,
    placeholder: Option<&str>,
    caret_col: Option<usize>,
    sel_range: Option<Range<usize>>,
    extends_eol: bool,
    line_height: f32,
    font_size: f32,
    h_scroll_x: f32,
    h_scroll_cell: &Rc<Cell<f32>>,
    theme: &JetBrainsDarkTheme,
    on_mouse_down: CenterMouseDownCb,
    on_mouse_drag: CenterMouseDragCb,
) -> AnyElement {
    let is_active_line = caret_col.is_some();
    let base_bg = cell_bg(cell.style, theme);
    let bg = if is_active_line && matches!(cell.style, MergeCellStyle::Common | MergeCellStyle::Empty) {
        theme.caret_line_bg
    } else {
        base_bg
    };
    let gutter_text = cell.line_no.map(|n| n.to_string()).unwrap_or_default();
    let shift_x = h_scroll_x.max(0.0);

    let show_placeholder = placeholder.filter(|_| !is_active_line && cell.text.is_empty());

    let mut code_box = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .px(px(CODE_PAD_X))
        .flex()
        .items_center()
        .overflow_hidden();

    if let Some(ph) = show_placeholder {
        code_box = code_box.child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px((font_size - 1.5).max(10.5)))
                .text_color(theme.git_conflict)
                .child(ph.to_string()),
        );
    } else {
        let mut shifted = div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .ml(px(-shift_x));

        if !cell.text.is_empty() {
            let spans = cell
                .line_index
                .and_then(|idx| highlights.get(idx))
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let runs = build_code_runs(
                &cell.text,
                spans,
                &[],
                None,
                &[],
                None,
                sel_range.as_ref(),
                theme,
            );
            let styled = StyledText::new(SharedString::from(cell.text.clone())).with_runs(runs);
            shifted = shifted.child(
                div()
                    .flex_shrink_0()
                    .whitespace_nowrap()
                    .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                    .text_size(px(font_size))
                    .line_height(px(line_height))
                    .child(styled),
            );
        }

        if extends_eol {
            shifted = shifted.child(
                div()
                    .h(px(line_height))
                    .w(px(if cell.text.is_empty() { 10.0 } else { 8.0 }))
                    .flex_shrink_0()
                    .bg(theme.code_selection_bg),
            );
        }

        code_box = code_box.child(shifted);
    }

    // Track exact screen X of the code area for pixel-accurate click-to-column & caret paint.
    let origin_x_cell = Rc::new(Cell::new(0.0f32));
    let origin_x_capture = origin_x_cell.clone();
    let line_txt_for_caret = cell.text.clone();
    let caret_color = theme.code_caret;
    let overlay_canvas = canvas(
        move |bounds, _window, _cx| {
            origin_x_capture.set(f32::from(bounds.origin.x));
        },
        move |bounds, (), window, _cx| {
            if let Some(col) = caret_col {
                let caret_x = if line_txt_for_caret.is_empty() || col == 0 {
                    px(0.0)
                } else {
                    let c = snap_char_boundary(&line_txt_for_caret, col);
                    let run = TextRun {
                        len: line_txt_for_caret.len(),
                        font: code_font(FontWeight::NORMAL, FontStyle::Normal),
                        color: gpui::white(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(line_txt_for_caret.clone()),
                        px(font_size),
                        &[run],
                        None,
                    );
                    shaped.x_for_index(c)
                };
                let draw_x = bounds.origin.x + px(CODE_PAD_X) + caret_x - px(shift_x);
                if draw_x >= bounds.origin.x && draw_x <= bounds.origin.x + bounds.size.width {
                    let caret_bounds = Bounds::new(
                        point(draw_x, bounds.origin.y + px(2.0)),
                        size(px(1.8), (bounds.size.height - px(4.0)).max(px(12.0))),
                    );
                    window.paint_quad(fill(caret_bounds, caret_color));
                }
            }
        },
    )
    .absolute()
    .inset_0();
    code_box = code_box.child(overlay_canvas);

    let mut row = div()
        .size_full()
        .h(px(line_height))
        .bg(bg)
        .flex()
        .items_center()
        .overflow_hidden()
        .child(
            div()
                .w(px(LINE_NO_COL_W))
                .h_full()
                .flex_shrink_0()
                .pr(px(5.0))
                .bg(theme.panel_bg)
                .border_r_1()
                .border_color(if is_active_line {
                    theme.border_focus
                } else {
                    theme.border
                })
                .flex()
                .items_center()
                .justify_end()
                .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                .text_size(px((font_size - 1.5).max(10.0)))
                .text_color(if is_active_line {
                    theme.text_bright
                } else {
                    theme.line_number
                })
                .child(gutter_text),
        )
        .child(code_box);

    if let Some(lidx) = center_chunk_line {
        let txt_down = cell.text.clone();
        let ox_down = origin_x_cell.clone();
        let hx_down = h_scroll_cell.clone();
        let txt_drag = cell.text.clone();
        let ox_drag = origin_x_cell;
        let hx_drag = h_scroll_cell.clone();
        row = row
            .cursor_text()
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                let local_x =
                    f32::from(ev.position.x) - ox_down.get() - CODE_PAD_X + hx_down.get().max(0.0);
                let col = compute_col_for_local_x(&txt_down, local_x, font_size, window);
                on_mouse_down(
                    chunk_index,
                    lidx,
                    col,
                    ev.click_count,
                    ev.modifiers.shift,
                    window,
                    cx,
                );
            })
            .on_mouse_move(move |ev, window, cx| {
                if ev.pressed_button == Some(MouseButton::Left) {
                    let local_x = f32::from(ev.position.x) - ox_drag.get() - CODE_PAD_X
                        + hx_drag.get().max(0.0);
                    let col = compute_col_for_local_x(&txt_drag, local_x, font_size, window);
                    on_mouse_drag(chunk_index, lidx, col, window, cx);
                }
            });
    }

    row.into_any_element()
}

/// Render JetBrains-style directional gutter controls (`×` `»` on Left↔Center, `«` `×` on Center↔Right).
#[allow(clippy::too_many_arguments)]
fn render_gutter_strip(
    is_left_side: bool,
    action: Option<GutterSideAction>,
    row_bg_style: MergeCellStyle,
    line_height: f32,
    theme: &JetBrainsDarkTheme,
    on_apply: ChunkIdxCb,
    on_ignore: ChunkIdxCb,
) -> AnyElement {
    let strip_bg = if matches!(row_bg_style, MergeCellStyle::Common | MergeCellStyle::Empty) {
        theme.panel_bg
    } else {
        cell_bg(row_bg_style, theme)
    };
    let mut col = div()
        .w(px(GUTTER_ACTION_COL_W))
        .h(px(line_height))
        .flex_shrink_0()
        .bg(strip_bg)
        .border_l_1()
        .border_r_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .justify_center()
        .gap(px(1.0));

    if let Some(act) = action {
        let cidx = act.chunk_index;
        let arrow_icon = if is_left_side {
            icons::MERGE_APPLY_LEFT
        } else {
            icons::MERGE_APPLY_RIGHT
        };
        let accent = if act.is_conflict {
            theme.git_conflict
        } else if is_left_side {
            theme.border_focus
        } else {
            gpui::rgb(0xa855f7).into()
        };

        let apply_btn = act.can_apply.then(|| {
            let id = SharedString::from(format!(
                "mg-{}-apply-{cidx}",
                if is_left_side { "l" } else { "r" }
            ));
            let tip = if is_left_side {
                "Accept Left into Center"
            } else {
                "Accept Right into Center"
            };
            div()
                .id(id)
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(3.5))
                .hover(|s| s.bg(accent.opacity(0.24)))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |_, cx| {
                    cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, None))
                        .into()
                })
                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                    on_apply(cidx, w, cx);
                })
                .child(svg().data(arrow_icon).size(px(11.5)).text_color(accent))
                .into_any_element()
        });

        let ignore_btn = act.can_ignore.then(|| {
            let id = SharedString::from(format!(
                "mg-{}-ignore-{cidx}",
                if is_left_side { "l" } else { "r" }
            ));
            let tip = if act.applied {
                if is_left_side {
                    "Undo / Remove Left"
                } else {
                    "Undo / Remove Right"
                }
            } else if is_left_side {
                "Ignore Left Change"
            } else {
                "Ignore Right Change"
            };
            div()
                .id(id)
                .w(px(15.0))
                .h(px(16.0))
                .rounded(px(3.5))
                .hover(|s| s.bg(theme.list_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |_, cx| {
                    cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, None))
                        .into()
                })
                .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                    on_ignore(cidx, w, cx);
                })
                .child(
                    svg()
                        .data(icons::CLOSE)
                        .size(px(9.5))
                        .text_color(theme.text_muted),
                )
                .into_any_element()
        });

        // Left↔Center order: [×] [»] (arrow points right into Center)
        // Center↔Right order: [«] [×] (arrow points left into Center)
        if is_left_side {
            if let Some(b) = ignore_btn {
                col = col.child(b);
            }
            if let Some(b) = apply_btn {
                col = col.child(b);
            }
        } else {
            if let Some(b) = apply_btn {
                col = col.child(b);
            }
            if let Some(b) = ignore_btn {
                col = col.child(b);
            }
        }
    }

    col.into_any_element()
}

pub fn render_merge_pane(props: MergePaneProps<'_>) -> AnyElement {
    let theme = *props.theme;
    let merge = props.merge;
    let cb = props.callbacks;
    let total_conflicts = merge.doc.conflict_count();
    let unresolved = merge.doc.unresolved_count();
    let pending_non_conflict = merge.doc.pending_non_conflicting_count();
    let pending_ours = merge.doc.pending_ours_non_conflicting_count();
    let pending_theirs = merge.doc.pending_theirs_non_conflicting_count();
    let all_resolved = unresolved == 0 && !merge.stages.is_binary;
    let can_apply = all_resolved && !merge.applying;
    let line_height = metrics::code_line_height(props.code_font_size).max(22.0);

    let on_prev = cb.on_prev_conflict.clone();
    let on_next = cb.on_next_conflict.clone();
    let on_non_conf = cb.on_apply_all_non_conflicting.clone();
    let on_non_conf_l = cb.on_apply_all_non_conflicting_ours.clone();
    let on_non_conf_r = cb.on_apply_all_non_conflicting_theirs.clone();
    let on_ai_all = cb.on_ai_resolve_all.clone();
    let on_apply = cb.on_apply_resolved.clone();
    let on_raw = cb.on_toggle_raw_diff.clone();

    let status_pill_text = if merge.stages.is_binary {
        "Binary conflict".to_string()
    } else if unresolved == 0 {
        if pending_non_conflict > 0 {
            format!("0 conflicts · {pending_non_conflict} auto")
        } else {
            "Resolved ✓".to_string()
        }
    } else if pending_non_conflict > 0 {
        format!("{unresolved} conflict · {pending_non_conflict} auto")
    } else {
        format!(
            "{unresolved} conflict{}",
            if unresolved == 1 { "" } else { "s" }
        )
    };
    let (pill_bg, pill_fg) = if unresolved == 0 && !merge.stages.is_binary {
        (theme.git_added.opacity(0.16), theme.git_added)
    } else {
        (theme.git_conflict.opacity(0.18), theme.git_conflict)
    };

    let toolbar_sep = || {
        div()
            .w(px(1.0))
            .h(px(14.0))
            .mx(px(3.0))
            .bg(theme.border_strong)
    };

    // 1. Minimal Icon-Driven Top Toolbar (JetBrains style!)
    let toolbar = div()
        .h(px(36.0))
        .w_full()
        .flex_shrink_0()
        .bg(theme.toolbar_bg)
        .border_b_1()
        .border_color(theme.border)
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .min_w_0()
                .flex_1()
                .child(file_type_icon(&merge.stages.path, &theme))
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_bright)
                        .child(merge.stages.path.clone()),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded(px(99.0))
                        .bg(pill_bg)
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(pill_fg)
                        .child(status_pill_text),
                )
                .when(total_conflicts > 0, |el| {
                    el.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(2.0))
                            .ml(px(2.0))
                            .child(
                                icon_button(
                                    "merge-prev-conflict",
                                    icons::ARROW_UP,
                                    false,
                                    "Previous Conflict",
                                    Some(crate::ui_helpers::platform_shortcut("⇧F7", "Shift+F7")),
                                    &theme,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_, window, cx| on_prev(window, cx),
                                ),
                            )
                            .child(
                                icon_button(
                                    "merge-next-conflict",
                                    icons::ARROW_DOWN,
                                    false,
                                    "Next Conflict",
                                    Some("F7"),
                                    &theme,
                                )
                                .on_mouse_down(
                                    MouseButton::Left,
                                    move |_, window, cx| on_next(window, cx),
                                ),
                            ),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_shrink_0()
                .when(!merge.stages.is_binary, |el| {
                    let ai_busy = merge.ai_resolving_all;
                    el.child(
                        icon_button(
                            "merge-apply-non-conflicting",
                            icons::MERGE_NON_CONFLICTING,
                            pending_non_conflict > 0,
                            "Apply All Non-Conflicting Changes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_non_conf(window, cx);
                        }),
                    )
                    .child(
                        icon_button(
                            "merge-apply-non-conflicting-left",
                            icons::MERGE_APPLY_LEFT,
                            pending_ours > 0,
                            "Apply All Non-Conflicting Left Changes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_non_conf_l(window, cx);
                        }),
                    )
                    .child(
                        icon_button(
                            "merge-apply-non-conflicting-right",
                            icons::MERGE_APPLY_RIGHT,
                            pending_theirs > 0,
                            "Apply All Non-Conflicting Right Changes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_non_conf_r(window, cx);
                        }),
                    )
                    .child(toolbar_sep())
                    .when(unresolved > 0, |el2| {
                        el2.child(
                            icon_button(
                                "merge-ai-resolve-all",
                                icons::SPARKLES,
                                ai_busy,
                                if ai_busy {
                                    "Resolving Conflicts with AI…"
                                } else {
                                    "AI Resolve Remaining Conflicts"
                                },
                                None,
                                &theme,
                            )
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                if !ai_busy {
                                    on_ai_all(window, cx);
                                }
                            }),
                        )
                    })
                })
                .child(
                    icon_button(
                        "merge-raw-diff-toggle",
                        icons::SIDE_BY_SIDE,
                        false,
                        "View Raw Conflict Diff",
                        None,
                        &theme,
                    )
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        on_raw(window, cx);
                    }),
                )
                .when(!merge.stages.is_binary, |el| {
                    el.child(toolbar_sep()).child(
                        div()
                            .id("merge-apply-resolved")
                            .h(px(24.0))
                            .px(px(10.0))
                            .ml(px(2.0))
                            .rounded(px(6.0))
                            .bg(if can_apply {
                                gpui::rgb(0x1f884d).into()
                            } else {
                                theme.button_bg
                            })
                            .hover(|s| {
                                if can_apply {
                                    s.bg(gpui::rgb(0x239b58))
                                } else {
                                    s.bg(theme.button_bg)
                                }
                            })
                            .when(can_apply, |b| b.cursor_pointer())
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if can_apply {
                                gpui::white()
                            } else {
                                theme.text_muted
                            })
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    crate::ui_helpers::GittyTooltip::new(
                                        "Save merged result and mark conflict resolved (git add)",
                                        None,
                                    )
                                })
                                .into()
                            })
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                on_apply(window, cx);
                            })
                            .child(
                                svg()
                                    .data(icons::CHECK)
                                    .size(px(11.5))
                                    .text_color(if can_apply {
                                        gpui::white()
                                    } else {
                                        theme.text_muted
                                    }),
                            )
                            .child(if merge.applying { "Applying…" } else { "Apply" }),
                    )
                }),
        );

    // Special case: Binary conflict
    if merge.stages.is_binary {
        let on_ours = cb.on_binary_keep_ours.clone();
        let on_theirs = cb.on_binary_keep_theirs.clone();
        return div()
            .size_full()
            .flex()
            .flex_col()
            .bg(theme.editor_bg)
            .child(toolbar)
            .child(
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(12.0))
                    .p(px(24.0))
                    .child(
                        div()
                            .text_size(px(14.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_bright)
                            .child("Binary File Merge Conflict"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .child(format!(
                                "Choose which version of \"{}\" to keep and mark as resolved:",
                                merge.stages.path
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .id("merge-bin-ours")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(7.0))
                                    .bg(theme.button_primary)
                                    .hover(|s| s.bg(theme.button_primary_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        on_ours(window, cx);
                                    })
                                    .child(format!("Keep {}", merge.stages.ours_label)),
                            )
                            .child(
                                div()
                                    .id("merge-bin-theirs")
                                    .h(px(32.0))
                                    .px(px(14.0))
                                    .rounded(px(7.0))
                                    .bg(theme.button_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                                    .hover(|s| s.bg(theme.button_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        on_theirs(window, cx);
                                    })
                                    .child(format!("Keep {}", merge.stages.theirs_label)),
                            ),
                    ),
            )
            .into_any_element();
    }

    // Optional Delete/Modify conflict banner
    let delete_banner: Option<AnyElement> =
        if !merge.stages.ours_exists || !merge.stages.theirs_exists {
            let msg = if !merge.stages.ours_exists && merge.stages.theirs_exists {
                format!(
                    "Delete/Modify conflict: deleted in {}, modified in {}.",
                    merge.stages.ours_label, merge.stages.theirs_label
                )
            } else if merge.stages.ours_exists && !merge.stages.theirs_exists {
                format!(
                    "Delete/Modify conflict: modified in {}, deleted in {}.",
                    merge.stages.ours_label, merge.stages.theirs_label
                )
            } else {
                "Both sides modified or added this file without a common base.".to_string()
            };
            let on_del = cb.on_accept_delete.clone();
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .py(px(6.0))
                    .bg(gpui::rgba(0xd9770624))
                    .border_b_1()
                    .border_color(gpui::rgba(0xd9770655))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(msg),
                    )
                    .child(
                        div()
                            .id("merge-accept-deletion")
                            .h(px(22.0))
                            .px(px(9.0))
                            .rounded(px(5.0))
                            .bg(gpui::rgb(0xd9434f))
                            .hover(|s| s.bg(gpui::rgb(0xe5535f)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                on_del(window, cx);
                            })
                            .child("Accept Deletion"),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

    // 2. Three-Column Sub-Header aligned with the two `36px` gutter columns
    let col_header = div()
        .h(px(25.0))
        .w_full()
        .flex_shrink_0()
        .bg(theme.panel_bg)
        .border_b_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .bg(theme.border_focus),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(merge.stages.ours_label.clone()),
                ),
        )
        .child(
            div()
                .w(px(GUTTER_ACTION_COL_W))
                .h_full()
                .flex_shrink_0()
                .border_l_1()
                .border_r_1()
                .border_color(theme.border),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .min_w_0()
                        .child(
                            div()
                                .w(px(7.0))
                                .h(px(7.0))
                                .rounded_full()
                                .bg(if unresolved == 0 {
                                    theme.git_added
                                } else {
                                    theme.git_conflict
                                }),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_bright)
                                .child("Result"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(10.0))
                        .text_color(if props.center_focused {
                            theme.border_focus
                        } else {
                            theme.text_muted
                        })
                        .child("Editable"),
                ),
        )
        .child(
            div()
                .w(px(GUTTER_ACTION_COL_W))
                .h_full()
                .flex_shrink_0()
                .border_l_1()
                .border_r_1()
                .border_color(theme.border),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .rounded_full()
                        .bg(gpui::rgb(0xa855f7)),
                )
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(merge.stages.theirs_label.clone()),
                ),
        );

    // 3. Synchronized 5-Column Body (Left | Gutter | Editable Center | Gutter | Right)
    let rows = merge.rows.clone();
    let row_count = rows.len();
    let ours_hl = merge.ours_highlights.clone();
    let center_hl = merge.center_highlights.clone();
    let theirs_hl = merge.theirs_highlights.clone();
    let active_caret = if props.center_focused {
        merge.caret
    } else {
        None
    };
    let ordered_sel = merge.ordered_selection();
    let side_sel = merge.side_selection;
    let on_apply_l = cb.on_apply_left_chunk.clone();
    let on_ignore_l = cb.on_ignore_left_chunk.clone();
    let on_apply_r = cb.on_apply_right_chunk.clone();
    let on_ignore_r = cb.on_ignore_right_chunk.clone();
    let on_resolve = cb.on_resolve_conflict.clone();
    let on_center_down = cb.on_center_mouse_down.clone();
    let on_center_drag = cb.on_center_mouse_drag.clone();
    let on_side_down = cb.on_side_mouse_down.clone();
    let on_side_drag = cb.on_side_mouse_drag.clone();
    let on_center_key = cb.on_center_key_down.clone();
    let on_reg_ime = cb.on_register_center_ime.clone();
    let fs = props.code_font_size;
    let lc = props.layout_cache;
    let left_h_list = lc.left_h_scroll_x.clone();
    let center_h_list = lc.center_h_scroll_x.clone();
    let right_h_list = lc.right_h_scroll_x.clone();
    let col_inset = LINE_NO_COL_W + CODE_PAD_X * 2.0;
    let col_w_now = lc.col_width.get().max(240.0);
    let left_max_h = max_h_scroll_px(merge.left_max_line_cols, fs, col_w_now, col_inset);
    let center_max_h = max_h_scroll_px(merge.center_max_line_cols, fs, col_w_now, col_inset);
    let right_max_h = max_h_scroll_px(merge.right_max_line_cols, fs, col_w_now, col_inset);
    if lc.left_h_scroll_x.get() > left_max_h {
        lc.left_h_scroll_x.set(left_max_h);
    }
    if lc.center_h_scroll_x.get() > center_max_h {
        lc.center_h_scroll_x.set(center_max_h);
    }
    if lc.right_h_scroll_x.get() > right_max_h {
        lc.right_h_scroll_x.set(right_max_h);
    }

    let list = uniform_list("merge-3way-list", row_count, move |range, _, _| {
        let lh_x = left_h_list.get();
        let ch_x = center_h_list.get();
        let rh_x = right_h_list.get();
        range
            .map(|idx| match &rows[idx] {
                MergeDisplayRow::ConflictHeader {
                    conflict_id,
                    resolution,
                    ..
                } => {
                    let cid = *conflict_id;
                    let is_res = resolution.is_resolved();
                    let strip_bg: gpui::Hsla = if is_res {
                        if theme.is_dark {
                            gpui::rgba(0x1e463199).into()
                        } else {
                            gpui::rgba(0x10b9811c).into()
                        }
                    } else if theme.is_dark {
                        gpui::rgba(0x5c202a99).into()
                    } else {
                        gpui::rgba(0xef44441e).into()
                    };
                    let badge_fg = if is_res {
                        theme.git_added
                    } else {
                        theme.git_conflict
                    };

                    let cb_reset = on_resolve.clone();

                    // Ultra-clean 3-column-aligned conflict header (no per-row AI button!).
                    div()
                        .h(px(line_height))
                        .w_full()
                        .bg(strip_bg)
                        .border_t_1()
                        .border_b_1()
                        .border_color(if is_res {
                            theme.git_added.opacity(0.32)
                        } else {
                            theme.git_conflict.opacity(0.38)
                        })
                        .flex()
                        .items_center()
                        .child(div().flex_1().min_w_0())
                        .child(
                            div()
                                .w(px(GUTTER_ACTION_COL_W))
                                .h_full()
                                .flex_shrink_0()
                                .border_l_1()
                                .border_r_1()
                                .border_color(theme.border.opacity(0.6)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .px(px(8.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(badge_fg)
                                        .child(format!("#{} · {}", cid + 1, resolution.label())),
                                )
                                .when(is_res, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("mc-reset-{cid}")))
                                            .w(px(17.0))
                                            .h(px(17.0))
                                            .rounded(px(4.0))
                                            .hover(|s| s.bg(theme.list_hover))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .tooltip(|_, cx| {
                                                cx.new(|_| {
                                                    crate::ui_helpers::GittyTooltip::new(
                                                        "Reset conflict",
                                                        None,
                                                    )
                                                })
                                                .into()
                                            })
                                            .on_mouse_down(MouseButton::Left, move |_, w, cx| {
                                                cb_reset(
                                                    cid,
                                                    ConflictResolution::Unresolved,
                                                    w,
                                                    cx,
                                                );
                                            })
                                            .child(
                                                svg()
                                                    .data(icons::ROLLBACK)
                                                    .size(px(10.5))
                                                    .text_color(theme.text_muted),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .w(px(GUTTER_ACTION_COL_W))
                                .h_full()
                                .flex_shrink_0()
                                .border_l_1()
                                .border_r_1()
                                .border_color(theme.border.opacity(0.6)),
                        )
                        .child(div().flex_1().min_w_0())
                        .into_any_element()
                }
                MergeDisplayRow::Code {
                    chunk_index,
                    center_chunk_line,
                    left,
                    center,
                    right,
                    left_gutter,
                    right_gutter,
                    unresolved_placeholder,
                    ..
                } => {
                    let caret_col = active_caret.and_then(|c| {
                        (*center_chunk_line == Some(c.line_in_chunk)
                            && *chunk_index == c.chunk_index)
                            .then_some(c.col)
                    });
                    let (sel_range, extends_eol) = if let (Some(lidx), Some((s, e))) =
                        (*center_chunk_line, ordered_sel)
                    {
                        let pos_start = (*chunk_index, lidx);
                        let s_key = (s.chunk_index, s.line_in_chunk);
                        let e_key = (e.chunk_index, e.line_in_chunk);
                        if pos_start < s_key || pos_start > e_key {
                            (None, false)
                        } else if s_key == e_key {
                            let a = snap_char_boundary(&center.text, s.col);
                            let b = snap_char_boundary(&center.text, e.col);
                            ((a < b).then_some(a..b), false)
                        } else if pos_start == s_key {
                            let a = snap_char_boundary(&center.text, s.col);
                            let len = center.text.len();
                            ((a < len).then_some(a..len), true)
                        } else if pos_start == e_key {
                            let b = snap_char_boundary(&center.text, e.col);
                            ((b > 0).then_some(0..b), false)
                        } else {
                            let len = center.text.len();
                            ((len > 0).then_some(0..len), true)
                        }
                    } else {
                        (None, false)
                    };

                    let (left_sel, left_eol) = match (side_sel, left.line_index) {
                        (Some(sel), Some(lidx)) if sel.is_left => {
                            sel.line_highlight(lidx, &left.text)
                        }
                        _ => (None, false),
                    };
                    let (right_sel, right_eol) = match (side_sel, right.line_index) {
                        (Some(sel), Some(lidx)) if !sel.is_left => {
                            sel.line_highlight(lidx, &right.text)
                        }
                        _ => (None, false),
                    };

                    div()
                        .h(px(line_height))
                        .w_full()
                        .flex()
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .child(render_side_readonly_cell(
                                    true,
                                    left,
                                    &ours_hl,
                                    left_sel,
                                    left_eol,
                                    line_height,
                                    fs,
                                    lh_x,
                                    &left_h_list,
                                    &theme,
                                    on_side_down.clone(),
                                    on_side_drag.clone(),
                                )),
                        )
                        .child(render_gutter_strip(
                            true,
                            *left_gutter,
                            left.style,
                            line_height,
                            &theme,
                            on_apply_l.clone(),
                            on_ignore_l.clone(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .child(render_center_editable_cell(
                                    *chunk_index,
                                    *center_chunk_line,
                                    center,
                                    &center_hl,
                                    unresolved_placeholder.as_deref(),
                                    caret_col,
                                    sel_range,
                                    extends_eol,
                                    line_height,
                                    fs,
                                    ch_x,
                                    &center_h_list,
                                    &theme,
                                    on_center_down.clone(),
                                    on_center_drag.clone(),
                                )),
                        )
                        .child(render_gutter_strip(
                            false,
                            *right_gutter,
                            right.style,
                            line_height,
                            &theme,
                            on_apply_r.clone(),
                            on_ignore_r.clone(),
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .overflow_hidden()
                                .child(render_side_readonly_cell(
                                    false,
                                    right,
                                    &theirs_hl,
                                    right_sel,
                                    right_eol,
                                    line_height,
                                    fs,
                                    rh_x,
                                    &right_h_list,
                                    &theme,
                                    on_side_down.clone(),
                                    on_side_drag.clone(),
                                )),
                        )
                        .into_any_element()
                }
            })
            .collect()
    })
    .track_scroll(props.scroll)
    .size_full();

    let ime_canvas = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), window, cx| {
            on_reg_ime(bounds, window, cx);
        },
    )
    .absolute()
    .inset_0();

    let make_col_h_overlay = |max_cols: usize,
                              max_h: f32,
                              h_scroll: Rc<Cell<f32>>,
                              dragging: Rc<Cell<bool>>,
                              axis_lock: Rc<Cell<ScrollAxisLock>>,
                              col_w_sink: Option<Rc<Cell<f32>>>| {
        let h_cap = h_scroll.clone();
        let cap_canvas = canvas(
            move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _cx| {
                let w = f32::from(bounds.size.width);
                if let Some(ref sink) = col_w_sink {
                    sink.set(w);
                }
                register_pane_h_scroll_capture(
                    window,
                    hitbox,
                    HScrollCaptureSpec {
                        pane_width: w,
                        max_line_cols: max_cols,
                        font_size: fs,
                        line_height,
                        left_inset: col_inset,
                    },
                    h_cap.clone(),
                    axis_lock.clone(),
                );
            },
        )
        .absolute()
        .inset_0();
        let mut col = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(cap_canvas);
        if let Some(h_bar) =
            render_h_scroll_indicator(h_scroll, dragging, max_h, col_inset, &theme)
        {
            col = col.child(h_bar);
        }
        col
    };

    let h_scroll_overlay = div()
        .absolute()
        .inset_0()
        .flex()
        .child(make_col_h_overlay(
            merge.left_max_line_cols,
            left_max_h,
            lc.left_h_scroll_x.clone(),
            lc.left_h_dragging.clone(),
            lc.left_scroll_axis.clone(),
            None,
        ))
        .child(div().w(px(GUTTER_ACTION_COL_W)).h_full().flex_shrink_0())
        .child(make_col_h_overlay(
            merge.center_max_line_cols,
            center_max_h,
            lc.center_h_scroll_x.clone(),
            lc.center_h_dragging.clone(),
            lc.center_scroll_axis.clone(),
            Some(lc.col_width.clone()),
        ))
        .child(div().w(px(GUTTER_ACTION_COL_W)).h_full().flex_shrink_0())
        .child(make_col_h_overlay(
            merge.right_max_line_cols,
            right_max_h,
            lc.right_h_scroll_x.clone(),
            lc.right_h_dragging.clone(),
            lc.right_scroll_axis.clone(),
            None,
        ));

    let body = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .bg(theme.editor_bg)
        .track_focus(props.center_focus)
        .on_key_down(move |ev, window, cx| {
            on_center_key(ev, window, cx);
        })
        .child(list)
        .child(ime_canvas)
        .child(h_scroll_overlay)
        .into_any_element();

    let mut root = div()
        .size_full()
        .flex()
        .flex_col()
        .bg(theme.editor_bg)
        .child(toolbar);
    if let Some(b) = delete_banner {
        root = root.child(b);
    }
    root.child(col_header).child(body).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_merge() -> LoadedMerge3 {
        let stages = MergeStages {
            path: "src/config.rs".to_string(),
            base_text: "const A: u32 = 1;\nconst B: u32 = 2;\nconst C: u32 = 3;\n".to_string(),
            ours_text: "const A: u32 = 1;\nconst B: u32 = 20;\nconst C: u32 = 3;\n".to_string(),
            theirs_text: "const A: u32 = 1;\nconst B: u32 = 30;\nconst C: u32 = 3;\n".to_string(),
            working_text: String::new(),
            ours_exists: true,
            theirs_exists: true,
            is_binary: false,
            ours_label: "Local (HEAD)".to_string(),
            theirs_label: "Incoming (feat)".to_string(),
        };
        LoadedMerge3::from_stages(
            PathBuf::from("/tmp"),
            String::new(),
            "src/config.rs".to_string(),
            stages,
        )
    }

    #[test]
    fn center_direct_edit_resolves_conflict_and_supports_undo_redo() {
        let mut m = sample_merge();
        assert_eq!(m.doc.unresolved_count(), 1);
        let conflict_chunk = m
            .doc
            .chunks
            .iter()
            .position(|c| c.conflict_id() == Some(0))
            .unwrap();

        // Click into the unresolved conflict line and edit directly
        m.set_caret(
            MergeCaret {
                chunk_index: conflict_chunk,
                line_in_chunk: 0,
                col: 15,
            },
            false,
        );
        assert!(m.insert_text("50; // merged"));
        assert_eq!(m.doc.unresolved_count(), 0);
        assert!(m.doc.assemble_result().contains("const B: u32 = 50; // merged"));

        // Undo reverts back to unresolved conflict
        assert!(m.undo());
        assert_eq!(m.doc.unresolved_count(), 1);

        // Redo restores the manual edit
        assert!(m.redo());
        assert_eq!(m.doc.unresolved_count(), 0);
        assert!(m.doc.assemble_result().contains("const B: u32 = 50; // merged"));
    }

    #[test]
    fn center_vertical_navigation_and_select_all_copy_work_across_chunks() {
        let mut m = sample_merge();
        m.set_caret(
            MergeCaret {
                chunk_index: 0,
                line_in_chunk: 0,
                col: 6,
            },
            false,
        );
        // Move down into the conflict chunk
        assert!(m.move_vertical(1, false));
        assert_eq!(m.caret.unwrap().chunk_index, 1);
        // Move down into the trailing common chunk
        assert!(m.move_vertical(1, false));
        assert_eq!(m.caret.unwrap().chunk_index, 2);

        m.select_all();
        let copied = m.copy_selected_text();
        assert_eq!(
            copied,
            "const A: u32 = 1;\nconst B: u32 = 2;\nconst C: u32 = 3;"
        );
    }

    #[test]
    fn left_and_right_panes_support_drag_word_line_selection_and_copy() {
        let mut m = sample_merge();

        // Double-click word on Left pane ("const B: u32 = 20;")
        m.start_side_selection(true, 1, 16, 2, false);
        assert_eq!(m.copy_side_selection(), "20");

        // Drag multi-line selection on Right pane ("const B: u32 = 30;\nconst C: u32 = 3;")
        m.start_side_selection(false, 1, 6, 1, false);
        m.extend_side_selection(false, 2, 7);
        assert_eq!(m.copy_side_selection(), "B: u32 = 30;\nconst C");

        // Clicking Center clears side selection
        m.set_caret(
            MergeCaret {
                chunk_index: 0,
                line_in_chunk: 0,
                col: 0,
            },
            false,
        );
        assert!(m.side_selection.is_none());
    }
}
