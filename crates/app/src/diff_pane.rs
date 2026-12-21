use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Entity, FocusHandle,
    FontStyle, FontWeight, Hitbox, HitboxBehavior, Image, ImageFormat, ImageSource, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, PathBuilder, Pixels,
    Point, ScrollEvent, SharedString, StyledText, TextRun, TouchPhase, UniformListScrollHandle,
    Window, canvas, div, fill, img, point, prelude::*, px, size, svg, uniform_list,
};
use jetdiff_diff_engine::{
    CellKind, DiffCell, DiffHunk, FileDiff, HunkKind, SideRow, UnifiedLineKind, UnifiedRow,
};
use jetdiff_git_core::{BlameLine, FileContentPair};
use jetdiff_syntax::FileHighlights;
use jetdiff_theme::{JetBrainsDarkTheme, icons, metrics};

use crate::code_editor::{TextPos, line_selection_for_bounds, snap_char_boundary};
use crate::review::{ReviewAnchor, ReviewComment, ReviewDraft, ReviewStatus};
use crate::text_input::TextInput;
use crate::ui_helpers::{
    build_code_runs, checkbox_visual, code_font, file_type_icon, find_matches_in_line, icon_button,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiffViewMode {
    SideBySide,
    Unified,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchHit {
    pub row_index: usize,
    pub is_right: bool,
    pub range: Range<usize>,
}

/// Fast deterministic 128-bit content fingerprint `(old_len, old_h1, new_len, new_h1, old_h2, new_h2)`
/// used to safely short-circuit unchanged diff/highlight reloads without stale-cache risk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ContentFingerprint {
    old_len: usize,
    old_h1: u64,
    old_h2: u64,
    new_len: usize,
    new_h1: u64,
    new_h2: u64,
}

impl ContentFingerprint {
    pub fn compute(old_text: &str, new_text: &str) -> Self {
        let (old_h1, old_h2) = dual_fnv_hash(old_text.as_bytes());
        let (new_h1, new_h2) = dual_fnv_hash(new_text.as_bytes());
        Self {
            old_len: old_text.len(),
            old_h1,
            old_h2,
            new_len: new_text.len(),
            new_h1,
            new_h2,
        }
    }
}

fn dual_fnv_hash(bytes: &[u8]) -> (u64, u64) {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    for &b in bytes {
        h1 ^= u64::from(b);
        h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
        h2 = h2.wrapping_mul(0x517c_c1b7_2722_0a95) ^ u64::from(b).wrapping_add(0x9e37_79b9);
    }
    (h1, h2)
}

pub(crate) fn estimate_max_line_display_cols_single(text: &str) -> usize {
    text.lines()
        .map(|line| {
            line.chars()
                .map(|ch| {
                    if ch == '\t' {
                        4
                    } else if ch.is_ascii() {
                        1
                    } else {
                        2
                    }
                })
                .sum::<usize>()
        })
        .max()
        .unwrap_or(0)
}

pub(crate) fn ensure_h_scroll_col_visible(
    h_scroll: &Cell<f32>,
    line_text: &str,
    byte_col: usize,
    font_size: f32,
    pane_width: f32,
    left_inset: f32,
    max_line_cols: usize,
) -> bool {
    let max_h = max_h_scroll_px(max_line_cols, font_size, pane_width.max(240.0), left_inset);
    if max_h <= 0.0 {
        if h_scroll.get() > 0.0 {
            h_scroll.set(0.0);
            return true;
        }
        return false;
    }
    let safe_col = snap_char_boundary(line_text, byte_col.min(line_text.len()));
    let cols: usize = line_text[..safe_col]
        .chars()
        .map(|ch| {
            if ch == '\t' {
                4
            } else if ch.is_ascii() {
                1
            } else {
                2
            }
        })
        .sum();
    let caret_x = cols as f32 * font_size * 0.62;
    let avail_w = (pane_width.max(240.0) - left_inset - 18.0).max(80.0);
    let pad = (font_size * 3.0).min(avail_w * 0.25);
    let cur = h_scroll.get().clamp(0.0, max_h);
    let next = if caret_x < cur + pad {
        (caret_x - pad).max(0.0)
    } else if caret_x > cur + avail_w - pad {
        (caret_x - avail_w + pad).min(max_h)
    } else {
        cur
    };
    if (next - cur).abs() > 0.5 {
        h_scroll.set(next);
        true
    } else {
        false
    }
}

/// Immutable snapshot of a loaded file diff + background tree-sitter syntax highlights
/// (or decoded raster images for Side-by-Side image comparison).
#[derive(Clone)]
pub struct LoadedDiff {
    pub pair: FileContentPair,
    pub diff: Arc<FileDiff>,
    pub hunks_arc: Arc<Vec<DiffHunk>>,
    pub left_highlights: Arc<FileHighlights>,
    pub right_highlights: Arc<FileHighlights>,
    pub old_image: Option<Arc<Image>>,
    pub new_image: Option<Arc<Image>>,
    pub old_image_dims: Option<(u32, u32)>,
    pub new_image_dims: Option<(u32, u32)>,
    pub left_max_line_cols: usize,
    pub right_max_line_cols: usize,
    pub max_line_cols: usize,
    pub content_fingerprint: ContentFingerprint,
}

impl LoadedDiff {
    pub fn from_parts(
        pair: FileContentPair,
        diff: Arc<FileDiff>,
        left_highlights: Arc<FileHighlights>,
        right_highlights: Arc<FileHighlights>,
    ) -> Self {
        let hunks_arc = Arc::new(diff.hunks.clone());
        let (left_max_line_cols, right_max_line_cols) = if pair.is_binary {
            (0, 0)
        } else {
            (
                estimate_max_line_display_cols_single(&pair.old_text),
                estimate_max_line_display_cols_single(&pair.new_text),
            )
        };
        let max_line_cols = left_max_line_cols.max(right_max_line_cols);
        let content_fingerprint = ContentFingerprint::compute(&pair.old_text, &pair.new_text);
        let img_fmt = image_format_for_path(&pair.path);
        let old_image_dims = pair.old_image_bytes.as_deref().and_then(sniff_image_dims);
        let new_image_dims = pair.new_image_bytes.as_deref().and_then(sniff_image_dims);
        let old_image = img_fmt.and_then(|fmt| {
            pair.old_image_bytes
                .as_ref()
                .map(|b| Arc::new(Image::from_bytes(fmt, b.clone())))
        });
        let new_image = img_fmt.and_then(|fmt| {
            pair.new_image_bytes
                .as_ref()
                .map(|b| Arc::new(Image::from_bytes(fmt, b.clone())))
        });
        Self {
            pair,
            diff,
            hunks_arc,
            left_highlights,
            right_highlights,
            old_image,
            new_image,
            old_image_dims,
            new_image_dims,
            left_max_line_cols,
            right_max_line_cols,
            max_line_cols,
            content_fingerprint,
        }
    }

    pub fn is_image_preview(&self) -> bool {
        self.old_image.is_some() || self.new_image.is_some()
    }

    pub fn update_diff(&mut self, new_diff: Arc<FileDiff>) {
        self.hunks_arc = Arc::new(new_diff.hunks.clone());
        self.diff = new_diff;
        if !self.pair.is_binary {
            self.left_max_line_cols = estimate_max_line_display_cols_single(&self.pair.old_text);
            self.right_max_line_cols = estimate_max_line_display_cols_single(&self.pair.new_text);
            self.max_line_cols = self.left_max_line_cols.max(self.right_max_line_cols);
            self.content_fingerprint =
                ContentFingerprint::compute(&self.pair.old_text, &self.pair.new_text);
        }
    }
}

fn image_format_for_path(path: &str) -> Option<ImageFormat> {
    let ext = std::path::Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => Some(ImageFormat::Png),
        Some("jpg" | "jpeg") => Some(ImageFormat::Jpeg),
        Some("webp") => Some(ImageFormat::Webp),
        Some("gif") => Some(ImageFormat::Gif),
        Some("bmp") => Some(ImageFormat::Bmp),
        Some("ico") => Some(ImageFormat::Ico),
        Some("tif" | "tiff") => Some(ImageFormat::Tiff),
        _ => None,
    }
}

fn sniff_image_dims(bytes: &[u8]) -> Option<(u32, u32)> {
    // PNG: 8-byte signature + IHDR chunk (width @ 16..20, height @ 20..24)
    if bytes.len() >= 24 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        let w = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let h = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return Some((w, h));
    }
    // GIF87a / GIF89a
    if bytes.len() >= 10 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
        let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
        return Some((w, h));
    }
    // WebP (RIFF....WEBP)
    if bytes.len() >= 30 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        match &bytes[12..16] {
            b"VP8X" if bytes.len() >= 30 => {
                let w = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
                let h = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
                return Some((w, h));
            }
            b"VP8 " if bytes.len() >= 30 => {
                let w = (u16::from_le_bytes([bytes[26], bytes[27]]) & 0x3fff) as u32;
                let h = (u16::from_le_bytes([bytes[28], bytes[29]]) & 0x3fff) as u32;
                return Some((w, h));
            }
            b"VP8L" if bytes.len() >= 25 => {
                let bits = u32::from_le_bytes([bytes[21], bytes[22], bytes[23], bytes[24]]);
                let w = (bits & 0x3fff) + 1;
                let h = ((bits >> 14) & 0x3fff) + 1;
                return Some((w, h));
            }
            _ => {}
        }
    }
    // JPEG: scan SOF0..SOF3 markers
    if bytes.len() >= 4 && bytes[0] == 0xFF && bytes[1] == 0xD8 {
        let mut i = 2usize;
        while i + 9 < bytes.len() {
            if bytes[i] != 0xFF {
                i += 1;
                continue;
            }
            let marker = bytes[i + 1];
            i += 2;
            if marker == 0xD9 || marker == 0xDA {
                break;
            }
            if i + 2 > bytes.len() {
                break;
            }
            let seg_len = u16::from_be_bytes([bytes[i], bytes[i + 1]]) as usize;
            if matches!(marker, 0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF)
                && i + 7 <= bytes.len()
            {
                let h = u16::from_be_bytes([bytes[i + 3], bytes[i + 4]]) as u32;
                let w = u16::from_be_bytes([bytes[i + 5], bytes[i + 6]]) as u32;
                return Some((w, h));
            }
            if seg_len < 2 {
                break;
            }
            i += seg_len;
        }
    }
    // BMP
    if bytes.len() >= 26 && &bytes[0..2] == b"BM" {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        return Some((w, h));
    }
    None
}

fn format_byte_size(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.2} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

pub const BLAME_GUTTER_WIDTH: f32 = 168.0;

pub type UiCallback = Arc<dyn Fn(&mut Window, &mut App)>;
pub type PointCallback = Arc<dyn Fn(gpui::Point<Pixels>, &mut Window, &mut App)>;
pub type IndexCallback = Arc<dyn Fn(usize, &mut Window, &mut App)>;
pub type ModeCallback = Arc<dyn Fn(DiffViewMode, &mut Window, &mut App)>;
pub type BlameClickCallback = Arc<dyn Fn(String, &mut Window, &mut App)>;
pub type ReviewLineCallback = Arc<dyn Fn(usize, &mut Window, &mut App)>;
pub type ReviewIdCallback = Arc<dyn Fn(String, &mut Window, &mut App)>;
type CardScrollCallback = Rc<dyn Fn(&ScrollEvent, &mut Window, &mut App)>;

/// Optional review-comment state & callbacks passed into `render_diff_pane` (enabled in Commit view).
pub struct DiffReviewProps<'a> {
    pub comments: &'a [ReviewComment],
    pub draft: Option<&'a ReviewDraft>,
    pub input: &'a Entity<TextInput>,
    pub on_start_line_comment: ReviewLineCallback,
    pub on_start_file_comment: UiCallback,
    pub on_save_draft: UiCallback,
    pub on_cancel_draft: UiCallback,
    pub on_edit_comment: ReviewIdCallback,
    pub on_toggle_expand: ReviewIdCallback,
    pub on_toggle_resolve: ReviewIdCallback,
    pub on_delete_comment: ReviewIdCallback,
}
/// `(is_right, line_idx, byte_col, click_count, shift_held, window, cx)`
pub type CodeMouseDownCallback =
    Arc<dyn Fn(bool, usize, usize, usize, bool, &mut Window, &mut App)>;
pub type CodeKeyDownCallback = Arc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;
pub type RegisterImeCallback = Arc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;
/// Which border line of the center Diff gutter is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitDragEdge {
    Left,
    Right,
}

/// `(edge, is_double_click, window, cx)`
pub type SplitDragStartCallback = Arc<dyn Fn(SplitDragEdge, bool, &mut Window, &mut App)>;

/// Window-space rectangle recorded during `paint` for a Diff pane viewport.
#[derive(Debug, Clone, Copy, Default)]
pub struct PaneRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PaneRect {
    fn from_bounds(bounds: Bounds<Pixels>) -> Self {
        Self {
            x: f32::from(bounds.origin.x),
            y: f32::from(bounds.origin.y),
            width: f32::from(bounds.size.width),
            height: f32::from(bounds.size.height),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ScrollAxis {
    Horizontal,
    Vertical,
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct ScrollAxisLock {
    axis: Option<ScrollAxis>,
    last_event: Option<std::time::Instant>,
}

/// Live painted geometry & right-pane display-row plan for Side-by-Side Diff.
/// Allows root-level drag-selection to keep tracking smoothly even when the mouse
/// moves outside the code pane (into line numbers, gutter, opposite pane, sidebar,
/// or above/below the editor viewport).
#[derive(Clone, Default)]
pub struct DiffPaneLayoutCache {
    left_rect: Rc<Cell<PaneRect>>,
    right_rect: Rc<Cell<PaneRect>>,
    unified_rect: Rc<Cell<PaneRect>>,
    left_h_scroll_x: Rc<Cell<f32>>,
    right_h_scroll_x: Rc<Cell<f32>>,
    unified_h_scroll_x: Rc<Cell<f32>>,
    left_h_dragging: Rc<Cell<bool>>,
    right_h_dragging: Rc<Cell<bool>>,
    unified_h_dragging: Rc<Cell<bool>>,
    left_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    right_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    unified_scroll_axis: Rc<Cell<ScrollAxisLock>>,
    right_plan: Rc<RefCell<Option<Arc<InlineDisplayPlan>>>>,
}

impl DiffPaneLayoutCache {
    pub fn reset_h_scroll(&self) {
        self.left_h_scroll_x.set(0.0);
        self.right_h_scroll_x.set(0.0);
        self.unified_h_scroll_x.set(0.0);
        self.left_h_dragging.set(false);
        self.right_h_dragging.set(false);
        self.unified_h_dragging.set(false);
        self.left_scroll_axis.set(ScrollAxisLock::default());
        self.right_scroll_axis.set(ScrollAxisLock::default());
        self.unified_scroll_axis.set(ScrollAxisLock::default());
    }

    pub fn ensure_right_col_visible(
        &self,
        line_text: &str,
        byte_col: usize,
        font_size: f32,
        blame_enabled: bool,
        max_line_cols: usize,
    ) {
        let inset = metrics::LINE_NUMBER_WIDTH
            + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
            + 18.0;
        ensure_h_scroll_col_visible(
            &self.right_h_scroll_x,
            line_text,
            byte_col,
            font_size,
            self.right_rect.get().width,
            inset,
            max_line_cols,
        );
    }

    pub fn ensure_search_hit_visible(
        &self,
        loaded: &LoadedDiff,
        mode: DiffViewMode,
        hit: &SearchHit,
        font_size: f32,
        blame_enabled: bool,
    ) {
        match mode {
            DiffViewMode::SideBySide => {
                let (rows, h_scroll, rect_w, inset, max_cols) = if hit.is_right {
                    (
                        &loaded.diff.right_rows,
                        &self.right_h_scroll_x,
                        self.right_rect.get().width,
                        metrics::LINE_NUMBER_WIDTH
                            + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
                            + 18.0,
                        loaded.right_max_line_cols,
                    )
                } else {
                    (
                        &loaded.diff.left_rows,
                        &self.left_h_scroll_x,
                        self.left_rect.get().width,
                        metrics::LINE_NUMBER_WIDTH + 18.0,
                        loaded.left_max_line_cols,
                    )
                };
                if let Some(SideRow::Line { cell, .. }) = rows.get(hit.row_index) {
                    ensure_h_scroll_col_visible(
                        h_scroll,
                        &cell.text,
                        hit.range.end,
                        font_size,
                        rect_w,
                        inset,
                        max_cols,
                    );
                }
            }
            DiffViewMode::Unified => {
                let inset = metrics::LINE_NUMBER_WIDTH * 2.0
                    + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
                    + 26.0;
                if let Some(UnifiedRow::Line { text, .. }) =
                    loaded.diff.unified_rows.get(hit.row_index)
                {
                    ensure_h_scroll_col_visible(
                        &self.unified_h_scroll_x,
                        text,
                        hit.range.end,
                        font_size,
                        self.unified_rect.get().width,
                        inset,
                        loaded.max_line_cols,
                    );
                }
            }
        }
    }
    /// Compute the left-pane split ratio `[0.20, 0.80]` from a window X coordinate
    /// when dragging either the left or right vertical divider line of the center gutter.
    pub fn compute_split_ratio(&self, edge: SplitDragEdge, window_x: Pixels) -> Option<f32> {
        let left = self.left_rect.get();
        let right = self.right_rect.get();
        let total_w = (right.x + right.width) - left.x;
        let available_w = total_w - metrics::CENTER_GUTTER_WIDTH;
        if available_w <= 40.0 {
            return None;
        }
        let desired_left = match edge {
            SplitDragEdge::Left => f32::from(window_x) - left.x,
            SplitDragEdge::Right => f32::from(window_x) - left.x - metrics::CENTER_GUTTER_WIDTH,
        };
        Some((desired_left / available_w).clamp(0.20, 0.80))
    }

    #[allow(clippy::too_many_arguments)]
    pub fn resolve_drag_position(
        &self,
        is_right: bool,
        window_pos: Point<Pixels>,
        diff: &FileDiff,
        left_scroll: &UniformListScrollHandle,
        right_scroll: &UniformListScrollHandle,
        font_size: f32,
        blame_enabled: bool,
        window: &Window,
    ) -> Option<(usize, usize, bool)> {
        let rect = if is_right {
            self.right_rect.get()
        } else {
            self.left_rect.get()
        };
        if rect.height <= 0.0 || rect.width <= 0.0 {
            return None;
        }

        let line_height = metrics::code_line_height(font_size);
        let pos_y = f32::from(window_pos.y);
        let active_scroll = if is_right { right_scroll } else { left_scroll };
        let opposite_scroll = if is_right { left_scroll } else { right_scroll };

        let right_plan = self
            .right_plan
            .borrow()
            .clone()
            .unwrap_or_else(|| Arc::new(InlineDisplayPlan::passthrough(diff.right_rows.len())));

        let mut scrolled = false;
        let top_edge = rect.y;
        let bot_edge = rect.y + rect.height;
        if pos_y < top_edge {
            let overshoot = top_edge - pos_y;
            let delta = (overshoot * 0.35).clamp(4.0, line_height * 1.8);
            let cur_y = read_scroll_y(active_scroll);
            let next_y = (cur_y + delta).min(0.0);
            if (next_y - cur_y).abs() > 0.25 {
                set_scroll_y(active_scroll, next_y);
                sync_opposite_scroll(
                    active_scroll,
                    opposite_scroll,
                    diff,
                    &right_plan,
                    line_height,
                    !is_right,
                );
                scrolled = true;
            }
        } else if pos_y > bot_edge {
            let overshoot = pos_y - bot_edge;
            let delta = (overshoot * 0.35).clamp(4.0, line_height * 1.8);
            let cur_y = read_scroll_y(active_scroll);
            let max_y = read_max_scroll_y(active_scroll).max(0.0);
            let next_y = (cur_y - delta).max(-max_y);
            if (next_y - cur_y).abs() > 0.25 {
                set_scroll_y(active_scroll, next_y);
                sync_opposite_scroll(
                    active_scroll,
                    opposite_scroll,
                    diff,
                    &right_plan,
                    line_height,
                    !is_right,
                );
                scrolled = true;
            }
        }

        let scroll_y = read_scroll_y(active_scroll);
        let clamped_y = pos_y.clamp(top_edge, (bot_edge - 1.0).max(top_edge));
        let content_y = (clamped_y - top_edge - scroll_y).max(0.0);

        let rows = if is_right {
            &diff.right_rows
        } else {
            &diff.left_rows
        };
        if rows.is_empty() {
            return None;
        }

        let total_display_rows = if is_right {
            right_plan.items.len()
        } else {
            rows.len()
        };
        if total_display_rows == 0 {
            return None;
        }

        let raw_disp_idx = (content_y / line_height).floor() as usize;
        let past_end = raw_disp_idx >= total_display_rows;
        let disp_idx = raw_disp_idx.min(total_display_rows - 1);

        let orig_idx = if is_right {
            resolve_display_row_to_orig(&right_plan.items, disp_idx)
                .filter(|&idx| idx < rows.len())
                .unwrap_or_else(|| disp_idx.min(rows.len() - 1))
        } else {
            disp_idx.min(rows.len() - 1)
        };

        let (line_idx, line_text) = nearest_code_cell(rows, orig_idx)?;

        let col = if pos_y < top_edge && disp_idx == 0 && scroll_y >= -0.5 {
            0
        } else if past_end || (pos_y > bot_edge && disp_idx + 1 >= total_display_rows) {
            line_text.len()
        } else {
            col_for_window_x(
                window,
                line_text,
                font_size,
                rect.x,
                is_right,
                blame_enabled,
                if is_right {
                    self.right_h_scroll_x.get()
                } else {
                    self.left_h_scroll_x.get()
                },
                window_pos.x,
            )
        };

        Some((line_idx, col, scrolled))
    }
}

fn resolve_display_row_to_orig(items: &[DisplayRowItem], disp_idx: usize) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let idx = disp_idx.min(items.len() - 1);
    if let DisplayRowItem::Code(orig) = items[idx] {
        return Some(orig);
    }
    for i in (0..idx).rev() {
        if let DisplayRowItem::Code(orig) = items[i] {
            return Some(orig);
        }
    }
    for item in &items[(idx + 1)..] {
        if let DisplayRowItem::Code(orig) = *item {
            return Some(orig);
        }
    }
    None
}

fn nearest_code_cell(rows: &[SideRow], orig_idx: usize) -> Option<(usize, &str)> {
    if rows.is_empty() {
        return None;
    }
    let idx = orig_idx.min(rows.len() - 1);
    if let SideRow::Line { cell, .. } = &rows[idx]
        && let Some(li) = cell.line_index
    {
        return Some((li, cell.text.as_str()));
    }
    for d in 1..rows.len() {
        if let Some(prev) = idx.checked_sub(d)
            && let SideRow::Line { cell, .. } = &rows[prev]
            && let Some(li) = cell.line_index
        {
            return Some((li, cell.text.as_str()));
        }
        let next = idx + d;
        if next < rows.len()
            && let SideRow::Line { cell, .. } = &rows[next]
            && let Some(li) = cell.line_index
        {
            return Some((li, cell.text.as_str()));
        }
    }
    None
}

pub type OpenInIdeAtLineCallback =
    Arc<dyn Fn(Option<usize>, Option<usize>, &mut Window, &mut App)>;
pub type CodeContextMenuCallback =
    Arc<dyn Fn(usize, gpui::Point<Pixels>, &mut Window, &mut App)>;

/// Callbacks triggered by user interactions inside the Diff Pane.
pub struct DiffCallbacks {
    pub on_set_mode: ModeCallback,
    pub on_prev_hunk: UiCallback,
    pub on_next_hunk: UiCallback,
    pub on_prev_file: Option<UiCallback>,
    pub on_next_file: Option<UiCallback>,
    pub on_toggle_fold: UiCallback,
    pub on_toggle_ignore_ws: UiCallback,
    pub on_toggle_blame: Option<UiCallback>,
    pub on_show_file_history: Option<UiCallback>,
    pub on_open_in_ide: Option<OpenInIdeAtLineCallback>,
    pub on_toggle_editor_picker: Option<PointCallback>,
    pub on_code_context_menu: Option<CodeContextMenuCallback>,
    pub on_click_blame_commit: Option<BlameClickCallback>,
    pub on_toggle_search: UiCallback,
    pub on_toggle_maximize: UiCallback,
    pub on_expand_fold: IndexCallback,
    pub on_toggle_hunk_commit: Option<IndexCallback>,
    pub on_revert_hunk: Option<IndexCallback>,
    pub on_code_mouse_down: Option<CodeMouseDownCallback>,
    pub on_split_drag_start: Option<SplitDragStartCallback>,
    pub on_right_key_down: Option<CodeKeyDownCallback>,
    pub on_register_right_ime: Option<RegisterImeCallback>,
    pub on_save_edits: Option<UiCallback>,
    pub on_discard_edits: Option<UiCallback>,
    pub on_search_prev: UiCallback,
    pub on_search_next: UiCallback,
    pub on_close_search: UiCallback,
    pub on_close_panel: Option<UiCallback>,
    pub on_open_external: Option<UiCallback>,
    pub on_quick_look: Option<UiCallback>,
    pub on_reveal_in_finder: Option<UiCallback>,
    pub on_copy_path: Option<BlameClickCallback>,
    pub on_toggle_file_reviewed: Option<UiCallback>,
}

pub struct DiffRenderProps<'a> {
    pub id_prefix: &'a str,
    pub loaded: Option<&'a LoadedDiff>,
    pub loading: bool,
    pub mode: DiffViewMode,
    pub fold_unchanged: bool,
    pub ignore_whitespace: bool,
    pub blame_enabled: bool,
    pub blame_loading: bool,
    pub blame_lines: Option<&'a Arc<Vec<BlameLine>>>,
    pub maximized: bool,
    pub font_size: f32,
    pub active_hunk: Option<usize>,
    pub selected_hunks: Option<&'a HashSet<usize>>,
    pub left_scroll: &'a UniformListScrollHandle,
    pub right_scroll: &'a UniformListScrollHandle,
    pub unified_scroll: &'a UniformListScrollHandle,
    pub left_label: &'a str,
    pub right_label: &'a str,
    pub editable: bool,
    pub right_editor_focus: Option<&'a FocusHandle>,
    pub right_caret: Option<TextPos>,
    pub right_selection: Option<(TextPos, TextPos)>,
    pub left_selection: Option<(TextPos, TextPos)>,
    pub layout_cache: DiffPaneLayoutCache,
    pub split_ratio: f32,
    pub dragging_split: Option<SplitDragEdge>,
    pub dirty_edits: bool,
    pub search_open: bool,
    pub search_input: &'a Entity<TextInput>,
    pub search_query: &'a str,
    pub search_hits: &'a [SearchHit],
    pub active_search_idx: usize,
    pub header_subtitle: Option<String>,
    /// Optional 1-based `(current_file_index, total_files)` for Android Studio `← 4/12 files →` bar.
    pub file_position: Option<(usize, usize)>,
    pub preferred_editor_label: Option<String>,
    pub editor_picker_open: bool,
    pub review: Option<DiffReviewProps<'a>>,
    pub file_reviewed: bool,
    pub theme: JetBrainsDarkTheme,
    pub callbacks: DiffCallbacks,
}

#[derive(Debug, Clone)]
enum DisplayRowItem {
    Code(usize),
    Spacer,
}

#[derive(Debug, Clone)]
enum PositionedCardKind {
    Saved(ReviewComment),
    Draft(ReviewDraft),
}

#[derive(Debug, Clone)]
struct PositionedReviewCard {
    display_row_start: usize,
    slot_count: usize,
    kind: PositionedCardKind,
}

#[derive(Debug, Clone)]
struct InlineDisplayPlan {
    items: Vec<DisplayRowItem>,
    orig_to_display: Vec<usize>,
    cards: Vec<PositionedReviewCard>,
    file_level_comments: Vec<ReviewComment>,
    file_level_draft: Option<ReviewDraft>,
    commented_lines: HashSet<usize>,
    draft_lines: HashSet<usize>,
}

impl InlineDisplayPlan {
    fn passthrough(orig_len: usize) -> Self {
        Self {
            items: (0..orig_len).map(DisplayRowItem::Code).collect(),
            orig_to_display: (0..orig_len).collect(),
            cards: Vec::new(),
            file_level_comments: Vec::new(),
            file_level_draft: None,
            commented_lines: HashSet::new(),
            draft_lines: HashSet::new(),
        }
    }

    fn build(
        row_line_nos: &[Option<usize>],
        comments: &[ReviewComment],
        draft: Option<&ReviewDraft>,
        line_height: f32,
    ) -> Self {
        if comments.is_empty() && draft.is_none() {
            return Self::passthrough(row_line_nos.len());
        }

        let composer_slots = ((126.0 / line_height).ceil() as usize).max(5);
        let mut commented_lines = HashSet::new();
        let mut draft_lines = HashSet::new();
        let mut file_level_comments = Vec::new();
        let mut file_level_draft = None;

        let editing_id = draft.and_then(|d| d.editing_id.as_deref());
        let mut line_comments: Vec<&ReviewComment> = Vec::new();

        for c in comments {
            match c.anchor {
                ReviewAnchor::File => {
                    if editing_id == Some(c.id.as_str()) {
                        if let Some(d) = draft {
                            file_level_draft = Some(d.clone());
                        }
                    } else {
                        file_level_comments.push(c.clone());
                    }
                }
                ReviewAnchor::LineRange {
                    start_line,
                    end_line,
                } => {
                    if c.status != ReviewStatus::Resolved {
                        for ln in start_line..=end_line {
                            commented_lines.insert(ln);
                        }
                    }
                    line_comments.push(c);
                }
            }
        }

        let mut new_line_draft: Option<&ReviewDraft> = None;
        if let Some(d) = draft {
            match d.anchor {
                ReviewAnchor::File => {
                    file_level_draft = Some(d.clone());
                }
                ReviewAnchor::LineRange {
                    start_line,
                    end_line,
                } => {
                    for ln in start_line..=end_line {
                        draft_lines.insert(ln);
                    }
                    if d.editing_id.is_none() {
                        new_line_draft = Some(d);
                    }
                }
            }
        }

        let max_visible_line = row_line_nos.iter().flatten().copied().max();
        let mut items = Vec::with_capacity(row_line_nos.len() + comments.len() * 4 + 8);
        let mut orig_to_display = Vec::with_capacity(row_line_nos.len());
        let mut cards = Vec::new();
        let mut placed_comment_ids: HashSet<&str> = HashSet::new();
        let mut placed_new_draft = false;

        for (orig_idx, line_no_opt) in row_line_nos.iter().enumerate() {
            orig_to_display.push(items.len());
            items.push(DisplayRowItem::Code(orig_idx));

            let Some(ln) = *line_no_opt else {
                continue;
            };
            let is_last_visible = max_visible_line == Some(ln);

            for c in &line_comments {
                let target = c.anchor.display_after_line().unwrap_or(ln);
                let matches = target == ln || (is_last_visible && target > ln);
                if matches && placed_comment_ids.insert(c.id.as_str()) {
                    if editing_id == Some(c.id.as_str()) {
                        if let Some(d) = draft {
                            let start = items.len();
                            for _ in 0..composer_slots {
                                items.push(DisplayRowItem::Spacer);
                            }
                            cards.push(PositionedReviewCard {
                                display_row_start: start,
                                slot_count: composer_slots,
                                kind: PositionedCardKind::Draft(d.clone()),
                            });
                        }
                    } else {
                        let slots = if c.is_collapsed_bar() {
                            2
                        } else {
                            estimate_saved_card_slots(&c.body, line_height)
                        };
                        let start = items.len();
                        for _ in 0..slots {
                            items.push(DisplayRowItem::Spacer);
                        }
                        cards.push(PositionedReviewCard {
                            display_row_start: start,
                            slot_count: slots,
                            kind: PositionedCardKind::Saved((*c).clone()),
                        });
                    }
                }
            }

            if let Some(d) = new_line_draft
                && !placed_new_draft
            {
                let target = d.anchor.display_after_line().unwrap_or(ln);
                if target == ln || (is_last_visible && target > ln) {
                    placed_new_draft = true;
                    let start = items.len();
                    for _ in 0..composer_slots {
                        items.push(DisplayRowItem::Spacer);
                    }
                    cards.push(PositionedReviewCard {
                        display_row_start: start,
                        slot_count: composer_slots,
                        kind: PositionedCardKind::Draft(d.clone()),
                    });
                }
            }
        }

        // Any comment anchored to a folded or vanished line still surfaces cleanly in the file strip.
        for c in &line_comments {
            if !placed_comment_ids.contains(c.id.as_str()) {
                if editing_id == Some(c.id.as_str()) {
                    if let Some(d) = draft {
                        file_level_draft = Some(d.clone());
                    }
                } else {
                    file_level_comments.push((*c).clone());
                }
            }
        }
        if let Some(d) = new_line_draft
            && !placed_new_draft
        {
            file_level_draft = Some(d.clone());
        }

        Self {
            items,
            orig_to_display,
            cards,
            file_level_comments,
            file_level_draft,
            commented_lines,
            draft_lines,
        }
    }

    fn map_orig_boundary_to_display(&self, orig_row: usize) -> f32 {
        if self.orig_to_display.is_empty() {
            return orig_row as f32;
        }
        if orig_row < self.orig_to_display.len() {
            self.orig_to_display[orig_row] as f32
        } else {
            self.items.len() as f32
        }
    }

    fn map_orig_f32_to_display(&self, orig_f: f32) -> f32 {
        if self.orig_to_display.is_empty() {
            return orig_f;
        }
        let clamped = orig_f.max(0.0);
        let lo = (clamped.floor() as usize).min(self.orig_to_display.len() - 1);
        let frac = clamped - (clamped.floor());
        let d_lo = self.orig_to_display[lo] as f32;
        let d_hi = if lo + 1 < self.orig_to_display.len() {
            self.orig_to_display[lo + 1] as f32
        } else {
            self.items.len() as f32
        };
        d_lo + frac * (d_hi - d_lo)
    }

    fn map_display_f32_to_orig(&self, disp_f: f32) -> f32 {
        if self.orig_to_display.is_empty() {
            return disp_f;
        }
        let target = disp_f.max(0.0);
        let idx = self
            .orig_to_display
            .partition_point(|&d| (d as f32) <= target)
            .saturating_sub(1);
        let d_lo = self.orig_to_display[idx] as f32;
        let d_hi = if idx + 1 < self.orig_to_display.len() {
            self.orig_to_display[idx + 1] as f32
        } else {
            self.items.len() as f32
        };
        let span = (d_hi - d_lo).max(1.0);
        idx as f32 + ((target - d_lo) / span).clamp(0.0, 1.0)
    }
}

fn estimate_saved_card_slots(body: &str, line_height: f32) -> usize {
    let mut wrapped_lines = 0usize;
    for raw_line in body.trim().lines() {
        let chars = raw_line.chars().count();
        wrapped_lines += (chars / 52) + 1;
    }
    let body_lines = wrapped_lines.clamp(1, 6);
    let px_needed = 46.0 + (body_lines as f32) * 18.0;
    ((px_needed / line_height).ceil() as usize).clamp(3, 8)
}

/// Convert a 1-based line number in the Working Tree to its display row index in Side-by-Side
/// (accounting for any inserted inline review comment ViewZones).
pub fn side_by_side_display_row_for_line(
    diff: &FileDiff,
    comments: &[ReviewComment],
    draft: Option<&ReviewDraft>,
    line_height: f32,
    target_line: usize,
) -> Option<usize> {
    let row_nos: Vec<Option<usize>> = diff
        .right_rows
        .iter()
        .map(|r| match r {
            SideRow::Line { cell, .. } => cell.line_no,
            SideRow::Folded { .. } => None,
        })
        .collect();
    let plan = InlineDisplayPlan::build(&row_nos, comments, draft, line_height);
    let orig_idx = row_nos
        .iter()
        .position(|ln| *ln == Some(target_line))?;
    plan.orig_to_display.get(orig_idx).copied()
}

/// Read the vertical scroll offset clamped to GPUI's exact valid range `[-max_y, 0.0]`.
/// GPUI's `ScrollEvent` listener increments `scroll_offset.y` unclamped before `uniform_list`
/// clamps it during `prepaint`; clamping here keeps center-gutter hunk controls, Bezier ribbons,
/// and inline review cards 100% pixel-locked to code lines even during fast overscroll at top/bottom.
fn read_scroll_y(handle: &UniformListScrollHandle) -> f32 {
    let state = handle.0.borrow();
    let raw_y: f32 = state.base_handle.offset().y.into();
    let max_y: f32 = state.base_handle.max_offset().y.into();
    raw_y.clamp(-max_y.max(0.0), 0.0)
}

fn read_max_scroll_y(handle: &UniformListScrollHandle) -> f32 {
    handle.0.borrow().base_handle.max_offset().y.into()
}

fn set_scroll_y(handle: &UniformListScrollHandle, y: f32) {
    let state = handle.0.borrow();
    let max_y: f32 = state.base_handle.max_offset().y.into();
    let clamped = y.clamp(-max_y.max(0.0), 0.0);
    let cur = state.base_handle.offset();
    state.base_handle.set_offset(point(cur.x, px(clamped)));
}

/// Synchronize opposite pane's vertical scroll position using JetBrains piecewise-linear anchor mapping,
/// accounting for any inline review comment ViewZones inserted into the right pane.
fn sync_opposite_scroll(
    src_handle: &UniformListScrollHandle,
    dst_handle: &UniformListScrollHandle,
    diff: &FileDiff,
    right_plan: &InlineDisplayPlan,
    line_height: f32,
    left_to_right: bool,
) {
    let src_y = read_scroll_y(src_handle);
    let viewport_h: f32 = src_handle
        .0
        .borrow()
        .last_item_size
        .map(|s| s.item.height.into())
        .unwrap_or(500.0);
    let focus_offset = (viewport_h * 0.25).max(0.0);
    let src_focus_row = ((-src_y + focus_offset) / line_height).max(0.0);

    let dst_focus_row = if left_to_right {
        let orig_right = diff.map_left_to_right_row(src_focus_row);
        right_plan.map_orig_f32_to_display(orig_right)
    } else {
        let orig_right = right_plan.map_display_f32_to_orig(src_focus_row);
        diff.map_right_to_left_row(orig_right)
    };

    let dst_top_px = (dst_focus_row * line_height - focus_offset).max(0.0);
    let max_dst = read_max_scroll_y(dst_handle).max(0.0);
    let target_y = -dst_top_px.min(max_dst);
    set_scroll_y(dst_handle, target_y);
}

/// Render the modernized Gitty Diff Pane with clean icon toolbar, tooltips,
/// live inline editing on the right pane, and JetBrains dual-editor continuous layout.
pub fn render_diff_pane(props: DiffRenderProps<'_>) -> AnyElement {
    let theme = props.theme;
    let callbacks = props.callbacks;
    let line_height = metrics::code_line_height(props.font_size);

    // 1. Minimal Modern Diff Toolbar (32px)
    let mut toolbar = div()
        .h(px(metrics::SUB_TOOLBAR_HEIGHT))
        .w_full()
        .flex_shrink_0()
        .bg(theme.toolbar_bg)
        .border_b_1()
        .border_color(theme.border)
        .px(px(10.0))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0));

    let mut left_info = div()
        .flex()
        .items_center()
        .gap(px(8.0))
        .min_w_0()
        .overflow_hidden();

    let pfx = props.id_prefix;
    let on_prev = callbacks.on_prev_hunk.clone();
    let on_next = callbacks.on_next_hunk.clone();
    let on_prev_file = callbacks.on_prev_file.clone();
    let on_next_file = callbacks.on_next_file.clone();
    let on_set_sbs = callbacks.on_set_mode.clone();
    let on_set_uni = callbacks.on_set_mode.clone();
    let on_fold = callbacks.on_toggle_fold.clone();
    let on_ws = callbacks.on_toggle_ignore_ws.clone();
    let on_blame = callbacks.on_toggle_blame.clone();
    let on_file_history = callbacks.on_show_file_history.clone();
    let on_search = callbacks.on_toggle_search.clone();
    let on_max = callbacks.on_toggle_maximize.clone();

    if let Some(close_cb) = callbacks.on_close_panel.clone() {
        left_info = left_info.child(
            icon_button(
                format!("{pfx}-close-panel"),
                icons::CLOSE,
                false,
                "Close Diff Preview",
                Some("Esc"),
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                close_cb(window, cx);
            }),
        );
    }

    // Android Studio–style Left Navigation Cluster: [ ↑ ↓ ] | [ ← 4/12 files → ] | file path
    if props.loaded.is_some() {
        left_info = left_info
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .flex_shrink_0()
                    .child(
                        icon_button(
                            format!("{pfx}-prev-hunk"),
                            icons::ARROW_UP,
                            false,
                            "Previous Change",
                            Some(crate::ui_helpers::platform_shortcut("⇧F7", "Shift+F7")),
                            &theme,
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_prev(window, cx)),
                    )
                    .child(
                        icon_button(
                            format!("{pfx}-next-hunk"),
                            icons::ARROW_DOWN,
                            false,
                            "Next Change",
                            Some("F7"),
                            &theme,
                        )
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_next(window, cx)),
                    ),
            )
            .child(div().w(px(1.0)).h(px(14.0)).flex_shrink_0().bg(theme.border));
    }

    if let Some((cur_idx, total)) = props.file_position
        && total > 0
        && (on_prev_file.is_some() || on_next_file.is_some())
    {
        let can_prev = cur_idx > 1;
        let can_next = cur_idx < total;
        let files_label = if total == 1 {
            format!("{cur_idx}/{total} file")
        } else {
            format!("{cur_idx}/{total} files")
        };

        let mut file_nav = div()
            .flex()
            .items_center()
            .gap(px(3.0))
            .flex_shrink_0();

        if let Some(pf) = on_prev_file {
            file_nav = file_nav.child(
                div()
                    .id(SharedString::from(format!("{pfx}-prev-file")))
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(6.0))
                    .when(can_prev, |el| el.hover(|s| s.bg(theme.list_hover)).cursor_pointer())
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|_, cx| {
                        cx.new(|_| crate::ui_helpers::GittyTooltip::new("Previous File", None))
                            .into()
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        if can_prev {
                            pf(window, cx);
                        }
                    })
                    .child(
                        svg()
                            .data(icons::ARROW_LEFT)
                            .size(px(14.5))
                            .text_color(if can_prev {
                                theme.text_secondary
                            } else {
                                theme.text_muted
                            }),
                    ),
            );
        }

        file_nav = file_nav.child(
            div()
                .px(px(3.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.git_modified)
                .whitespace_nowrap()
                .child(files_label),
        );

        if let Some(nf) = on_next_file {
            file_nav = file_nav.child(
                div()
                    .id(SharedString::from(format!("{pfx}-next-file")))
                    .w(px(24.0))
                    .h(px(24.0))
                    .rounded(px(6.0))
                    .when(can_next, |el| el.hover(|s| s.bg(theme.list_hover)).cursor_pointer())
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|_, cx| {
                        cx.new(|_| crate::ui_helpers::GittyTooltip::new("Next File", None))
                            .into()
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        if can_next {
                            nf(window, cx);
                        }
                    })
                    .child(
                        svg()
                            .data(icons::ARROW_RIGHT)
                            .size(px(14.5))
                            .text_color(if can_next {
                                theme.text_secondary
                            } else {
                                theme.text_muted
                            }),
                    ),
            );
        }

        left_info = left_info
            .child(file_nav)
            .child(div().w(px(1.0)).h(px(14.0)).flex_shrink_0().bg(theme.border));
    }

    if let Some(loaded) = props.loaded {
        let path = &loaded.pair.path;
        let (dir_part, file_part) = match path.rsplit_once('/') {
            Some((d, f)) => (Some(format!("{d}/")), f.to_string()),
            None => (None, path.clone()),
        };

        let path_copy = path.clone();
        let copy_path_cb = callbacks.on_copy_path.clone();
        let mut crumb = div()
            .id(SharedString::from(format!("{pfx}-header-copy-path")))
            .px(px(4.0))
            .py(px(2.0))
            .rounded(px(4.0))
            .hover(|s| s.bg(theme.list_hover))
            .cursor_pointer()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.0))
            .tooltip(|_, cx| {
                cx.new(|_| crate::ui_helpers::GittyTooltip::new("Click to copy file path", None))
                    .into()
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path_copy.clone()));
                if let Some(cb) = &copy_path_cb {
                    cb(path_copy.clone(), window, cx);
                }
                cx.stop_propagation();
            });

        if let Some(d) = dir_part {
            crumb = crumb.child(div().text_color(theme.text_muted).child(d));
        }
        crumb = crumb.child(
            div()
                .text_color(theme.text_bright)
                .font_weight(FontWeight::MEDIUM)
                .child(file_part),
        );
        if let Some(old_p) = &loaded.pair.old_path {
            crumb = crumb.child(
                div()
                    .ml(px(6.0))
                    .text_color(theme.text_muted)
                    .text_size(px(11.0))
                    .child(format!("← {old_p}")),
            );
        }
        left_info = left_info.child(crumb);

        if let Some(sub) = props.header_subtitle {
            left_info = left_info.child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(theme.surface_elevated)
                    .text_size(px(10.5))
                    .text_color(theme.text_secondary)
                    .child(sub),
            );
        }

        if !loaded.pair.is_binary {
            let adds = loaded.diff.additions;
            let dels = loaded.diff.deletions;
            let hunk_total = loaded.diff.hunks.len();
            left_info = left_info
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .flex_shrink_0()
                        .text_size(px(11.5))
                        .font_family(jetdiff_theme::CODE_FONT_FAMILY)
                        .child(div().text_color(theme.git_added).child(format!("+{adds}")))
                        .child(div().text_color(theme.error_fg).child(format!("-{dels}"))),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(match (props.active_hunk, hunk_total) {
                            (Some(idx), n) if n > 0 => format!("{}/{n}", idx + 1),
                            (_, n) => format!("{n}"),
                        }),
                );
        } else if loaded.is_image_preview() {
            left_info = left_info.child(
                div()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(theme.surface_elevated)
                    .text_size(px(10.5))
                    .text_color(theme.text_secondary)
                    .child("Image"),
            );
        }
        let _ = (props.dirty_edits, &callbacks.on_save_edits, &callbacks.on_discard_edits);

        // File-level actions placed directly to the right of the file path & stats,
        // matching the exact flat-icon toolbar language of the right-side controls:
        // [ Open in IDE ▾ ]  [ Reviewed ]  [ AI Note ]
        let has_file_actions = callbacks.on_open_in_ide.is_some()
            || callbacks.on_toggle_file_reviewed.is_some()
            || props.review.is_some();
        if has_file_actions {
            let press_bg: gpui::Hsla = if theme.is_dark {
                theme.border_strong
            } else {
                gpui::rgb(0xd6dce8).into()
            };
            let mut file_actions = div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .flex_shrink_0();

            if let Some(ide_cb) = callbacks.on_open_in_ide.clone() {
                let ide_label = props
                    .preferred_editor_label
                    .clone()
                    .unwrap_or_else(|| "External Editor".to_string());
                let tip_label = format!("Open in {ide_label}");
                let picker_cb = callbacks.on_toggle_editor_picker.clone();
                let picker_open = props.editor_picker_open;

                let main_btn = div()
                    .id(SharedString::from(format!("{pfx}-open-ide")))
                    .h(px(23.0))
                    .w(px(23.0))
                    .rounded_l(px(5.0))
                    .when(picker_cb.is_none(), |d| d.rounded(px(5.0)))
                    .hover(|s| s.bg(theme.button_hover))
                    .active(move |s| s.bg(press_bg))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(move |_, cx| {
                        let lbl = tip_label.clone();
                        cx.new(move |_| crate::ui_helpers::GittyTooltip::new(lbl, Some("F4")))
                            .into()
                    })
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        ide_cb(None, None, window, cx);
                        cx.stop_propagation();
                    })
                    .child(
                        svg()
                            .data(icons::EXTERNAL_OPEN)
                            .size(px(14.0))
                            .text_color(theme.text_secondary),
                    );

                if let Some(toggle_picker) = picker_cb {
                    file_actions = file_actions.child(
                        div()
                            .h(px(25.0))
                            .rounded(px(6.0))
                            .bg(if picker_open {
                                theme.list_selected
                            } else {
                                gpui::transparent_black()
                            })
                            .border_1()
                            .border_color(if picker_open {
                                theme.border_focus
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| {
                                s.border_color(if picker_open {
                                    theme.border_focus
                                } else {
                                    theme.border
                                })
                            })
                            .flex()
                            .items_center()
                            .child(main_btn)
                            .child(
                                div()
                                    .id(SharedString::from(format!("{pfx}-open-ide-picker")))
                                    .h(px(23.0))
                                    .w(px(13.0))
                                    .rounded_r(px(5.0))
                                    .hover(|s| s.bg(theme.button_hover))
                                    .active(move |s| s.bg(press_bg))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .tooltip(|_, cx| {
                                        cx.new(|_| {
                                            crate::ui_helpers::GittyTooltip::new(
                                                "Choose External Editor / IDE",
                                                None,
                                            )
                                        })
                                        .into()
                                    })
                                    .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                                        toggle_picker(ev.position, window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        svg()
                                            .data(icons::CHEVRON_DOWN)
                                            .size(px(8.5))
                                            .text_color(theme.text_muted),
                                    ),
                            ),
                    );
                } else {
                    file_actions = file_actions.child(main_btn);
                }
            }

            if let Some(on_toggle_reviewed) = callbacks.on_toggle_file_reviewed.clone() {
                let is_reviewed = props.file_reviewed;
                let rev_sc = crate::ui_helpers::platform_shortcut("⌘⇧R", "Ctrl+Shift+R");
                let rev_group = SharedString::from(format!("{pfx}-review-toggle-grp"));
                let default_bg = if is_reviewed {
                    theme.git_added.opacity(0.15)
                } else {
                    gpui::transparent_black()
                };
                let hover_bg = if is_reviewed {
                    theme.git_added.opacity(0.22)
                } else {
                    theme.button_hover
                };
                let active_bg = if is_reviewed {
                    theme.git_added.opacity(0.28)
                } else {
                    press_bg
                };
                let fg = if is_reviewed {
                    theme.git_added
                } else {
                    theme.text_secondary
                };
                let hover_fg = if is_reviewed {
                    theme.git_added
                } else {
                    theme.text_bright
                };
                let rev_icon: AnyElement = if is_reviewed {
                    div()
                        .w(px(13.5))
                        .h(px(13.5))
                        .rounded_full()
                        .bg(theme.git_added)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .child(
                            svg()
                                .data(icons::CHECK)
                                .size(px(9.0))
                                .text_color(gpui::white()),
                        )
                        .into_any_element()
                } else {
                    svg()
                        .data(icons::CIRCLE_EMPTY)
                        .size(px(14.0))
                        .flex_shrink_0()
                        .text_color(theme.text_muted)
                        .group_hover(rev_group.clone(), move |s| s.text_color(hover_fg))
                        .into_any_element()
                };
                file_actions = file_actions.child(
                    div()
                        .id(SharedString::from(format!("{pfx}-review-toggle")))
                        .group(rev_group.clone())
                        .h(px(25.0))
                        .px(px(6.5))
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.5))
                        .bg(default_bg)
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(active_bg))
                        .tooltip(move |_, cx| {
                            let tip = if is_reviewed {
                                "Marked Reviewed (click to unmark)"
                            } else {
                                "Mark File Reviewed & Next Unreviewed"
                            };
                            cx.new(|_| crate::ui_helpers::GittyTooltip::new(tip, Some(rev_sc)))
                                .into()
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_toggle_reviewed(window, cx);
                            cx.stop_propagation();
                        })
                        .child(rev_icon)
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_reviewed {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(fg)
                                .group_hover(rev_group, move |s| s.text_color(hover_fg))
                                .whitespace_nowrap()
                                .child(if is_reviewed {
                                    "Reviewed"
                                } else {
                                    "Mark Reviewed"
                                }),
                        ),
                );
            }

            if let Some(ref rev) = props.review {
                let on_add_comment = rev.on_start_file_comment.clone();
                let has_active_draft = rev.draft.is_some();
                let open_notes_count = rev
                    .comments
                    .iter()
                    .filter(|c| matches!(c.status, ReviewStatus::Pending | ReviewStatus::Copied))
                    .count();
                let active_note_accent = has_active_draft || open_notes_count > 0;
                let sc = crate::ui_helpers::platform_shortcut("⌘⇧C", "Ctrl+Shift+C");
                let note_group = SharedString::from(format!("{pfx}-add-review-grp"));
                let default_bg = if active_note_accent {
                    theme.list_selected
                } else {
                    gpui::transparent_black()
                };
                let hover_bg = if active_note_accent {
                    theme.list_selected
                } else {
                    theme.button_hover
                };
                let active_bg = if active_note_accent {
                    theme.list_selected
                } else {
                    press_bg
                };
                let fg = if active_note_accent {
                    theme.border_focus
                } else {
                    theme.text_secondary
                };
                let hover_fg = if active_note_accent {
                    theme.border_focus
                } else {
                    theme.text_bright
                };
                file_actions = file_actions.child(
                    div()
                        .id(SharedString::from(format!("{pfx}-add-review")))
                        .group(note_group.clone())
                        .h(px(25.0))
                        .min_w(px(27.0))
                        .px(if open_notes_count > 0 {
                            px(6.0)
                        } else {
                            px(0.0)
                        })
                        .rounded(px(6.0))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(3.5))
                        .bg(default_bg)
                        .hover(move |s| s.bg(hover_bg))
                        .active(move |s| s.bg(active_bg))
                        .tooltip(move |_, cx| {
                            let tip = if open_notes_count > 0 {
                                format!(
                                    "Add AI Review Note ({open_notes_count} open on this file)"
                                )
                            } else {
                                "Add AI Review Note (selection or file)".to_string()
                            };
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, Some(sc)))
                                .into()
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_add_comment(window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            svg()
                                .data(icons::SPARKLES)
                                .size(px(15.0))
                                .text_color(fg)
                                .group_hover(note_group, move |s| s.text_color(hover_fg)),
                        )
                        .when(open_notes_count > 0, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.border_focus)
                                    .child(open_notes_count.to_string()),
                            )
                        }),
                );
            }

            left_info = left_info.child(file_actions);
        }
    } else {
        left_info = left_info.child(
            div()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("No file selected"),
        );
    }

    // Right side: Clean view-mode toggle & diff options (navigation cluster now sits cleanly on the left!)
    let is_sbs = props.mode == DiffViewMode::SideBySide;
    let mode_switch = div()
        .h(px(26.0))
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(if theme.is_dark {
            theme.editor_bg
        } else {
            gpui::rgb(0xe8ebf2).into()
        })
        .border_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .gap(px(2.0))
        .child(
            icon_button(
                format!("{pfx}-mode-sbs"),
                icons::SIDE_BY_SIDE,
                is_sbs,
                "Side-by-Side Diff",
                None,
                &theme,
            )
            .h(px(20.0))
            .w(px(24.0))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_set_sbs(DiffViewMode::SideBySide, window, cx);
            }),
        )
        .child(
            icon_button(
                format!("{pfx}-mode-uni"),
                icons::UNIFIED,
                !is_sbs,
                "Unified Diff",
                None,
                &theme,
            )
            .h(px(20.0))
            .w(px(24.0))
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                on_set_uni(DiffViewMode::Unified, window, cx);
            }),
        );

    let mut right_controls = div()
        .flex()
        .items_center()
        .gap(px(3.0))
        .flex_shrink_0();

    right_controls = right_controls
        .child(mode_switch)
        .child(div().w(px(1.0)).h(px(14.0)).mx(px(3.0)).bg(theme.border))
        .child(
            icon_button(
                format!("{pfx}-fold"),
                icons::FOLD,
                props.fold_unchanged,
                "Collapse Unchanged Lines",
                None,
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| on_fold(window, cx)),
        )
        .child(
            icon_button(
                format!("{pfx}-ws"),
                icons::WHITESPACE,
                props.ignore_whitespace,
                "Ignore Whitespace",
                None,
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| on_ws(window, cx)),
        );

    if let Some(blame_cb) = on_blame {
        right_controls = right_controls.child(
            icon_button(
                format!("{pfx}-blame"),
                icons::BLAME,
                props.blame_enabled,
                "Annotate with Git Blame",
                None,
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| blame_cb(window, cx)),
        );
    }

    if let Some(history_cb) = on_file_history
        && props.loaded.is_some()
    {
        right_controls = right_controls.child(
            icon_button(
                format!("{pfx}-file-history"),
                icons::HISTORY,
                false,
                "Show File History",
                None,
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                history_cb(window, cx);
                cx.stop_propagation();
            }),
        );
    }

    right_controls = right_controls
        .child(
            icon_button(
                format!("{pfx}-find"),
                icons::SEARCH,
                props.search_open,
                "Find in Diff",
                Some(crate::ui_helpers::platform_shortcut("⌘F", "Ctrl+F")),
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| on_search(window, cx)),
        )
        .child(
            icon_button(
                format!("{pfx}-max"),
                if props.maximized {
                    icons::RESTORE
                } else {
                    icons::MAXIMIZE
                },
                props.maximized,
                if props.maximized {
                    "Restore Split View"
                } else {
                    "Maximize Diff"
                },
                Some(crate::ui_helpers::platform_shortcut("⌘D", "Ctrl+D")),
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| on_max(window, cx)),
        );

    toolbar = toolbar.child(left_info).child(right_controls);

    // 2. Optional Inline Find Bar (Cmd+F)
    let search_bar = if props.search_open {
        let on_sp = callbacks.on_search_prev.clone();
        let on_sn = callbacks.on_search_next.clone();
        let on_sc = callbacks.on_close_search.clone();
        let count_text = if props.search_query.trim().is_empty() {
            "0/0".to_string()
        } else if props.search_hits.is_empty() {
            "0 results".to_string()
        } else {
            format!("{}/{}", props.active_search_idx + 1, props.search_hits.len())
        };

        Some(
            div()
                .h(px(34.0))
                .w_full()
                .flex_shrink_0()
                .bg(theme.panel_bg)
                .border_b_1()
                .border_color(theme.border)
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(div().w(px(260.0)).child(props.search_input.clone()))
                .child(
                    div()
                        .min_w(px(58.0))
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child(count_text),
                )
                .child(
                    icon_button(
                        format!("{pfx}-find-prev"),
                        icons::ARROW_UP,
                        false,
                        "Previous Match",
                        None,
                        &theme,
                    )
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| on_sp(window, cx)),
                )
                .child(
                    icon_button(
                        format!("{pfx}-find-next"),
                        icons::ARROW_DOWN,
                        false,
                        "Next Match",
                        Some("Enter"),
                        &theme,
                    )
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| on_sn(window, cx)),
                )
                .child(
                    icon_button(
                        format!("{pfx}-find-close"),
                        icons::CLOSE,
                        false,
                        "Close Find",
                        Some("Esc"),
                        &theme,
                    )
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| on_sc(window, cx)),
                ),
        )
    } else {
        None
    };

    // 3. Body content
    let body: AnyElement = if props.loading && props.loaded.is_none() {
        div()
            .flex_1()
            .bg(theme.editor_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme.text_muted)
            .child("Computing diff…")
            .into_any_element()
    } else if let Some(loaded) = props.loaded {
        if loaded.is_image_preview() {
            render_image_diff_pane(loaded, props.left_label, props.right_label, theme)
        } else if loaded.pair.is_binary {
            render_binary_preview_pane(
                loaded,
                callbacks.on_open_external,
                callbacks.on_quick_look,
                callbacks.on_reveal_in_finder,
                theme,
            )
        } else if props.mode == DiffViewMode::SideBySide {
            render_jetbrains_dual_pane(
                props.id_prefix,
                loaded,
                props.font_size,
                line_height,
                props.active_hunk,
                props.selected_hunks,
                props.left_scroll,
                props.right_scroll,
                props.left_label,
                props.right_label,
                props.editable,
                props.right_editor_focus,
                props.right_caret,
                props.right_selection,
                props.left_selection,
                props.layout_cache,
                props.split_ratio,
                props.dragging_split,
                props.dirty_edits,
                props.blame_enabled,
                props.blame_loading,
                props.blame_lines.cloned(),
                props.search_query,
                props.search_hits,
                props.search_hits.get(props.active_search_idx),
                props.review.as_ref(),
                theme,
                callbacks.on_expand_fold,
                callbacks.on_toggle_hunk_commit,
                callbacks.on_revert_hunk,
                callbacks.on_click_blame_commit,
                callbacks.on_code_mouse_down,
                callbacks.on_code_context_menu,
                callbacks.on_split_drag_start,
                callbacks.on_right_key_down,
                callbacks.on_register_right_ime,
            )
        } else {
            render_unified_list(
                props.id_prefix,
                loaded,
                props.font_size,
                line_height,
                props.active_hunk,
                props.unified_scroll,
                props.layout_cache,
                props.blame_enabled,
                props.blame_lines.cloned(),
                props.search_query,
                props.search_hits,
                props.search_hits.get(props.active_search_idx),
                props.review.as_ref(),
                theme,
                callbacks.on_expand_fold,
                callbacks.on_click_blame_commit,
                callbacks.on_code_context_menu,
            )
        }
    } else {
        div()
            .flex_1()
            .bg(theme.editor_bg)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(10.0))
            .child(
                div()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(12.0))
                    .bg(theme.panel_bg)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        svg()
                            .data(icons::SIDE_BY_SIDE)
                            .size(px(20.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child("Select a file to review changes"),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child(crate::ui_helpers::platform_shortcut(
                        "Use F7 / ⇧F7 to jump between diff hunks",
                        "Use F7 / Shift+F7 to jump between diff hunks",
                    )),
            )
            .into_any_element()
    };

    let mut root = div()
        .flex_1()
        .h_full()
        .min_w_0()
        .bg(theme.editor_bg)
        .flex()
        .flex_col()
        .child(toolbar);

    if let Some(sb) = search_bar {
        root = root.child(sb);
    }

    root.child(body).into_any_element()
}

/// True JetBrains Dual-Editor Continuous Side-by-Side Diff with full live right-pane editing
/// and pixel-exact mouse drag selection on both panes.
#[allow(clippy::too_many_arguments)]
fn render_jetbrains_dual_pane(
    id_prefix: &str,
    loaded: &LoadedDiff,
    font_size: f32,
    line_height: f32,
    active_hunk: Option<usize>,
    selected_hunks: Option<&HashSet<usize>>,
    left_scroll: &UniformListScrollHandle,
    right_scroll: &UniformListScrollHandle,
    left_label: &str,
    right_label: &str,
    editable: bool,
    right_editor_focus: Option<&FocusHandle>,
    right_caret: Option<TextPos>,
    right_selection: Option<(TextPos, TextPos)>,
    left_selection: Option<(TextPos, TextPos)>,
    layout_cache: DiffPaneLayoutCache,
    split_ratio: f32,
    dragging_split: Option<SplitDragEdge>,
    dirty_edits: bool,
    blame_enabled: bool,
    blame_loading: bool,
    blame_lines: Option<Arc<Vec<BlameLine>>>,
    search_query: &str,
    search_hits: &[SearchHit],
    active_search_hit: Option<&SearchHit>,
    review: Option<&DiffReviewProps<'_>>,
    theme: JetBrainsDarkTheme,
    on_expand_fold: IndexCallback,
    on_toggle_hunk_commit: Option<IndexCallback>,
    on_revert_hunk: Option<IndexCallback>,
    on_click_blame_commit: Option<BlameClickCallback>,
    on_code_mouse_down: Option<CodeMouseDownCallback>,
    on_code_context_menu: Option<CodeContextMenuCallback>,
    on_split_drag_start: Option<SplitDragStartCallback>,
    on_right_key_down: Option<CodeKeyDownCallback>,
    on_register_right_ime: Option<RegisterImeCallback>,
) -> AnyElement {
    let diff = loaded.diff.clone();
    let left_hl = loaded.left_highlights.clone();
    let right_hl = loaded.right_highlights.clone();
    let left_count = diff.left_rows.len();
    let right_row_nos: Vec<Option<usize>> = diff
        .right_rows
        .iter()
        .map(|r| match r {
            SideRow::Line { cell, .. } => cell.line_no,
            SideRow::Folded { .. } => None,
        })
        .collect();
    let right_plan = Arc::new(match review {
        Some(rev) => InlineDisplayPlan::build(&right_row_nos, rev.comments, rev.draft, line_height),
        None => InlineDisplayPlan::passthrough(diff.right_rows.len()),
    });
    *layout_cache.right_plan.borrow_mut() = Some(right_plan.clone());
    let right_display_count = right_plan.items.len();
    let query_lower = search_query.trim().to_lowercase();
    let active_hit = active_search_hit.cloned();

    let gutter_w = metrics::CENTER_GUTTER_WIDTH;
    let ratio = split_ratio.clamp(0.20, 0.80);
    let left_grow = ratio * 100.0;
    let right_grow = (1.0 - ratio) * 100.0;
    let _ = dirty_edits;

    let make_edge_sash = |sash_id: String, edge: SplitDragEdge| -> AnyElement {
        let is_active = dragging_split == Some(edge);
        let mut sash = div()
            .id(SharedString::from(sash_id))
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .w(px(4.0));
        sash = match edge {
            SplitDragEdge::Left => sash.left(px(0.0)).border_l_1(),
            SplitDragEdge::Right => sash.right(px(0.0)).border_r_1(),
        };
        sash = sash.border_color(if is_active {
            theme.border_focus
        } else {
            theme.border
        });
        if let Some(drag_start) = on_split_drag_start.clone() {
            sash = sash
                .cursor(CursorStyle::ResizeLeftRight)
                .hover(|s| s.border_color(theme.border_focus))
                .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                    drag_start(edge, ev.click_count >= 2, window, cx);
                    cx.stop_propagation();
                });
        }
        sash.into_any_element()
    };

    let rev_header_center = div()
        .relative()
        .w(px(gutter_w))
        .h_full()
        .flex_shrink_0()
        .bg(theme.titlebar_bg)
        .child(make_edge_sash(
            format!("{id_prefix}-hdr-sash-l"),
            SplitDragEdge::Left,
        ))
        .child(make_edge_sash(
            format!("{id_prefix}-hdr-sash-r"),
            SplitDragEdge::Right,
        ));

    let rev_header = div()
        .h(px(26.0))
        .w_full()
        .flex_shrink_0()
        .bg(theme.titlebar_bg)
        .border_b_1()
        .border_color(theme.border)
        .flex()
        .items_center()
        .child(
            div()
                .flex_1()
                .flex_grow(left_grow)
                .min_w_0()
                .px(px(12.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(left_label.to_string()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(format!("{} lines", diff.old_line_count)),
                ),
        )
        .child(rev_header_center)
        .child(
            div()
                .flex_1()
                .flex_grow(right_grow)
                .min_w_0()
                .px(px(12.0))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(right_label.to_string()),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(format!("{} lines", diff.new_line_count)),
                ),
        );

    // 1. Left Editor Pane (read-only old revision, supports drag-select + Cmd+C copy)
    let diff_left = diff.clone();
    let expand_left = on_expand_fold.clone();
    let q_left = query_lower.clone();
    let hit_left = active_hit.clone();
    let left_md = on_code_mouse_down.clone();
    let left_ctx = on_code_context_menu.clone();
    let left_rect_row = layout_cache.left_rect.clone();
    let h_scroll_cell_l = layout_cache.left_h_scroll_x.clone();
    let id_prefix_left = id_prefix.to_string();
    let left_list = uniform_list(
        SharedString::from(format!("{id_prefix}-sbs-left")),
        left_count,
        move |range, _window, _cx| {
            let h_scroll_x = h_scroll_cell_l.get();
            range
                .map(|row_idx| {
                    let row = &diff_left.left_rows[row_idx];
                    let line_no = match row {
                        SideRow::Line { cell, .. } => cell.line_no,
                        SideRow::Folded { .. } => None,
                    };
                    let el = render_side_row(
                        &id_prefix_left,
                        row,
                        row_idx,
                        false,
                        &left_hl,
                        font_size,
                        line_height,
                        h_scroll_x,
                        active_hunk,
                        None,
                        left_selection,
                        &left_rect_row,
                        &h_scroll_cell_l,
                        false,
                        false,
                        None,
                        (0, 0),
                        None,
                        left_md.as_ref(),
                        None,
                        false,
                        false,
                        &q_left,
                        hit_left.as_ref(),
                        &theme,
                        &expand_left,
                    );
                    if let (Some(ln), Some(ctx_cb)) = (line_no, left_ctx.clone()) {
                        div()
                            .w_full()
                            .h(px(line_height))
                            .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                                ctx_cb(ln, ev.position, window, cx);
                                cx.stop_propagation();
                            })
                            .child(el)
                            .into_any_element()
                    } else {
                        el
                    }
                })
                .collect()
        },
    )
    .track_scroll(left_scroll)
    .size_full();

    let ls_for_left = left_scroll.clone();
    let rs_for_left = right_scroll.clone();
    let diff_for_left_sync = diff.clone();
    let plan_for_left_sync = right_plan.clone();
    let left_rect_paint = layout_cache.left_rect.clone();
    let h_scroll_left_ev = layout_cache.left_h_scroll_x.clone();
    let left_axis_lock = layout_cache.left_scroll_axis.clone();
    let left_max_line_cols = loaded.left_max_line_cols;
    let right_max_line_cols = loaded.right_max_line_cols;
    let left_inset = metrics::LINE_NUMBER_WIDTH + 18.0;
    let left_max_h_now = max_h_scroll_px(
        left_max_line_cols,
        font_size,
        layout_cache.left_rect.get().width.max(240.0),
        left_inset,
    );
    if layout_cache.left_h_scroll_x.get() > left_max_h_now && left_max_h_now >= 0.0 {
        layout_cache.left_h_scroll_x.set(left_max_h_now);
    }
    let left_bounds_tracker = canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            left_rect_paint.set(PaneRect::from_bounds(bounds));
            register_pane_h_scroll_capture(
                window,
                hitbox,
                HScrollCaptureSpec {
                    pane_width: f32::from(bounds.size.width),
                    max_line_cols: left_max_line_cols,
                    font_size,
                    line_height,
                    left_inset,
                },
                h_scroll_left_ev.clone(),
                left_axis_lock.clone(),
            );
        },
    )
    .absolute()
    .inset_0();
    let mut left_pane = div()
        .relative()
        .flex_1()
        .flex_grow(left_grow)
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .bg(theme.editor_bg)
        .on_scroll(move |_ev: &ScrollEvent, window, _cx| {
            sync_opposite_scroll(
                &ls_for_left,
                &rs_for_left,
                &diff_for_left_sync,
                &plan_for_left_sync,
                line_height,
                true,
            );
            window.refresh();
        })
        .child(left_bounds_tracker)
        .child(left_list);

    if let Some(h_bar) = render_h_scroll_indicator(
        layout_cache.left_h_scroll_x.clone(),
        layout_cache.left_h_dragging.clone(),
        left_max_h_now,
        left_inset,
        &theme,
    ) {
        left_pane = left_pane.child(h_bar);
    }

    // 2. Right Editor Pane (live IDE-grade editable working-tree pane + inline Review ViewZones!)
    let diff_right = diff.clone();
    let expand_right = on_expand_fold;
    let q_right = query_lower;
    let hit_right = active_hit;
    let right_md = on_code_mouse_down;
    let right_ctx = on_code_context_menu;
    let right_rect_row = layout_cache.right_rect.clone();
    let h_scroll_cell_r = layout_cache.right_h_scroll_x.clone();
    let id_prefix_right = id_prefix.to_string();
    let right_blame_lines = blame_lines;
    let right_blame_bounds = blame_time_bounds(right_blame_lines.as_deref().map(Vec::as_slice));
    let right_blame_cb = on_click_blame_commit;
    let right_plan_list = right_plan.clone();
    let on_line_comment = review.map(|r| r.on_start_line_comment.clone());
    let right_list = uniform_list(
        SharedString::from(format!("{id_prefix}-sbs-right")),
        right_display_count,
        move |range, _window, _cx| {
            let h_scroll_x = h_scroll_cell_r.get();
            range
                .map(|disp_idx| match right_plan_list.items[disp_idx] {
                    DisplayRowItem::Spacer => div()
                        .h(px(line_height))
                        .w_full()
                        .bg(theme.editor_bg)
                        .into_any_element(),
                    DisplayRowItem::Code(orig_idx) => {
                        let row = &diff_right.right_rows[orig_idx];
                        let line_no = match row {
                            SideRow::Line { cell, .. } => cell.line_no,
                            SideRow::Folded { .. } => None,
                        };
                        let has_comment = line_no
                            .is_some_and(|ln| right_plan_list.commented_lines.contains(&ln));
                        let in_draft =
                            line_no.is_some_and(|ln| right_plan_list.draft_lines.contains(&ln));
                        let el = render_side_row(
                            &id_prefix_right,
                            row,
                            orig_idx,
                            true,
                            &right_hl,
                            font_size,
                            line_height,
                            h_scroll_x,
                            active_hunk,
                            right_caret,
                            right_selection,
                            &right_rect_row,
                            &h_scroll_cell_r,
                            blame_enabled,
                            blame_loading,
                            right_blame_lines.as_deref().map(Vec::as_slice),
                            right_blame_bounds,
                            right_blame_cb.as_ref(),
                            right_md.as_ref(),
                            on_line_comment.as_ref(),
                            has_comment,
                            in_draft,
                            &q_right,
                            hit_right.as_ref(),
                            &theme,
                            &expand_right,
                        );
                        if let (Some(ln), Some(ctx_cb)) = (line_no, right_ctx.clone()) {
                            div()
                                .w_full()
                                .h(px(line_height))
                                .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                                    ctx_cb(ln, ev.position, window, cx);
                                    cx.stop_propagation();
                                })
                                .child(el)
                                .into_any_element()
                        } else {
                            el
                        }
                    }
                })
                .collect()
        },
    )
    .track_scroll(right_scroll)
    .size_full();

    let ls_for_right = left_scroll.clone();
    let rs_for_right = right_scroll.clone();
    let diff_for_right_sync = diff.clone();
    let plan_for_right_sync = right_plan.clone();
    let right_rect_paint = layout_cache.right_rect.clone();
    let h_scroll_right_ev = layout_cache.right_h_scroll_x.clone();
    let right_axis_lock = layout_cache.right_scroll_axis.clone();
    let right_h_scroll_now = layout_cache.right_h_scroll_x.get();
    let right_inset = metrics::LINE_NUMBER_WIDTH
        + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
        + 18.0;
    let right_max_h_now = max_h_scroll_px(
        right_max_line_cols,
        font_size,
        layout_cache.right_rect.get().width.max(240.0),
        right_inset,
    );
    if right_h_scroll_now > right_max_h_now && right_max_h_now >= 0.0 {
        layout_cache.right_h_scroll_x.set(right_max_h_now);
    }
    let right_bounds_tracker = canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            right_rect_paint.set(PaneRect::from_bounds(bounds));
            if let Some(ref reg_ime) = on_register_right_ime {
                reg_ime(bounds, window, cx);
            }
            register_pane_h_scroll_capture(
                window,
                hitbox,
                HScrollCaptureSpec {
                    pane_width: f32::from(bounds.size.width),
                    max_line_cols: right_max_line_cols,
                    font_size,
                    line_height,
                    left_inset: right_inset,
                },
                h_scroll_right_ev.clone(),
                right_axis_lock.clone(),
            );
        },
    )
    .absolute()
    .inset_0();
    let mut right_pane = div()
        .relative()
        .flex_1()
        .flex_grow(right_grow)
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .bg(theme.editor_bg)
        .on_scroll(move |_ev: &ScrollEvent, window, _cx| {
            sync_opposite_scroll(
                &rs_for_right,
                &ls_for_right,
                &diff_for_right_sync,
                &plan_for_right_sync,
                line_height,
                false,
            );
            window.refresh();
        })
        .child(right_bounds_tracker)
        .child(right_list);

    if let Some(h_bar) = render_h_scroll_indicator(
        layout_cache.right_h_scroll_x.clone(),
        layout_cache.right_h_dragging.clone(),
        right_max_h_now,
        right_inset,
        &theme,
    ) {
        right_pane = right_pane.child(h_bar);
    }

    // Mount inline review comment cards & active composer into the reserved ViewZone gaps
    let right_y_now = read_scroll_y(right_scroll);
    if let Some(rev) = review {
        let on_card_scroll: CardScrollCallback = {
            let l = left_scroll.clone();
            let r = right_scroll.clone();
            let d = diff.clone();
            let p = right_plan.clone();
            Rc::new(move |ev: &ScrollEvent, window: &mut Window, _cx: &mut App| {
                let delta_y: f32 = ev.delta.pixel_delta(px(line_height)).y.into();
                let next_ry = read_scroll_y(&r) + delta_y;
                set_scroll_y(&r, next_ry);
                sync_opposite_scroll(&r, &l, &d, &p, line_height, false);
                window.refresh();
            })
        };
        for (card_idx, card) in right_plan.cards.iter().enumerate() {
            let top_y = card.display_row_start as f32 * line_height + right_y_now;
            let card_h = card.slot_count as f32 * line_height;
            if top_y + card_h < -80.0 || top_y > 2400.0 {
                continue;
            }
            right_pane = right_pane.child(render_positioned_review_card(
                id_prefix,
                card_idx,
                top_y,
                card_h,
                &card.kind,
                rev,
                on_card_scroll.clone(),
                &theme,
            ));
        }
    }

    if editable {
        if let Some(fh) = right_editor_focus {
            right_pane = right_pane.track_focus(fh);
        }
        if let Some(key_cb) = on_right_key_down {
            right_pane = right_pane.on_key_down(move |ev: &KeyDownEvent, window, cx| {
                key_cb(ev, window, cx);
            });
        }
    }

    // 3. Center Divider Gutter: Dynamic live-synced cubic-Bezier ribbons + hunk controls
    let hunks_arc = loaded.hunks_arc.clone();
    let ls_for_canvas = left_scroll.clone();
    let rs_for_canvas = right_scroll.clone();
    let plan_for_canvas = right_plan.clone();
    let left_y_now = read_scroll_y(left_scroll);

    let ribbon_canvas = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let w: f32 = bounds.size.width.into();
            let h: f32 = bounds.size.height.into();
            let left_x = ox;
            let right_x = ox + w;
            let ctrl = w * 0.48;

            let ly = read_scroll_y(&ls_for_canvas);
            let ry = read_scroll_y(&rs_for_canvas);

            for hunk in hunks_arc.iter() {
                let mut l_top = oy + hunk.left_side_rows.start as f32 * line_height + ly;
                let mut l_bot = oy + hunk.left_side_rows.end as f32 * line_height + ly;
                if (l_bot - l_top) < 2.0 {
                    l_top -= 0.8;
                    l_bot = l_top + 1.8;
                }

                let mut r_top = oy
                    + plan_for_canvas.map_orig_boundary_to_display(hunk.right_side_rows.start)
                        * line_height
                    + ry;
                let mut r_bot = if hunk.right_side_rows.end > hunk.right_side_rows.start {
                    oy + (plan_for_canvas
                        .map_orig_boundary_to_display(hunk.right_side_rows.end - 1)
                        + 1.0)
                        * line_height
                        + ry
                } else {
                    r_top
                };
                if (r_bot - r_top) < 2.0 {
                    r_top -= 0.8;
                    r_bot = r_top + 1.8;
                }

                if l_bot < oy - 40.0 && r_bot < oy - 40.0 {
                    continue;
                }
                if l_top > oy + h + 40.0 && r_top > oy + h + 40.0 {
                    continue;
                }

                let (fill_color, stroke_color) = match hunk.kind {
                    HunkKind::Added => (theme.diff_added_connector, theme.diff_added_gutter),
                    HunkKind::Deleted => (theme.diff_deleted_connector, theme.diff_deleted_gutter),
                    HunkKind::Modified => (theme.diff_modified_connector, theme.diff_modified_gutter),
                };

                let mut fill = PathBuilder::fill();
                fill.move_to(point(px(left_x), px(l_top)));
                fill.cubic_bezier_to(
                    point(px(right_x), px(r_top)),
                    point(px(left_x + ctrl), px(l_top)),
                    point(px(right_x - ctrl), px(r_top)),
                );
                fill.line_to(point(px(right_x), px(r_bot)));
                fill.cubic_bezier_to(
                    point(px(left_x), px(l_bot)),
                    point(px(right_x - ctrl), px(r_bot)),
                    point(px(left_x + ctrl), px(l_bot)),
                );
                fill.close();
                if let Ok(path) = fill.build() {
                    window.paint_path(path, fill_color);
                }

                let is_active = active_hunk == Some(hunk.id);
                let border_w = if is_active { 1.3 } else { 0.85 };
                let edge_color = if is_active {
                    theme.diff_active_hunk_border
                } else {
                    stroke_color
                };

                let mut top_c = PathBuilder::stroke(px(border_w));
                top_c.move_to(point(px(left_x), px(l_top)));
                top_c.cubic_bezier_to(
                    point(px(right_x), px(r_top)),
                    point(px(left_x + ctrl), px(l_top)),
                    point(px(right_x - ctrl), px(r_top)),
                );
                if let Ok(path) = top_c.build() {
                    window.paint_path(path, edge_color);
                }

                let mut bot_c = PathBuilder::stroke(px(border_w));
                bot_c.move_to(point(px(left_x), px(l_bot)));
                bot_c.cubic_bezier_to(
                    point(px(right_x), px(r_bot)),
                    point(px(left_x + ctrl), px(l_bot)),
                    point(px(right_x - ctrl), px(r_bot)),
                );
                if let Ok(path) = bot_c.build() {
                    window.paint_path(path, edge_color);
                }
            }
        },
    )
    .size_full();

    let mut center_gutter = div()
        .w(px(gutter_w))
        .h_full()
        .flex_shrink_0()
        .bg(theme.panel_bg)
        .relative()
        .overflow_hidden()
        .child(ribbon_canvas)
        .child(make_edge_sash(
            format!("{id_prefix}-gutter-sash-l"),
            SplitDragEdge::Left,
        ))
        .child(make_edge_sash(
            format!("{id_prefix}-gutter-sash-r"),
            SplitDragEdge::Right,
        ));

    let ls_for_center = left_scroll.clone();
    let rs_for_center = right_scroll.clone();
    let diff_for_center = diff.clone();
    let plan_for_center = right_plan.clone();
    center_gutter = center_gutter.on_scroll(move |ev: &ScrollEvent, window, _cx| {
        let delta_y: f32 = ev.delta.pixel_delta(px(line_height)).y.into();
        let next_ly = read_scroll_y(&ls_for_center) + delta_y;
        set_scroll_y(&ls_for_center, next_ly);
        sync_opposite_scroll(
            &ls_for_center,
            &rs_for_center,
            &diff_for_center,
            &plan_for_center,
            line_height,
            true,
        );
        window.refresh();
    });

    if on_toggle_hunk_commit.is_some() || on_revert_hunk.is_some() {
        for hunk in loaded.hunks_arc.iter() {
            let l_top = hunk.left_side_rows.start as f32 * line_height + left_y_now;
            let r_top = right_plan.map_orig_boundary_to_display(hunk.right_side_rows.start)
                * line_height
                + right_y_now;
            let anchor_y = if hunk.left_side_rows.is_empty() {
                r_top
            } else {
                l_top
            };
            if anchor_y < -24.0 || anchor_y > 1600.0 {
                continue;
            }

            let hunk_id = hunk.id;
            let checked = selected_hunks
                .map(|s| s.contains(&hunk_id))
                .unwrap_or(true);

            let mut ctrl_row = div()
                .absolute()
                .left(px(4.0))
                .top(px(anchor_y + ((line_height - 16.0) * 0.5).max(1.0)))
                .w(px(gutter_w - 8.0))
                .h(px(16.0))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(2.0));

            if let Some(toggle_cb) = on_toggle_hunk_commit.clone() {
                let state = if checked {
                    jetdiff_git_core::CheckState::Checked
                } else {
                    jetdiff_git_core::CheckState::Unchecked
                };
                ctrl_row = ctrl_row.child(
                    div()
                        .id(SharedString::from(format!("hunk-chk-{hunk_id}")))
                        .cursor_pointer()
                        .tooltip(|_, cx| {
                            cx.new(|_| {
                                crate::ui_helpers::GittyTooltip::new(
                                    "Include hunk in commit",
                                    None,
                                )
                            })
                            .into()
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            toggle_cb(hunk_id, window, cx);
                            cx.stop_propagation();
                        })
                        .child(checkbox_visual(state, &theme)),
                );
            }

            if let Some(revert_cb) = on_revert_hunk.clone() {
                ctrl_row = ctrl_row.child(
                    div()
                        .id(SharedString::from(format!("hunk-rev-{hunk_id}")))
                        .w(px(18.0))
                        .h(px(16.0))
                        .rounded(px(3.0))
                        .hover(|s| s.bg(theme.list_hover))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .tooltip(|_, cx| {
                            cx.new(|_| {
                                crate::ui_helpers::GittyTooltip::new(
                                    "Revert hunk",
                                    Some(crate::ui_helpers::platform_shortcut(
                                        "⌘Z undo",
                                        "Ctrl+Z undo",
                                    )),
                                )
                            })
                            .into()
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            revert_cb(hunk_id, window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            svg()
                                .data(icons::REVERT_HUNK)
                                .size(px(13.5))
                                .text_color(theme.text_bright),
                        ),
                );
            }

            center_gutter = center_gutter.child(ctrl_row);
        }
    }

    let mut container = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(rev_header);

    if let Some(rev) = review
        && (!right_plan.file_level_comments.is_empty() || right_plan.file_level_draft.is_some())
    {
        container = container.child(render_file_level_review_strip(
            id_prefix,
            &right_plan.file_level_comments,
            right_plan.file_level_draft.as_ref(),
            rev,
            &theme,
        ));
    }

    let overview_gutter = render_sbs_overview_gutter(
        id_prefix,
        &loaded.hunks_arc,
        &right_plan,
        search_hits,
        right_display_count,
        line_height,
        left_scroll,
        right_scroll,
        &diff,
        &theme,
    );

    container
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .child(left_pane)
                .child(center_gutter)
                .child(right_pane)
                .child(overview_gutter),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn col_for_window_x(
    window: &Window,
    line_text: &str,
    font_size: f32,
    pane_origin_x: f32,
    is_right: bool,
    blame_enabled: bool,
    h_scroll_x: f32,
    window_x: Pixels,
) -> usize {
    if line_text.is_empty() {
        return 0;
    }
    // Left pane places line numbers on the right (adjacent to center gutter), so code starts at +10px.
    // Right pane places [Line#][Optional Blame][Code (+8px)].
    let left_inset = if is_right {
        metrics::LINE_NUMBER_WIDTH
            + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
            + 8.0
    } else {
        10.0
    };
    let text_origin_x = pane_origin_x + left_inset;
    let local_x = (f32::from(window_x) - text_origin_x + h_scroll_x.max(0.0)).max(0.0);
    let run = TextRun {
        len: line_text.len(),
        font: code_font(FontWeight::NORMAL, FontStyle::Normal),
        color: gpui::white(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(line_text.to_string()),
        px(font_size),
        &[run],
        None,
    );
    snap_char_boundary(line_text, shaped.closest_index_for_x(px(local_x)))
}

fn blame_time_bounds(lines: Option<&[BlameLine]>) -> (i64, i64) {
    let Some(lines) = lines else {
        return (0, 0);
    };
    let mut min_ts = i64::MAX;
    let mut max_ts = i64::MIN;
    for l in lines {
        if !l.is_uncommitted && l.timestamp > 0 {
            min_ts = min_ts.min(l.timestamp);
            max_ts = max_ts.max(l.timestamp);
        }
    }
    if min_ts == i64::MAX {
        (0, 0)
    } else {
        (min_ts, max_ts)
    }
}

/// Android Studio–style time-recency heat-map background color:
/// older commits are muted slate, newer commits glow brighter cobalt/sky blue.
fn blame_age_bg_color(ts: i64, min_ts: i64, max_ts: i64, is_dark: bool) -> gpui::Hsla {
    let t = if max_ts <= min_ts {
        0.72f32
    } else {
        ((ts - min_ts) as f32 / (max_ts - min_ts) as f32).clamp(0.0, 1.0)
    };
    let lerp = |a: f32, b: f32| (a + (b - a) * t).round().clamp(0.0, 255.0) as u32;
    let (r, g, b) = if is_dark {
        // Dark Mode: #1C2029 (oldest) -> #314E84 (newest)
        (
            lerp(0x1c as f32, 0x31 as f32),
            lerp(0x20 as f32, 0x4e as f32),
            lerp(0x29 as f32, 0x84 as f32),
        )
    } else {
        // Light Mode: #EEF1F6 (oldest) -> #C2DAFC (newest)
        (
            lerp(0xee as f32, 0xc2 as f32),
            lerp(0xf1 as f32, 0xda as f32),
            lerp(0xf6 as f32, 0xfc as f32),
        )
    };
    gpui::rgb((r << 16) | (g << 8) | b).into()
}

#[allow(clippy::too_many_arguments)]
fn render_blame_gutter_cell(
    id_prefix: &str,
    row_idx: usize,
    line_index: Option<usize>,
    line_height: f32,
    blame_loading: bool,
    blame_lines: Option<&[BlameLine]>,
    time_bounds: (i64, i64),
    on_click_blame: Option<&BlameClickCallback>,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let base = div()
        .w(px(BLAME_GUTTER_WIDTH))
        .h(px(line_height))
        .flex_shrink_0()
        .border_r_1()
        .border_color(theme.border)
        .bg(theme.editor_bg)
        .flex()
        .items_center()
        .overflow_hidden();

    let Some(li) = line_index else {
        return base.into_any_element();
    };
    let Some(lines) = blame_lines else {
        return if blame_loading && row_idx == 0 {
            base.px(px(7.0))
                .text_size(px(10.5))
                .text_color(theme.text_muted)
                .child("Loading blame…")
                .into_any_element()
        } else {
            base.into_any_element()
        };
    };
    let Some(info) = lines.get(li) else {
        return base.into_any_element();
    };

    // Uncommitted local lines stay blank (matching Android Studio Annotate)
    if info.is_uncommitted {
        return base.into_any_element();
    }

    let bg = blame_age_bg_color(info.timestamp, time_bounds.0, time_bounds.1, theme.is_dark);
    let hover_bg: gpui::Hsla = if theme.is_dark {
        gpui::rgb(0x3b5d9c).into()
    } else {
        gpui::rgb(0xa9cbfc).into()
    };
    let date_fg: gpui::Hsla = if theme.is_dark {
        gpui::rgb(0xa4b0c6).into()
    } else {
        gpui::rgb(0x525d70).into()
    };
    let author_fg: gpui::Hsla = if theme.is_dark {
        gpui::rgb(0xc6d0e2).into()
    } else {
        gpui::rgb(0x1f2633).into()
    };
    let hash_for_click = info.hash.clone();
    let tooltip_title = format!(
        "{} · {} · {}",
        info.short_hash, info.author, info.relative_time
    );
    let tooltip_sub = if info.summary.is_empty() {
        "Click to view in Git Log".to_string()
    } else {
        format!("{}  (Click → Git Log)", info.summary)
    };
    let click_cb = on_click_blame.cloned();

    div()
        .id(SharedString::from(format!("{id_prefix}-blame-{row_idx}")))
        .w(px(BLAME_GUTTER_WIDTH))
        .h(px(line_height))
        .flex_shrink_0()
        .border_r_1()
        .border_color(theme.border)
        .bg(bg)
        .hover(move |s| s.bg(hover_bg))
        .cursor_pointer()
        .px(px(6.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden()
        .tooltip(move |_, cx| {
            let t = tooltip_title.clone();
            let s = tooltip_sub.clone();
            cx.new(move |_| crate::ui_helpers::GittyTooltip::with_detail(t, s))
                .into()
        })
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if let Some(cb) = &click_cb {
                cb(hash_for_click.clone(), window, cx);
            }
            cx.stop_propagation();
        })
        .child(
            div()
                .w(px(68.0))
                .flex_shrink_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(11.0))
                .text_color(date_fg)
                .child(info.short_date.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(11.0))
                .text_color(author_fg)
                .child(info.author.clone()),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_side_row(
    id_prefix: &str,
    row: &SideRow,
    row_idx: usize,
    is_right: bool,
    highlights: &FileHighlights,
    font_size: f32,
    line_height: f32,
    h_scroll_x: f32,
    active_hunk: Option<usize>,
    caret: Option<TextPos>,
    selection: Option<(TextPos, TextPos)>,
    pane_rect: &Rc<Cell<PaneRect>>,
    h_scroll_cell: &Rc<Cell<f32>>,
    blame_enabled: bool,
    blame_loading: bool,
    blame_lines: Option<&[BlameLine]>,
    blame_time_bounds: (i64, i64),
    on_click_blame: Option<&BlameClickCallback>,
    on_mouse_down: Option<&CodeMouseDownCallback>,
    on_start_line_comment: Option<&ReviewLineCallback>,
    has_review_comment: bool,
    in_review_draft: bool,
    query_lower: &str,
    active_search_hit: Option<&SearchHit>,
    theme: &JetBrainsDarkTheme,
    on_expand_fold: &IndexCallback,
) -> AnyElement {
    match row {
        SideRow::Folded {
            fold_id,
            hidden_count,
        } => {
            let fid = *fold_id;
            let expand_cb = on_expand_fold.clone();
            div()
                .h(px(line_height))
                .w_full()
                .bg(theme.diff_folded_bg)
                .hover(|s| s.bg(theme.diff_folded_hover))
                .border_y_1()
                .border_color(theme.border)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .text_color(theme.text_muted)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    expand_cb(fid, window, cx);
                })
                .child(format!("⋯  {hidden_count} unchanged lines  ⋯"))
                .into_any_element()
        }
        SideRow::Line {
            cell,
            hunk_id,
            marker_before,
            marker_after,
        } => {
            let is_active = hunk_id.is_some() && *hunk_id == active_hunk;
            let active_range = active_search_hit
                .filter(|h| h.row_index == row_idx && h.is_right == is_right)
                .map(|h| &h.range);

            let caret_col = cell
                .line_index
                .and_then(|li| caret.filter(|c| c.line == li).map(|c| c.col));
            let line_sel = cell.line_index.and_then(|li| {
                selection.and_then(|(s, e)| line_selection_for_bounds(s, e, li, cell.text.len()))
            });

            let blame_el = if is_right && blame_enabled {
                Some(render_blame_gutter_cell(
                    id_prefix,
                    row_idx,
                    cell.line_index,
                    line_height,
                    blame_loading,
                    blame_lines,
                    blame_time_bounds,
                    on_click_blame,
                    theme,
                ))
            } else {
                None
            };

            let row_group: Option<SharedString> = if is_right && on_start_line_comment.is_some() {
                Some(SharedString::from(format!("{id_prefix}-rrow-{row_idx}")))
            } else {
                None
            };
            let mut el = render_code_cell(
                cell,
                is_right,
                highlights,
                font_size,
                line_height,
                h_scroll_x,
                is_active,
                caret_col,
                line_sel.as_ref(),
                blame_el,
                row_group.clone(),
                on_start_line_comment,
                has_review_comment,
                in_review_draft,
                query_lower,
                active_range,
                theme,
            );

            if let Some(line_idx) = cell.line_index {
                el = el.cursor(CursorStyle::IBeam);
                if let Some(md_cb) = on_mouse_down.cloned() {
                    let rect_cell = pane_rect.clone();
                    let h_cell = h_scroll_cell.clone();
                    let line_txt = cell.text.clone();
                    el = el.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                        let col = col_for_window_x(
                            window,
                            &line_txt,
                            font_size,
                            rect_cell.get().x,
                            is_right,
                            blame_enabled,
                            h_cell.get(),
                            ev.position.x,
                        );
                        md_cb(
                            is_right,
                            line_idx,
                            col,
                            ev.click_count,
                            ev.modifiers.shift,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    });
                }
            }

            if let Some(kind) = marker_before {
                let c = match kind {
                    HunkKind::Added => theme.diff_added_gutter,
                    HunkKind::Deleted => theme.diff_deleted_gutter,
                    HunkKind::Modified => theme.diff_modified_gutter,
                };
                el = el.border_t_1().border_color(c);
            }
            if let Some(kind) = marker_after {
                let c = match kind {
                    HunkKind::Added => theme.diff_added_gutter,
                    HunkKind::Deleted => theme.diff_deleted_gutter,
                    HunkKind::Modified => theme.diff_modified_gutter,
                };
                el = el.border_b_1().border_color(c);
            }

            if let Some(grp) = row_group {
                el.id(grp.clone()).group(grp).into_any_element()
            } else {
                el.into_any_element()
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_code_cell(
    cell: &DiffCell,
    is_right: bool,
    highlights: &FileHighlights,
    font_size: f32,
    line_height: f32,
    h_scroll_x: f32,
    is_active_hunk: bool,
    caret_col: Option<usize>,
    line_sel: Option<&crate::code_editor::LineSelection>,
    blame_el: Option<AnyElement>,
    row_group: Option<SharedString>,
    on_start_line_comment: Option<&ReviewLineCallback>,
    has_review_comment: bool,
    in_review_draft: bool,
    query_lower: &str,
    active_search_range: Option<&Range<usize>>,
    theme: &JetBrainsDarkTheme,
) -> gpui::Div {
    let is_caret_line = caret_col.is_some();
    let (base_row_bg, word_bg, gutter_accent) = match cell.kind {
        CellKind::Unchanged => (theme.editor_bg, None, None),
        CellKind::Added => (
            theme.diff_added_line,
            Some(theme.diff_added_word),
            Some(theme.diff_added_gutter),
        ),
        CellKind::Deleted => (
            theme.diff_deleted_line,
            Some(theme.diff_deleted_word),
            Some(theme.diff_deleted_gutter),
        ),
        CellKind::Modified => (
            theme.diff_modified_line,
            Some(theme.diff_modified_word),
            Some(theme.diff_modified_gutter),
        ),
        CellKind::Empty => (theme.diff_filler_bg, None, None),
    };
    let row_bg = if is_caret_line && cell.kind == CellKind::Unchanged {
        theme.caret_line_bg
    } else {
        base_row_bg
    };

    let line_no_text = cell.line_no.map(|n| n.to_string()).unwrap_or_default();

    let gutter_bar_color = if in_review_draft {
        theme.border_focus
    } else if has_review_comment {
        theme.border_focus.opacity(0.85)
    } else if is_caret_line {
        theme.border_focus
    } else if is_active_hunk && gutter_accent.is_some() {
        theme.diff_active_hunk_border
    } else {
        gutter_accent.unwrap_or(gpui::transparent_black())
    };

    let syntax_spans = cell
        .line_index
        .and_then(|idx| highlights.get(idx))
        .map(Vec::as_slice)
        .unwrap_or(&[]);

    let search_matches = find_matches_in_line(&cell.text, query_lower);
    let sel_range = line_sel.map(|s| &s.range);
    let extends_eol = line_sel.is_some_and(|s| s.extends_eol);

    let code_pl = if is_right { 8.0 } else { 10.0 };
    let mut code_box = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .whitespace_nowrap()
        .pl(px(code_pl))
        .pr(px(10.0))
        .flex()
        .items_center()
        .text_size(px(font_size))
        .line_height(px(line_height));

    let mut shifted = div()
        .flex()
        .items_center()
        .flex_shrink_0()
        .ml(px(-h_scroll_x.max(0.0)));

    if !cell.text.is_empty() {
        let runs = build_code_runs(
            &cell.text,
            syntax_spans,
            &cell.word_highlights,
            word_bg,
            &search_matches,
            active_search_range,
            sel_range,
            theme,
        );
        shifted = shifted.child(StyledText::new(cell.text.clone()).with_runs(runs));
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

    if let Some(col) = caret_col {
        let line_txt = cell.text.clone();
        let caret_color = theme.code_caret;
        let h_shift = h_scroll_x.max(0.0);
        let caret_canvas = canvas(
            move |_bounds, _window, _cx| (),
            move |bounds, (), window, _cx| {
                let caret_x = if line_txt.is_empty() || col == 0 {
                    px(0.0)
                } else {
                    let c = snap_char_boundary(&line_txt, col);
                    let run = TextRun {
                        len: line_txt.len(),
                        font: code_font(FontWeight::NORMAL, FontStyle::Normal),
                        color: gpui::white(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    };
                    let shaped = window.text_system().shape_line(
                        SharedString::from(line_txt.clone()),
                        px(font_size),
                        &[run],
                        None,
                    );
                    shaped.x_for_index(c)
                };
                let draw_x = bounds.origin.x + px(code_pl) + caret_x - px(h_shift);
                if draw_x + px(2.0) >= bounds.origin.x
                    && draw_x <= bounds.origin.x + bounds.size.width
                {
                    let caret_bounds = Bounds::new(
                        point(draw_x, bounds.origin.y + px(2.0)),
                        size(px(1.8), (bounds.size.height - px(4.0)).max(px(12.0))),
                    );
                    window.paint_quad(fill(caret_bounds, caret_color));
                }
            },
        )
        .absolute()
        .inset_0();
        code_box = code_box.child(caret_canvas);
    }

    let accent_bar = div()
        .w(px(3.0))
        .h_full()
        .flex_shrink_0()
        .bg(gutter_bar_color);

    let mut line_num_col = div()
        .relative()
        .w(px(metrics::LINE_NUMBER_WIDTH - 3.0))
        .h_full()
        .flex_shrink_0()
        .pr(px(8.0))
        .bg(if in_review_draft {
            theme.list_selected.opacity(0.65)
        } else if is_caret_line {
            theme.caret_line_bg
        } else {
            theme.editor_bg
        })
        .flex()
        .items_center()
        .justify_end()
        .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
        .text_size(px((font_size - 1.0).max(10.0)))
        .text_color(if in_review_draft || has_review_comment {
            theme.border_focus
        } else if is_caret_line {
            theme.text_bright
        } else if is_active_hunk {
            theme.line_number_active
        } else {
            theme.line_number
        })
        .child(line_no_text);

    // AI Sparkles hover button in the right-pane line-number gutter to add an inline AI review note
    if is_right
        && let (Some(ln), Some(grp), Some(cb)) = (cell.line_no, row_group, on_start_line_comment)
    {
        let cb_clone = cb.clone();
        let btn_top = ((line_height - 17.0) * 0.5).max(1.0);
        line_num_col = line_num_col.child(
            div()
                .id(SharedString::from(format!("rev-plus-{grp}")))
                .absolute()
                .left(px(2.0))
                .top(px(btn_top))
                .w(px(17.0))
                .h(px(17.0))
                .rounded(px(4.5))
                .bg(theme.button_primary)
                .hover(|s| s.bg(theme.button_primary_hover))
                .opacity(0.0)
                .group_hover(grp, |s| s.opacity(1.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .tooltip(move |_, cx| {
                    cx.new(move |_| {
                        crate::ui_helpers::GittyTooltip::new(
                            format!("Add AI review note on L{ln}"),
                            None,
                        )
                    })
                    .into()
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    cb_clone(ln, window, cx);
                    cx.stop_propagation();
                })
                .child(
                    svg()
                        .data(icons::SPARKLES)
                        .size(px(11.5))
                        .text_color(gpui::white()),
                ),
        );
    }

    let mut row = div()
        .h(px(line_height))
        .w_full()
        .min_w_0()
        .bg(row_bg)
        .flex()
        .items_center()
        .overflow_hidden();

    if is_right {
        // Right pane: [3px accent] [Right Line#] [Optional Blame] [Code]
        row = row
            .child(accent_bar)
            .child(line_num_col.border_r_1().border_color(theme.border));
        if let Some(blame) = blame_el {
            row = row.child(blame);
        }
        row.child(code_box)
    } else {
        // JetBrains-style Left pane: [Code] [Left Line#] [3px accent] — line numbers meet in the center!
        row.child(code_box)
            .child(line_num_col.border_l_1().border_color(theme.border))
            .child(accent_bar)
    }
}

#[allow(clippy::too_many_arguments)]
fn render_unified_list(
    id_prefix: &str,
    loaded: &LoadedDiff,
    font_size: f32,
    line_height: f32,
    active_hunk: Option<usize>,
    scroll_handle: &UniformListScrollHandle,
    layout_cache: DiffPaneLayoutCache,
    blame_enabled: bool,
    blame_lines: Option<Arc<Vec<BlameLine>>>,
    search_query: &str,
    search_hits: &[SearchHit],
    active_search_hit: Option<&SearchHit>,
    review: Option<&DiffReviewProps<'_>>,
    theme: JetBrainsDarkTheme,
    on_expand_fold: IndexCallback,
    on_click_blame_commit: Option<BlameClickCallback>,
    on_code_context_menu: Option<CodeContextMenuCallback>,
) -> AnyElement {
    let diff = loaded.diff.clone();
    let left_hl = loaded.left_highlights.clone();
    let right_hl = loaded.right_highlights.clone();
    let row_line_nos: Vec<Option<usize>> = diff
        .unified_rows
        .iter()
        .map(|r| match r {
            UnifiedRow::Line { new_line_no, .. } => *new_line_no,
            UnifiedRow::Folded { .. } => None,
        })
        .collect();
    let plan = Arc::new(match review {
        Some(rev) => InlineDisplayPlan::build(&row_line_nos, rev.comments, rev.draft, line_height),
        None => InlineDisplayPlan::passthrough(diff.unified_rows.len()),
    });
    let display_count = plan.items.len();
    let query_lower = search_query.trim().to_lowercase();
    let active_hit = active_search_hit.cloned();
    let pfx_owned = id_prefix.to_string();
    let u_blame_bounds = blame_time_bounds(blame_lines.as_deref().map(Vec::as_slice));
    let on_line_comment = review.map(|r| r.on_start_line_comment.clone());
    let plan_list = plan.clone();

    let h_scroll_unified_list = layout_cache.unified_h_scroll_x.clone();
    let list_id = SharedString::from(format!("{id_prefix}-unified-list"));
    let list = uniform_list(list_id, display_count, move |range, _window, _cx| {
        let h_scroll_x = h_scroll_unified_list.get();
        range
            .map(|disp_idx| match plan_list.items[disp_idx] {
                DisplayRowItem::Spacer => div()
                    .h(px(line_height))
                    .w_full()
                    .bg(theme.editor_bg)
                    .into_any_element(),
                DisplayRowItem::Code(row_idx) => {
                let row = &diff.unified_rows[row_idx];
                match row {
                    UnifiedRow::Folded {
                        fold_id,
                        hidden_count,
                    } => {
                        let fid = *fold_id;
                        let expand_cb = on_expand_fold.clone();
                        div()
                            .h(px(line_height))
                            .w_full()
                            .bg(theme.diff_folded_bg)
                            .hover(|s| s.bg(theme.diff_folded_hover))
                            .border_y_1()
                            .border_color(theme.border)
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(11.5))
                            .text_color(theme.text_muted)
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                expand_cb(fid, window, cx);
                            })
                            .child(format!(
                                "⋯  {hidden_count} unchanged lines  (click to expand)  ⋯"
                            ))
                            .into_any_element()
                    }
                    UnifiedRow::Line {
                        old_line_no,
                        new_line_no,
                        old_line_index,
                        new_line_index,
                        text,
                        kind,
                        word_highlights,
                        hunk_id,
                    } => {
                        let is_active = hunk_id.is_some() && *hunk_id == active_hunk;
                        let has_comment = new_line_no
                            .is_some_and(|ln| plan_list.commented_lines.contains(&ln));
                        let in_draft =
                            new_line_no.is_some_and(|ln| plan_list.draft_lines.contains(&ln));
                        let (bg, word_bg, prefix, prefix_fg) = match kind {
                            UnifiedLineKind::Context => {
                                (theme.editor_bg, None, " ", theme.text_muted)
                            }
                            UnifiedLineKind::Added => (
                                theme.diff_added_line,
                                Some(theme.diff_added_word),
                                "+",
                                theme.git_added,
                            ),
                            UnifiedLineKind::Deleted => (
                                theme.diff_deleted_line,
                                Some(theme.diff_deleted_word),
                                "-",
                                theme.error_fg,
                            ),
                        };

                        let syntax_spans = match kind {
                            UnifiedLineKind::Deleted => old_line_index
                                .and_then(|i| left_hl.get(i))
                                .map(Vec::as_slice)
                                .unwrap_or(&[]),
                            _ => new_line_index
                                .and_then(|i| right_hl.get(i))
                                .map(Vec::as_slice)
                                .unwrap_or(&[]),
                        };

                        let search_matches = find_matches_in_line(text, &query_lower);
                        let active_range = active_hit
                            .as_ref()
                            .filter(|h| h.row_index == row_idx)
                            .map(|h| &h.range);

                        let runs = build_code_runs(
                            text,
                            syntax_spans,
                            word_highlights,
                            word_bg,
                            &search_matches,
                            active_range,
                            None,
                            &theme,
                        );

                        let row_group: Option<SharedString> =
                            if new_line_no.is_some() && on_line_comment.is_some() {
                                Some(SharedString::from(format!("{pfx_owned}-urow-{row_idx}")))
                            } else {
                                None
                            };

                        let mut new_num_col = div()
                            .relative()
                            .w(px(42.0))
                            .h_full()
                            .flex_shrink_0()
                            .pr(px(6.0))
                            .border_r_1()
                            .border_color(theme.border)
                            .bg(if in_draft {
                                theme.list_selected.opacity(0.65)
                            } else {
                                theme.editor_bg
                            })
                            .flex()
                            .items_center()
                            .justify_end()
                            .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                            .text_size(px((font_size - 1.0).max(10.0)))
                            .text_color(if has_comment || in_draft {
                                theme.border_focus
                            } else if is_active {
                                theme.line_number_active
                            } else {
                                theme.line_number
                            })
                            .child(new_line_no.map(|n| n.to_string()).unwrap_or_default());

                        if let (Some(ln), Some(grp), Some(cb)) =
                            (*new_line_no, row_group.clone(), on_line_comment.as_ref())
                        {
                            let cb_clone = cb.clone();
                            let btn_top = ((line_height - 16.0) * 0.5).max(1.0);
                            new_num_col = new_num_col.child(
                                div()
                                    .id(SharedString::from(format!("urev-plus-{grp}")))
                                    .absolute()
                                    .left(px(2.0))
                                    .top(px(btn_top))
                                    .w(px(16.0))
                                    .h(px(16.0))
                                    .rounded(px(4.0))
                                    .bg(theme.button_primary)
                                    .hover(|s| s.bg(theme.button_primary_hover))
                                    .opacity(0.0)
                                    .group_hover(grp, |s| s.opacity(1.0))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        cb_clone(ln, window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        svg()
                                            .data(icons::SPARKLES)
                                            .size(px(11.5))
                                            .text_color(gpui::white()),
                                    ),
                            );
                        }

                        let mut urow = div()
                            .h(px(line_height))
                            .w_full()
                            .bg(bg)
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .child(
                                div()
                                    .w(px(42.0))
                                    .h_full()
                                    .flex_shrink_0()
                                    .pr(px(6.0))
                                    .bg(theme.editor_bg)
                                    .flex()
                                    .items_center()
                                    .justify_end()
                                    .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                                    .text_size(px((font_size - 1.0).max(10.0)))
                                    .text_color(if is_active {
                                        theme.line_number_active
                                    } else {
                                        theme.line_number
                                    })
                                    .child(old_line_no.map(|n| n.to_string()).unwrap_or_default()),
                            )
                            .child(new_num_col);

                        if blame_enabled {
                            urow = urow.child(render_blame_gutter_cell(
                                &pfx_owned,
                                row_idx,
                                *new_line_index,
                                line_height,
                                false,
                                blame_lines.as_deref().map(Vec::as_slice),
                                u_blame_bounds,
                                on_click_blame_commit.as_ref(),
                                &theme,
                            ));
                        }

                        let urow = urow
                            .child(
                                div()
                                    .w(px(18.0))
                                    .flex_shrink_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font(code_font(FontWeight::BOLD, FontStyle::Normal))
                                    .text_size(px(font_size))
                                    .text_color(prefix_fg)
                                    .child(prefix),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .pr(px(8.0))
                                    .text_size(px(font_size))
                                    .line_height(px(line_height))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .ml(px(-h_scroll_x.max(0.0)))
                                            .child(StyledText::new(text.clone()).with_runs(runs)),
                                    ),
                            );

                        let urow = if let (Some(ln), Some(ctx_cb)) =
                            ((*new_line_no).or(*old_line_no), on_code_context_menu.clone())
                        {
                            urow.on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                                ctx_cb(ln, ev.position, window, cx);
                                cx.stop_propagation();
                            })
                        } else {
                            urow
                        };

                        if let Some(grp) = row_group {
                            urow.id(grp.clone()).group(grp).into_any_element()
                        } else {
                            urow.into_any_element()
                        }
                    }
                }
                }
            })
            .collect()
    })
    .track_scroll(scroll_handle)
    .size_full();

    let scroll_y_now = read_scroll_y(scroll_handle);
    let unified_rect_paint = layout_cache.unified_rect.clone();
    let h_scroll_unified_ev = layout_cache.unified_h_scroll_x.clone();
    let unified_axis_lock = layout_cache.unified_scroll_axis.clone();
    let unified_inset = metrics::LINE_NUMBER_WIDTH * 2.0
        + if blame_enabled { BLAME_GUTTER_WIDTH } else { 0.0 }
        + 26.0;
    let max_line_cols = loaded.max_line_cols;
    let unified_max_h_now = max_h_scroll_px(
        max_line_cols,
        font_size,
        layout_cache.unified_rect.get().width.max(320.0),
        unified_inset,
    );
    if layout_cache.unified_h_scroll_x.get() > unified_max_h_now {
        layout_cache.unified_h_scroll_x.set(unified_max_h_now);
    }
    let unified_bounds_tracker = canvas(
        move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            unified_rect_paint.set(PaneRect::from_bounds(bounds));
            register_pane_h_scroll_capture(
                window,
                hitbox,
                HScrollCaptureSpec {
                    pane_width: f32::from(bounds.size.width).max(320.0),
                    max_line_cols,
                    font_size,
                    line_height,
                    left_inset: unified_inset,
                },
                h_scroll_unified_ev.clone(),
                unified_axis_lock.clone(),
            );
        },
    )
    .absolute()
    .inset_0();
    let mut list_wrap = div()
        .relative()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .child(unified_bounds_tracker)
        .child(list);

    if let Some(h_bar) = render_h_scroll_indicator(
        layout_cache.unified_h_scroll_x.clone(),
        layout_cache.unified_h_dragging.clone(),
        unified_max_h_now,
        unified_inset,
        &theme,
    ) {
        list_wrap = list_wrap.child(h_bar);
    }

    if let Some(rev) = review {
        let sh_card = scroll_handle.clone();
        let on_card_scroll: CardScrollCallback =
            Rc::new(move |ev: &ScrollEvent, window: &mut Window, _cx: &mut App| {
                let delta_y: f32 = ev.delta.pixel_delta(px(line_height)).y.into();
                let next_y = read_scroll_y(&sh_card) + delta_y;
                set_scroll_y(&sh_card, next_y);
                window.refresh();
            });
        for (card_idx, card) in plan.cards.iter().enumerate() {
            let top_y = card.display_row_start as f32 * line_height + scroll_y_now;
            let card_h = card.slot_count as f32 * line_height;
            if top_y + card_h < -80.0 || top_y > 2400.0 {
                continue;
            }
            list_wrap = list_wrap.child(render_positioned_review_card(
                id_prefix,
                card_idx,
                top_y,
                card_h,
                &card.kind,
                rev,
                on_card_scroll.clone(),
                &theme,
            ));
        }
    }

    let mut container = div().flex_1().min_h_0().w_full().flex().flex_col();
    if let Some(rev) = review
        && (!plan.file_level_comments.is_empty() || plan.file_level_draft.is_some())
    {
        container = container.child(render_file_level_review_strip(
            id_prefix,
            &plan.file_level_comments,
            plan.file_level_draft.as_ref(),
            rev,
            &theme,
        ));
    }
    let overview_gutter = render_unified_overview_gutter(
        id_prefix,
        &loaded.hunks_arc,
        &plan,
        search_hits,
        display_count,
        line_height,
        scroll_handle,
        &theme,
    );

    container
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .child(list_wrap)
                .child(overview_gutter),
        )
        .into_any_element()
}

const OVERVIEW_GUTTER_WIDTH: f32 = 10.0;

pub(crate) fn max_h_scroll_px(
    max_line_cols: usize,
    font_size: f32,
    pane_width: f32,
    left_inset: f32,
) -> f32 {
    if max_line_cols == 0 {
        return 0.0;
    }
    let est_content_w = max_line_cols as f32 * font_size * 0.62 + 48.0;
    let avail_w = (pane_width - left_inset).max(120.0);
    (est_content_w - avail_w).max(0.0)
}

fn apply_h_scroll_delta(cur: f32, raw_dx: f32, max_h: f32) -> f32 {
    if max_h <= 0.0 {
        return 0.0;
    }
    (cur - raw_dx).clamp(0.0, max_h)
}

fn classify_scroll_axis(
    lock: &mut ScrollAxisLock,
    dx: f32,
    dy: f32,
    shift_held: bool,
    touch_phase: TouchPhase,
    now: std::time::Instant,
) -> Option<ScrollAxis> {
    const GESTURE_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(160);

    if shift_held {
        lock.axis = Some(ScrollAxis::Horizontal);
        lock.last_event = Some(now);
        return Some(ScrollAxis::Horizontal);
    }

    let timed_out = lock
        .last_event
        .is_none_or(|prev| now.duration_since(prev) >= GESTURE_TIMEOUT);
    if touch_phase == TouchPhase::Started || timed_out {
        lock.axis = None;
    }

    let ax = dx.abs();
    let ay = dy.abs();
    if ax <= 0.05 && ay <= 0.05 {
        if matches!(touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
            lock.last_event = Some(now);
        }
        return lock.axis;
    }

    if lock.axis.is_none() {
        lock.axis = if ax > ay * 1.15 {
            Some(ScrollAxis::Horizontal)
        } else {
            Some(ScrollAxis::Vertical)
        };
    }
    lock.last_event = Some(now);
    lock.axis
}

pub(crate) struct HScrollCaptureSpec {
    pub(crate) pane_width: f32,
    pub(crate) max_line_cols: usize,
    pub(crate) font_size: f32,
    pub(crate) line_height: f32,
    pub(crate) left_inset: f32,
}

pub(crate) fn register_pane_h_scroll_capture(
    window: &mut Window,
    hitbox: Hitbox,
    spec: HScrollCaptureSpec,
    h_scroll: Rc<Cell<f32>>,
    axis_lock: Rc<Cell<ScrollAxisLock>>,
) {
    let max_h = max_h_scroll_px(
        spec.max_line_cols,
        spec.font_size,
        spec.pane_width.max(240.0),
        spec.left_inset,
    );
    window.on_mouse_event(move |ev: &ScrollEvent, phase, window, cx| {
        if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
            return;
        }
        let delta = ev.delta.pixel_delta(px(spec.line_height));
        let dx: f32 = delta.x.into();
        let dy: f32 = delta.y.into();
        let mut lock = axis_lock.get();
        let axis = classify_scroll_axis(
            &mut lock,
            dx,
            dy,
            ev.modifiers.shift,
            ev.touch_phase,
            std::time::Instant::now(),
        );
        axis_lock.set(lock);

        if axis == Some(ScrollAxis::Horizontal) {
            let raw_dx = if ev.modifiers.shift && dx.abs() < 0.01 {
                dy
            } else {
                dx
            };
            if raw_dx.abs() > 0.01 {
                let cur = h_scroll.get();
                let next = apply_h_scroll_delta(cur, raw_dx, max_h);
                if (next - cur).abs() > 0.1 {
                    h_scroll.set(next);
                    window.refresh();
                }
            }
            // Block horizontal gestures (and Shift+Wheel) before uniform_list runs in Bubble
            // so stray diagonal `dy` never causes vertical jitter or opposite-pane scrolling.
            cx.stop_propagation();
        }
    });
}

pub(crate) fn render_h_scroll_indicator(
    h_scroll: Rc<Cell<f32>>,
    dragging: Rc<Cell<bool>>,
    max_h: f32,
    left_inset: f32,
    theme: &JetBrainsDarkTheme,
) -> Option<AnyElement> {
    if max_h <= 4.0 {
        return None;
    }
    let h_scroll_x = h_scroll.get().clamp(0.0, max_h);
    let is_dragging = dragging.get();
    let ratio = (h_scroll_x / max_h).clamp(0.0, 1.0);
    let idle_color = if h_scroll_x > 0.5 {
        theme.text_muted.opacity(0.45)
    } else {
        theme.text_muted.opacity(0.22)
    };
    let active_color = theme.text_muted.opacity(0.72);

    Some(
        div()
            .absolute()
            .left(px(left_inset))
            .right(px(8.0))
            .bottom(px(0.0))
            .h(px(10.0))
            .cursor(CursorStyle::PointingHand)
            .child(
                canvas(
                    move |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, _cx| {
                        let track_left = f32::from(bounds.origin.x);
                        let track_w = f32::from(bounds.size.width).max(40.0);
                        let thumb_w =
                            (track_w * (track_w / (track_w + max_h))).clamp(28.0, track_w);
                        let travel = (track_w - thumb_w).max(0.0);
                        let hovered = hitbox.is_hovered(window) || is_dragging;
                        let bar_h = if hovered { 4.5 } else { 3.0 };
                        let x = track_left + ratio * travel;
                        let y =
                            f32::from(bounds.origin.y) + f32::from(bounds.size.height) - bar_h - 2.0;
                        window.paint_quad(fill(
                            Bounds::new(point(px(x), px(y)), size(px(thumb_w), px(bar_h))),
                            if hovered { active_color } else { idle_color },
                        ));

                        let jump_to = move |mouse_x: Pixels, h_cell: &Cell<f32>| {
                            if travel <= 0.5 {
                                h_cell.set(0.0);
                                return;
                            }
                            let centered = f32::from(mouse_x) - track_left - thumb_w * 0.5;
                            let next = ((centered / travel).clamp(0.0, 1.0)) * max_h;
                            h_cell.set(next);
                        };

                        let h_down = h_scroll.clone();
                        let d_down = dragging.clone();
                        let hb_down = hitbox.clone();
                        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble
                                && ev.button == MouseButton::Left
                                && hb_down.is_hovered(window)
                            {
                                d_down.set(true);
                                jump_to(ev.position.x, &h_down);
                                window.refresh();
                                cx.stop_propagation();
                            }
                        });

                        let h_move = h_scroll.clone();
                        let d_move = dragging.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, _cx| {
                            if phase == DispatchPhase::Bubble && d_move.get() {
                                jump_to(ev.position.x, &h_move);
                                window.refresh();
                            }
                        });

                        let d_up = dragging.clone();
                        window.on_mouse_event(move |_ev: &MouseUpEvent, phase, window, _cx| {
                            if phase == DispatchPhase::Bubble && d_up.get() {
                                d_up.set(false);
                                window.refresh();
                            }
                        });
                    },
                )
                .size_full(),
            )
            .into_any_element(),
    )
}

fn overview_ratio_to_scroll_y(
    click_y: f32,
    track_top: f32,
    track_h: f32,
    total_rows: usize,
    line_height: f32,
    max_scroll_y: f32,
) -> f32 {
    if track_h <= 1.0 || total_rows == 0 || max_scroll_y <= 0.0 {
        return 0.0;
    }
    let ratio = ((click_y - track_top) / track_h).clamp(0.0, 1.0);
    let total_content_h = total_rows as f32 * line_height;
    let target_center = ratio * total_content_h;
    let target_top = (target_center - track_h * 0.5).clamp(0.0, max_scroll_y);
    -target_top
}

#[derive(Clone, Copy)]
struct OverviewTick {
    start_row: f32,
    end_row: f32,
    color: gpui::Hsla,
}

type OverviewJumpCallback = Rc<dyn Fn(f32, &mut Window)>;

#[allow(clippy::too_many_arguments)]
fn render_sbs_overview_gutter(
    id_prefix: &str,
    hunks: &[DiffHunk],
    right_plan: &Arc<InlineDisplayPlan>,
    search_hits: &[SearchHit],
    total_rows: usize,
    line_height: f32,
    left_scroll: &UniformListScrollHandle,
    right_scroll: &UniformListScrollHandle,
    diff: &Arc<FileDiff>,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let mut ticks = Vec::with_capacity(hunks.len() + search_hits.len().min(128));
    for h in hunks {
        let color = match h.kind {
            HunkKind::Added => theme.diff_added_gutter,
            HunkKind::Deleted => theme.diff_deleted_gutter,
            HunkKind::Modified => theme.diff_modified_gutter,
        };
        let start_row = right_plan.map_orig_boundary_to_display(h.right_side_rows.start);
        let end_row = if h.right_side_rows.end > h.right_side_rows.start {
            right_plan.map_orig_boundary_to_display(h.right_side_rows.end - 1) + 1.0
        } else {
            start_row + 1.0
        };
        ticks.push(OverviewTick {
            start_row,
            end_row,
            color,
        });
    }
    for hit in search_hits.iter().take(128) {
        let r = if hit.is_right {
            right_plan.map_orig_boundary_to_display(hit.row_index)
        } else {
            hit.row_index as f32
        };
        ticks.push(OverviewTick {
            start_row: r,
            end_row: r + 1.0,
            color: theme.search_match_bg,
        });
    }

    let ls = left_scroll.clone();
    let rs = right_scroll.clone();
    let d = diff.clone();
    let p = right_plan.clone();
    let on_jump: OverviewJumpCallback = Rc::new(move |next_y: f32, window: &mut Window| {
        set_scroll_y(&rs, next_y);
        sync_opposite_scroll(&rs, &ls, &d, &p, line_height, false);
        window.refresh();
    });

    render_overview_strip(
        SharedString::from(format!("{id_prefix}-sbs-overview")),
        ticks,
        total_rows,
        line_height,
        right_scroll,
        on_jump,
        theme,
    )
}

#[allow(clippy::too_many_arguments)]
fn render_unified_overview_gutter(
    id_prefix: &str,
    hunks: &[DiffHunk],
    plan: &Arc<InlineDisplayPlan>,
    search_hits: &[SearchHit],
    total_rows: usize,
    line_height: f32,
    scroll_handle: &UniformListScrollHandle,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let mut ticks = Vec::with_capacity(hunks.len() + search_hits.len().min(128));
    for h in hunks {
        let color = match h.kind {
            HunkKind::Added => theme.diff_added_gutter,
            HunkKind::Deleted => theme.diff_deleted_gutter,
            HunkKind::Modified => theme.diff_modified_gutter,
        };
        let span = (h.old_lines.len() + h.new_lines.len()).max(1);
        let start_row = plan.map_orig_boundary_to_display(h.unified_row_start);
        let end_row = plan.map_orig_boundary_to_display(h.unified_row_start + span - 1) + 1.0;
        ticks.push(OverviewTick {
            start_row,
            end_row,
            color,
        });
    }
    for hit in search_hits.iter().take(128) {
        let r = plan.map_orig_boundary_to_display(hit.row_index);
        ticks.push(OverviewTick {
            start_row: r,
            end_row: r + 1.0,
            color: theme.search_match_bg,
        });
    }

    let sh = scroll_handle.clone();
    let on_jump: OverviewJumpCallback = Rc::new(move |next_y: f32, window: &mut Window| {
        set_scroll_y(&sh, next_y);
        window.refresh();
    });

    render_overview_strip(
        SharedString::from(format!("{id_prefix}-uni-overview")),
        ticks,
        total_rows,
        line_height,
        scroll_handle,
        on_jump,
        theme,
    )
}

fn render_overview_strip(
    id: SharedString,
    ticks: Vec<OverviewTick>,
    total_rows: usize,
    line_height: f32,
    scroll_handle: &UniformListScrollHandle,
    on_jump: OverviewJumpCallback,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let track_rect = Rc::new(Cell::new(PaneRect::default()));
    let dragging = Rc::new(Cell::new(false));
    let track_paint = track_rect.clone();
    let sh_paint = scroll_handle.clone();
    let thumb_color = theme.text_muted.opacity(0.28);

    let overview_canvas = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), window, _cx| {
            track_paint.set(PaneRect::from_bounds(bounds));
            let h = f32::from(bounds.size.height);
            let w = f32::from(bounds.size.width);
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            if h <= 4.0 || total_rows == 0 {
                return;
            }
            let total_f = total_rows as f32;

            // 1. Paint subtle viewport thumb when content overflows vertically
            let max_y = read_max_scroll_y(&sh_paint).max(0.0);
            if max_y > 1.0 {
                let content_h = (total_f * line_height).max(h);
                let visible_frac = (h / content_h).clamp(0.0, 1.0);
                let thumb_h = (h * visible_frac).clamp(20.0, h);
                let scroll_frac = (-read_scroll_y(&sh_paint) / max_y).clamp(0.0, 1.0);
                let thumb_y = oy + scroll_frac * (h - thumb_h);
                window.paint_quad(fill(
                    Bounds::new(point(px(ox + 1.0), px(thumb_y)), size(px((w - 2.0).max(2.0)), px(thumb_h))),
                    thumb_color,
                ));
            }

            // 2. Paint crisp hunk & search ticks
            let tick_w = (w - 3.0).max(3.0);
            let tick_x = ox + (w - tick_w) * 0.5;
            for tick in &ticks {
                let y0 = oy + (tick.start_row / total_f).clamp(0.0, 1.0) * h;
                let y1 = oy + (tick.end_row / total_f).clamp(0.0, 1.0) * h;
                let th = (y1 - y0).max(2.5).min(h - (y0 - oy));
                if th > 0.0 {
                    window.paint_quad(fill(
                        Bounds::new(point(px(tick_x), px(y0)), size(px(tick_w), px(th))),
                        tick.color.opacity(0.85),
                    ));
                }
            }
        },
    )
    .size_full();

    let tr_down = track_rect.clone();
    let dr_down = dragging.clone();
    let sh_down = scroll_handle.clone();
    let jump_down = on_jump.clone();

    let tr_move = track_rect;
    let dr_move = dragging.clone();
    let sh_move = scroll_handle.clone();
    let jump_move = on_jump;

    let dr_up = dragging;

    div()
        .id(id)
        .w(px(OVERVIEW_GUTTER_WIDTH))
        .h_full()
        .flex_shrink_0()
        .bg(theme.editor_bg)
        .border_l_1()
        .border_color(theme.border.opacity(0.55))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
            dr_down.set(true);
            let r = tr_down.get();
            let max_y = read_max_scroll_y(&sh_down).max(0.0);
            let next_y = overview_ratio_to_scroll_y(
                f32::from(ev.position.y),
                r.y,
                r.height,
                total_rows,
                line_height,
                max_y,
            );
            jump_down(next_y, window);
            cx.stop_propagation();
        })
        .on_mouse_move(move |ev: &MouseMoveEvent, window, _cx| {
            if !dr_move.get() {
                return;
            }
            if !ev.dragging() {
                dr_move.set(false);
                return;
            }
            let r = tr_move.get();
            let max_y = read_max_scroll_y(&sh_move).max(0.0);
            let next_y = overview_ratio_to_scroll_y(
                f32::from(ev.position.y),
                r.y,
                r.height,
                total_rows,
                line_height,
                max_y,
            );
            jump_move(next_y, window);
        })
        .on_mouse_up(MouseButton::Left, move |_: &MouseUpEvent, _window, _cx| {
            dr_up.set(false);
        })
        .child(overview_canvas)
        .into_any_element()
}

fn render_file_level_review_strip(
    id_prefix: &str,
    comments: &[ReviewComment],
    draft: Option<&ReviewDraft>,
    review: &DiffReviewProps<'_>,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let mut strip = div()
        .w_full()
        .flex_shrink_0()
        .bg(theme.panel_bg)
        .border_b_1()
        .border_color(theme.border)
        .px(px(12.0))
        .py(px(6.0))
        .flex()
        .flex_col()
        .gap(px(6.0));

    for (idx, c) in comments.iter().enumerate() {
        strip = strip.child(render_saved_review_card_inner(
            &format!("{id_prefix}-frev-{idx}"),
            c,
            review,
            theme,
        ));
    }
    if let Some(d) = draft {
        strip = strip.child(render_review_composer_inner(
            &format!("{id_prefix}-frev-draft"),
            d,
            review,
            theme,
        ));
    }
    strip.into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_positioned_review_card(
    id_prefix: &str,
    card_idx: usize,
    top_y: f32,
    card_h: f32,
    kind: &PositionedCardKind,
    review: &DiffReviewProps<'_>,
    on_scroll_forward: CardScrollCallback,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let inner = match kind {
        PositionedCardKind::Saved(c) => render_saved_review_card_inner(
            &format!("{id_prefix}-irev-{card_idx}"),
            c,
            review,
            theme,
        ),
        PositionedCardKind::Draft(d) => render_review_composer_inner(
            &format!("{id_prefix}-idraft-{card_idx}"),
            d,
            review,
            theme,
        ),
    };

    div()
        .absolute()
        .left(px(0.0))
        .right(px(0.0))
        .top(px(top_y))
        .h(px(card_h))
        .pl(px(metrics::LINE_NUMBER_WIDTH + 8.0))
        .pr(px(16.0))
        .py(px(4.0))
        .flex()
        .items_center()
        .on_mouse_down(MouseButton::Left, |_, _, cx| {
            cx.stop_propagation();
        })
        .on_scroll(move |ev: &ScrollEvent, window, cx| {
            on_scroll_forward(ev, window, cx);
            cx.stop_propagation();
        })
        .child(inner)
        .into_any_element()
}

fn render_saved_review_card_inner(
    id_base: &str,
    comment: &ReviewComment,
    review: &DiffReviewProps<'_>,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let is_resolved = comment.status == ReviewStatus::Resolved;
    let is_updated = comment.status == ReviewStatus::Updated;
    let anchor_label = comment.anchor.short_label();

    // Auto-collapsed sleek 1-line confirmation bar when AI has modified the anchored lines
    if comment.is_collapsed_bar() {
        let expand_cb = review.on_toggle_expand.clone();
        let dismiss_cb = review.on_delete_comment.clone();
        let id_exp = comment.id.clone();
        let id_dis = comment.id.clone();
        let preview = comment.body.lines().next().unwrap_or("").to_string();

        return div()
            .id(SharedString::from(format!("{id_base}-updated-bar")))
            .w_full()
            .max_w(px(500.0))
            .h(px(30.0))
            .rounded(px(7.0))
            .bg(if theme.is_dark {
                gpui::rgb(0x162d23)
            } else {
                gpui::rgb(0xe8f8ee)
            })
            .border_1()
            .border_color(theme.git_added.opacity(0.60))
            .shadow_sm()
            .pl(px(5.0))
            .flex()
            .items_center()
            .child(
                div()
                    .w(px(3.0))
                    .h(px(16.0))
                    .rounded_full()
                    .flex_shrink_0()
                    .bg(theme.git_added),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(
                                svg()
                                    .data(icons::SPARKLES)
                                    .size(px(12.0))
                                    .flex_shrink_0()
                                    .text_color(theme.git_added),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .font(code_font(FontWeight::MEDIUM, FontStyle::Normal))
                                    .text_size(px(11.0))
                                    .text_color(theme.text_secondary)
                                    .child(anchor_label),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(5.5))
                                    .py(px(1.0))
                                    .rounded(px(4.0))
                                    .bg(theme.git_added.opacity(0.18))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.git_added)
                                    .child("Updated"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .text_color(theme.text_secondary)
                                    .child(preview),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_base}-expand")))
                                    .h(px(20.0))
                                    .px(px(6.0))
                                    .rounded(px(4.5))
                                    .hover(|s| s.bg(theme.button_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_secondary)
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        expand_cb(id_exp.clone(), window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child("Expand"),
                            )
                            .child(
                                div()
                                    .id(SharedString::from(format!("{id_base}-dismiss")))
                                    .h(px(20.0))
                                    .px(px(6.0))
                                    .rounded(px(4.5))
                                    .bg(theme.git_added.opacity(0.16))
                                    .hover(|s| s.bg(theme.git_added.opacity(0.28)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.git_added)
                                    .tooltip(|_, cx| {
                                        cx.new(|_| {
                                            crate::ui_helpers::GittyTooltip::new(
                                                "Confirm fix & dismiss note",
                                                None,
                                            )
                                        })
                                        .into()
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        dismiss_cb(id_dis.clone(), window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(
                                        svg()
                                            .data(icons::CHECK)
                                            .size(px(11.0))
                                            .text_color(theme.git_added),
                                    )
                                    .child("Dismiss"),
                            ),
                    ),
            )
            .into_any_element();
    }

    let (accent, badge_bg, badge_fg) = match comment.status {
        ReviewStatus::Pending => (
            theme.border_focus,
            theme.border_focus.opacity(0.15),
            theme.border_focus,
        ),
        ReviewStatus::Copied => (
            theme.text_muted,
            theme.surface_elevated,
            theme.text_secondary,
        ),
        ReviewStatus::Updated | ReviewStatus::Resolved => (
            theme.git_added,
            theme.git_added.opacity(0.15),
            theme.git_added,
        ),
    };

    let edit_cb = review.on_edit_comment.clone();
    let expand_cb = review.on_toggle_expand.clone();
    let resolve_cb = review.on_toggle_resolve.clone();
    let delete_cb = review.on_delete_comment.clone();
    let id_edit = comment.id.clone();
    let id_col = comment.id.clone();
    let id_res = comment.id.clone();
    let id_del = comment.id.clone();

    let (card_bg, card_border) = match comment.status {
        ReviewStatus::Pending => {
            if theme.is_dark {
                (gpui::rgb(0x1c2538).into(), theme.border_focus.opacity(0.62))
            } else {
                (gpui::rgb(0xf2f7ff).into(), gpui::rgb(0x9bc0fa).into())
            }
        }
        ReviewStatus::Copied => {
            if theme.is_dark {
                (gpui::rgb(0x1d212d).into(), theme.border_strong)
            } else {
                (gpui::rgb(0xf4f6fa).into(), theme.border_strong)
            }
        }
        ReviewStatus::Updated => {
            if theme.is_dark {
                (gpui::rgb(0x162d23).into(), theme.git_added.opacity(0.60))
            } else {
                (gpui::rgb(0xe8f8ee).into(), theme.git_added.opacity(0.55))
            }
        }
        ReviewStatus::Resolved => (theme.panel_bg.opacity(0.75), theme.border),
    };

    div()
        .w_full()
        .max_w(px(500.0))
        .rounded(px(8.0))
        .bg(card_bg)
        .border_1()
        .border_color(card_border)
        .shadow_sm()
        .pl(px(5.0))
        .flex()
        .items_stretch()
        .child(
            div()
                .w(px(3.0))
                .my(px(6.0))
                .rounded_full()
                .flex_shrink_0()
                .bg(accent),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(10.0))
                .py(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .w_full()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .child(
                                    svg()
                                        .data(icons::SPARKLES)
                                        .size(px(12.5))
                                        .text_color(accent),
                                )
                                .child(
                                    div()
                                        .font(code_font(FontWeight::MEDIUM, FontStyle::Normal))
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child(anchor_label),
                                )
                                .child(
                                    div()
                                        .px(px(5.5))
                                        .py(px(1.0))
                                        .rounded(px(4.0))
                                        .bg(badge_bg)
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(badge_fg)
                                        .child(comment.status.label()),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(2.0))
                                .when(is_updated, |el| {
                                    el.child(
                                        div()
                                            .id(SharedString::from(format!("{id_base}-collapse")))
                                            .h(px(20.0))
                                            .px(px(5.0))
                                            .rounded(px(4.5))
                                            .hover(|s| s.bg(theme.button_hover))
                                            .cursor_pointer()
                                            .flex()
                                            .items_center()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                                expand_cb(id_col.clone(), window, cx);
                                                cx.stop_propagation();
                                            })
                                            .child("Collapse"),
                                    )
                                })
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{id_base}-edit")))
                                        .w(px(22.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(|_, cx| {
                                            cx.new(|_| {
                                                crate::ui_helpers::GittyTooltip::new(
                                                    "Edit Note",
                                                    None,
                                                )
                                            })
                                            .into()
                                        })
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            edit_cb(id_edit.clone(), window, cx);
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            svg()
                                                .data(icons::EDIT)
                                                .size(px(12.5))
                                                .text_color(theme.text_secondary),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{id_base}-res")))
                                        .w(px(22.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(move |_, cx| {
                                            let lbl = if is_updated {
                                                "Confirm fix & dismiss"
                                            } else if is_resolved {
                                                "Reopen Note"
                                            } else {
                                                "Mark Resolved"
                                            };
                                            cx.new(move |_| {
                                                crate::ui_helpers::GittyTooltip::new(lbl, None)
                                            })
                                            .into()
                                        })
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            resolve_cb(id_res.clone(), window, cx);
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            svg()
                                                .data(icons::CHECK)
                                                .size(px(12.5))
                                                .text_color(if is_resolved || is_updated {
                                                    theme.git_added
                                                } else {
                                                    theme.text_secondary
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .id(SharedString::from(format!("{id_base}-del")))
                                        .w(px(22.0))
                                        .h(px(20.0))
                                        .rounded(px(5.0))
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .tooltip(|_, cx| {
                                            cx.new(|_| {
                                                crate::ui_helpers::GittyTooltip::new(
                                                    "Delete Note",
                                                    None,
                                                )
                                            })
                                            .into()
                                        })
                                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                            delete_cb(id_del.clone(), window, cx);
                                            cx.stop_propagation();
                                        })
                                        .child(
                                            svg()
                                                .data(icons::TRASH)
                                                .size(px(12.5))
                                                .text_color(theme.text_secondary),
                                        ),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .text_size(px(12.5))
                        .line_height(px(18.0))
                        .text_color(if is_resolved {
                            theme.text_muted
                        } else if comment.status == ReviewStatus::Pending {
                            theme.text_bright
                        } else {
                            theme.text_primary
                        })
                        .child(comment.body.clone()),
                ),
        )
        .into_any_element()
}

fn render_review_composer_inner(
    id_base: &str,
    draft: &ReviewDraft,
    review: &DiffReviewProps<'_>,
    theme: &JetBrainsDarkTheme,
) -> AnyElement {
    let on_save = review.on_save_draft.clone();
    let on_cancel = review.on_cancel_draft.clone();
    let on_cancel_x = review.on_cancel_draft.clone();
    let title = if draft.editing_id.is_some() {
        format!("Edit AI review note · {}", draft.anchor.short_label())
    } else {
        format!("AI review note · {}", draft.anchor.short_label())
    };
    let save_hint = if cfg!(target_os = "macos") {
        "⌘↵ Save · Esc Cancel"
    } else {
        "Ctrl+↵ Save · Esc Cancel"
    };

    div()
        .w_full()
        .max_w(px(480.0))
        .rounded(px(8.0))
        .bg(if theme.is_dark {
            gpui::rgb(0x1e283d)
        } else {
            gpui::rgb(0xf2f7ff)
        })
        .border_1()
        .border_color(theme.border_focus)
        .shadow_md()
        .px(px(10.0))
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap(px(7.0))
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            svg()
                                .data(icons::SPARKLES)
                                .size(px(13.0))
                                .text_color(theme.border_focus),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_bright)
                                .child(title),
                        ),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("{id_base}-close")))
                        .w(px(20.0))
                        .h(px(20.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(theme.button_hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            on_cancel_x(window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            svg()
                                .data(icons::CLOSE)
                                .size(px(11.5))
                                .text_color(theme.text_muted),
                        ),
                ),
        )
        .child(
            div()
                .w_full()
                .rounded(px(6.0))
                .bg(theme.input_bg)
                .border_1()
                .border_color(theme.border_strong)
                .overflow_hidden()
                .child(review.input.clone()),
        )
        .child(
            div()
                .w_full()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(save_hint),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_base}-cancel")))
                                .h(px(24.0))
                                .px(px(9.0))
                                .rounded(px(6.0))
                                .bg(theme.button_bg)
                                .border_1()
                                .border_color(theme.border_strong)
                                .hover(|s| s.bg(theme.button_hover))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(11.5))
                                .text_color(theme.text_secondary)
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    on_cancel(window, cx);
                                    cx.stop_propagation();
                                })
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("{id_base}-save")))
                                .h(px(24.0))
                                .px(px(10.0))
                                .rounded(px(6.0))
                                .bg(theme.button_primary)
                                .hover(|s| s.bg(theme.button_primary_hover))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(gpui::white())
                                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                    on_save(window, cx);
                                    cx.stop_propagation();
                                })
                                .child("Save"),
                        ),
                ),
        )
        .into_any_element()
}

/// Compute all search hits across the currently loaded diff (Side-by-Side continuous panes or Unified).
pub fn compute_search_hits(diff: &FileDiff, mode: DiffViewMode, query: &str) -> Vec<SearchHit> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    match mode {
        DiffViewMode::SideBySide => {
            for (row_idx, row) in diff.left_rows.iter().enumerate() {
                if let SideRow::Line { cell, .. } = row {
                    for range in find_matches_in_line(&cell.text, &q) {
                        hits.push(SearchHit {
                            row_index: row_idx,
                            is_right: false,
                            range,
                        });
                    }
                }
            }
            for (row_idx, row) in diff.right_rows.iter().enumerate() {
                if let SideRow::Line { cell, .. } = row {
                    for range in find_matches_in_line(&cell.text, &q) {
                        hits.push(SearchHit {
                            row_index: row_idx,
                            is_right: true,
                            range,
                        });
                    }
                }
            }
        }
        DiffViewMode::Unified => {
            for (row_idx, row) in diff.unified_rows.iter().enumerate() {
                if let UnifiedRow::Line { text, .. } = row {
                    for range in find_matches_in_line(text, &q) {
                        hits.push(SearchHit {
                            row_index: row_idx,
                            is_right: true,
                            range,
                        });
                    }
                }
            }
        }
    }
    hits
}

/// Side-by-side raster image diff viewer with dark transparency checkerboard,
/// pixel dimensions, and human-readable file size comparison.
fn render_image_diff_pane(
    loaded: &LoadedDiff,
    left_label: &str,
    right_label: &str,
    theme: JetBrainsDarkTheme,
) -> AnyElement {
    let old_meta = match (loaded.old_image_dims, loaded.pair.old_size) {
        (Some((w, h)), sz) if sz > 0 => format!("{w} × {h} px  ·  {}", format_byte_size(sz)),
        (None, sz) if sz > 0 => format_byte_size(sz),
        _ => "Not present".to_string(),
    };
    let size_delta = if loaded.pair.old_size > 0 && loaded.pair.new_size > 0 {
        let diff_pct = ((loaded.pair.new_size as f64 - loaded.pair.old_size as f64)
            / loaded.pair.old_size as f64)
            * 100.0;
        if diff_pct.abs() >= 0.1 {
            Some((
                format!("{:+.1}%", diff_pct),
                if diff_pct < 0.0 {
                    theme.git_added
                } else {
                    theme.warning_fg
                },
            ))
        } else {
            None
        }
    } else {
        None
    };
    let new_meta = match (loaded.new_image_dims, loaded.pair.new_size) {
        (Some((w, h)), sz) if sz > 0 => format!("{w} × {h} px  ·  {}", format_byte_size(sz)),
        (None, sz) if sz > 0 => format_byte_size(sz),
        _ => "Deleted".to_string(),
    };

    let render_card = |label: &str,
                       meta: String,
                       delta: Option<(String, gpui::Hsla)>,
                       image: Option<Arc<Image>>,
                       empty_msg: &'static str,
                       border_accent: gpui::Hsla| {
        let checker = canvas(
            move |_bounds, _window, _cx| (),
            move |bounds, (), window, _cx| {
                let tile = 12.0_f32;
                let c_a: gpui::Hsla = gpui::rgb(0x161920).into();
                let c_b: gpui::Hsla = gpui::rgb(0x1e222c).into();
                let ox: f32 = bounds.origin.x.into();
                let oy: f32 = bounds.origin.y.into();
                let w: f32 = bounds.size.width.into();
                let h: f32 = bounds.size.height.into();
                let cols = (w / tile).ceil() as usize;
                let rows = (h / tile).ceil() as usize;
                window.paint_quad(fill(bounds, c_a));
                for r in 0..rows {
                    let y = oy + r as f32 * tile;
                    let rh = (oy + h - y).min(tile);
                    for c in 0..cols {
                        if (r + c) % 2 == 1 {
                            let x = ox + c as f32 * tile;
                            let rw = (ox + w - x).min(tile);
                            if rw > 0.0 && rh > 0.0 {
                                window.paint_quad(fill(
                                    Bounds::new(point(px(x), px(y)), size(px(rw), px(rh))),
                                    c_b,
                                ));
                            }
                        }
                    }
                }
            },
        )
        .absolute()
        .inset_0();

        let mut header_right = div()
            .flex()
            .items_center()
            .gap(px(6.0))
            .text_size(px(11.5))
            .text_color(theme.text_muted)
            .child(meta);
        if let Some((delta_str, delta_col)) = delta {
            header_right = header_right.child(
                div()
                    .text_size(px(11.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(delta_col)
                    .child(delta_str),
            );
        }

        let preview_body = if let Some(arc_img) = image {
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
                .p(px(16.0))
                .child(checker)
                .child(
                    img(ImageSource::Image(arc_img))
                        .object_fit(ObjectFit::Contain)
                        .max_w_full()
                        .max_h_full(),
                )
        } else {
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(theme.editor_bg)
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.5))
                .text_color(theme.text_muted)
                .child(empty_msg)
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .rounded(px(8.0))
            .border_1()
            .border_color(border_accent)
            .bg(theme.panel_bg)
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(30.0))
                    .w_full()
                    .flex_shrink_0()
                    .px(px(12.0))
                    .bg(theme.titlebar_bg)
                    .border_b_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child(label.to_string()),
                    )
                    .child(header_right),
            )
            .child(preview_body)
    };

    let left_border = if loaded.old_image.is_some() && loaded.new_image.is_none() {
        theme.diff_deleted_gutter
    } else {
        theme.border
    };
    let right_border = if loaded.old_image.is_none() && loaded.new_image.is_some() {
        theme.diff_added_gutter
    } else {
        theme.border
    };

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .p(px(16.0))
        .bg(theme.editor_bg)
        .flex()
        .gap(px(16.0))
        .child(render_card(
            left_label,
            old_meta,
            None,
            loaded.old_image.clone(),
            "Added — not in base revision",
            left_border,
        ))
        .child(render_card(
            right_label,
            new_meta,
            size_delta,
            loaded.new_image.clone(),
            "Deleted in target",
            right_border,
        ))
        .into_any_element()
}

/// Clean preview card for non-image binary / media files (video, audio, PDF, archives, etc.)
/// offering one-click Open in Default App, macOS Quick Look, and Reveal in Finder.
fn render_binary_preview_pane(
    loaded: &LoadedDiff,
    on_open_external: Option<UiCallback>,
    on_quick_look: Option<UiCallback>,
    on_reveal_in_finder: Option<UiCallback>,
    theme: JetBrainsDarkTheme,
) -> AnyElement {
    let file_name = std::path::Path::new(&loaded.pair.path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(&loaded.pair.path)
        .to_string();
    let ext = std::path::Path::new(&loaded.pair.path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "BINARY".to_string());

    let size_summary = match (loaded.pair.old_size, loaded.pair.new_size) {
        (0, n) => format!("Added · {}", format_byte_size(n)),
        (o, 0) => format!("Deleted · {}", format_byte_size(o)),
        (o, n) => format!("{}  →  {}", format_byte_size(o), format_byte_size(n)),
    };

    let mut actions = div().flex().items_center().gap(px(8.0)).mt(px(8.0));

    if let Some(open_cb) = on_open_external {
        actions = actions.child(
            div()
                .id("binary-open-default")
                .h(px(30.0))
                .px(px(13.0))
                .rounded(px(6.0))
                .bg(theme.button_primary)
                .hover(|s| s.bg(theme.button_primary_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme.text_bright)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    open_cb(window, cx);
                })
                .child(
                    svg()
                        .data(icons::EXTERNAL_OPEN)
                        .size(px(14.0))
                        .text_color(theme.text_bright),
                )
                .child("Open in Default App"),
        );
    }

    if cfg!(target_os = "macos")
        && let Some(ql_cb) = on_quick_look
    {
        actions = actions.child(
            div()
                .id("binary-quick-look")
                .h(px(30.0))
                .px(px(12.0))
                .rounded(px(6.0))
                .bg(theme.button_bg)
                .border_1()
                .border_color(theme.border_strong)
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme.text_primary)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    ql_cb(window, cx);
                })
                .child(
                    svg()
                        .data(icons::QUICK_LOOK)
                        .size(px(14.0))
                        .text_color(theme.text_secondary),
                )
                .child("Quick Look"),
        );
    }

    if let Some(rev_cb) = on_reveal_in_finder {
        let reveal_label = if cfg!(target_os = "windows") {
            "Reveal in Explorer"
        } else {
            "Reveal in Finder"
        };
        actions = actions.child(
            div()
                .id("binary-reveal-finder")
                .h(px(30.0))
                .px(px(12.0))
                .rounded(px(6.0))
                .bg(theme.button_bg)
                .border_1()
                .border_color(theme.border_strong)
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.5))
                .text_color(theme.text_primary)
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    rev_cb(window, cx);
                })
                .child(reveal_label),
        );
    }

    div()
        .flex_1()
        .bg(theme.editor_bg)
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .px(px(32.0))
                .py(px(26.0))
                .rounded(px(10.0))
                .bg(theme.panel_bg)
                .border_1()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(file_type_icon(&loaded.pair.path, &theme))
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_bright)
                                .child(file_name),
                        )
                        .child(
                            div()
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(theme.surface_elevated)
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_muted)
                                .child(ext),
                        ),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(theme.text_secondary)
                        .child(size_summary),
                )
                .child(actions),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_line(line_idx: usize, text: &str) -> SideRow {
        SideRow::Line {
            cell: DiffCell {
                line_no: Some(line_idx + 1),
                line_index: Some(line_idx),
                text: text.to_string(),
                kind: CellKind::Unchanged,
                word_highlights: Vec::new(),
            },
            hunk_id: None,
            marker_before: None,
            marker_after: None,
        }
    }

    #[test]
    fn spacer_rows_resolve_to_preceding_code_row() {
        let items = vec![
            DisplayRowItem::Code(0),
            DisplayRowItem::Code(1),
            DisplayRowItem::Spacer,
            DisplayRowItem::Spacer,
            DisplayRowItem::Code(2),
        ];
        assert_eq!(resolve_display_row_to_orig(&items, 0), Some(0));
        assert_eq!(resolve_display_row_to_orig(&items, 2), Some(1));
        assert_eq!(resolve_display_row_to_orig(&items, 3), Some(1));
        assert_eq!(resolve_display_row_to_orig(&items, 4), Some(2));
        assert_eq!(resolve_display_row_to_orig(&items, 99), Some(2));
    }

    #[test]
    fn folded_row_resolves_to_nearest_code_cell() {
        let rows = vec![
            mk_line(0, "fn main() {"),
            SideRow::Folded {
                fold_id: 1,
                hidden_count: 10,
            },
            mk_line(11, "}"),
        ];
        assert_eq!(nearest_code_cell(&rows, 0), Some((0, "fn main() {")));
        assert_eq!(nearest_code_cell(&rows, 1), Some((0, "fn main() {")));
        assert_eq!(nearest_code_cell(&rows, 2), Some((11, "}")));
    }

    #[test]
    fn split_ratio_maps_and_clamps_window_x() {
        let cache = DiffPaneLayoutCache::default();
        let gutter = metrics::CENTER_GUTTER_WIDTH;
        cache.left_rect.set(PaneRect {
            x: 200.0,
            y: 100.0,
            width: 480.0,
            height: 600.0,
        });
        cache.right_rect.set(PaneRect {
            x: 200.0 + 480.0 + gutter,
            y: 100.0,
            width: 480.0,
            height: 600.0,
        });
        // Exact left border line -> 0.50 (zero jump)
        let left_edge_x = 200.0 + 480.0;
        let mid_l = cache
            .compute_split_ratio(SplitDragEdge::Left, px(left_edge_x))
            .unwrap();
        assert!((mid_l - 0.5).abs() < 1e-4);
        // Exact right border line -> 0.50 (zero jump)
        let right_edge_x = 200.0 + 480.0 + gutter;
        let mid_r = cache
            .compute_split_ratio(SplitDragEdge::Right, px(right_edge_x))
            .unwrap();
        assert!((mid_r - 0.5).abs() < 1e-4);
        // Dragging far left clamps to 0.20
        assert!(
            (cache
                .compute_split_ratio(SplitDragEdge::Left, px(100.0))
                .unwrap()
                - 0.20)
                .abs()
                < 1e-4
        );
        // Dragging far right clamps to 0.80
        assert!(
            (cache
                .compute_split_ratio(SplitDragEdge::Right, px(2000.0))
                .unwrap()
                - 0.80)
                .abs()
                < 1e-4
        );
    }

    #[test]
    fn horizontal_scroll_overview_and_content_fingerprint_helpers() {
        // Horizontal scroll clamps cleanly within [0, max_h]
        let max_h = max_h_scroll_px(240, 13.0, 500.0, 60.0);
        assert!(max_h > 500.0);
        assert_eq!(apply_h_scroll_delta(0.0, -120.0, max_h), 120.0);
        assert_eq!(apply_h_scroll_delta(120.0, 500.0, max_h), 0.0);
        assert_eq!(apply_h_scroll_delta(max_h - 10.0, -100.0, max_h), max_h);

        // Axis lock keeps horizontal gestures strictly horizontal (even with stray diagonal dy)
        // and vertical gestures strictly vertical until a new gesture or timeout.
        let t0 = std::time::Instant::now();
        let mut lock = ScrollAxisLock::default();
        assert_eq!(
            classify_scroll_axis(&mut lock, -14.0, 4.0, false, TouchPhase::Started, t0),
            Some(ScrollAxis::Horizontal)
        );
        // Diagonal jitter mid-swipe stays locked Horizontal
        assert_eq!(
            classify_scroll_axis(
                &mut lock,
                -3.0,
                9.0,
                false,
                TouchPhase::Moved,
                t0 + std::time::Duration::from_millis(16)
            ),
            Some(ScrollAxis::Horizontal)
        );
        // Fresh vertical gesture locks Vertical
        assert_eq!(
            classify_scroll_axis(
                &mut lock,
                3.0,
                -18.0,
                false,
                TouchPhase::Started,
                t0 + std::time::Duration::from_millis(40)
            ),
            Some(ScrollAxis::Vertical)
        );
        // Shift + vertical wheel forces Horizontal
        assert_eq!(
            classify_scroll_axis(
                &mut lock,
                0.0,
                -24.0,
                true,
                TouchPhase::Moved,
                t0 + std::time::Duration::from_millis(56)
            ),
            Some(ScrollAxis::Horizontal)
        );

        // Caret / search hit horizontal auto-follow scrolls right for far columns and back left for col 0
        let h_cell = Cell::new(0.0f32);
        let long_line = "x".repeat(220);
        assert!(ensure_h_scroll_col_visible(
            &h_cell, &long_line, 180, 13.0, 500.0, 60.0, 220
        ));
        assert!(h_cell.get() > 500.0);
        assert!(ensure_h_scroll_col_visible(
            &h_cell, &long_line, 0, 13.0, 500.0, 60.0, 220
        ));
        assert_eq!(h_cell.get(), 0.0);

        // Overview gutter ratio maps top/middle/bottom cleanly
        assert_eq!(overview_ratio_to_scroll_y(100.0, 100.0, 500.0, 200, 20.0, 3500.0), 0.0);
        assert_eq!(overview_ratio_to_scroll_y(600.0, 100.0, 500.0, 200, 20.0, 3500.0), -3500.0);
        let mid = overview_ratio_to_scroll_y(350.0, 100.0, 500.0, 200, 20.0, 3500.0);
        assert!((mid + 1750.0).abs() < 1.0);

        // ContentFingerprint distinguishes even single-byte edits deterministically
        let a = ContentFingerprint::compute("fn main() {}\n", "fn main() { 1 }\n");
        let b = ContentFingerprint::compute("fn main() {}\n", "fn main() { 1 }\n");
        let c = ContentFingerprint::compute("fn main() {}\n", "fn main() { 2 }\n");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }
}
