use std::ops::Range;

use gpui::{Font, FontStyle, FontWeight, Hsla, SharedString, StyledText, TextRun};
use jetdiff_theme::{JetBrainsDarkTheme, UI_FONT_FAMILY};

use crate::ui_helpers::code_font;
use crate::updater::{CURRENT_VERSION, is_newer_version};

/// Embedded root `CHANGELOG.md` so the in-app post-upgrade modal works offline
/// and stays 100% consistent with GitHub Release notes.
pub const EMBEDDED_CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseNotesLang {
    Zh,
    En,
}

impl ReleaseNotesLang {
    /// Detect a sensible default language for the release notes modal without spawning subprocesses.
    pub fn detect_default() -> Self {
        for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(val) = std::env::var(key) {
                let lower = val.to_ascii_lowercase();
                if lower.starts_with("zh") {
                    return Self::Zh;
                }
                if !lower.is_empty() && lower != "c" && lower != "posix" {
                    return Self::En;
                }
            }
        }
        // On macOS, GUI apps launched from Finder often have no LANG env var.
        // Fall back to checking the user's preferred language list via `defaults` only when unset.
        #[cfg(target_os = "macos")]
        if let Ok(out) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleLanguages"])
            .output()
            && out.status.success()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(first_lang) = text
                .lines()
                .map(str::trim)
                .find(|l| l.starts_with('"') || l.chars().next().is_some_and(|c| c.is_alphabetic()))
                && first_lang
                    .trim_matches(|c: char| c == '"' || c == ',' || c.is_whitespace())
                    .to_ascii_lowercase()
                    .starts_with("zh")
            {
                return Self::Zh;
            }
        }
        Self::En
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNoteItem {
    pub text: String,
    pub sub_items: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNoteCategory {
    pub title: Option<String>,
    pub items: Vec<ReleaseNoteItem>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseNotesEntry {
    pub version: String,
    pub tag: String,
    pub en: Vec<ReleaseNoteCategory>,
    pub zh: Vec<ReleaseNoteCategory>,
}

impl ReleaseNotesEntry {
    pub fn categories(&self, lang: ReleaseNotesLang) -> &[ReleaseNoteCategory] {
        match lang {
            ReleaseNotesLang::Zh => {
                if !self.zh.is_empty() {
                    &self.zh
                } else {
                    &self.en
                }
            }
            ReleaseNotesLang::En => {
                if !self.en.is_empty() {
                    &self.en
                } else {
                    &self.zh
                }
            }
        }
    }

    pub fn has_both_languages(&self) -> bool {
        !self.en.is_empty() && !self.zh.is_empty()
    }

    pub fn release_url(&self) -> String {
        format!(
            "https://github.com/iteron-me/gitty/releases/tag/{}",
            self.tag
        )
    }
}

/// Pick the higher SemVer between two optional version strings (never downgrades).
pub fn pick_higher_version(a: Option<&str>, b: Option<&str>) -> Option<String> {
    let a = a.map(str::trim).filter(|s| !s.is_empty());
    let b = b.map(str::trim).filter(|s| !s.is_empty());
    match (a, b) {
        (None, None) => None,
        (Some(va), None) => Some(va.to_string()),
        (None, Some(vb)) => Some(vb.to_string()),
        (Some(va), Some(vb)) => {
            if is_newer_version(va, vb) {
                Some(vb.to_string())
            } else {
                Some(va.to_string())
            }
        }
    }
}

/// Decide whether to automatically show the post-upgrade release notes modal on startup.
///
/// - Fresh installs (`!config_existed`): silent (no modal), record current version.
/// - Existing installs without `last_seen_version`: upgraded from a version before tracking → show.
/// - Existing installs with `last_seen_version < current_version`: upgraded → show.
/// - Same version or downgrade: silent.
pub fn should_show_upgrade_notes(
    config_existed: bool,
    last_seen_version: Option<&str>,
    current_version: &str,
) -> bool {
    if !config_existed {
        return false;
    }
    match last_seen_version.map(str::trim).filter(|s| !s.is_empty()) {
        None => true,
        Some(prev) => is_newer_version(prev, current_version),
    }
}

/// Load release notes for the currently compiled Gitty version from the embedded `CHANGELOG.md`.
pub fn current_version_release_notes() -> Option<ReleaseNotesEntry> {
    parse_changelog_for_version(EMBEDDED_CHANGELOG, CURRENT_VERSION)
}

fn normalize_version(raw: &str) -> &str {
    raw.trim().strip_prefix('v').unwrap_or(raw.trim())
}

fn extract_heading_version(line: &str) -> Option<&str> {
    let rest = line.trim().strip_prefix("## ")?.trim();
    if let Some(after_open) = rest.strip_prefix('[') {
        let end = after_open.find(']')?;
        Some(after_open[..end].trim())
    } else {
        rest.split_whitespace().next()
    }
}

/// Parse a single version section (`## [vX.Y.Z]`) from a bilingual `CHANGELOG.md`.
///
/// Supports both categorized entries (`#### New Features` / `#### 新增功能`) and
/// legacy flat bullet lists, including one level of indented sub-bullets.
pub fn parse_changelog_for_version(markdown: &str, version: &str) -> Option<ReleaseNotesEntry> {
    let target = normalize_version(version);
    if target.is_empty() {
        return None;
    }

    let mut in_version = false;
    let mut matched_tag: Option<String> = None;
    let mut active_lang: Option<ReleaseNotesLang> = None;
    let mut en_cats: Vec<ReleaseNoteCategory> = Vec::new();
    let mut zh_cats: Vec<ReleaseNoteCategory> = Vec::new();

    for raw_line in markdown.lines() {
        let trimmed = raw_line.trim();
        if let Some(ver_token) = extract_heading_version(trimmed) {
            if in_version {
                break;
            }
            if normalize_version(ver_token) == target {
                in_version = true;
                matched_tag = Some(if ver_token.starts_with('v') {
                    ver_token.to_string()
                } else {
                    format!("v{ver_token}")
                });
            }
            continue;
        }
        if !in_version {
            continue;
        }

        if let Some(lang_heading) = trimmed.strip_prefix("### ") {
            let h = lang_heading.trim().to_ascii_lowercase();
            active_lang = if h.contains("english") || h == "en" {
                Some(ReleaseNotesLang::En)
            } else if h.contains("中文") || h.contains("chinese") || h == "zh" {
                Some(ReleaseNotesLang::Zh)
            } else {
                None
            };
            continue;
        }

        let Some(lang) = active_lang else {
            continue;
        };
        let cats = match lang {
            ReleaseNotesLang::En => &mut en_cats,
            ReleaseNotesLang::Zh => &mut zh_cats,
        };

        if let Some(cat_heading) = trimmed.strip_prefix("#### ") {
            let title = cat_heading.trim();
            if !title.is_empty() {
                cats.push(ReleaseNoteCategory {
                    title: Some(title.to_string()),
                    items: Vec::new(),
                });
            }
            continue;
        }

        if trimmed.is_empty() {
            continue;
        }

        let indent = raw_line.chars().take_while(|c| *c == ' ' || *c == '\t').count();
        let bullet_text = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "));

        if let Some(content) = bullet_text {
            let content = content.trim();
            if content.is_empty() {
                continue;
            }
            if indent >= 2
                && let Some(last_cat) = cats.last_mut()
                && let Some(last_item) = last_cat.items.last_mut()
            {
                last_item.sub_items.push(content.to_string());
            } else {
                if cats.is_empty() {
                    cats.push(ReleaseNoteCategory {
                        title: None,
                        items: Vec::new(),
                    });
                }
                if let Some(last_cat) = cats.last_mut() {
                    last_cat.items.push(ReleaseNoteItem {
                        text: content.to_string(),
                        sub_items: Vec::new(),
                    });
                }
            }
        }
    }

    en_cats.retain(|c| !c.items.is_empty());
    zh_cats.retain(|c| !c.items.is_empty());

    let tag = matched_tag?;
    if en_cats.is_empty() && zh_cats.is_empty() {
        return None;
    }

    Some(ReleaseNotesEntry {
        version: target.to_string(),
        tag,
        en: en_cats,
        zh: zh_cats,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineStyle {
    Normal,
    Bold,
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSegment {
    pub text: String,
    pub style: InlineStyle,
}

/// Parse lightweight inline markdown (`**bold**` and `` `code` ``) into plain segments.
pub fn parse_inline_markdown(input: &str) -> Vec<InlineSegment> {
    let mut out = Vec::new();
    let mut rest = input;

    while !rest.is_empty() {
        let next_bold = rest.find("**");
        let next_code = rest.find('`');

        let next_special = match (next_bold, next_code) {
            (Some(b), Some(c)) => {
                if b <= c {
                    Some((b, true))
                } else {
                    Some((c, false))
                }
            }
            (Some(b), None) => Some((b, true)),
            (None, Some(c)) => Some((c, false)),
            (None, None) => None,
        };

        let Some((idx, is_bold)) = next_special else {
            push_segment(&mut out, rest, InlineStyle::Normal);
            break;
        };

        if idx > 0 {
            push_segment(&mut out, &rest[..idx], InlineStyle::Normal);
        }

        if is_bold {
            let after_open = &rest[idx + 2..];
            if let Some(close) = after_open.find("**")
                && close > 0
            {
                let inner = &after_open[..close];
                // Allow inline `code` inside `**...**` cleanly
                if inner.contains('`') {
                    for seg in parse_inline_code_only(inner, InlineStyle::Bold) {
                        push_segment(&mut out, &seg.text, seg.style);
                    }
                } else {
                    push_segment(&mut out, inner, InlineStyle::Bold);
                }
                rest = &after_open[close + 2..];
            } else {
                push_segment(&mut out, "**", InlineStyle::Normal);
                rest = after_open;
            }
        } else {
            let after_open = &rest[idx + 1..];
            if let Some(close) = after_open.find('`')
                && close > 0
            {
                push_segment(&mut out, &after_open[..close], InlineStyle::Code);
                rest = &after_open[close + 1..];
            } else {
                push_segment(&mut out, "`", InlineStyle::Normal);
                rest = after_open;
            }
        }
    }

    out
}

fn parse_inline_code_only(input: &str, default_style: InlineStyle) -> Vec<InlineSegment> {
    let mut out = Vec::new();
    let mut rest = input;
    while !rest.is_empty() {
        let Some(idx) = rest.find('`') else {
            push_segment(&mut out, rest, default_style);
            break;
        };
        if idx > 0 {
            push_segment(&mut out, &rest[..idx], default_style);
        }
        let after_open = &rest[idx + 1..];
        if let Some(close) = after_open.find('`')
            && close > 0
        {
            push_segment(&mut out, &after_open[..close], InlineStyle::Code);
            rest = &after_open[close + 1..];
        } else {
            push_segment(&mut out, "`", default_style);
            rest = after_open;
        }
    }
    out
}

fn push_segment(out: &mut Vec<InlineSegment>, text: &str, style: InlineStyle) {
    if text.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.style == style
    {
        last.text.push_str(text);
        return;
    }
    out.push(InlineSegment {
        text: text.to_string(),
        style,
    });
}

/// Build a GPUI `StyledText` element with bold titles and monospace inline code styling.
pub fn build_rich_release_text(
    markdown_line: &str,
    base_color: Hsla,
    theme: &JetBrainsDarkTheme,
) -> StyledText {
    let segments = parse_inline_markdown(markdown_line);
    let mut plain = String::with_capacity(markdown_line.len());
    let mut spans: Vec<(Range<usize>, InlineStyle)> = Vec::with_capacity(segments.len());

    for seg in segments {
        let start = plain.len();
        if seg.style == InlineStyle::Code {
            plain.push('\u{2009}');
            plain.push_str(&seg.text);
            plain.push('\u{2009}');
        } else {
            plain.push_str(&seg.text);
        }
        let end = plain.len();
        if end > start {
            spans.push((start..end, seg.style));
        }
    }

    let ui_normal = Font {
        family: SharedString::from(UI_FONT_FAMILY),
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
        ..Default::default()
    };
    let ui_bold = Font {
        family: SharedString::from(UI_FONT_FAMILY),
        weight: FontWeight::SEMIBOLD,
        style: FontStyle::Normal,
        ..Default::default()
    };
    let mono = code_font(FontWeight::MEDIUM, FontStyle::Normal);
    let code_bg = if theme.is_dark {
        gpui::rgba(0xffffff12).into()
    } else {
        gpui::rgba(0x0000000d).into()
    };

    let runs: Vec<TextRun> = spans
        .into_iter()
        .map(|(range, style)| match style {
            InlineStyle::Normal => TextRun {
                len: range.len(),
                font: ui_normal.clone(),
                color: base_color,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            InlineStyle::Bold => TextRun {
                len: range.len(),
                font: ui_bold.clone(),
                color: theme.text_bright,
                background_color: None,
                underline: None,
                strikethrough: None,
            },
            InlineStyle::Code => TextRun {
                len: range.len(),
                font: mono.clone(),
                color: theme.text_bright,
                background_color: Some(code_bg),
                underline: None,
                strikethrough: None,
            },
        })
        .collect();

    StyledText::new(plain).with_runs(runs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_embedded_changelog_contains_current_version() {
        let entry = current_version_release_notes().unwrap_or_else(|| {
            panic!(
                "CHANGELOG.md must contain a valid bilingual section for current version v{CURRENT_VERSION}"
            )
        });
        assert_eq!(entry.version, CURRENT_VERSION);
        assert!(
            !entry.en.is_empty(),
            "CHANGELOG.md v{CURRENT_VERSION} must include ### English entries"
        );
        assert!(
            !entry.zh.is_empty(),
            "CHANGELOG.md v{CURRENT_VERSION} must include ### 简体中文 entries"
        );
    }

    #[test]
    fn test_parse_categorized_bilingual_changelog() {
        let sample = r#"# Changelog

## [v0.1.0] - 2026-12-20

### English
#### New Features
- **Baseline Snapshot (`Pin`)**: Review only changes since your last review round.
  - Auto-pins on `Copy` of AI review notes.
  - Supports single-hunk revert back to snapshot.
#### Bug Fixes
- Fixed `⌘Z` undo restoring stale buffer.

### 简体中文
#### 新增功能
- **本轮改动快照（`Pin`）**：仅回审上一轮之后的新增改动。
  - 点击 AI 批注 `Copy` 时自动锁定基线。
#### 问题修复
- 修复 `⌘Z` 撤销恢复旧内容的问题。

## [v0.0.9]
### English
- Older item.
"#;

        let entry = parse_changelog_for_version(sample, "0.1.0").expect("should parse v0.1.0");
        assert_eq!(entry.tag, "v0.1.0");
        assert_eq!(entry.en.len(), 2);
        assert_eq!(entry.en[0].title.as_deref(), Some("New Features"));
        assert_eq!(entry.en[0].items.len(), 1);
        assert_eq!(entry.en[0].items[0].sub_items.len(), 2);
        assert_eq!(entry.en[1].title.as_deref(), Some("Bug Fixes"));
        assert_eq!(entry.zh.len(), 2);
        assert_eq!(entry.zh[0].title.as_deref(), Some("新增功能"));
        assert_eq!(entry.zh[0].items[0].sub_items.len(), 1);
        assert_eq!(entry.zh[1].title.as_deref(), Some("问题修复"));
    }

    #[test]
    fn test_inline_markdown_mixed_cjk_and_code() {
        let segs = parse_inline_markdown(
            "**修复 Windows 启动问题（`Gitty.exe`）**：分离 `bin\\gitty.exe` 路径。",
        );
        assert_eq!(
            segs,
            vec![
                InlineSegment {
                    text: "修复 Windows 启动问题（".to_string(),
                    style: InlineStyle::Bold,
                },
                InlineSegment {
                    text: "Gitty.exe".to_string(),
                    style: InlineStyle::Code,
                },
                InlineSegment {
                    text: "）".to_string(),
                    style: InlineStyle::Bold,
                },
                InlineSegment {
                    text: "：分离 ".to_string(),
                    style: InlineStyle::Normal,
                },
                InlineSegment {
                    text: "bin\\gitty.exe".to_string(),
                    style: InlineStyle::Code,
                },
                InlineSegment {
                    text: " 路径。".to_string(),
                    style: InlineStyle::Normal,
                },
            ]
        );
    }

    #[test]
    fn test_should_show_upgrade_notes_rules() {
        // Fresh install -> silent
        assert!(!should_show_upgrade_notes(false, None, "0.0.9"));
        // Upgraded from older version before tracking field existed -> show
        assert!(should_show_upgrade_notes(true, None, "0.0.9"));
        // Upgraded from 0.0.8 -> 0.0.9 -> show
        assert!(should_show_upgrade_notes(true, Some("0.0.8"), "0.0.9"));
        // Same version -> silent
        assert!(!should_show_upgrade_notes(true, Some("0.0.9"), "0.0.9"));
        // Downgrade -> silent
        assert!(!should_show_upgrade_notes(true, Some("0.1.0"), "0.0.9"));
    }

    #[test]
    fn test_pick_higher_version_monotonic() {
        assert_eq!(pick_higher_version(None, None), None);
        assert_eq!(
            pick_higher_version(None, Some("0.1.0")).as_deref(),
            Some("0.1.0")
        );
        assert_eq!(
            pick_higher_version(Some("0.0.9"), Some("0.1.0")).as_deref(),
            Some("0.1.0")
        );
        assert_eq!(
            pick_higher_version(Some("0.1.0"), Some("0.0.9")).as_deref(),
            Some("0.1.0")
        );
        assert_eq!(
            pick_higher_version(Some("0.1.0"), Some("0.1.0")).as_deref(),
            Some("0.1.0")
        );
    }
}
