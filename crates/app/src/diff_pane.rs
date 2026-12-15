use std::cell::Cell;
use std::collections::HashSet;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, CursorStyle, Entity, FocusHandle, FontStyle, FontWeight, Image,
    ImageFormat, ImageSource, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    ObjectFit, PathBuilder, Pixels, ScrollEvent, SharedString, StyledText, TextRun,
    UniformListScrollHandle, Window, canvas, div, fill, img, point, prelude::*, px, size, svg,
    uniform_list,
};
use jetdiff_diff_engine::{
    CellKind, DiffCell, DiffHunk, FileDiff, HunkKind, SideRow, UnifiedLineKind, UnifiedRow,
};
use jetdiff_git_core::{BlameLine, FileContentPair};
use jetdiff_syntax::FileHighlights;
use jetdiff_theme::{JetBrainsDarkTheme, icons, metrics};

use crate::code_editor::{TextPos, line_selection_for_bounds, snap_char_boundary};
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
}

impl LoadedDiff {
    pub fn from_parts(
        pair: FileContentPair,
        diff: Arc<FileDiff>,
        left_highlights: Arc<FileHighlights>,
        right_highlights: Arc<FileHighlights>,
    ) -> Self {
        let hunks_arc = Arc::new(diff.hunks.clone());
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
        }
    }

    pub fn is_image_preview(&self) -> bool {
        self.old_image.is_some() || self.new_image.is_some()
    }

    pub fn update_diff(&mut self, new_diff: Arc<FileDiff>) {
        self.hunks_arc = Arc::new(new_diff.hunks.clone());
        self.diff = new_diff;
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
pub type IndexCallback = Arc<dyn Fn(usize, &mut Window, &mut App)>;
pub type ModeCallback = Arc<dyn Fn(DiffViewMode, &mut Window, &mut App)>;
pub type BlameClickCallback = Arc<dyn Fn(String, &mut Window, &mut App)>;
/// `(is_right, line_idx, byte_col, click_count, shift_held, window, cx)`
pub type CodeMouseDownCallback =
    Arc<dyn Fn(bool, usize, usize, usize, bool, &mut Window, &mut App)>;
/// `(is_right, line_idx, byte_col, window, cx)`
pub type CodeMouseDragCallback = Arc<dyn Fn(bool, usize, usize, &mut Window, &mut App)>;
pub type CodeKeyDownCallback = Arc<dyn Fn(&KeyDownEvent, &mut Window, &mut App)>;
pub type RegisterImeCallback = Arc<dyn Fn(Bounds<Pixels>, &mut Window, &mut App)>;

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
    pub on_click_blame_commit: Option<BlameClickCallback>,
    pub on_toggle_search: UiCallback,
    pub on_toggle_maximize: UiCallback,
    pub on_expand_fold: IndexCallback,
    pub on_toggle_hunk_commit: Option<IndexCallback>,
    pub on_revert_hunk: Option<IndexCallback>,
    pub on_code_mouse_down: Option<CodeMouseDownCallback>,
    pub on_code_mouse_drag: Option<CodeMouseDragCallback>,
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
    pub left_origin_x: Rc<Cell<f32>>,
    pub right_origin_x: Rc<Cell<f32>>,
    pub dirty_edits: bool,
    pub search_open: bool,
    pub search_input: &'a Entity<TextInput>,
    pub search_query: &'a str,
    pub search_hits: &'a [SearchHit],
    pub active_search_idx: usize,
    pub header_subtitle: Option<String>,
    /// Optional 1-based `(current_file_index, total_files)` for Android Studio `← 4/12 files →` bar.
    pub file_position: Option<(usize, usize)>,
    pub theme: JetBrainsDarkTheme,
    pub callbacks: DiffCallbacks,
}

fn read_scroll_y(handle: &UniformListScrollHandle) -> f32 {
    handle.0.borrow().base_handle.offset().y.into()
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

/// Synchronize opposite pane's vertical scroll position using JetBrains piecewise-linear anchor mapping.
fn sync_opposite_scroll(
    src_handle: &UniformListScrollHandle,
    dst_handle: &UniformListScrollHandle,
    diff: &FileDiff,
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
        diff.map_left_to_right_row(src_focus_row)
    } else {
        diff.map_right_to_left_row(src_focus_row)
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
                            Some("⇧F7"),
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

        let mut crumb = div()
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_size(px(12.0));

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
        .flex_shrink_0()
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

    right_controls = right_controls
        .child(
            icon_button(
                format!("{pfx}-find"),
                icons::SEARCH,
                props.search_open,
                "Find in Diff",
                Some("⌘F"),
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
                Some("⌘D"),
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
                props.left_origin_x,
                props.right_origin_x,
                props.dirty_edits,
                props.blame_enabled,
                props.blame_loading,
                props.blame_lines.cloned(),
                props.search_query,
                props.search_hits.get(props.active_search_idx),
                theme,
                callbacks.on_expand_fold,
                callbacks.on_toggle_hunk_commit,
                callbacks.on_revert_hunk,
                callbacks.on_click_blame_commit,
                callbacks.on_code_mouse_down,
                callbacks.on_code_mouse_drag,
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
                props.blame_enabled,
                props.blame_lines.cloned(),
                props.search_query,
                props.search_hits.get(props.active_search_idx),
                theme,
                callbacks.on_expand_fold,
                callbacks.on_click_blame_commit,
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
                    .child("Use F7 / ⇧F7 to jump between diff hunks"),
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
    left_origin_x: Rc<Cell<f32>>,
    right_origin_x: Rc<Cell<f32>>,
    dirty_edits: bool,
    blame_enabled: bool,
    blame_loading: bool,
    blame_lines: Option<Arc<Vec<BlameLine>>>,
    search_query: &str,
    active_search_hit: Option<&SearchHit>,
    theme: JetBrainsDarkTheme,
    on_expand_fold: IndexCallback,
    on_toggle_hunk_commit: Option<IndexCallback>,
    on_revert_hunk: Option<IndexCallback>,
    on_click_blame_commit: Option<BlameClickCallback>,
    on_code_mouse_down: Option<CodeMouseDownCallback>,
    on_code_mouse_drag: Option<CodeMouseDragCallback>,
    on_right_key_down: Option<CodeKeyDownCallback>,
    on_register_right_ime: Option<RegisterImeCallback>,
) -> AnyElement {
    let diff = loaded.diff.clone();
    let left_hl = loaded.left_highlights.clone();
    let right_hl = loaded.right_highlights.clone();
    let left_count = diff.left_rows.len();
    let right_count = diff.right_rows.len();
    let query_lower = search_query.trim().to_lowercase();
    let active_hit = active_search_hit.cloned();

    let gutter_w = metrics::CENTER_GUTTER_WIDTH;
    let _ = dirty_edits;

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
        .child(
            div()
                .w(px(gutter_w))
                .h_full()
                .flex_shrink_0()
                .border_x_1()
                .border_color(theme.border)
                .bg(theme.titlebar_bg),
        )
        .child(
            div()
                .flex_1()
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
    let left_drag = on_code_mouse_drag.clone();
    let left_ox_row = left_origin_x.clone();
    let id_prefix_left = id_prefix.to_string();
    let left_list = uniform_list(
        SharedString::from(format!("{id_prefix}-sbs-left")),
        left_count,
        move |range, _window, _cx| {
            range
                .map(|row_idx| {
                    render_side_row(
                        &id_prefix_left,
                        &diff_left.left_rows[row_idx],
                        row_idx,
                        false,
                        &left_hl,
                        font_size,
                        line_height,
                        active_hunk,
                        None,
                        left_selection,
                        &left_ox_row,
                        false,
                        false,
                        None,
                        (0, 0),
                        None,
                        left_md.as_ref(),
                        left_drag.as_ref(),
                        &q_left,
                        hit_left.as_ref(),
                        &theme,
                        &expand_left,
                    )
                })
                .collect()
        },
    )
    .track_scroll(left_scroll)
    .size_full();

    let ls_for_left = left_scroll.clone();
    let rs_for_left = right_scroll.clone();
    let diff_for_left_sync = diff.clone();
    let left_ox_paint = left_origin_x;
    let left_bounds_tracker = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), _window, _cx| {
            left_ox_paint.set(f32::from(bounds.origin.x));
        },
    )
    .absolute()
    .inset_0();
    let left_pane = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.editor_bg)
        .on_scroll(move |_ev: &ScrollEvent, window, _cx| {
            let l = ls_for_left.clone();
            let r = rs_for_left.clone();
            let d = diff_for_left_sync.clone();
            window.on_next_frame(move |window, _cx| {
                sync_opposite_scroll(&l, &r, &d, line_height, true);
                window.refresh();
            });
        })
        .child(left_bounds_tracker)
        .child(left_list);

    // 2. Right Editor Pane (live IDE-grade editable working-tree pane in Commit view!)
    let diff_right = diff.clone();
    let expand_right = on_expand_fold;
    let q_right = query_lower;
    let hit_right = active_hit;
    let right_md = on_code_mouse_down;
    let right_drag = on_code_mouse_drag;
    let right_ox_row = right_origin_x.clone();
    let id_prefix_right = id_prefix.to_string();
    let right_blame_lines = blame_lines;
    let right_blame_bounds = blame_time_bounds(right_blame_lines.as_deref().map(Vec::as_slice));
    let right_blame_cb = on_click_blame_commit;
    let right_list = uniform_list(
        SharedString::from(format!("{id_prefix}-sbs-right")),
        right_count,
        move |range, _window, _cx| {
            range
                .map(|row_idx| {
                    render_side_row(
                        &id_prefix_right,
                        &diff_right.right_rows[row_idx],
                        row_idx,
                        true,
                        &right_hl,
                        font_size,
                        line_height,
                        active_hunk,
                        right_caret,
                        right_selection,
                        &right_ox_row,
                        blame_enabled,
                        blame_loading,
                        right_blame_lines.as_deref().map(Vec::as_slice),
                        right_blame_bounds,
                        right_blame_cb.as_ref(),
                        right_md.as_ref(),
                        right_drag.as_ref(),
                        &q_right,
                        hit_right.as_ref(),
                        &theme,
                        &expand_right,
                    )
                })
                .collect()
        },
    )
    .track_scroll(right_scroll)
    .size_full();

    let ls_for_right = left_scroll.clone();
    let rs_for_right = right_scroll.clone();
    let diff_for_right_sync = diff.clone();
    let right_ox_paint = right_origin_x;
    let right_bounds_tracker = canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), window, cx| {
            right_ox_paint.set(f32::from(bounds.origin.x));
            if let Some(ref reg_ime) = on_register_right_ime {
                reg_ime(bounds, window, cx);
            }
        },
    )
    .absolute()
    .inset_0();
    let mut right_pane = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .bg(theme.editor_bg)
        .on_scroll(move |_ev: &ScrollEvent, window, _cx| {
            let l = ls_for_right.clone();
            let r = rs_for_right.clone();
            let d = diff_for_right_sync.clone();
            window.on_next_frame(move |window, _cx| {
                sync_opposite_scroll(&r, &l, &d, line_height, false);
                window.refresh();
            });
        })
        .child(right_bounds_tracker)
        .child(right_list);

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
    let left_y_now = read_scroll_y(left_scroll);
    let right_y_now = read_scroll_y(right_scroll);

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

                let mut r_top = oy + hunk.right_side_rows.start as f32 * line_height + ry;
                let mut r_bot = oy + hunk.right_side_rows.end as f32 * line_height + ry;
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
        .border_x_1()
        .border_color(theme.border)
        .relative()
        .overflow_hidden()
        .child(ribbon_canvas);

    let ls_for_center = left_scroll.clone();
    let rs_for_center = right_scroll.clone();
    let diff_for_center = diff.clone();
    center_gutter = center_gutter.on_scroll(move |ev: &ScrollEvent, window, _cx| {
        let delta_y: f32 = ev.delta.pixel_delta(px(line_height)).y.into();
        let next_ly = read_scroll_y(&ls_for_center) + delta_y;
        set_scroll_y(&ls_for_center, next_ly);
        sync_opposite_scroll(&ls_for_center, &rs_for_center, &diff_for_center, line_height, true);
        window.refresh();
    });

    if on_toggle_hunk_commit.is_some() || on_revert_hunk.is_some() {
        for hunk in loaded.hunks_arc.iter() {
            let l_top = hunk.left_side_rows.start as f32 * line_height + left_y_now;
            let r_top = hunk.right_side_rows.start as f32 * line_height + right_y_now;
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
                                    Some("⌘Z undo"),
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

    div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .flex_col()
        .child(rev_header)
        .child(
            div()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .overflow_hidden()
                .child(left_pane)
                .child(center_gutter)
                .child(right_pane),
        )
        .into_any_element()
}

fn col_for_window_x(
    window: &Window,
    line_text: &str,
    font_size: f32,
    pane_origin_x: f32,
    is_right: bool,
    blame_enabled: bool,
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
    let local_x = (f32::from(window_x) - text_origin_x).max(0.0);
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
    active_hunk: Option<usize>,
    caret: Option<TextPos>,
    selection: Option<(TextPos, TextPos)>,
    pane_origin_x: &Rc<Cell<f32>>,
    blame_enabled: bool,
    blame_loading: bool,
    blame_lines: Option<&[BlameLine]>,
    blame_time_bounds: (i64, i64),
    on_click_blame: Option<&BlameClickCallback>,
    on_mouse_down: Option<&CodeMouseDownCallback>,
    on_mouse_drag: Option<&CodeMouseDragCallback>,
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

            let mut el = render_code_cell(
                cell,
                is_right,
                highlights,
                font_size,
                line_height,
                is_active,
                caret_col,
                line_sel.as_ref(),
                blame_el,
                query_lower,
                active_range,
                theme,
            );

            if let Some(line_idx) = cell.line_index {
                el = el.cursor(CursorStyle::IBeam);
                if let Some(md_cb) = on_mouse_down.cloned() {
                    let ox_cell = pane_origin_x.clone();
                    let line_txt = cell.text.clone();
                    el = el.on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, window, cx| {
                        let col = col_for_window_x(
                            window,
                            &line_txt,
                            font_size,
                            ox_cell.get(),
                            is_right,
                            blame_enabled,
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
                if let Some(drag_cb) = on_mouse_drag.cloned() {
                    let ox_cell = pane_origin_x.clone();
                    let line_txt = cell.text.clone();
                    el = el.on_mouse_move(move |ev: &MouseMoveEvent, window, cx| {
                        if ev.pressed_button == Some(MouseButton::Left) {
                            let col = col_for_window_x(
                                window,
                                &line_txt,
                                font_size,
                                ox_cell.get(),
                                is_right,
                                blame_enabled,
                                ev.position.x,
                            );
                            drag_cb(is_right, line_idx, col, window, cx);
                        }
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

            el.into_any_element()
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
    is_active_hunk: bool,
    caret_col: Option<usize>,
    line_sel: Option<&crate::code_editor::LineSelection>,
    blame_el: Option<AnyElement>,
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

    let gutter_bar_color = if is_caret_line {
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
        code_box = code_box.child(StyledText::new(cell.text.clone()).with_runs(runs));
    }

    if extends_eol {
        code_box = code_box.child(
            div()
                .h_full()
                .w(px(if cell.text.is_empty() { 10.0 } else { 8.0 }))
                .flex_shrink_0()
                .bg(theme.code_selection_bg),
        );
    }

    if let Some(col) = caret_col {
        let line_txt = cell.text.clone();
        let caret_color = theme.code_caret;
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
                let caret_bounds = Bounds::new(
                    point(
                        bounds.origin.x + px(code_pl) + caret_x,
                        bounds.origin.y + px(2.0),
                    ),
                    size(px(1.8), (bounds.size.height - px(4.0)).max(px(12.0))),
                );
                window.paint_quad(fill(caret_bounds, caret_color));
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

    let line_num_col = div()
        .w(px(metrics::LINE_NUMBER_WIDTH - 3.0))
        .h_full()
        .flex_shrink_0()
        .pr(px(8.0))
        .bg(if is_caret_line {
            theme.caret_line_bg
        } else {
            theme.editor_bg
        })
        .flex()
        .items_center()
        .justify_end()
        .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
        .text_size(px((font_size - 1.0).max(10.0)))
        .text_color(if is_caret_line {
            theme.text_bright
        } else if is_active_hunk {
            theme.line_number_active
        } else {
            theme.line_number
        })
        .child(line_no_text);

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
    blame_enabled: bool,
    blame_lines: Option<Arc<Vec<BlameLine>>>,
    search_query: &str,
    active_search_hit: Option<&SearchHit>,
    theme: JetBrainsDarkTheme,
    on_expand_fold: IndexCallback,
    on_click_blame_commit: Option<BlameClickCallback>,
) -> AnyElement {
    let diff = loaded.diff.clone();
    let left_hl = loaded.left_highlights.clone();
    let right_hl = loaded.right_highlights.clone();
    let row_count = diff.unified_rows.len();
    let query_lower = search_query.trim().to_lowercase();
    let active_hit = active_search_hit.cloned();
    let pfx_owned = id_prefix.to_string();
    let u_blame_bounds = blame_time_bounds(blame_lines.as_deref().map(Vec::as_slice));

    let list_id = SharedString::from(format!("{id_prefix}-unified-list"));
    let list = uniform_list(list_id, row_count, move |range, _window, _cx| {
        range
            .map(|row_idx| {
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
                            .child(
                                div()
                                    .w(px(42.0))
                                    .h_full()
                                    .flex_shrink_0()
                                    .pr(px(6.0))
                                    .border_r_1()
                                    .border_color(theme.border)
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
                                    .child(new_line_no.map(|n| n.to_string()).unwrap_or_default()),
                            );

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

                        urow.child(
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
                                .child(StyledText::new(text.clone()).with_runs(runs)),
                        )
                        .into_any_element()
                    }
                }
            })
            .collect()
    })
    .track_scroll(scroll_handle)
    .size_full();

    div().flex_1().min_h_0().w_full().child(list).into_any_element()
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

    if let Some(ql_cb) = on_quick_look {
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
                .child("Reveal in Finder"),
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
