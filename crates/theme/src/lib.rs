pub mod icons;

use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};

use gpui::{Hsla, TextSystem, rgb, rgba};

static ACTIVE_IS_DARK: AtomicBool = AtomicBool::new(true);

/// Embedded JetBrains Mono font family extracted from Android Studio.
pub const CODE_FONT_FAMILY: &str = "JetBrains Mono";
#[cfg(target_os = "macos")]
pub const UI_FONT_FAMILY: &str = ".SystemUIFont";
#[cfg(target_os = "windows")]
pub const UI_FONT_FAMILY: &str = "Segoe UI";
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub const UI_FONT_FAMILY: &str = "sans-serif";

pub const JETBRAINS_MONO_REGULAR: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Regular.ttf");
pub const JETBRAINS_MONO_BOLD: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Bold.ttf");
pub const JETBRAINS_MONO_ITALIC: &[u8] =
    include_bytes!("../../../assets/fonts/JetBrainsMono-Italic.ttf");

/// Load embedded JetBrains Mono fonts into GPUI's text system at startup.
pub fn register_embedded_fonts(text_system: &TextSystem) -> anyhow::Result<()> {
    text_system.add_fonts(vec![
        Cow::Borrowed(JETBRAINS_MONO_REGULAR),
        Cow::Borrowed(JETBRAINS_MONO_BOLD),
        Cow::Borrowed(JETBRAINS_MONO_ITALIC),
    ])
}

/// Compact modern IDE spacing and density constants.
pub mod metrics {
    pub const TOP_BAR_HEIGHT: f32 = 40.0;
    pub const SUB_TOOLBAR_HEIGHT: f32 = 34.0;
    pub const TREE_ROW_HEIGHT: f32 = 26.0;
    pub const LOG_ROW_HEIGHT: f32 = 28.0;
    pub const DEFAULT_SIDEBAR_WIDTH: f32 = 304.0;
    pub const MIN_SIDEBAR_WIDTH: f32 = 220.0;
    pub const MAX_SIDEBAR_WIDTH: f32 = 540.0;
    pub const CENTER_GUTTER_WIDTH: f32 = 48.0;
    pub const LINE_NUMBER_WIDTH: f32 = 46.0;
    pub const DEFAULT_CODE_FONT_SIZE: f32 = 14.5;
    pub const MIN_CODE_FONT_SIZE: f32 = 10.0;
    pub const MAX_CODE_FONT_SIZE: f32 = 22.0;
    pub const CODE_LINE_HEIGHT_RATIO: f32 = 1.5;
    pub const UI_FONT_SIZE: f32 = 13.0;
    pub const UI_SMALL_FONT_SIZE: f32 = 12.0;

    pub fn code_line_height(font_size: f32) -> f32 {
        (font_size * CODE_LINE_HEIGHT_RATIO).round().max(17.0)
    }
}

/// Modern deep-obsidian IDE palette for Gitty (inspired by IntelliJ Islands Dark + Linear/Zed):
/// eliminates muddy mid-gray wash while keeping low-saturation eye-friendly Diff blocks.
#[derive(Debug, Clone, Copy)]
pub struct JetBrainsDarkTheme {
    pub is_dark: bool,
    // Layered Deep Obsidian Surfaces
    pub editor_bg: Hsla,
    pub panel_bg: Hsla,
    pub toolbar_bg: Hsla,
    pub titlebar_bg: Hsla,
    pub surface_elevated: Hsla,
    pub input_bg: Hsla,
    pub border: Hsla,
    pub border_strong: Hsla,
    pub border_focus: Hsla,

    // Interactive States
    pub list_selected: Hsla,
    pub list_selected_inactive: Hsla,
    pub list_hover: Hsla,
    pub button_bg: Hsla,
    pub button_hover: Hsla,
    pub button_primary: Hsla,
    pub button_primary_hover: Hsla,
    pub checkbox_border: Hsla,
    pub checkbox_checked: Hsla,
    pub caret_line_bg: Hsla,
    pub code_selection_bg: Hsla,
    pub code_caret: Hsla,

    // Typography
    pub text_primary: Hsla,
    pub text_bright: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub line_number: Hsla,
    pub line_number_active: Hsla,

    // Git Status Colors
    pub git_modified: Hsla,
    pub git_added: Hsla,
    pub git_deleted: Hsla,
    pub git_untracked: Hsla,
    pub git_conflict: Hsla,
    pub git_renamed: Hsla,

    // Eye-Friendly Low-Saturation Diff Colors
    pub diff_added_line: Hsla,
    pub diff_added_word: Hsla,
    pub diff_added_gutter: Hsla,
    pub diff_added_connector: Hsla,

    pub diff_modified_line: Hsla,
    pub diff_modified_word: Hsla,
    pub diff_modified_gutter: Hsla,
    pub diff_modified_connector: Hsla,

    pub diff_deleted_line: Hsla,
    pub diff_deleted_word: Hsla,
    pub diff_deleted_gutter: Hsla,
    pub diff_deleted_connector: Hsla,

    pub diff_filler_bg: Hsla,
    pub diff_folded_bg: Hsla,
    pub diff_folded_hover: Hsla,
    pub diff_active_hunk_border: Hsla,
    pub search_match_bg: Hsla,
    pub search_current_bg: Hsla,

    // Syntax Highlighting (Islands Dark refined)
    pub syn_keyword: Hsla,
    pub syn_string: Hsla,
    pub syn_comment: Hsla,
    pub syn_doc_comment: Hsla,
    pub syn_function: Hsla,
    pub syn_number: Hsla,
    pub syn_type: Hsla,
    pub syn_constant: Hsla,
    pub syn_attribute: Hsla,
    pub syn_tag: Hsla,
    pub syn_operator: Hsla,
    pub syn_plain: Hsla,

    // Semantic / Status Badges
    pub badge_branch_bg: Hsla,
    pub badge_branch_fg: Hsla,
    pub badge_remote_bg: Hsla,
    pub badge_remote_fg: Hsla,
    pub badge_tag_bg: Hsla,
    pub badge_tag_fg: Hsla,
    pub error_bg: Hsla,
    pub error_fg: Hsla,
    pub success_bg: Hsla,
    pub success_fg: Hsla,
    pub warning_bg: Hsla,
    pub warning_fg: Hsla,
}

impl Default for JetBrainsDarkTheme {
    fn default() -> Self {
        Self::dark()
    }
}

impl JetBrainsDarkTheme {
    pub fn set_active_dark(is_dark: bool) {
        ACTIVE_IS_DARK.store(is_dark, Ordering::Relaxed);
    }

    pub fn current() -> Self {
        Self::for_dark(ACTIVE_IS_DARK.load(Ordering::Relaxed))
    }

    pub fn for_dark(is_dark: bool) -> Self {
        if is_dark {
            Self::dark()
        } else {
            Self::light()
        }
    }

    pub fn dark() -> Self {
        Self {
            is_dark: true,
            // Deep obsidian-slate surfaces (crisp Linear/Zed hierarchy, calm contrast)
            editor_bg: rgb(0x111318).into(),
            panel_bg: rgb(0x16181f).into(),
            toolbar_bg: rgb(0x16181f).into(),
            titlebar_bg: rgb(0x13151b).into(),
            surface_elevated: rgb(0x212530).into(),
            input_bg: rgb(0x111318).into(),
            border: rgb(0x232732).into(),
            border_strong: rgb(0x333947).into(),
            border_focus: rgb(0x4c8dff).into(),

            // Interactive States
            list_selected: rgb(0x1e3252).into(),
            list_selected_inactive: rgb(0x232833).into(),
            list_hover: rgb(0x1f232d).into(),
            button_bg: rgb(0x20242e).into(),
            button_hover: rgb(0x2d3342).into(),
            button_primary: rgb(0x2f6feb).into(),
            button_primary_hover: rgb(0x3d7ef5).into(),
            checkbox_border: rgb(0x4a5160).into(),
            checkbox_checked: rgb(0x3b7df8).into(),
            caret_line_bg: rgb(0x1a1e26).into(),
            code_selection_bg: rgb(0x264b7a).into(),
            code_caret: rgb(0xe8eef8).into(),

            // Typography
            text_primary: rgb(0xd6dae3).into(),
            text_bright: rgb(0xf2f4f8).into(),
            text_secondary: rgb(0x949ba8).into(),
            text_muted: rgb(0x606778).into(),
            line_number: rgb(0x484f5e).into(),
            line_number_active: rgb(0x9ca4b5).into(),

            // Git Status
            git_modified: rgb(0x669dff).into(),
            git_added: rgb(0x5ec277).into(),
            git_deleted: rgb(0x8890a0).into(),
            git_untracked: rgb(0xe0786c).into(),
            git_conflict: rgb(0xf75e6e).into(),
            git_renamed: rgb(0x669dff).into(),

            // Modern Low-Saturation Diff Tints on #13151A
            diff_added_line: rgb(0x15271e).into(),
            diff_added_word: rgb(0x214c35).into(),
            diff_added_gutter: rgb(0x3fb968).into(),
            diff_added_connector: rgba(0x1f402ecc).into(),

            diff_modified_line: rgb(0x152336).into(),
            diff_modified_word: rgb(0x24446e).into(),
            diff_modified_gutter: rgb(0x4c8dff).into(),
            diff_modified_connector: rgba(0x213a5ecc).into(),

            diff_deleted_line: rgb(0x26191d).into(),
            diff_deleted_word: rgb(0x4a262e).into(),
            diff_deleted_gutter: rgb(0xd66874).into(),
            diff_deleted_connector: rgba(0x3d2228cc).into(),

            diff_filler_bg: rgb(0x17191f).into(),
            diff_folded_bg: rgb(0x1a1d24).into(),
            diff_folded_hover: rgb(0x232732).into(),
            diff_active_hunk_border: rgb(0x5c9aff).into(),
            search_match_bg: rgb(0x1c4a5c).into(),
            search_current_bg: rgb(0x2f6b3d).into(),

            // Syntax Highlighting (distinct semantic hues on deep obsidian)
            syn_keyword: rgb(0xd98c65).into(),
            syn_string: rgb(0x73c27e).into(),
            syn_comment: rgb(0x6e7687).into(),
            syn_doc_comment: rgb(0x648f73).into(),
            syn_function: rgb(0x61b2ff).into(),
            syn_number: rgb(0x3bc4d1).into(),
            syn_type: rgb(0xe5c07b).into(),
            syn_constant: rgb(0xd188c6).into(),
            syn_attribute: rgb(0xc8c26b).into(),
            syn_tag: rgb(0xe87d7d).into(),
            syn_operator: rgb(0x949ba8).into(),
            syn_plain: rgb(0xd6dae3).into(),

            // Badges & Feedback
            badge_branch_bg: rgb(0x1c2b47).into(),
            badge_branch_fg: rgb(0x82b1ff).into(),
            badge_remote_bg: rgb(0x292038).into(),
            badge_remote_fg: rgb(0xc8a2fa).into(),
            badge_tag_bg: rgb(0x332818).into(),
            badge_tag_fg: rgb(0xf2c55c).into(),
            error_bg: rgb(0x381e22).into(),
            error_fg: rgb(0xf28b92).into(),
            success_bg: rgb(0x193022).into(),
            success_fg: rgb(0x7ad492).into(),
            warning_bg: rgb(0x332818).into(),
            warning_fg: rgb(0xf2c55c).into(),
        }
    }

    /// Refined JetBrains New UI Light palette: crisp paper canvas, subtle slate borders,
    /// low-saturation eye-friendly Diff tints, and high-contrast syntax colors.
    pub fn light() -> Self {
        Self {
            is_dark: false,
            editor_bg: rgb(0xffffff).into(),
            panel_bg: rgb(0xf7f8fa).into(),
            toolbar_bg: rgb(0xf7f8fa).into(),
            titlebar_bg: rgb(0xf1f3f7).into(),
            surface_elevated: rgb(0xffffff).into(),
            input_bg: rgb(0xffffff).into(),
            border: rgb(0xe4e7ef).into(),
            border_strong: rgb(0xc9cfd9).into(),
            border_focus: rgb(0x2b6ce6).into(),

            list_selected: rgb(0xdce8ff).into(),
            list_selected_inactive: rgb(0xe6eaf2).into(),
            list_hover: rgb(0xedf0f6).into(),
            button_bg: rgb(0xffffff).into(),
            button_hover: rgb(0xe0e5ef).into(),
            button_primary: rgb(0x2b6ce6).into(),
            button_primary_hover: rgb(0x1f5ed6).into(),
            checkbox_border: rgb(0x9ea6b8).into(),
            checkbox_checked: rgb(0x3574f0).into(),
            caret_line_bg: rgb(0xf2f6ff).into(),
            code_selection_bg: rgb(0xb8d4fa).into(),
            code_caret: rgb(0x1e222b).into(),

            text_primary: rgb(0x222630).into(),
            text_bright: rgb(0x11141c).into(),
            text_secondary: rgb(0x555d6e).into(),
            text_muted: rgb(0x828b9c).into(),
            line_number: rgb(0x9ca4b3).into(),
            line_number_active: rgb(0x303746).into(),

            git_modified: rgb(0x1b63d6).into(),
            git_added: rgb(0x1e874b).into(),
            git_deleted: rgb(0x778091).into(),
            git_untracked: rgb(0xc44536).into(),
            git_conflict: rgb(0xd93848).into(),
            git_renamed: rgb(0x1b63d6).into(),

            diff_added_line: rgb(0xe7f6eb).into(),
            diff_added_word: rgb(0xbde7c8).into(),
            diff_added_gutter: rgb(0x3ab064).into(),
            diff_added_connector: rgba(0xd2efd9cc).into(),

            diff_modified_line: rgb(0xe7f0fe).into(),
            diff_modified_word: rgb(0xc2dafc).into(),
            diff_modified_gutter: rgb(0x4688f5).into(),
            diff_modified_connector: rgba(0xd0e2fdcc).into(),

            diff_deleted_line: rgb(0xfceced).into(),
            diff_deleted_word: rgb(0xf5c2c7).into(),
            diff_deleted_gutter: rgb(0xd95663).into(),
            diff_deleted_connector: rgba(0xf7d2d6cc).into(),

            diff_filler_bg: rgb(0xf3f5f8).into(),
            diff_folded_bg: rgb(0xf1f3f7).into(),
            diff_folded_hover: rgb(0xe5e9f2).into(),
            diff_active_hunk_border: rgb(0x3574f0).into(),
            search_match_bg: rgb(0xfde8a9).into(),
            search_current_bg: rgb(0xf7c552).into(),

            // Syntax Highlighting (high-contrast distinct hues on crisp paper)
            syn_keyword: rgb(0x0033b3).into(),
            syn_string: rgb(0x0a7b34).into(),
            syn_comment: rgb(0x7c8594).into(),
            syn_doc_comment: rgb(0x4f7a47).into(),
            syn_function: rgb(0x795e26).into(),
            syn_number: rgb(0xc2410c).into(),
            syn_type: rgb(0x0b7285).into(),
            syn_constant: rgb(0x871094).into(),
            syn_attribute: rgb(0x9a6700).into(),
            syn_tag: rgb(0xb42318).into(),
            syn_operator: rgb(0x4b5563).into(),
            syn_plain: rgb(0x1f2328).into(),

            badge_branch_bg: rgb(0xdfe9fc).into(),
            badge_branch_fg: rgb(0x1d5bd6).into(),
            badge_remote_bg: rgb(0xefe5fa).into(),
            badge_remote_fg: rgb(0x6e38b8).into(),
            badge_tag_bg: rgb(0xfdf1d6).into(),
            badge_tag_fg: rgb(0x9e6700).into(),
            error_bg: rgb(0xfde8ea).into(),
            error_fg: rgb(0xc73340).into(),
            success_bg: rgb(0xe3f5e9).into(),
            success_fg: rgb(0x1b7a43).into(),
            warning_bg: rgb(0xfef3d9).into(),
            warning_fg: rgb(0x9a6300).into(),
        }
    }

    /// Commit Graph branch lane colors.
    pub fn graph_lane_color(&self, lane: usize) -> Hsla {
        const PALETTE: [u32; 8] = [
            0x4c8dff, // Sapphire Blue
            0x5ec277, // Emerald Green
            0xc882e8, // Amethyst Purple
            0xe8935a, // Warm Amber
            0x42c2b5, // Cyan Teal
            0xf2c55c, // Gold
            0xeb737c, // Coral Rose
            0x82b1ff, // Sky Blue
        ];
        rgb(PALETTE[lane % PALETTE.len()]).into()
    }
}
