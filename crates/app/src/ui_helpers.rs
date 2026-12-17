use std::ops::Range;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, ElementId, Font, FontFallbacks,
    FontFeatures, FontStyle, FontWeight, Hsla, SharedString, Stateful, TextRun, Transformation,
    Window, div, percentage, prelude::*, px, svg,
};
use jetdiff_diff_engine::WordHighlight;
use jetdiff_git_core::{CheckState, FileStatus, RefKind};
use jetdiff_syntax::{HighlightSpan, TokenKind};
use jetdiff_theme::{CODE_FONT_FAMILY, JetBrainsDarkTheme, UI_FONT_FAMILY};

/// Build the JetBrains Mono code font with platform-appropriate CJK & symbol fallbacks.
pub fn code_font(weight: FontWeight, style: FontStyle) -> Font {
    #[cfg(target_os = "macos")]
    let fallbacks = vec![
        "PingFang SC".to_string(),
        "Hiragino Sans GB".to_string(),
        "Menlo".to_string(),
    ];
    #[cfg(target_os = "windows")]
    let fallbacks = vec![
        "Microsoft YaHei UI".to_string(),
        "Microsoft YaHei".to_string(),
        "Consolas".to_string(),
        "Segoe UI Symbol".to_string(),
    ];
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let fallbacks = vec![
        "Noto Sans CJK SC".to_string(),
        "DejaVu Sans Mono".to_string(),
    ];
    Font {
        family: SharedString::from(CODE_FONT_FAMILY),
        features: FontFeatures::default(),
        fallbacks: Some(FontFallbacks::from_fonts(fallbacks)),
        weight,
        style,
    }
}

/// Platform-aware shortcut display helper (macOS symbols on macOS, readable `Ctrl+` on Windows/Linux).
pub const fn platform_shortcut(macos: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        macos
    } else {
        other
    }
}

/// Smooth rotating loading spinner SVG for in-progress buttons and states.
pub fn spinner_icon(id: impl Into<ElementId>, size: f32, color: Hsla) -> AnyElement {
    svg()
        .data(jetdiff_theme::icons::SPINNER)
        .size(px(size))
        .flex_shrink_0()
        .text_color(color)
        .with_animation(
            id,
            Animation::new(Duration::from_millis(850)).repeat(),
            |el, delta| el.with_transformation(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

pub fn file_status_color(status: FileStatus, theme: &JetBrainsDarkTheme) -> Hsla {
    match status {
        FileStatus::Modified => theme.git_modified,
        FileStatus::Added => theme.git_added,
        FileStatus::Deleted => theme.git_deleted,
        FileStatus::Renamed => theme.git_renamed,
        FileStatus::Untracked => theme.git_untracked,
        FileStatus::Conflicted => theme.git_conflict,
    }
}

/// Crisp bold vector chevron for collapsible tree rows (directories & groups).
pub fn tree_chevron(collapsed: bool, theme: &JetBrainsDarkTheme) -> AnyElement {
    let data = if collapsed {
        jetdiff_theme::icons::CHEVRON_RIGHT
    } else {
        jetdiff_theme::icons::CHEVRON_DOWN
    };
    div()
        .w(px(14.0))
        .h(px(14.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .data(data)
                .size(px(13.0))
                .text_color(theme.text_secondary),
        )
        .into_any_element()
}

/// Crisp folder icon for directory tree rows (closed / open).
pub fn folder_icon(collapsed: bool, theme: &JetBrainsDarkTheme) -> AnyElement {
    let data = if collapsed {
        jetdiff_theme::icons::FOLDER
    } else {
        jetdiff_theme::icons::FOLDER_OPEN
    };
    svg()
        .data(data)
        .size(px(14.0))
        .flex_shrink_0()
        .text_color(theme.text_muted)
        .into_any_element()
}

/// Color-coded JetBrains-style file-type icon for Commit & Log file trees.
pub fn file_type_icon(path: &str, theme: &JetBrainsDarkTheme) -> AnyElement {
    let p = std::path::Path::new(path);
    let file_name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = p
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    let (icon_svg, color): (&'static [u8], Hsla) = if file_name.ends_with(".gradle.kts")
        || file_name.ends_with(".gradle")
        || file_name == "gradlew"
        || file_name == "gradlew.bat"
    {
        (jetdiff_theme::icons::FILE_GRADLE, gpui::rgb(0x5ec277).into())
    } else if file_name == "cargo.toml" || file_name == "cargo.lock" {
        (jetdiff_theme::icons::FILE_GRADLE, gpui::rgb(0xe07850).into())
    } else if matches!(
        file_name.as_str(),
        "makefile" | "dockerfile" | ".gitignore" | ".gitattributes"
    ) {
        (jetdiff_theme::icons::FILE_CONFIG, theme.text_secondary)
    } else {
        match ext.as_str() {
            "kt" | "kts" => (jetdiff_theme::icons::FILE_KOTLIN, gpui::rgb(0xb17bff).into()),
            "java" => (jetdiff_theme::icons::FILE_JAVA, gpui::rgb(0xe8935a).into()),
            "xml" | "iml" | "plist" | "html" | "htm" | "xhtml" | "xsd" => {
                (jetdiff_theme::icons::FILE_XML, gpui::rgb(0xe0c07d).into())
            }
            "gradle" | "groovy" => (jetdiff_theme::icons::FILE_GRADLE, gpui::rgb(0x5ec277).into()),
            "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" | "tif" | "tiff"
            | "heic" => (jetdiff_theme::icons::FILE_IMAGE, gpui::rgb(0x42c2b5).into()),
            "mp4" | "mov" | "webm" | "mkv" | "avi" | "m4v" | "mp3" | "wav" | "ogg" | "svga"
            | "pag" => (jetdiff_theme::icons::FILE_VIDEO, gpui::rgb(0xe8799b).into()),
            "rs" => (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0xe07850).into()),
            "json" | "jsonc" => (jetdiff_theme::icons::FILE_JSON, gpui::rgb(0xf2c55c).into()),
            "yaml" | "yml" | "toml" | "properties" | "pro" | "ini" | "cfg" | "env" => {
                (jetdiff_theme::icons::FILE_CONFIG, gpui::rgb(0x79c2cf).into())
            }
            "md" | "markdown" | "mdx" | "txt" | "rst" => {
                (jetdiff_theme::icons::FILE_DOC, gpui::rgb(0x66b2ff).into())
            }
            "ts" | "tsx" | "mts" | "cts" => {
                (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0x549bff).into())
            }
            "js" | "jsx" | "mjs" | "cjs" => {
                (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0xf2c55c).into())
            }
            "swift" => (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0xf08050).into()),
            "py" | "pyi" => (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0x5ca4f5).into()),
            "sh" | "bash" | "zsh" => {
                (jetdiff_theme::icons::TERMINAL, gpui::rgb(0x6aab73).into())
            }
            "c" | "h" | "cpp" | "cc" | "hpp" | "m" | "mm" | "go" | "dart" | "css" | "scss" => {
                (jetdiff_theme::icons::FILE_CODE, gpui::rgb(0x79c2cf).into())
            }
            _ => (jetdiff_theme::icons::FILE_GENERIC, theme.text_muted),
        }
    };

    svg()
        .data(icon_svg)
        .size(px(14.5))
        .flex_shrink_0()
        .text_color(color)
        .into_any_element()
}

pub fn syntax_token_color(kind: TokenKind, theme: &JetBrainsDarkTheme) -> Hsla {
    match kind {
        TokenKind::Plain => theme.syn_plain,
        TokenKind::Keyword => theme.syn_keyword,
        TokenKind::String => theme.syn_string,
        TokenKind::Comment => theme.syn_comment,
        TokenKind::DocComment => theme.syn_doc_comment,
        TokenKind::Function => theme.syn_function,
        TokenKind::Number => theme.syn_number,
        TokenKind::Type => theme.syn_type,
        TokenKind::Constant => theme.syn_constant,
        TokenKind::Attribute => theme.syn_attribute,
        TokenKind::Tag => theme.syn_tag,
        TokenKind::Operator => theme.syn_operator,
    }
}

pub fn ref_badge_colors(kind: &RefKind, theme: &JetBrainsDarkTheme) -> (Hsla, Hsla) {
    match kind {
        RefKind::Head => (theme.button_primary, gpui::white()),
        RefKind::LocalBranch => (theme.badge_branch_bg, theme.badge_branch_fg),
        RefKind::RemoteBranch => (theme.badge_remote_bg, theme.badge_remote_fg),
        RefKind::Tag => (theme.badge_tag_bg, theme.badge_tag_fg),
    }
}

/// Crisp floating tooltip shown on hover over any icon button or blame line.
pub struct GittyTooltip {
    text: SharedString,
    shortcut: Option<SharedString>,
    detail: Option<SharedString>,
}

impl GittyTooltip {
    pub fn new(text: impl Into<SharedString>, shortcut: Option<&'static str>) -> Self {
        Self {
            text: text.into(),
            shortcut: shortcut.map(SharedString::from),
            detail: None,
        }
    }

    pub fn with_detail(text: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        Self {
            text: text.into(),
            shortcut: None,
            detail: Some(detail.into()),
        }
    }
}

impl Render for GittyTooltip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let theme = JetBrainsDarkTheme::current();
        if let Some(detail) = &self.detail {
            return div()
                .px(px(9.0))
                .py(px(6.0))
                .rounded(px(6.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .shadow_md()
                .font_family(UI_FONT_FAMILY)
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_bright)
                        .child(self.text.clone()),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_secondary)
                        .child(detail.clone()),
                );
        }
        let mut tip = div()
            .px(px(8.0))
            .py(px(4.5))
            .rounded(px(5.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_md()
            .font_family(UI_FONT_FAMILY)
            .flex()
            .items_center()
            .gap(px(7.0))
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(theme.text_bright)
                    .child(self.text.clone()),
            );

        if let Some(sc) = &self.shortcut {
            tip = tip.child(
                div()
                    .px(px(4.5))
                    .py(px(1.0))
                    .rounded(px(3.0))
                    .bg(theme.editor_bg)
                    .text_size(px(10.5))
                    .text_color(theme.text_secondary)
                    .child(sc.clone()),
            );
        }
        tip
    }
}

/// Modern 27x25 crisp SVG icon button with instant hover feedback, tooltip, and consistent active styling.
pub fn icon_button(
    id: impl Into<SharedString>,
    icon_svg: &'static [u8],
    active: bool,
    tooltip_label: &'static str,
    shortcut: Option<&'static str>,
    theme: &JetBrainsDarkTheme,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let group: SharedString = format!("btn-{id}").into();
    let bg = if active {
        theme.list_selected
    } else {
        gpui::transparent_black()
    };
    let fg = if active {
        theme.border_focus
    } else {
        theme.text_secondary
    };
    let hover_fg = if active {
        theme.border_focus
    } else {
        theme.text_bright
    };

    let hover_bg = if active {
        theme.list_selected
    } else {
        theme.button_hover
    };
    let active_bg = if active {
        theme.list_selected
    } else if theme.is_dark {
        theme.border_strong
    } else {
        gpui::rgb(0xd6dce8).into()
    };

    div()
        .id(id)
        .group(group.clone())
        .w(px(27.0))
        .h(px(25.0))
        .rounded(px(6.0))
        .bg(bg)
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .tooltip(move |_window, cx| cx.new(|_| GittyTooltip::new(tooltip_label, shortcut)).into())
        .child(
            svg()
                .data(icon_svg)
                .size(px(15.0))
                .text_color(fg)
                .group_hover(group, |s| s.text_color(hover_fg)),
        )
}

/// Top-bar icon-only action button with optional subtle count badge and semantic icon tint (Pull / Push).
#[allow(clippy::too_many_arguments)]
pub fn header_icon_action_button(
    id: impl Into<SharedString>,
    icon_svg: &'static [u8],
    badge: Option<String>,
    active: bool,
    icon_tint: Option<gpui::Hsla>,
    tooltip_label: impl Into<SharedString>,
    shortcut: Option<&'static str>,
    theme: &JetBrainsDarkTheme,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let group: SharedString = format!("hdr-{id}").into();
    let tooltip_label: SharedString = tooltip_label.into();
    let bg = if active {
        theme.list_selected
    } else {
        gpui::transparent_black()
    };
    let hover_bg = if active {
        theme.list_selected
    } else {
        theme.button_hover
    };
    let active_bg = if active {
        theme.list_selected
    } else if theme.is_dark {
        theme.border_strong
    } else {
        gpui::rgb(0xd6dce8).into()
    };
    let icon_fg = if active {
        theme.text_bright
    } else {
        icon_tint.unwrap_or(theme.text_secondary)
    };
    let hover_icon_fg = icon_tint.unwrap_or(theme.text_bright);

    let mut btn = div()
        .id(id)
        .group(group.clone())
        .h(px(26.0))
        .min_w(px(28.0))
        .px(px(6.0))
        .rounded(px(6.0))
        .bg(bg)
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(active_bg))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.0))
        .cursor_pointer()
        .tooltip(move |_window, cx| {
            let label = tooltip_label.clone();
            cx.new(move |_| GittyTooltip::new(label, shortcut)).into()
        })
        .child(
            svg()
                .data(icon_svg)
                .size(px(15.0))
                .text_color(icon_fg)
                .group_hover(group, |s| s.text_color(hover_icon_fg)),
        );

    if let Some(count) = badge {
        btn = btn.child(
            div()
                .text_size(px(11.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if active {
                    theme.text_bright
                } else {
                    icon_tint.unwrap_or(theme.git_modified)
                })
                .child(count),
        );
    }

    btn
}

/// Crisp 14x14 tri-state checkbox (Checked / Indeterminate / Unchecked).
pub fn checkbox_visual(state: CheckState, theme: &JetBrainsDarkTheme) -> AnyElement {
    let (bg, border, glyph) = match state {
        CheckState::Checked => (theme.checkbox_checked, theme.checkbox_checked, "✓"),
        CheckState::Indeterminate => (theme.checkbox_checked, theme.checkbox_checked, "−"),
        CheckState::Unchecked => (theme.input_bg, theme.checkbox_border, ""),
    };

    div()
        .w(px(15.0))
        .h(px(15.0))
        .flex_shrink_0()
        .rounded(px(4.0))
        .bg(bg)
        .border_1()
        .border_color(border)
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(9.5))
        .font_weight(FontWeight::BOLD)
        .text_color(gpui::white())
        .child(glyph)
        .into_any_element()
}

/// Subtle text pill button (used sparingly for Clear / Save / Discard actions).
pub fn toolbar_pill(
    label: impl Into<SharedString>,
    active: bool,
    theme: &JetBrainsDarkTheme,
) -> Div {
    let bg = if active {
        theme.list_selected
    } else {
        gpui::transparent_black()
    };
    let fg = if active {
        theme.text_bright
    } else {
        theme.text_secondary
    };

    div()
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(4.0))
        .bg(bg)
        .hover(|s| {
            s.bg(if active {
                theme.list_selected
            } else {
                theme.list_hover
            })
        })
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_size(px(11.5))
        .text_color(fg)
        .child(label.into())
}

/// Merge tree-sitter syntax highlights, inline word-diff backgrounds, search matches,
/// and active text selection into contiguous, valid UTF-8 `TextRun`s covering the entire `text`.
#[allow(clippy::too_many_arguments)]
pub fn build_code_runs(
    text: &str,
    syntax_spans: &[HighlightSpan],
    word_highlights: &[WordHighlight],
    word_bg: Option<Hsla>,
    search_matches: &[Range<usize>],
    active_search_match: Option<&Range<usize>>,
    selection_range: Option<&Range<usize>>,
    theme: &JetBrainsDarkTheme,
) -> Vec<TextRun> {
    let len = text.len();
    if len == 0 {
        return Vec::new();
    }

    let base_font = code_font(FontWeight::NORMAL, FontStyle::Normal);
    let italic_font = code_font(FontWeight::NORMAL, FontStyle::Italic);

    let mut cuts: Vec<usize> = Vec::with_capacity(
        4 + syntax_spans.len() * 2 + word_highlights.len() * 2 + search_matches.len() * 2,
    );
    cuts.push(0);
    cuts.push(len);

    let push_clamped = |cuts: &mut Vec<usize>, r: &Range<usize>| {
        let s = snap_char_boundary(text, r.start.min(len));
        let e = snap_char_boundary(text, r.end.min(len));
        if s < e {
            cuts.push(s);
            cuts.push(e);
        }
    };

    for sp in syntax_spans {
        push_clamped(&mut cuts, &sp.range);
    }
    for wh in word_highlights {
        push_clamped(&mut cuts, &wh.range);
    }
    for sm in search_matches {
        push_clamped(&mut cuts, sm);
    }
    if let Some(am) = active_search_match {
        push_clamped(&mut cuts, am);
    }
    if let Some(sel) = selection_range {
        push_clamped(&mut cuts, sel);
    }

    cuts.sort_unstable();
    cuts.dedup();

    let mut runs: Vec<TextRun> = Vec::with_capacity(cuts.len());
    for pair in cuts.windows(2) {
        let s = pair[0];
        let e = pair[1];
        if s >= e {
            continue;
        }

        let token_kind = syntax_spans
            .iter()
            .find(|sp| sp.range.start <= s && sp.range.end >= e)
            .map(|sp| sp.kind)
            .unwrap_or(TokenKind::Plain);
        let color = syntax_token_color(token_kind, theme);
        let font = if matches!(token_kind, TokenKind::DocComment | TokenKind::Comment) {
            italic_font.clone()
        } else {
            base_font.clone()
        };

        let bg = if selection_range.is_some_and(|m| m.start <= s && m.end >= e) {
            Some(theme.code_selection_bg)
        } else if active_search_match.is_some_and(|m| m.start <= s && m.end >= e) {
            Some(theme.search_current_bg)
        } else if search_matches.iter().any(|m| m.start <= s && m.end >= e) {
            Some(theme.search_match_bg)
        } else if word_bg.is_some()
            && word_highlights
                .iter()
                .any(|w| w.range.start <= s && w.range.end >= e)
        {
            word_bg
        } else {
            None
        };

        if let Some(prev) = runs.last_mut()
            && prev.color == color
            && prev.background_color == bg
            && prev.font.style == font.style
        {
            prev.len += e - s;
            continue;
        }

        runs.push(TextRun {
            len: e - s,
            font,
            color,
            background_color: bg,
            underline: None,
            strikethrough: None,
        });
    }

    runs
}

fn snap_char_boundary(s: &str, mut idx: usize) -> usize {
    idx = idx.min(s.len());
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

/// Find all case-insensitive occurrences of `query` inside `line`.
pub fn find_matches_in_line(line: &str, query_lower: &str) -> Vec<Range<usize>> {
    if query_lower.is_empty() || line.is_empty() {
        return Vec::new();
    }
    if line.is_ascii() && query_lower.is_ascii() {
        let lower = line.to_ascii_lowercase();
        let mut out = Vec::new();
        let mut start = 0usize;
        while let Some(pos) = lower[start..].find(query_lower) {
            let abs = start + pos;
            let end = abs + query_lower.len();
            out.push(abs..end);
            start = end;
        }
        return out;
    }

    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let q_chars: Vec<char> = query_lower.chars().collect();
    if q_chars.is_empty() || chars.len() < q_chars.len() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i + q_chars.len() <= chars.len() {
        let matched = q_chars.iter().enumerate().all(|(j, &qc)| {
            chars[i + j]
                .1
                .to_lowercase()
                .next()
                .is_some_and(|lc| lc == qc)
        });
        if matched {
            let b_start = chars[i].0;
            let last_idx = i + q_chars.len() - 1;
            let b_end = chars[last_idx].0 + chars[last_idx].1.len_utf8();
            out.push(b_start..b_end);
            i += q_chars.len();
        } else {
            i += 1;
        }
    }
    out
}
