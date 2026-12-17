use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, Context, CursorStyle, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, ScrollHandle,
    ScrollStrategy, SharedString, Subscription, UTF16Selection, UniformListScrollHandle, Window,
    WindowAppearance, WindowControlArea, actions, div, prelude::*, px, svg, uniform_list,
};
use jetdiff_diff_engine::{
    ConflictResolution, DiffOptions, MergeDisplayRow, SideRow, compute_diff,
};
use jetdiff_git_core::{
    AuthorInfo, BlameLine, BranchList, ChangedFile, CheckState, CommitEntry, FileStatus,
    FileTreeNode, GitOpOutcome, GitResetMode, LogFilter, MultiCommitFile, PartialFileCommit,
    RepoInfo, StashEntry, SubRepoInfo, WorktreeInfo, WorktreeMergeOutcome, WorktreeMergeStrategy,
    abort_merge, add_file_to_git, build_file_tree, canonicalize_clean,
    capture_working_tree_snapshot, checkout_branch, checkout_remote_branch, cherry_pick_commit,
    collect_dir_keys, collect_node_paths, commit_partial, compute_group_check_state,
    create_and_checkout_branch, create_branch_at_commit, create_tag_at_commit,
    default_worktree_merge_message, delete_file_from_repo, delete_local_branch, delete_local_tag,
    delete_remote_branch, delete_remote_tag, discover_repo_root, discover_sub_repos, fetch,
    file_patch_text, full_commit_message, git_blame, git_common_dir, git_log, is_merge_in_progress,
    last_commit_message, list_authors, list_branches, list_stashes, list_top_level_dirs,
    list_tracked_files, list_worktrees, merge_ref_into_head, merge_worktree_into_base,
    multi_commit_changed_files, prune_worktrees, pull, push, push_branch, push_tag,
    push_to_target, read_commit_diff_contents, read_merge_stages, read_stash_file_contents,
    read_working_diff_contents, read_working_diff_contents_against, rebase_head_onto,
    remove_worktree, rename_branch, repo_info, reset_branch_to_commit, resolve_conflict_delete,
    resolve_conflict_file, resolve_conflict_side, restore_file_from_commit, revert_commit,
    revert_hunk_on_disk, rollback_file, stash_apply, stash_changed_files, stash_drop, stash_pop,
    stash_push, status, status_vs_base, status_vs_snapshot, strip_windows_verbatim_prefix,
    validate_push_ref_name, write_working_file_on_disk, inspect_push_plan,
};
use jetdiff_syntax::{highlight_file, is_fast_inline_highlight};
use jetdiff_theme::{JetBrainsDarkTheme, UI_FONT_FAMILY, icons, metrics};

use crate::ai_commit::{
    AiCommitConfig, AiProviderKind, CommitDiffTarget, CommitLanguage, DetectedAiBackends,
    detect_ai_backends, generate_commit_message, load_ai_config, resolve_backend,
    resolve_conflict_with_ai, save_ai_config,
};
use crate::code_editor::{
    CodeEditorBuffer, ReadOnlySelection, TextPos, snap_char_boundary, utf8_to_utf16, utf16_to_utf8,
    word_range_at,
};
use crate::diff_pane::{
    DiffCallbacks, DiffPaneLayoutCache, DiffRenderProps, DiffReviewProps, DiffViewMode, LoadedDiff,
    SearchHit, SplitDragEdge, compute_search_hits, render_diff_pane,
    side_by_side_display_row_for_line,
};
use crate::external_editor::{
    DetectedEditor, ExternalEditorId, ProjectKind, detect_installed_editors, detect_project_kind,
    open_file_in_editor, resolve_preferred_editor_for_kind,
};
use crate::log_pane::{
    DateRangePreset, LogCallbacks, LogFilterMenu, LogRefKind, LogRenderProps,
    extract_tracked_dirs, filter_repo_paths, render_log_view,
};
use crate::merge_pane::{
    LoadedMerge3, MergeCaret, MergePaneCallbacks, MergePaneProps, render_merge_pane,
};
use crate::push_modal::{
    PushModalState, PushOutcomeSummary, PushRepoItem, default_set_upstream,
    format_push_success_banner, matches_existing_upstream, validate_repo_push_readiness,
};
use crate::release_notes::{
    ReleaseNotesEntry, ReleaseNotesLang, build_rich_release_text, current_version_release_notes,
    pick_higher_version, should_show_upgrade_notes,
};
use crate::review::{
    ReviewAnchor, ReviewComment, ReviewDraft, ReviewStatus, detect_updated_comments_for_file,
    extract_code_snippet, format_review_prompt, load_reviews, prune_clean_file_comments,
    save_reviews,
};
use crate::text_input::{TextInput, TextInputEvent};
use crate::ui_helpers::{
    checkbox_visual, file_status_color, file_type_icon, folder_icon, header_icon_action_button,
    icon_button, tree_chevron,
};
use crate::watcher::{RepoWatcher, start_repo_watcher};

actions!(
    jetdiff,
    [
        NextDiff,
        PrevDiff,
        ToggleMaximizeDiff,
        RollbackSelected,
        FocusCommitMessage,
        OpenPushModal,
        ExecuteCommit,
        ToggleFind,
        AddReviewComment,
        EscapeAction,
        SwitchToCommit,
        SwitchToLog,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        NewWindow,
        OpenRepository,
        RefreshRepo,
        SaveInlineEdits,
        UndoAction,
        RedoAction,
        JumpToSource,
        QuitApp,
        CloseWindow,
        MinimizeWindow,
        HideApp,
    ]
);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveView {
    Commit,
    Log,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CommitSidebarTab {
    Changes,
    Stash,
}

#[derive(Debug, Clone)]
struct RepoStashEntry {
    repo_rel: String,
    repo_name: String,
    repo_root: PathBuf,
    entry: StashEntry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreference {
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub fn next(self) -> Self {
        match self {
            Self::System => Self::Light,
            Self::Light => Self::Dark,
            Self::Dark => Self::System,
        }
    }

    pub fn resolve_is_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            Self::Dark => true,
            Self::Light => false,
            Self::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        }
    }

    pub fn icon(self) -> &'static [u8] {
        match self {
            Self::System => icons::THEME_SYSTEM,
            Self::Light => icons::THEME_LIGHT,
            Self::Dark => icons::THEME_DARK,
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Self::System => "Theme: Auto (System) · click for Light",
            Self::Light => "Theme: Light · click for Dark",
            Self::Dark => "Theme: Dark · click for Auto (System)",
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn parse(s: &str) -> Self {
        match s.trim() {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SavedWindowGeometry {
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
}

impl Default for SavedWindowGeometry {
    fn default() -> Self {
        Self {
            width: 1600.0,
            height: 980.0,
            maximized: false,
        }
    }
}

impl SavedWindowGeometry {
    pub fn clamped(width: f32, height: f32, maximized: bool) -> Self {
        Self {
            width: if width.is_finite() {
                width.clamp(720.0, 3840.0).round()
            } else {
                1600.0
            },
            height: if height.is_finite() {
                height.clamp(480.0, 2160.0).round()
            } else {
                980.0
            },
            maximized,
        }
    }
}

pub fn load_saved_window_geometry() -> SavedWindowGeometry {
    load_gitty_config().window_geometry
}

static UPGRADE_NOTES_HANDLED: AtomicBool = AtomicBool::new(false);

#[derive(Debug, Clone)]
pub struct LaunchOptions {
    pub initial_path: Option<PathBuf>,
    pub initial_view: ActiveView,
    pub compare_top_two: bool,
    pub select_file: Option<String>,
    pub initial_blame: bool,
    pub initial_stash: bool,
    pub initial_theme: Option<ThemePreference>,
    pub persist_window_geometry: bool,
    pub show_release_notes: bool,
}

impl LaunchOptions {
    pub fn blank() -> Self {
        Self {
            initial_path: None,
            initial_view: ActiveView::Commit,
            compare_top_two: false,
            select_file: None,
            initial_blame: false,
            initial_stash: false,
            initial_theme: None,
            persist_window_geometry: true,
            show_release_notes: false,
        }
    }

    pub fn for_path(path: PathBuf) -> Self {
        Self {
            initial_path: Some(path),
            ..Self::blank()
        }
    }
}

struct ReleaseNotesModalState {
    entry: ReleaseNotesEntry,
    upgraded_from: Option<String>,
    lang: ReleaseNotesLang,
    scroll_handle: ScrollHandle,
}

struct GittyConfig {
    exists: bool,
    theme_pref: ThemePreference,
    recent_repos: Vec<PathBuf>,
    window_geometry: SavedWindowGeometry,
    last_seen_version: Option<String>,
    preferred_editor: ExternalEditorId,
}

#[derive(Debug, Clone)]
enum ConfirmAction {
    RollbackFile {
        repo_rel: String,
        repo_root: PathBuf,
        file: ChangedFile,
    },
    RollbackFiles {
        items: Vec<(String, PathBuf, ChangedFile)>,
    },
    DeleteFile {
        repo_rel: String,
        repo_root: PathBuf,
        file: ChangedFile,
    },
    DeleteFiles {
        items: Vec<(String, PathBuf, ChangedFile)>,
    },
    DropStash {
        repo_root: PathBuf,
        stash_ref: String,
        message: String,
    },
    DeleteLocalBranch {
        repo_root: PathBuf,
        branch: String,
        force: bool,
    },
    DeleteRemoteBranch {
        repo_root: PathBuf,
        remote_branch: String,
    },
    DeleteLocalTag {
        repo_root: PathBuf,
        tag: String,
    },
    DeleteRemoteTag {
        repo_root: PathBuf,
        tag: String,
    },
    RestoreFileFromCommit {
        repo_root: PathBuf,
        repo_rel: String,
        hash: String,
        short_hash: String,
        path: String,
    },
    RevertHunk {
        repo_root: PathBuf,
        file_key: String,
        file: ChangedFile,
        hunk_id: usize,
    },
    RemoveWorktree {
        main_root: PathBuf,
        wt: WorktreeInfo,
        delete_branch: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChangesScope {
    /// Normal working tree vs HEAD (staging & commit workflow).
    Working,
    /// Worktree review mode: working tree vs `merge-base(main, HEAD)` (branch commits + uncommitted edits).
    BranchReview,
    /// Incremental review mode: working tree vs pinned review snapshot (Diff Since Last Copy / Pin).
    Snapshot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SnapshotOrigin {
    CopiedNotes,
    ManualPin,
}

#[derive(Debug, Clone)]
struct ReviewSnapshot {
    time_label: String,
    origin: SnapshotOrigin,
    /// Per-repository immutable Git tree OID captured at baseline time (`""` for root repo).
    repo_trees: HashMap<String, String>,
    /// Per-repository files changed since `repo_trees[repo_rel]`.
    repo_files: HashMap<String, Vec<ChangedFile>>,
    /// Per-repository file trees built from `repo_files`.
    repo_trees_ui: HashMap<String, Vec<FileTreeNode>>,
}

impl ReviewSnapshot {
    fn total_changed_count(&self) -> usize {
        self.repo_files.values().map(Vec::len).sum()
    }

    fn origin_label(&self) -> &'static str {
        match self.origin {
            SnapshotOrigin::CopiedNotes => "Copied AI notes",
            SnapshotOrigin::ManualPin => "Pinned baseline",
        }
    }

    fn diff_left_label(&self) -> String {
        format!("Snapshot ({})", self.time_label)
    }

    fn diff_subtitle(&self) -> String {
        format!("since {}", self.time_label)
    }
}

#[derive(Debug, Clone)]
struct WorktreeMergeModal {
    source_wt: WorktreeInfo,
    target_wt: WorktreeInfo,
    target_branch: String,
    strategy: WorktreeMergeStrategy,
    cleanup_after_merge: bool,
    auto_commit_dirty: bool,
    merging: bool,
    ai_generating: bool,
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct ContextMenuState {
    repo_rel: String,
    repo_root: PathBuf,
    file: ChangedFile,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
struct LogCommitMenuState {
    repo_root: PathBuf,
    repo_rel: String,
    commit: CommitEntry,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
enum LogCommitModalKind {
    Reset { mode: GitResetMode },
    NewBranch { checkout: bool },
    RenameBranch { old_name: String },
    CreateTag,
}

#[derive(Debug, Clone)]
struct LogRefMenuState {
    repo_root: PathBuf,
    repo_rel: String,
    kind: LogRefKind,
    name: String,
    is_head: bool,
    current_branch: Option<String>,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
struct LogFileMenuState {
    repo_root: PathBuf,
    repo_rel: String,
    commit_hash: String,
    commit_short: String,
    file: ChangedFile,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
struct DiffLineMenuState {
    line: usize,
    is_commit_view: bool,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
struct LogCommitModal {
    repo_root: PathBuf,
    repo_rel: String,
    commit: CommitEntry,
    kind: LogCommitModalKind,
    running: bool,
    error: Option<String>,
}

#[derive(Debug, Clone)]
struct StatusBanner {
    is_error: bool,
    message: String,
}

#[derive(Debug, Clone)]
enum UpdateState {
    Idle,
    Checking,
    Available(crate::updater::UpdateRelease),
    Downloading(crate::updater::UpdateRelease),
    Ready(crate::updater::PreparedUpdate),
}

pub struct JetDiffApp {
    focus_handle: FocusHandle,
    theme: JetBrainsDarkTheme,
    theme_pref: ThemePreference,
    window_geometry: SavedWindowGeometry,
    persist_window_geometry: bool,
    last_seen_version: Option<String>,
    release_notes_modal: Option<ReleaseNotesModalState>,
    bounds_save_gen: u64,
    active_view: ActiveView,

    // Repositories, Recent Projects, Sub-Repositories & Worktrees
    repo_root: Option<PathBuf>,
    repo_common_dir: Option<PathBuf>,
    last_window_title: String,
    recent_repos: Vec<PathBuf>,
    welcome_error: Option<String>,
    opened_tabs: Vec<PathBuf>,
    repo_info: Option<RepoInfo>,
    worktrees: Vec<WorktreeInfo>,
    worktree_menu_open: bool,
    wt_dropdown_scroll: ScrollHandle,
    changes_scope: ChangesScope,
    changes_scope_user_pinned: bool,
    branch_review_base_branch: Option<String>,
    branch_review_base_commit: Option<String>,
    branch_review_files: Vec<ChangedFile>,
    branch_review_tree: Vec<FileTreeNode>,
    review_snapshot: Option<ReviewSnapshot>,
    snapshot_gen: u64,
    merge_in_progress: bool,
    merge_loaded: Option<LoadedMerge3>,
    merge_gen: u64,
    merge_scroll: UniformListScrollHandle,
    merge_editor_focus: FocusHandle,
    merge_raw_diff_override: bool,
    wt_merge_modal: Option<WorktreeMergeModal>,
    wt_merge_message_input: Entity<TextInput>,
    wt_last_merge_strategy: WorktreeMergeStrategy,
    wt_merge_ai_gen: u64,
    branch_menu_open: bool,
    branch_new_mode: bool,
    branch_filter_input: Entity<TextInput>,
    branch_new_input: Entity<TextInput>,
    branch_scroll: ScrollHandle,

    // Inline Code Review Comments (Phase 1: annotate diff & send to Agent)
    review_comments: Vec<ReviewComment>,
    review_loaded_branch: Option<(PathBuf, String)>,
    review_draft: Option<ReviewDraft>,
    review_input: Entity<TextInput>,
    review_popover_open: bool,
    review_popover_scroll: ScrollHandle,
    /// Root repo (index 0) + all discovered Git submodules / nested `.git` sub-repositories.
    sub_repos: Vec<SubRepoInfo>,
    /// Changed files keyed by `repo_rel` (`""` for root repo, `"libs/im_sdk"` for sub-repo).
    sub_repo_files: HashMap<String, Vec<ChangedFile>>,
    /// Built `(tracked_tree, unversioned_tree)` per `repo_rel`.
    sub_repo_trees: HashMap<String, (Vec<FileTreeNode>, Vec<FileTreeNode>)>,
    collapsed_repos: HashSet<String>,

    // Background watcher
    _watcher: Option<RepoWatcher>,
    watcher_rx: Arc<std::sync::Mutex<Option<mpsc::Receiver<()>>>>,

    // Commit View State
    sidebar_tab: CommitSidebarTab,
    changed_files: Vec<ChangedFile>,
    changes_tree: Vec<FileTreeNode>,
    unversioned_tree: Vec<FileTreeNode>,
    tree_view_mode: bool,
    collapsed_dirs: HashSet<String>,
    changes_group_collapsed: bool,
    unversioned_group_collapsed: bool,
    checked_files: HashSet<String>,
    /// Per-file hunk selection override (present only when a subset of hunks is selected).
    partial_hunk_selections: HashMap<String, HashSet<usize>>,
    selected_file_path: Option<String>,
    /// Multi-selected file keys in the left Changes tree (populated via Cmd/Ctrl+Click & Shift+Click).
    selected_file_keys: HashSet<String>,
    sidebar_width: f32,
    dragging_sidebar: bool,
    file_tree_scroll: UniformListScrollHandle,

    // Native Git Stash State (default all collapsed, independent multi-expand)
    stashes: Vec<RepoStashEntry>,
    expanded_stashes: HashSet<(String, String)>,
    stash_files_cache: HashMap<(String, String), Vec<ChangedFile>>,
    active_stash_key: Option<(String, String)>,
    selected_stash_file: Option<(String, String, ChangedFile)>,
    stash_diff_loaded: Option<LoadedDiff>,
    stash_diff_loading: bool,
    stash_dialog_open: bool,
    stash_message_input: Entity<TextInput>,
    stash_scroll: ScrollHandle,
    stash_diff_left_scroll: UniformListScrollHandle,
    stash_diff_right_scroll: UniformListScrollHandle,
    stash_diff_unified_scroll: UniformListScrollHandle,
    stash_diff_layout: DiffPaneLayoutCache,
    stash_expanded_folds: HashSet<usize>,
    stash_active_hunk: Option<usize>,

    // Git Blame (Annotate) State
    blame_enabled: bool,
    commit_blame_lines: Option<Arc<Vec<BlameLine>>>,
    commit_blame_loading: bool,
    log_blame_lines: Option<Arc<Vec<BlameLine>>>,
    log_blame_loading: bool,
    pending_jump_commit_hash: Option<String>,

    // Commit Box State
    commit_input: Entity<TextInput>,
    amend_checked: bool,
    committing: bool,
    status_banner: Option<StatusBanner>,

    // AI Commit Message Generator & Settings
    ai_config: AiCommitConfig,
    ai_detected: DetectedAiBackends,
    ai_generating: bool,
    ai_commit_gen: u64,
    ai_settings_open: bool,
    ai_draft_provider: AiProviderKind,
    ai_draft_language: CommitLanguage,
    ai_cli_model_input: Entity<TextInput>,
    ai_api_url_input: Entity<TextInput>,
    ai_api_key_input: Entity<TextInput>,
    ai_api_model_input: Entity<TextInput>,
    ai_generate_after_save: bool,

    // Commit Diff State
    diff_loaded: Option<LoadedDiff>,
    diff_loading: bool,
    diff_mode: DiffViewMode,
    fold_unchanged: bool,
    ignore_whitespace: bool,
    expanded_folds: HashSet<usize>,
    active_hunk: Option<usize>,
    diff_maximized: bool,
    code_font_size: f32,
    diff_left_scroll: UniformListScrollHandle,
    diff_right_scroll: UniformListScrollHandle,
    diff_unified_scroll: UniformListScrollHandle,
    diff_search_open: bool,
    diff_search_input: Entity<TextInput>,
    diff_search_hits: Vec<SearchHit>,
    diff_search_idx: usize,

    // Right-Pane Live IDE Code Editor & Drag Selection State
    right_editor_focus: FocusHandle,
    code_editor: Option<CodeEditorBuffer>,
    readonly_selection: Option<ReadOnlySelection>,
    log_readonly_selection: Option<ReadOnlySelection>,
    commit_diff_layout: DiffPaneLayoutCache,
    log_diff_layout: DiffPaneLayoutCache,
    diff_split_ratio: f32,
    dragging_diff_split: Option<SplitDragEdge>,
    /// Undo stack for instant one-click hunk reverts: `(repo_root, file_key, rel_path, previous_disk_text)`.
    hunk_revert_undo: Vec<(PathBuf, String, String, String)>,
    cli_installed: bool,
    update_state: UpdateState,

    // Log View State
    show_branches_panel: bool,
    log_repo_rel: String,
    branches: BranchList,
    log_selected_branch: Option<String>,
    log_authors: Vec<AuthorInfo>,
    log_git_me: Option<String>,
    log_selected_authors: HashSet<String>,
    log_author_input: Entity<TextInput>,
    log_selected_date: DateRangePreset,
    log_top_level_dirs: Vec<String>,
    log_tracked_dirs: Vec<String>,
    log_tracked_files: Vec<String>,
    log_open_filter_menu: Option<LogFilterMenu>,
    log_query_input: Entity<TextInput>,
    log_path_input: Entity<TextInput>,
    /// Committed file/folder path filter applied to `git log` (supports `--follow` for files).
    log_path_filter: String,
    log_path_filter_is_dir: bool,
    /// When filtering by a single file, auto-open & keep locked on that file's Diff across commits.
    log_auto_open_history_file: bool,
    log_commits: Arc<Vec<CommitEntry>>,
    log_limit: usize,
    log_loading: bool,
    log_selected_indices: Vec<usize>,
    log_selected_full_message: Option<String>,
    log_last_clicked_idx: Option<usize>,
    log_scroll: UniformListScrollHandle,
    log_branches_scroll: ScrollHandle,
    log_files_scroll: UniformListScrollHandle,
    log_multi_files: Vec<MultiCommitFile>,
    log_commit_files: Vec<ChangedFile>,
    log_commit_tree: Vec<FileTreeNode>,
    log_collapsed_dirs: HashSet<String>,
    log_selected_file: Option<ChangedFile>,
    log_diff_loaded: Option<LoadedDiff>,
    log_diff_loading: bool,
    log_diff_left_scroll: UniformListScrollHandle,
    log_diff_right_scroll: UniformListScrollHandle,
    log_diff_unified_scroll: UniformListScrollHandle,
    log_diff_maximized: bool,
    log_expanded_folds: HashSet<usize>,
    log_active_hunk: Option<usize>,
    log_search_open: bool,
    log_search_input: Entity<TextInput>,
    log_search_hits: Vec<SearchHit>,
    log_search_idx: usize,

    // Overlays
    confirm_modal: Option<ConfirmAction>,
    context_menu: Option<ContextMenuState>,
    log_commit_menu: Option<LogCommitMenuState>,
    log_ref_menu: Option<LogRefMenuState>,
    log_file_menu: Option<LogFileMenuState>,
    diff_line_menu: Option<DiffLineMenuState>,
    log_commit_modal: Option<LogCommitModal>,
    log_modal_primary_input: Entity<TextInput>,
    log_modal_secondary_input: Entity<TextInput>,
    push_modal: Option<PushModalState>,
    push_target_input: Entity<TextInput>,

    // External Editor / IDE Jump-to-Source
    preferred_editor: ExternalEditorId,
    detected_editors: Vec<DetectedEditor>,
    repo_project_kinds: HashMap<PathBuf, ProjectKind>,
    editor_picker_open: bool,

    // Async generation counters (prevent stale background updates)
    open_gen: u64,
    status_gen: u64,
    meta_gen: u64,
    authors_gen: u64,
    diff_gen: u64,
    log_gen: u64,
    log_files_gen: u64,
    log_diff_gen: u64,
    stash_diff_gen: u64,
    commit_blame_gen: u64,
    log_blame_gen: u64,
    auto_save_gen: u64,
    live_hl_gen: u64,
    toast_gen: u64,
    toast_last_seen: Option<String>,
    suppress_watcher_until: Option<std::time::Instant>,
    initial_select_file: Option<String>,
    initial_compare_top_two: bool,

    _subscriptions: Vec<Subscription>,
}

impl Focusable for JetDiffApp {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl JetDiffApp {
    pub fn new(
        opts: LaunchOptions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let commit_input =
            cx.new(|cx| TextInput::new("Write a commit message…", true, cx).with_borderless(true));
        let stash_message_input = cx.new(|cx| TextInput::new("Stash message (optional)…", false, cx));
        let diff_search_input = cx.new(|cx| TextInput::new("Find in diff…", false, cx));
        let log_search_input = cx.new(|cx| TextInput::new("Find in diff…", false, cx));
        let log_author_input = cx.new(|cx| TextInput::new("Search users…", false, cx));
        let log_query_input = cx.new(|cx| TextInput::new("Text or hash…", false, cx));
        let log_path_input = cx.new(|cx| TextInput::new("Search files or folders…", false, cx));
        let branch_filter_input = cx.new(|cx| TextInput::new("Filter branches…", false, cx));
        let branch_new_input = cx.new(|cx| TextInput::new("New branch name…", false, cx));
        let review_input = cx.new(|cx| {
            TextInput::new("Write a review comment for your AI agent…", true, cx)
                .with_borderless(true)
        });
        let wt_merge_message_input = cx.new(|cx| {
            TextInput::new("Commit message for merged changes…", true, cx).with_borderless(true)
        });
        let merge_editor_focus = cx.focus_handle();
        let ai_config = load_ai_config();
        let ai_draft_provider = ai_config.provider;
        let ai_draft_language = ai_config.language;
        let ai_cli_model_input =
            cx.new(|cx| TextInput::new("Optional (leave blank to use CLI default)", false, cx));
        let ai_api_url_input = cx.new(|cx| {
            TextInput::new("https://api.openai.com/v1 or http://127.0.0.1:11434/v1", false, cx)
        });
        let ai_api_key_input =
            cx.new(|cx| TextInput::new("sk-... (optional for local Ollama)", false, cx));
        let ai_api_model_input =
            cx.new(|cx| TextInput::new("gpt-4o-mini / deepseek-chat / qwen2.5-coder", false, cx));
        let log_modal_primary_input = cx.new(|cx| TextInput::new("Name…", false, cx));
        let log_modal_secondary_input =
            cx.new(|cx| TextInput::new("Annotation message (optional)…", false, cx));
        let push_target_input = cx.new(|cx| TextInput::new("Target branch…", false, cx));

        let saved_cfg = load_gitty_config();
        let saved_theme_pref = saved_cfg.theme_pref;
        let saved_recent_repos = saved_cfg.recent_repos;
        let saved_window_geometry = saved_cfg.window_geometry;
        let saved_preferred_editor = saved_cfg.preferred_editor;
        let mut last_seen_version = saved_cfg.last_seen_version.clone();
        let mut release_notes_modal: Option<ReleaseNotesModalState> = None;
        let mut should_persist_version = false;

        if opts.show_release_notes {
            if let Some(entry) = current_version_release_notes() {
                let upgraded_from = saved_cfg
                    .last_seen_version
                    .clone()
                    .filter(|v| v != crate::updater::CURRENT_VERSION);
                release_notes_modal = Some(ReleaseNotesModalState {
                    entry,
                    upgraded_from,
                    lang: ReleaseNotesLang::detect_default(),
                    scroll_handle: ScrollHandle::new(),
                });
            }
        } else if opts.persist_window_geometry
            && !UPGRADE_NOTES_HANDLED.swap(true, Ordering::SeqCst)
        {
            if should_show_upgrade_notes(
                saved_cfg.exists,
                saved_cfg.last_seen_version.as_deref(),
                crate::updater::CURRENT_VERSION,
            ) {
                if let Some(entry) = current_version_release_notes() {
                    release_notes_modal = Some(ReleaseNotesModalState {
                        entry,
                        upgraded_from: saved_cfg.last_seen_version.clone(),
                        lang: ReleaseNotesLang::detect_default(),
                        scroll_handle: ScrollHandle::new(),
                    });
                }
                last_seen_version = Some(crate::updater::CURRENT_VERSION.to_string());
                should_persist_version = true;
            } else if !saved_cfg.exists || saved_cfg.last_seen_version.is_none() {
                last_seen_version = Some(crate::updater::CURRENT_VERSION.to_string());
                should_persist_version = true;
            } else {
                // Ensure the dedicated marker file is migrated/kept up to date even when config already matches
                persist_last_seen_version_monotonic(
                    last_seen_version
                        .as_deref()
                        .unwrap_or(crate::updater::CURRENT_VERSION),
                );
            }
        }

        let theme_pref = opts.initial_theme.unwrap_or(saved_theme_pref);
        if should_persist_version {
            save_gitty_config(
                saved_theme_pref,
                &saved_recent_repos,
                saved_window_geometry,
                last_seen_version.as_deref(),
                saved_preferred_editor,
            );
        }
        let initial_is_dark = theme_pref.resolve_is_dark(window.appearance());
        JetBrainsDarkTheme::set_active_dark(initial_is_dark);
        let initial_theme = JetBrainsDarkTheme::for_dark(initial_is_dark);

        let mut subscriptions = Vec::new();

        // Automatically follow macOS Light/Dark system appearance when in System Auto mode
        subscriptions.push(cx.observe_window_appearance(window, |this, window, cx| {
            this.sync_theme_with_window(window, cx);
        }));

        // Remember the user's preferred window size & maximized state (debounced 300ms)
        subscriptions.push(cx.observe_window_bounds(window, |this, window, cx| {
            this.on_window_bounds_changed(window, cx);
        }));

        // Automatically refresh repo status & diff whenever user switches back to Gitty
        // (eliminating stale diff / "changed on disk" friction after external edits).
        subscriptions.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active()
                && this.repo_root.is_some()
                && !this.committing
                && !this.is_code_editor_dirty()
            {
                this.refresh_status_fast_async(None, true, cx);
            }
        }));

        subscriptions.push(cx.subscribe_in(
            &log_modal_primary_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Submit) {
                    this.execute_log_commit_modal(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &log_modal_secondary_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| {
                if matches!(event, TextInputEvent::Submit) {
                    this.execute_log_commit_modal(window, cx);
                }
            },
        ));
        subscriptions.push(cx.subscribe_in(
            &push_target_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.on_push_target_branch_changed(cx),
                TextInputEvent::Submit => this.execute_push_modal(cx),
                TextInputEvent::Escape => {
                    if !this.push_modal.as_ref().is_some_and(|m| m.pushing) {
                        this.push_modal = None;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &commit_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => this.trigger_commit(false, window, cx),
                TextInputEvent::Escape => {
                    window.focus(&this.focus_handle, cx);
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &stash_message_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    this.stash_dialog_open = false;
                    this.stash_checked_or_all_async(cx);
                    window.focus(&this.focus_handle, cx);
                }
                TextInputEvent::Escape => {
                    this.stash_dialog_open = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &diff_search_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.recompute_commit_search(cx),
                TextInputEvent::Submit => this.jump_commit_search(true, cx),
                TextInputEvent::Escape => {
                    this.diff_search_open = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &log_search_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => this.recompute_log_search(cx),
                TextInputEvent::Submit => this.jump_log_search(true, cx),
                TextInputEvent::Escape => {
                    this.log_search_open = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &log_author_input,
            window,
            |_this, _, event: &TextInputEvent, _window, cx| {
                if matches!(event, TextInputEvent::Changed) {
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &log_query_input,
            window,
            |this, _, event: &TextInputEvent, _window, cx| match event {
                TextInputEvent::Changed | TextInputEvent::Submit => {
                    this.load_log_async(cx);
                }
                _ => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &log_path_input,
            window,
            |this, inp, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => {
                    cx.notify();
                }
                TextInputEvent::Submit => {
                    let typed = inp.read(cx).text().trim().to_string();
                    if typed.is_empty() {
                        this.apply_log_path_filter(String::new(), cx);
                    } else {
                        let chosen = filter_repo_paths(
                            &typed,
                            &this.log_top_level_dirs,
                            &this.log_tracked_dirs,
                            &this.log_tracked_files,
                            1,
                        )
                        .first()
                        .map(|(p, _)| (*p).to_string())
                        .unwrap_or(typed);
                        this.apply_log_path_filter(chosen, cx);
                    }
                    window.focus(&this.focus_handle, cx);
                }
                TextInputEvent::Escape => {
                    this.log_open_filter_menu = None;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &branch_filter_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Changed => cx.notify(),
                TextInputEvent::Escape => {
                    this.branch_menu_open = false;
                    this.branch_new_mode = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Submit => {}
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &branch_new_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    this.submit_create_branch(window, cx);
                }
                TextInputEvent::Escape => {
                    this.branch_new_mode = false;
                    window.focus(&this.focus_handle, cx);
                    cx.notify();
                }
                TextInputEvent::Changed => cx.notify(),
            },
        ));

        subscriptions.push(cx.subscribe_in(
            &review_input,
            window,
            |this, _, event: &TextInputEvent, window, cx| match event {
                TextInputEvent::Submit => {
                    this.save_review_draft(window, cx);
                }
                TextInputEvent::Escape => {
                    this.cancel_review_draft(window, cx);
                }
                TextInputEvent::Changed => cx.notify(),
            },
        ));

        let focus_handle = cx.focus_handle();
        let right_editor_focus = cx.focus_handle();
        window.focus(&focus_handle, cx);

        let mut app = Self {
            focus_handle,
            theme: initial_theme,
            theme_pref,
            window_geometry: saved_window_geometry,
            persist_window_geometry: opts.persist_window_geometry,
            last_seen_version,
            release_notes_modal,
            bounds_save_gen: 0,
            active_view: opts.initial_view,
            repo_root: None,
            repo_common_dir: None,
            last_window_title: "Gitty".to_string(),
            recent_repos: saved_recent_repos,
            welcome_error: None,
            opened_tabs: Vec::new(),
            repo_info: None,
            worktrees: Vec::new(),
            worktree_menu_open: false,
            wt_dropdown_scroll: ScrollHandle::new(),
            changes_scope: ChangesScope::Working,
            changes_scope_user_pinned: false,
            branch_review_base_branch: None,
            branch_review_base_commit: None,
            branch_review_files: Vec::new(),
            branch_review_tree: Vec::new(),
            review_snapshot: None,
            snapshot_gen: 0,
            merge_in_progress: false,
            merge_loaded: None,
            merge_gen: 0,
            merge_scroll: UniformListScrollHandle::new(),
            merge_editor_focus,
            merge_raw_diff_override: false,
            wt_merge_modal: None,
            wt_merge_message_input,
            wt_last_merge_strategy: WorktreeMergeStrategy::Squash,
            wt_merge_ai_gen: 0,
            branch_menu_open: false,
            branch_new_mode: false,
            branch_filter_input,
            branch_new_input,
            branch_scroll: ScrollHandle::new(),
            review_comments: Vec::new(),
            review_loaded_branch: None,
            review_draft: None,
            review_input,
            review_popover_open: false,
            review_popover_scroll: ScrollHandle::new(),
            sub_repos: Vec::new(),
            sub_repo_files: HashMap::new(),
            sub_repo_trees: HashMap::new(),
            collapsed_repos: HashSet::new(),
            _watcher: None,
            watcher_rx: Arc::new(std::sync::Mutex::new(None)),
            sidebar_tab: if opts.initial_stash {
                CommitSidebarTab::Stash
            } else {
                CommitSidebarTab::Changes
            },
            changed_files: Vec::new(),
            changes_tree: Vec::new(),
            unversioned_tree: Vec::new(),
            tree_view_mode: true,
            collapsed_dirs: HashSet::new(),
            changes_group_collapsed: false,
            unversioned_group_collapsed: false,
            checked_files: HashSet::new(),
            partial_hunk_selections: HashMap::new(),
            selected_file_path: None,
            selected_file_keys: HashSet::new(),
            sidebar_width: metrics::DEFAULT_SIDEBAR_WIDTH,
            dragging_sidebar: false,
            file_tree_scroll: UniformListScrollHandle::new(),
            stashes: Vec::new(),
            expanded_stashes: HashSet::new(),
            stash_files_cache: HashMap::new(),
            active_stash_key: None,
            selected_stash_file: None,
            stash_diff_loaded: None,
            stash_diff_loading: false,
            stash_dialog_open: false,
            stash_message_input,
            stash_scroll: ScrollHandle::new(),
            stash_diff_left_scroll: UniformListScrollHandle::new(),
            stash_diff_right_scroll: UniformListScrollHandle::new(),
            stash_diff_unified_scroll: UniformListScrollHandle::new(),
            stash_diff_layout: DiffPaneLayoutCache::default(),
            stash_expanded_folds: HashSet::new(),
            stash_active_hunk: None,
            blame_enabled: opts.initial_blame,
            commit_blame_lines: None,
            commit_blame_loading: false,
            log_blame_lines: None,
            log_blame_loading: false,
            pending_jump_commit_hash: None,
            commit_input,
            amend_checked: false,
            committing: false,
            status_banner: None,
            ai_config,
            ai_detected: DetectedAiBackends::default(),
            ai_generating: false,
            ai_commit_gen: 0,
            ai_settings_open: false,
            ai_draft_provider,
            ai_draft_language,
            ai_cli_model_input,
            ai_api_url_input,
            ai_api_key_input,
            ai_api_model_input,
            ai_generate_after_save: false,
            diff_loaded: None,
            diff_loading: false,
            diff_mode: DiffViewMode::SideBySide,
            fold_unchanged: false,
            ignore_whitespace: false,
            expanded_folds: HashSet::new(),
            active_hunk: None,
            diff_maximized: false,
            code_font_size: metrics::DEFAULT_CODE_FONT_SIZE,
            diff_left_scroll: UniformListScrollHandle::new(),
            diff_right_scroll: UniformListScrollHandle::new(),
            diff_unified_scroll: UniformListScrollHandle::new(),
            diff_search_open: false,
            diff_search_input,
            diff_search_hits: Vec::new(),
            diff_search_idx: 0,
            right_editor_focus,
            code_editor: None,
            readonly_selection: None,
            log_readonly_selection: None,
            commit_diff_layout: DiffPaneLayoutCache::default(),
            log_diff_layout: DiffPaneLayoutCache::default(),
            diff_split_ratio: 0.5,
            dragging_diff_split: None,
            hunk_revert_undo: Vec::new(),
            cli_installed: is_gitty_cli_installed(),
            update_state: UpdateState::Idle,
            show_branches_panel: true,
            log_repo_rel: String::new(),
            branches: BranchList {
                current: None,
                local: Vec::new(),
                remote: Vec::new(),
                tags: Vec::new(),
            },
            log_selected_branch: None,
            log_authors: Vec::new(),
            log_git_me: None,
            log_selected_authors: HashSet::new(),
            log_author_input,
            log_selected_date: DateRangePreset::All,
            log_top_level_dirs: Vec::new(),
            log_tracked_dirs: Vec::new(),
            log_tracked_files: Vec::new(),
            log_open_filter_menu: None,
            log_query_input,
            log_path_input,
            log_path_filter: String::new(),
            log_path_filter_is_dir: false,
            log_auto_open_history_file: false,
            log_commits: Arc::new(Vec::new()),
            log_limit: 400,
            log_loading: false,
            log_selected_indices: Vec::new(),
            log_selected_full_message: None,
            log_last_clicked_idx: None,
            log_scroll: UniformListScrollHandle::new(),
            log_branches_scroll: ScrollHandle::new(),
            log_files_scroll: UniformListScrollHandle::new(),
            log_multi_files: Vec::new(),
            log_commit_files: Vec::new(),
            log_commit_tree: Vec::new(),
            log_collapsed_dirs: HashSet::new(),
            log_selected_file: None,
            log_diff_loaded: None,
            log_diff_loading: false,
            log_diff_left_scroll: UniformListScrollHandle::new(),
            log_diff_right_scroll: UniformListScrollHandle::new(),
            log_diff_unified_scroll: UniformListScrollHandle::new(),
            log_diff_maximized: false,
            log_expanded_folds: HashSet::new(),
            log_active_hunk: None,
            log_search_open: false,
            log_search_input,
            log_search_hits: Vec::new(),
            log_search_idx: 0,
            confirm_modal: None,
            context_menu: None,
            log_commit_menu: None,
            log_ref_menu: None,
            log_file_menu: None,
            diff_line_menu: None,
            log_commit_modal: None,
            log_modal_primary_input,
            log_modal_secondary_input,
            preferred_editor: saved_preferred_editor,
            detected_editors: Vec::new(),
            repo_project_kinds: HashMap::new(),
            editor_picker_open: false,
            push_modal: None,
            push_target_input,
            open_gen: 0,
            status_gen: 0,
            meta_gen: 0,
            authors_gen: 0,
            diff_gen: 0,
            log_gen: 0,
            log_files_gen: 0,
            log_diff_gen: 0,
            stash_diff_gen: 0,
            commit_blame_gen: 0,
            log_blame_gen: 0,
            auto_save_gen: 0,
            live_hl_gen: 0,
            toast_gen: 0,
            toast_last_seen: None,
            suppress_watcher_until: None,
            initial_select_file: opts.select_file,
            initial_compare_top_two: opts.compare_top_two,
            _subscriptions: subscriptions,
        };

        // Detect installed local AI CLIs & env keys in background (zero startup block)
        app.refresh_ai_detection_async(cx);
        // Detect installed external IDEs/editors in background (zero startup block)
        app.refresh_detected_editors_async(cx);

        // Start lightweight background poll loop for file watcher notifications (zero UI block)
        let watcher_rx_shared = app.watcher_rx.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;

                // Drain file watcher triggers
                let mut watcher_triggered = false;
                if let Ok(guard) = watcher_rx_shared.lock()
                    && let Some(ref rx) = *guard
                {
                    while rx.try_recv().is_ok() {
                        watcher_triggered = true;
                    }
                }

                if this.upgrade().is_none() {
                    break;
                }

                if watcher_triggered {
                    let ok = this.update(cx, |app, cx| {
                        let watcher_suppressed = app
                            .suppress_watcher_until
                            .is_some_and(|until| std::time::Instant::now() < until);
                        if !watcher_suppressed
                            && !app.committing
                            && !app.is_code_editor_dirty()
                        {
                            app.refresh_status_fast_async(None, true, cx);
                        }
                    });
                    if ok.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();

        if let Some(p) = opts.initial_path {
            app.open_repository_path(p, cx);
        }
        app.schedule_update_check(cx);
        app
    }

    fn sync_theme_with_window(&mut self, window: &Window, cx: &mut Context<Self>) {
        let is_dark = self.theme_pref.resolve_is_dark(window.appearance());
        if self.theme.is_dark != is_dark {
            JetBrainsDarkTheme::set_active_dark(is_dark);
            self.theme = JetBrainsDarkTheme::for_dark(is_dark);
            cx.notify();
        }
    }

    fn on_window_bounds_changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        if !self.persist_window_geometry {
            return;
        }
        let maximized = window.is_maximized();
        let vp = window.viewport_size();
        let w: f32 = vp.width.into();
        let h: f32 = vp.height.into();
        // On Windows, minimizing a window fires a transient `(0, 0)` viewport resize event;
        // ignore degenerate sizes so we never overwrite saved window geometry or maximized state.
        if !maximized && (w < 100.0 || h < 100.0) {
            return;
        }
        let next = if maximized {
            SavedWindowGeometry {
                maximized: true,
                ..self.window_geometry
            }
        } else {
            SavedWindowGeometry::clamped(w, h, false)
        };
        if next == self.window_geometry {
            return;
        }
        self.window_geometry = next;
        self.bounds_save_gen = self.bounds_save_gen.wrapping_add(1);
        let epoch = self.bounds_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(300))
                .await;
            let _ = this.update(cx, |app, _| {
                if app.bounds_save_gen == epoch {
                    save_gitty_config(
                        app.theme_pref,
                        &app.recent_repos,
                        app.window_geometry,
                        app.last_seen_version.as_deref(),
                        app.preferred_editor,
                    );
                }
            });
        })
        .detach();
    }

    pub fn repo_root(&self) -> Option<&std::path::Path> {
        self.repo_root.as_deref()
    }

    pub fn repo_common_dir(&self) -> Option<&std::path::Path> {
        self.repo_common_dir.as_deref()
    }

    pub fn show_open_repo_error(&mut self, msg: String, cx: &mut Context<Self>) {
        if self.repo_root.is_none() {
            self.welcome_error = Some(msg);
        } else {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: msg,
            });
        }
        cx.notify();
    }

    fn sync_recent_repos_to_other_windows(&self, cx: &mut Context<Self>) {
        let my_entity = cx.entity_id();
        let recents = self.recent_repos.clone();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                if let Some(wh) = handle.downcast::<JetDiffApp>() {
                    let _ = wh.update(cx, |other, _, cx| {
                        if cx.entity_id() != my_entity && other.recent_repos != recents {
                            other.recent_repos = recents.clone();
                            cx.notify();
                        }
                    });
                }
            }
        });
    }

    fn cycle_theme_preference(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.theme_pref = self.theme_pref.next();
        let pref = self.theme_pref;
        let is_dark = pref.resolve_is_dark(window.appearance());
        JetBrainsDarkTheme::set_active_dark(is_dark);
        self.theme = JetBrainsDarkTheme::for_dark(is_dark);
        save_gitty_config(
            self.theme_pref,
            &self.recent_repos,
            self.window_geometry,
            self.last_seen_version.as_deref(),
            self.preferred_editor,
        );
        let my_win_id = window.window_handle().window_id();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                if handle.window_id() == my_win_id {
                    continue;
                }
                if let Some(wh) = handle.downcast::<JetDiffApp>() {
                    let _ = wh.update(cx, |other, _, cx| {
                        other.theme_pref = pref;
                        other.theme = JetBrainsDarkTheme::for_dark(is_dark);
                        cx.notify();
                    });
                }
            }
        });
        cx.notify();
    }

    fn prompt_open_repository(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.worktree_menu_open = false;
        let requester_win = Some(window.window_handle().window_id());
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Open Git Repository".into()),
        });
        cx.spawn(async move |_, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(chosen) = paths.into_iter().next()
            {
                cx.update(|cx| {
                    crate::open_or_focus_project(chosen, requester_win, cx);
                });
            }
        })
        .detach();
    }

    fn remove_recent_repo(&mut self, target: &PathBuf, cx: &mut Context<Self>) {
        self.recent_repos.retain(|p| p != target);
        save_gitty_config(
            self.theme_pref,
            &self.recent_repos,
            self.window_geometry,
            self.last_seen_version.as_deref(),
            self.preferred_editor,
        );
        self.sync_recent_repos_to_other_windows(cx);
        cx.notify();
    }

    pub fn open_repository_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_gen = self.open_gen.wrapping_add(1);
        let epoch = self.open_gen;
        let current_root = self.repo_root.clone();
        let path_display = path.display().to_string();

        cx.spawn(async move |this, cx| {
            let outcome = cx
                .background_executor()
                .spawn(async move {
                    let root = discover_repo_root(&path)?;
                    let common_dir = git_common_dir(&root).unwrap_or_else(|| root.clone());
                    let root_kind = detect_project_kind(&root);
                    if current_root.as_ref() == Some(&root) {
                        return anyhow::Ok((root, common_dir, root_kind, None, None));
                    }
                    let (tx, rx) = mpsc::channel::<()>();
                    let watcher = start_repo_watcher(root.clone(), move || {
                        let _ = tx.send(());
                    })
                    .ok();
                    anyhow::Ok((root, common_dir, root_kind, watcher, Some(rx)))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.open_gen != epoch {
                    return;
                }
                let (root, common_dir, root_kind, new_watcher, new_rx) = match outcome {
                    Ok(v) => v,
                    Err(_) => {
                        let msg = format!(
                            "“{path_display}” is not a Git repository. Please choose a folder containing a .git repository.",
                        );
                        app.show_open_repo_error(msg, cx);
                        return;
                    }
                };

                app.welcome_error = None;
                app.repo_project_kinds.insert(root.clone(), root_kind);
                // Record at the top of Recent Repositories
                app.recent_repos.retain(|p| p != &root);
                app.recent_repos.insert(0, root.clone());
                app.recent_repos.truncate(10);
                save_gitty_config(
                    app.theme_pref,
                    &app.recent_repos,
                    app.window_geometry,
                    app.last_seen_version.as_deref(),
                    app.preferred_editor,
                );
                app.sync_recent_repos_to_other_windows(cx);

                if app.repo_root.as_ref() == Some(&root) {
                    app.repo_common_dir = Some(common_dir);
                    app.refresh_repo_async(true, cx);
                    return;
                }

                if !app.opened_tabs.contains(&root) {
                    app.opened_tabs.push(root.clone());
                }

                app.repo_root = Some(root);
                app.repo_common_dir = Some(common_dir);
                app.worktree_menu_open = false;
                app.changes_scope = ChangesScope::Working;
                app.changes_scope_user_pinned = false;
                app.branch_review_base_branch = None;
                app.branch_review_base_commit = None;
                app.branch_review_files.clear();
                app.branch_review_tree.clear();
                app.review_snapshot = None;
                app.snapshot_gen = app.snapshot_gen.wrapping_add(1);
                app.merge_in_progress = false;
                app.merge_loaded = None;
                app.merge_gen = app.merge_gen.wrapping_add(1);
                app.merge_raw_diff_override = false;
                app.wt_merge_modal = None;
                app.review_popover_open = false;
                app.review_draft = None;
                app.review_comments.clear();
                app.review_loaded_branch = None;
                app.selected_file_keys.clear();
                app.sub_repos.clear();
                app.sub_repo_files.clear();
                app.sub_repo_trees.clear();
                app.collapsed_repos.clear();
                app.stashes.clear();
                app.expanded_stashes.clear();
                app.stash_files_cache.clear();
                app.active_stash_key = None;
                app.selected_stash_file = None;
                app.stash_diff_loaded = None;
                app.log_repo_rel.clear();
                app.log_selected_authors.clear();
                app.log_selected_date = DateRangePreset::All;
                app.log_open_filter_menu = None;
                app.log_commit_menu = None;
                app.log_ref_menu = None;
                app.log_file_menu = None;
                app.log_commit_modal = None;
                app.push_modal = None;
                app.log_limit = 400;
                app.log_selected_full_message = None;
                app.log_path_filter.clear();
                app.log_path_filter_is_dir = false;
                app.log_auto_open_history_file = false;
                app.log_tracked_dirs.clear();
                app.log_tracked_files.clear();
                app.log_path_input.update(cx, |i, cx| i.clear(cx));
                app.log_last_clicked_idx = None;
                app.log_multi_files.clear();
                app.selected_file_path = None;
                app.checked_files.clear();
                app.partial_hunk_selections.clear();
                app.diff_loaded = None;
                app.active_hunk = None;
                app.clear_inline_edit_state();
                app.expanded_folds.clear();
                app.log_selected_indices.clear();
                app.log_commit_files.clear();
                app.log_commit_tree.clear();
                app.log_selected_file = None;
                app.log_diff_loaded = None;
                app.log_selected_branch = None;

                if let Some(rx) = new_rx
                    && let Ok(mut guard) = app.watcher_rx.lock()
                {
                    *guard = Some(rx);
                }
                app._watcher = new_watcher;

                app.refresh_repo_async(true, cx);
                app.load_log_async(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn resume_watcher_if_missing(&mut self) {
        if self._watcher.is_some() {
            return;
        }
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let (tx, rx) = mpsc::channel::<()>();
        if let Ok(watcher) = start_repo_watcher(root, move || {
            let _ = tx.send(());
        }) {
            if let Ok(mut guard) = self.watcher_rx.lock() {
                *guard = Some(rx);
            }
            self._watcher = Some(watcher);
        }
    }

    fn repo_root_for_rel(&self, repo_rel: &str) -> Option<PathBuf> {
        if repo_rel.is_empty() {
            return self.repo_root.clone();
        }
        self.sub_repos
            .iter()
            .find(|r| r.rel_path == repo_rel)
            .map(|r| r.root.clone())
    }

    fn active_log_repo_root(&self) -> Option<PathBuf> {
        self.repo_root_for_rel(&self.log_repo_rel)
            .or_else(|| self.repo_root.clone())
    }

    fn total_changed_file_count(&self) -> usize {
        if self.sub_repos.len() <= 1 {
            self.changed_files.len()
        } else {
            self.sub_repo_files.values().map(Vec::len).sum()
        }
    }

    fn all_changed_file_keys(&self) -> Vec<String> {
        if self.sub_repos.len() <= 1 {
            return self.changed_files.iter().map(|f| f.path.clone()).collect();
        }
        let mut keys = Vec::new();
        for repo in &self.sub_repos {
            if let Some(files) = self.sub_repo_files.get(&repo.rel_path) {
                for f in files {
                    keys.push(make_file_key(&repo.rel_path, &f.path));
                }
            }
        }
        keys
    }

    fn is_branch_review_mode(&self) -> bool {
        self.changes_scope == ChangesScope::BranchReview && self.branch_review_base_commit.is_some()
    }

    fn is_snapshot_review_mode(&self) -> bool {
        self.changes_scope == ChangesScope::Snapshot && self.review_snapshot.is_some()
    }

    fn apply_snapshot_status_updates(&mut self, snap_updates: HashMap<String, Vec<ChangedFile>>) {
        let Some(snap) = &mut self.review_snapshot else {
            return;
        };
        for (rel, files) in snap_updates {
            let tree = build_file_tree(&files, true);
            snap.repo_files.insert(rel.clone(), files);
            snap.repo_trees_ui.insert(rel, tree);
        }
    }

    fn capture_review_snapshot_async(
        &mut self,
        origin: SnapshotOrigin,
        switch_to_snapshot: bool,
        banner_prefix: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let targets: Vec<SubRepoInfo> = if self.sub_repos.is_empty() {
            let name = root
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("repo")
                .to_string();
            vec![SubRepoInfo {
                name,
                rel_path: String::new(),
                root: root.clone(),
                is_root: true,
                branch: self
                    .repo_info
                    .as_ref()
                    .map(|i| i.branch.clone())
                    .unwrap_or_default(),
                ahead: 0,
                behind: 0,
            }]
        } else {
            self.sub_repos.clone()
        };
        let exclude_rels: Vec<String> = targets
            .iter()
            .filter(|r| !r.is_root)
            .map(|r| r.rel_path.clone())
            .collect();

        self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        let epoch = self.snapshot_gen;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let captured = cx
                .background_executor()
                .spawn(async move {
                    let results: Vec<(String, anyhow::Result<String>)> = std::thread::scope(|s| {
                        let handles: Vec<_> = targets
                            .iter()
                            .map(|sr| {
                                let excl = if sr.is_root {
                                    exclude_rels.as_slice()
                                } else {
                                    &[]
                                };
                                s.spawn(move || {
                                    (
                                        sr.rel_path.clone(),
                                        capture_working_tree_snapshot(&sr.root, excl),
                                    )
                                })
                            })
                            .collect();
                        handles.into_iter().filter_map(|h| h.join().ok()).collect()
                    });
                    let mut repo_trees = HashMap::new();
                    let mut first_err: Option<anyhow::Error> = None;
                    for (rel, res) in results {
                        match res {
                            Ok(tree) => {
                                repo_trees.insert(rel, tree);
                            }
                            Err(err) => {
                                if first_err.is_none() {
                                    first_err = Some(err);
                                }
                            }
                        }
                    }
                    if repo_trees.is_empty() {
                        Err(first_err
                            .unwrap_or_else(|| anyhow::anyhow!("failed to capture snapshot")))
                    } else {
                        Ok(repo_trees)
                    }
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.snapshot_gen != epoch || app.repo_root.as_ref() != Some(&root) {
                    return;
                }
                match captured {
                    Ok(repo_trees) => {
                        let time_label = chrono::Local::now().format("%H:%M").to_string();
                        app.review_snapshot = Some(ReviewSnapshot {
                            time_label: time_label.clone(),
                            origin,
                            repo_trees,
                            repo_files: HashMap::new(),
                            repo_trees_ui: HashMap::new(),
                        });
                        if switch_to_snapshot {
                            app.switch_changes_scope(ChangesScope::Snapshot, cx);
                        } else if app.changes_scope == ChangesScope::Snapshot {
                            // Re-pinned while already inside Snapshot mode -> delta resets cleanly to 0
                            app.selected_file_path = None;
                            app.selected_file_keys.clear();
                            app.diff_loaded = None;
                            app.active_hunk = None;
                            app.code_editor = None;
                        }
                        let msg = match banner_prefix {
                            Some(prefix) => format!("{prefix} · Baseline pinned ({time_label})"),
                            None => format!(
                                "Baseline snapshot pinned ({time_label}) — subsequent edits appear in Since {time_label}"
                            ),
                        };
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: msg,
                        });
                        cx.notify();
                    }
                    Err(err) => {
                        if origin == SnapshotOrigin::ManualPin {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!("Failed to pin snapshot: {err}"),
                            });
                        }
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn clear_review_snapshot(&mut self, cx: &mut Context<Self>) {
        self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
        self.review_snapshot = None;
        if self.changes_scope == ChangesScope::Snapshot {
            self.switch_changes_scope(ChangesScope::Working, cx);
        } else {
            cx.notify();
        }
    }

    fn current_worktree(&self) -> Option<&WorktreeInfo> {
        let root = self.repo_root.as_ref()?;
        self.worktrees.iter().find(|w| &w.path == root)
    }

    fn main_worktree(&self) -> Option<&WorktreeInfo> {
        self.worktrees.iter().find(|w| w.is_main && !w.is_bare)
    }

    /// Return all changed file keys in the exact top-to-bottom visual order displayed
    /// in the left Commit sidebar (Tree mode: Changes tree -> Unversioned tree with dirs
    /// before files; Flat mode: tracked -> unversioned; Multi-repo: per-repo order).
    fn ordered_commit_file_keys(&self) -> Vec<String> {
        let mut keys = Vec::new();
        if self.is_snapshot_review_mode() {
            if let Some(snap) = &self.review_snapshot {
                if self.sub_repos.len() <= 1 {
                    if self.tree_view_mode {
                        if let Some(tree) = snap.repo_trees_ui.get("") {
                            collect_tree_file_keys("", tree, &mut keys);
                        }
                    } else if let Some(files) = snap.repo_files.get("") {
                        for f in files {
                            keys.push(f.path.clone());
                        }
                    }
                } else {
                    for sr in &self.sub_repos {
                        let files = snap
                            .repo_files
                            .get(&sr.rel_path)
                            .map(Vec::as_slice)
                            .unwrap_or(&[]);
                        if files.is_empty() {
                            continue;
                        }
                        if self.tree_view_mode {
                            if let Some(tree) = snap.repo_trees_ui.get(&sr.rel_path) {
                                collect_tree_file_keys(&sr.rel_path, tree, &mut keys);
                            }
                        } else {
                            for f in files {
                                keys.push(make_file_key(&sr.rel_path, &f.path));
                            }
                        }
                    }
                }
            }
            return keys;
        }
        if self.is_branch_review_mode() {
            if self.tree_view_mode {
                collect_tree_file_keys("", &self.branch_review_tree, &mut keys);
            } else {
                for f in &self.branch_review_files {
                    keys.push(f.path.clone());
                }
            }
            return keys;
        }
        if self.sub_repos.len() <= 1 {
            if self.tree_view_mode {
                collect_tree_file_keys("", &self.changes_tree, &mut keys);
                collect_tree_file_keys("", &self.unversioned_tree, &mut keys);
            } else {
                for f in self.changed_files.iter().filter(|f| !f.status.is_unversioned()) {
                    keys.push(f.path.clone());
                }
                for f in self.changed_files.iter().filter(|f| f.status.is_unversioned()) {
                    keys.push(f.path.clone());
                }
            }
        } else {
            for sr in &self.sub_repos {
                let files = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if files.is_empty() {
                    continue;
                }
                if self.tree_view_mode {
                    if let Some((tracked_tree, unv_tree)) = self.sub_repo_trees.get(&sr.rel_path) {
                        collect_tree_file_keys(&sr.rel_path, tracked_tree, &mut keys);
                        collect_tree_file_keys(&sr.rel_path, unv_tree, &mut keys);
                    }
                } else {
                    for f in files {
                        keys.push(make_file_key(&sr.rel_path, &f.path));
                    }
                }
            }
        }
        keys
    }

    /// Return changed files in the exact top-to-bottom visual order of the Log file tree.
    fn ordered_log_commit_files(&self) -> Vec<ChangedFile> {
        let mut files = Vec::new();
        collect_tree_changed_files(&self.log_commit_tree, &mut files);
        if files.is_empty() {
            return self.log_commit_files.clone();
        }
        files
    }

    fn select_commit_file_key(&mut self, next_key: String, cx: &mut Context<Self>) {
        self.save_inline_edits(cx);
        self.selected_file_path = Some(next_key.clone());
        self.selected_file_keys.clear();
        self.selected_file_keys.insert(next_key);
        self.expanded_folds.clear();
        self.load_selected_commit_diff_async(cx);
        cx.notify();
    }

    fn selected_file_and_repo(&self) -> Option<(PathBuf, String, ChangedFile)> {
        let key = self.selected_file_path.as_deref()?;
        if self.is_snapshot_review_mode() {
            let snap = self.review_snapshot.as_ref()?;
            let (repo_rel, rel_path) = split_file_key(key);
            let root = self.repo_root_for_rel(repo_rel)?;
            let file = snap
                .repo_files
                .get(repo_rel)
                .and_then(|list| list.iter().find(|f| f.path == rel_path))?;
            return Some((root, repo_rel.to_string(), file.clone()));
        }
        if self.is_branch_review_mode() {
            let root = self.repo_root.clone()?;
            let file = self.branch_review_files.iter().find(|f| f.path == key)?;
            return Some((root, String::new(), file.clone()));
        }
        let (repo_rel, rel_path) = split_file_key(key);
        let root = self.repo_root_for_rel(repo_rel)?;
        let file = if repo_rel.is_empty() {
            self.changed_files.iter().find(|f| f.path == rel_path)
        } else {
            self.sub_repo_files
                .get(repo_rel)
                .and_then(|list| list.iter().find(|f| f.path == rel_path))
        }?;
        Some((root, repo_rel.to_string(), file.clone()))
    }

    fn load_log_authors_async(&mut self, log_root: PathBuf, cx: &mut Context<Self>) {
        self.authors_gen = self.authors_gen.wrapping_add(1);
        let epoch = self.authors_gen;
        cx.spawn(async move |this, cx| {
            let (authors, git_me) = cx
                .background_executor()
                .spawn(async move { list_authors(&log_root) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.authors_gen != epoch {
                    return;
                }
                app.log_authors = authors;
                app.log_git_me = git_me;
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_sub_repo_status_updates(
        &mut self,
        updates: HashMap<String, Vec<ChangedFile>>,
        reload_selected_diff: bool,
        cx: &mut Context<Self>,
    ) {
        let old_known: HashSet<String> = self.all_changed_file_keys().into_iter().collect();

        for (rel, files) in updates {
            if rel.is_empty() {
                self.changed_files = files.clone();
            }
            self.sub_repo_files.insert(rel, files);
        }

        let mut new_keys: HashSet<String> = HashSet::new();
        let mut first_key: Option<String> = None;
        for sr in &self.sub_repos {
            if let Some(files) = self.sub_repo_files.get(&sr.rel_path) {
                for f in files {
                    let k = make_file_key(&sr.rel_path, &f.path);
                    if first_key.is_none() {
                        first_key = Some(k.clone());
                    }
                    if !old_known.contains(&k) && !f.status.is_unversioned() {
                        self.checked_files.insert(k.clone());
                    }
                    new_keys.insert(k);
                }
            }
        }

        self.checked_files.retain(|k| new_keys.contains(k));
        self.partial_hunk_selections
            .retain(|k, _| new_keys.contains(k));
        self.rebuild_file_trees();

        let active_ordered = self.ordered_commit_file_keys();
        let active_set: HashSet<&str> = active_ordered.iter().map(String::as_str).collect();
        let still_exists = self
            .selected_file_path
            .as_deref()
            .is_some_and(|k| active_set.contains(k));

        let next_sel = if still_exists {
            self.selected_file_path.clone()
        } else if let Some(init_f) = self.initial_select_file.take()
            && active_set.contains(init_f.as_str())
        {
            Some(init_f)
        } else if self.is_snapshot_review_mode() || self.is_branch_review_mode() {
            active_ordered.into_iter().next()
        } else {
            active_ordered.into_iter().next().or(first_key)
        };

        let changed_selection = next_sel != self.selected_file_path;
        self.selected_file_path = next_sel;

        if self.selected_file_path.is_none() {
            self.diff_loaded = None;
            self.active_hunk = None;
            self.code_editor = None;
        } else if changed_selection || reload_selected_diff || self.diff_loaded.is_none() {
            self.load_selected_commit_diff_async(cx);
        }
        cx.notify();
    }

    /// Ultra-fast status-only refresh: skips `discover_sub_repos`, `git shortlog` (authors),
    /// branches, worktrees, and stashes. If `target_repo_rel` is `Some`, spawns only a single
    /// `git status` process on that repository; otherwise queries known sub-repos in parallel.
    fn refresh_status_fast_async(
        &mut self,
        target_repo_rel: Option<String>,
        reload_selected_diff: bool,
        cx: &mut Context<Self>,
    ) {
        if self.sub_repos.is_empty() {
            self.refresh_repo_async(reload_selected_diff, cx);
            return;
        }
        let targets: Vec<SubRepoInfo> = match target_repo_rel {
            Some(ref rel) => self
                .sub_repos
                .iter()
                .filter(|sr| sr.rel_path == *rel)
                .cloned()
                .collect(),
            None => self.sub_repos.clone(),
        };
        if targets.is_empty() {
            self.refresh_repo_async(reload_selected_diff, cx);
            return;
        }

        let sub_rel_set: HashSet<String> = self
            .sub_repos
            .iter()
            .filter(|r| !r.is_root)
            .map(|r| r.rel_path.clone())
            .collect();

        let refresh_wt_meta = target_repo_rel.is_none();
        let root_for_meta = self.repo_root.clone();
        let snap_trees = self
            .review_snapshot
            .as_ref()
            .map(|s| s.repo_trees.clone());
        let snap_epoch = self.snapshot_gen;
        let exclude_rels: Vec<String> = sub_rel_set.iter().cloned().collect();
        self.status_gen = self.status_gen.wrapping_add(1);
        let epoch = self.status_gen;

        cx.spawn(async move |this, cx| {
            let (updates, snap_updates, wt_meta) = cx
                .background_executor()
                .spawn(async move {
                    let (results, snap_results, wt_meta) = std::thread::scope(|s| {
                        let h_wt = s.spawn(move || {
                            if !refresh_wt_meta {
                                return None;
                            }
                            let root = root_for_meta?;
                            let worktrees = list_worktrees(&root).unwrap_or_default();
                            let merge_act = is_merge_in_progress(&root);
                            let linked_base = worktrees
                                .iter()
                                .find(|w| w.path == root)
                                .filter(|w| !w.is_main)
                                .and_then(|_| {
                                    worktrees
                                        .iter()
                                        .find(|w| w.is_main && !w.is_bare)
                                        .and_then(|m| m.branch.clone())
                                });
                            let br_rev = linked_base.and_then(|base_br| {
                                let (mb, files) = status_vs_base(&root, &base_br).ok()?;
                                Some((base_br, mb, files))
                            });
                            Some((worktrees, merge_act, br_rev))
                        });

                        let handles: Vec<_> = targets
                            .iter()
                            .map(|sr| {
                                let sub_rel_ref = &sub_rel_set;
                                s.spawn(move || {
                                    let mut fs = status(&sr.root).unwrap_or_default();
                                    if sr.is_root && !sub_rel_ref.is_empty() {
                                        fs.retain(|f| {
                                            !(f.status.is_unversioned()
                                                && sub_rel_ref
                                                    .contains(f.path.trim_end_matches('/')))
                                        });
                                    }
                                    (sr.rel_path.clone(), fs)
                                })
                            })
                            .collect();

                        let snap_handles: Vec<_> = if let Some(ref trees) = snap_trees {
                            targets
                                .iter()
                                .filter_map(|sr| {
                                    let tree_sha = trees.get(&sr.rel_path)?.clone();
                                    let excl = if sr.is_root {
                                        exclude_rels.as_slice()
                                    } else {
                                        &[]
                                    };
                                    Some(s.spawn(move || {
                                        let fs = status_vs_snapshot(&sr.root, &tree_sha, excl)
                                            .unwrap_or_default();
                                        (sr.rel_path.clone(), fs)
                                    }))
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };

                        let res: Vec<(String, Vec<ChangedFile>)> = handles
                            .into_iter()
                            .filter_map(|h| h.join().ok())
                            .collect();
                        let snap_res: Vec<(String, Vec<ChangedFile>)> = snap_handles
                            .into_iter()
                            .filter_map(|h| h.join().ok())
                            .collect();
                        let meta = h_wt.join().ok().flatten();
                        (res, snap_res, meta)
                    });
                    (
                        results.into_iter().collect::<HashMap<String, Vec<ChangedFile>>>(),
                        snap_results
                            .into_iter()
                            .collect::<HashMap<String, Vec<ChangedFile>>>(),
                        wt_meta,
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.status_gen != epoch {
                    return;
                }
                if app.snapshot_gen == snap_epoch && !snap_updates.is_empty() {
                    app.apply_snapshot_status_updates(snap_updates);
                }
                if let Some((worktrees, merge_act, br_rev)) = wt_meta {
                    app.worktrees = worktrees;
                    app.merge_in_progress = merge_act;
                    match br_rev {
                        Some((base_br, base_commit, files)) => {
                            app.branch_review_base_branch = Some(base_br);
                            app.branch_review_base_commit = Some(base_commit);
                            app.branch_review_tree = build_file_tree(&files, true);
                            app.branch_review_files = files;
                        }
                        None => {
                            app.branch_review_base_branch = None;
                            app.branch_review_base_commit = None;
                            app.branch_review_files.clear();
                            app.branch_review_tree.clear();
                            if app.changes_scope == ChangesScope::BranchReview {
                                app.changes_scope = ChangesScope::Working;
                            }
                        }
                    }
                }
                app.apply_sub_repo_status_updates(updates, reload_selected_diff, cx);
            });
        })
        .detach();
    }

    /// Immediately remove a file from the sidebar UI (optimistic update for Rollback / Delete)
    /// so user actions feel instantaneous (< 1ms) while git runs in the background.
    fn optimistic_remove_file(&mut self, repo_rel: &str, file_path: &str, cx: &mut Context<Self>) {
        let key = make_file_key(repo_rel, file_path);

        // Pick a sensible neighbor before mutating so selection doesn't jump to the top of the tree.
        let ordered_keys = self.ordered_commit_file_keys();
        let next_neighbor = ordered_keys
            .iter()
            .position(|k| k == &key)
            .and_then(|idx| {
                ordered_keys
                    .get(idx + 1)
                    .or_else(|| idx.checked_sub(1).and_then(|p| ordered_keys.get(p)))
                    .cloned()
            });

        if let Some(files) = self.sub_repo_files.get_mut(repo_rel) {
            files.retain(|f| f.path != file_path);
        }
        if repo_rel.is_empty() {
            self.changed_files.retain(|f| f.path != file_path);
        }
        self.checked_files.remove(&key);
        self.partial_hunk_selections.remove(&key);
        self.rebuild_file_trees();

        if self.selected_file_path.as_deref() == Some(key.as_str()) {
            self.selected_file_path = next_neighbor;
            if self.selected_file_path.is_some() {
                self.load_selected_commit_diff_async(cx);
            } else {
                self.diff_loaded = None;
                self.active_hunk = None;
                self.code_editor = None;
            }
        }
        cx.notify();
    }

    /// Immediately update a file's status in the sidebar UI (optimistic update for Add to Git / tracked Delete).
    fn optimistic_update_file_status(
        &mut self,
        repo_rel: &str,
        file_path: &str,
        new_status: FileStatus,
        check_file: bool,
        cx: &mut Context<Self>,
    ) {
        let key = make_file_key(repo_rel, file_path);
        if let Some(files) = self.sub_repo_files.get_mut(repo_rel)
            && let Some(f) = files.iter_mut().find(|f| f.path == file_path)
        {
            f.status = new_status;
        }
        if repo_rel.is_empty()
            && let Some(f) = self.changed_files.iter_mut().find(|f| f.path == file_path)
        {
            f.status = new_status;
        }
        if check_file {
            self.checked_files.insert(key);
        }
        self.rebuild_file_trees();
        cx.notify();
    }

    fn refresh_repo_async(&mut self, reload_selected_diff: bool, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let log_repo_rel = self.log_repo_rel.clone();
        let need_authors = self.log_authors.is_empty() || self.active_view == ActiveView::Log;
        let snap_trees = self
            .review_snapshot
            .as_ref()
            .map(|s| s.repo_trees.clone());
        let snap_epoch = self.snapshot_gen;
        self.meta_gen = self.meta_gen.wrapping_add(1);
        let epoch = self.meta_gen;

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    // Run independent discovery & metadata queries concurrently via thread scope
                    let (info_res, worktrees, sub_repos) = std::thread::scope(|s| {
                        let h_info = s.spawn(|| repo_info(&root));
                        let h_wt = s.spawn(|| list_worktrees(&root).unwrap_or_default());
                        let h_sub = s.spawn(|| discover_sub_repos(&root));
                        (
                            h_info.join().unwrap_or_else(|_| repo_info(&root)),
                            h_wt.join().unwrap_or_default(),
                            h_sub.join().unwrap_or_default(),
                        )
                    });
                    let info = info_res?;

                    let sub_rel_set: HashSet<&str> = sub_repos
                        .iter()
                        .filter(|r| !r.is_root)
                        .map(|r| r.rel_path.as_str())
                        .collect();
                    let exclude_rels: Vec<String> =
                        sub_rel_set.iter().map(|s| (*s).to_string()).collect();

                    let log_root = sub_repos
                        .iter()
                        .find(|r| r.rel_path == log_repo_rel)
                        .map(|r| r.root.clone())
                        .unwrap_or_else(|| root.clone());

                    let (
                        sub_results,
                        snap_results,
                        branches,
                        top_dirs,
                        tracked_files,
                        merge_active,
                        branch_review,
                    ) = std::thread::scope(|s| {
                        let sub_handles: Vec<_> = sub_repos
                            .iter()
                            .map(|sr| {
                                let sub_rel_ref = &sub_rel_set;
                                s.spawn(move || {
                                    let mut fs = status(&sr.root).unwrap_or_default();
                                    if sr.is_root && !sub_rel_ref.is_empty() {
                                        fs.retain(|f| {
                                            !(f.status.is_unversioned()
                                                && sub_rel_ref
                                                    .contains(f.path.trim_end_matches('/')))
                                        });
                                    }
                                    let stashes: Vec<RepoStashEntry> = list_stashes(&sr.root)
                                        .unwrap_or_default()
                                        .into_iter()
                                        .map(|entry| RepoStashEntry {
                                            repo_rel: sr.rel_path.clone(),
                                            repo_name: sr.name.clone(),
                                            repo_root: sr.root.clone(),
                                            entry,
                                        })
                                        .collect();
                                    (sr.rel_path.clone(), fs, stashes)
                                })
                            })
                            .collect();

                        let snap_handles: Vec<_> = if let Some(ref trees) = snap_trees {
                            sub_repos
                                .iter()
                                .filter_map(|sr| {
                                    let tree_sha = trees.get(&sr.rel_path)?.clone();
                                    let excl = if sr.is_root {
                                        exclude_rels.as_slice()
                                    } else {
                                        &[]
                                    };
                                    Some(s.spawn(move || {
                                        let fs = status_vs_snapshot(&sr.root, &tree_sha, excl)
                                            .unwrap_or_default();
                                        (sr.rel_path.clone(), fs)
                                    }))
                                })
                                .collect()
                        } else {
                            Vec::new()
                        };

                        let h_branches = s.spawn(|| {
                            list_branches(&log_root).unwrap_or(BranchList {
                                current: Some(info.branch.clone()),
                                local: Vec::new(),
                                remote: Vec::new(),
                                tags: Vec::new(),
                            })
                        });
                        let h_dirs = s.spawn(|| list_top_level_dirs(&log_root));
                        let h_tracked = s.spawn(|| list_tracked_files(&log_root));
                        let root_for_merge = root.clone();
                        let h_merge = s.spawn(move || is_merge_in_progress(&root_for_merge));

                        let linked_base_branch = worktrees
                            .iter()
                            .find(|w| w.path == root)
                            .filter(|w| !w.is_main)
                            .and_then(|_| {
                                worktrees
                                    .iter()
                                    .find(|w| w.is_main && !w.is_bare)
                                    .and_then(|m| m.branch.clone())
                            });
                        let root_for_br = root.clone();
                        let h_branch_rev = s.spawn(move || {
                            let base_br = linked_base_branch?;
                            let (mb, files) = status_vs_base(&root_for_br, &base_br).ok()?;
                            Some((base_br, mb, files))
                        });

                        let sub_res: Vec<_> = sub_handles
                            .into_iter()
                            .filter_map(|h| h.join().ok())
                            .collect();
                        let snap_res: HashMap<String, Vec<ChangedFile>> = snap_handles
                            .into_iter()
                            .filter_map(|h| h.join().ok())
                            .collect();
                        let br = h_branches.join().unwrap_or(BranchList {
                            current: Some(info.branch.clone()),
                            local: Vec::new(),
                            remote: Vec::new(),
                            tags: Vec::new(),
                        });
                        let dirs = h_dirs.join().unwrap_or_default();
                        let tracked = h_tracked.join().unwrap_or_default();
                        let merge_act = h_merge.join().unwrap_or(false);
                        let br_rev = h_branch_rev.join().ok().flatten();
                        (sub_res, snap_res, br, dirs, tracked, merge_act, br_rev)
                    });

                    let mut sub_files_map: HashMap<String, Vec<ChangedFile>> = HashMap::new();
                    let mut all_stashes: Vec<RepoStashEntry> = Vec::new();
                    for (rel, fs, stashes) in sub_results {
                        sub_files_map.insert(rel, fs);
                        all_stashes.extend(stashes);
                    }
                    let root_files = sub_files_map.get("").cloned().unwrap_or_default();

                    anyhow::Ok((
                        info,
                        worktrees,
                        sub_repos,
                        sub_files_map,
                        snap_results,
                        root_files,
                        all_stashes,
                        branches,
                        top_dirs,
                        tracked_files,
                        log_root,
                        merge_active,
                        branch_review,
                    ))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.meta_gen != epoch {
                    return;
                }
                match result {
                    Ok((
                        info,
                        worktrees,
                        sub_repos,
                        sub_files_map,
                        snap_updates,
                        root_files,
                        all_stashes,
                        branches,
                        top_dirs,
                        tracked_files,
                        log_root,
                        merge_active,
                        branch_review,
                    )) => {
                        app.repo_info = Some(info);
                        app.sync_reviews_for_current_branch();
                        if app.snapshot_gen == snap_epoch && !snap_updates.is_empty() {
                            app.apply_snapshot_status_updates(snap_updates);
                        }
                        app.worktrees = worktrees;
                        app.merge_in_progress = merge_active;
                        match branch_review {
                            Some((base_br, base_commit, files)) => {
                                app.branch_review_base_branch = Some(base_br);
                                app.branch_review_base_commit = Some(base_commit);
                                app.branch_review_tree = build_file_tree(&files, true);
                                app.branch_review_files = files;
                                if !app.changes_scope_user_pinned
                                    && app.changes_scope != ChangesScope::Snapshot
                                    && root_files.is_empty()
                                    && !app.branch_review_files.is_empty()
                                {
                                    app.changes_scope = ChangesScope::BranchReview;
                                }
                            }
                            None => {
                                app.branch_review_base_branch = None;
                                app.branch_review_base_commit = None;
                                app.branch_review_files.clear();
                                app.branch_review_tree.clear();
                                if app.changes_scope == ChangesScope::BranchReview {
                                    app.changes_scope = ChangesScope::Working;
                                }
                            }
                        }
                        app.branches = branches;
                        app.log_top_level_dirs = top_dirs;
                        app.log_tracked_dirs = extract_tracked_dirs(&tracked_files);
                        app.log_tracked_files = tracked_files;
                        if need_authors {
                            app.load_log_authors_async(log_root, cx);
                        }

                        app.stashes = all_stashes;
                        // Keep all stashes collapsed by default; prune keys that no longer exist
                        let valid_stash_keys: HashSet<(String, String)> = app
                            .stashes
                            .iter()
                            .map(|s| (s.repo_rel.clone(), s.entry.reference.clone()))
                            .collect();
                        app.expanded_stashes
                            .retain(|k| valid_stash_keys.contains(k));
                        app.stash_files_cache.clear();
                        if app
                            .active_stash_key
                            .as_ref()
                            .is_some_and(|k| !valid_stash_keys.contains(k))
                        {
                            app.active_stash_key = None;
                            app.selected_stash_file = None;
                            app.stash_diff_loaded = None;
                        }
                        // Refresh file lists for any stashes the user currently has expanded
                        let to_reload: Vec<RepoStashEntry> = app
                            .stashes
                            .iter()
                            .filter(|s| {
                                app.expanded_stashes
                                    .contains(&(s.repo_rel.clone(), s.entry.reference.clone()))
                            })
                            .cloned()
                            .collect();
                        for st in to_reload {
                            app.fetch_stash_files_async(st, cx);
                        }

                        let old_known: HashSet<String> = app
                            .all_changed_file_keys()
                            .into_iter()
                            .collect();

                        let mut new_keys: HashSet<String> = HashSet::new();
                        let mut first_key: Option<String> = None;
                        for sr in &sub_repos {
                            if let Some(files) = sub_files_map.get(&sr.rel_path) {
                                for f in files {
                                    let k = make_file_key(&sr.rel_path, &f.path);
                                    if first_key.is_none() {
                                        first_key = Some(k.clone());
                                    }
                                    if !old_known.contains(&k) && !f.status.is_unversioned() {
                                        app.checked_files.insert(k.clone());
                                    }
                                    new_keys.insert(k);
                                }
                            }
                        }

                        app.checked_files.retain(|k| new_keys.contains(k));
                        app.partial_hunk_selections
                            .retain(|k, _| new_keys.contains(k));

                        app.sub_repos = sub_repos;
                        app.cache_missing_project_kinds_async(cx);
                        app.sub_repo_files = sub_files_map;
                        app.changed_files = root_files;
                        app.rebuild_file_trees();

                        let active_ordered = app.ordered_commit_file_keys();
                        let active_set: HashSet<&str> =
                            active_ordered.iter().map(String::as_str).collect();
                        let still_exists = app
                            .selected_file_path
                            .as_deref()
                            .is_some_and(|k| active_set.contains(k));

                        let next_sel = if still_exists {
                            app.selected_file_path.clone()
                        } else if let Some(init_f) = app.initial_select_file.take()
                            && active_set.contains(init_f.as_str())
                        {
                            Some(init_f)
                        } else if app.is_snapshot_review_mode() || app.is_branch_review_mode() {
                            active_ordered.into_iter().next()
                        } else {
                            active_ordered.into_iter().next().or(first_key)
                        };

                        let changed_selection = next_sel != app.selected_file_path;
                        app.selected_file_path = next_sel;

                        if app.selected_file_path.is_none() {
                            app.diff_loaded = None;
                            app.active_hunk = None;
                            app.code_editor = None;
                        } else if changed_selection || reload_selected_diff || app.diff_loaded.is_none()
                        {
                            app.load_selected_commit_diff_async(cx);
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn rebuild_file_trees(&mut self) {
        self.sub_repo_trees.clear();
        for sr in &self.sub_repos {
            let files = self
                .sub_repo_files
                .get(&sr.rel_path)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let tracked: Vec<ChangedFile> = files
                .iter()
                .filter(|f| !f.status.is_unversioned())
                .cloned()
                .collect();
            let unversioned: Vec<ChangedFile> = files
                .iter()
                .filter(|f| f.status.is_unversioned())
                .cloned()
                .collect();
            self.sub_repo_trees.insert(
                sr.rel_path.clone(),
                (build_file_tree(&tracked, true), build_file_tree(&unversioned, true)),
            );
        }
        if let Some((t, u)) = self.sub_repo_trees.get("").cloned() {
            self.changes_tree = t;
            self.unversioned_tree = u;
        } else {
            self.changes_tree.clear();
            self.unversioned_tree.clear();
        }
        let mut active_review_keys: HashSet<String> =
            self.all_changed_file_keys().into_iter().collect();
        for f in &self.branch_review_files {
            active_review_keys.insert(f.path.clone());
        }
        if let Some(snap) = &self.review_snapshot {
            for (rel, files) in &snap.repo_files {
                for f in files {
                    active_review_keys.insert(make_file_key(rel, &f.path));
                }
            }
        }
        self.selected_file_keys
            .retain(|k| active_review_keys.contains(k));
        // Automatically prune AI review notes for files that are now clean (committed / rolled back)
        if self.review_loaded_branch.is_some()
            && !self.review_comments.is_empty()
            && prune_clean_file_comments(&mut self.review_comments, &active_review_keys)
        {
            if self.review_comments.is_empty() {
                self.review_popover_open = false;
            }
            self.persist_reviews();
        }
    }

    /// Return all currently multi-selected files (falling back to the single active file if only one is selected).
    fn selected_files_with_repos(&self) -> Vec<(PathBuf, String, ChangedFile)> {
        let mut out = Vec::new();
        if !self.selected_file_keys.is_empty() {
            for sr in &self.sub_repos {
                let files = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                for f in files {
                    let fk = make_file_key(&sr.rel_path, &f.path);
                    if self.selected_file_keys.contains(&fk) {
                        out.push((sr.root.clone(), sr.rel_path.clone(), f.clone()));
                    }
                }
            }
        }
        if out.is_empty()
            && let Some(single) = self.selected_file_and_repo()
        {
            out.push(single);
        }
        out
    }

    fn request_rollback_selected(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected_files_with_repos();
        let tracked: Vec<(String, PathBuf, ChangedFile)> = selected
            .into_iter()
            .filter(|(_, _, f)| !f.status.is_unversioned())
            .map(|(root, rel, f)| (rel, root, f))
            .collect();
        if tracked.is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: "No tracked files selected to rollback (use Delete for unversioned files)"
                    .to_string(),
            });
            cx.notify();
            return;
        }
        if tracked.len() == 1 {
            let (repo_rel, repo_root, file) = tracked.into_iter().next().unwrap();
            self.confirm_modal = Some(ConfirmAction::RollbackFile {
                repo_rel,
                repo_root,
                file,
            });
        } else {
            self.confirm_modal = Some(ConfirmAction::RollbackFiles { items: tracked });
        }
        cx.notify();
    }

    fn selected_changed_file(&self) -> Option<ChangedFile> {
        self.selected_file_and_repo().map(|(_, _, f)| f)
    }

    fn load_selected_commit_diff_async(&mut self, cx: &mut Context<Self>) {
        let Some((root, repo_rel, file)) = self.selected_file_and_repo() else {
            self.diff_loaded = None;
            self.diff_loading = false;
            self.merge_loaded = None;
            self.merge_raw_diff_override = false;
            return;
        };

        let file_key = make_file_key(&repo_rel, &file.path);
        if file.status == FileStatus::Conflicted
            && !self.is_snapshot_review_mode()
            && !self.is_branch_review_mode()
        {
            let already_loaded = self
                .merge_loaded
                .as_ref()
                .is_some_and(|m| m.file_key == file_key);
            if !already_loaded {
                self.merge_raw_diff_override = false;
                self.load_selected_merge_3way_async(
                    root.clone(),
                    repo_rel.clone(),
                    file_key,
                    file.path.clone(),
                    cx,
                );
            }
        } else {
            self.merge_loaded = None;
            self.merge_raw_diff_override = false;
        }

        self.diff_gen = self.diff_gen.wrapping_add(1);
        let epoch = self.diff_gen;
        self.diff_loading = true;
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.expanded_folds.clone();
        let diff_base_rev = if self.is_snapshot_review_mode() {
            self.review_snapshot
                .as_ref()
                .and_then(|s| s.repo_trees.get(&repo_rel).cloned())
        } else if self.is_branch_review_mode() {
            self.branch_review_base_commit.clone()
        } else {
            None
        };

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let pair = match diff_base_rev.as_deref() {
                        Some(base) => read_working_diff_contents_against(&root, base, &file)?,
                        None => read_working_diff_contents(&root, &file)?,
                    };
                    let (diff, left_hl, right_hl) = if pair.is_binary {
                        (compute_diff("", "", opts, &expanded), Vec::new(), Vec::new())
                    } else {
                        std::thread::scope(|s| {
                            let h_diff =
                                s.spawn(|| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded));
                            let h_left = s.spawn(|| highlight_file(&pair.path, &pair.old_text));
                            let h_right = s.spawn(|| highlight_file(&pair.path, &pair.new_text));
                            (
                                h_diff
                                    .join()
                                    .unwrap_or_else(|_| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded)),
                                h_left.join().unwrap_or_default(),
                                h_right.join().unwrap_or_default(),
                            )
                        })
                    };
                    anyhow::Ok(LoadedDiff::from_parts(
                        pair,
                        Arc::new(diff),
                        Arc::new(left_hl),
                        Arc::new(right_hl),
                    ))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.diff_gen != epoch {
                    return;
                }
                app.diff_loading = false;
                if let Ok(loaded) = result {
                    let same_file = app
                        .diff_loaded
                        .as_ref()
                        .is_some_and(|prev| prev.pair.path == loaded.pair.path);
                    let unchanged_content = same_file
                        && app.diff_loaded.as_ref().is_some_and(|prev| {
                            prev.pair.old_text == loaded.pair.old_text
                                && prev.pair.new_text == loaded.pair.new_text
                        });
                    if unchanged_content {
                        cx.notify();
                        return;
                    }

                    let prev_cursor = if same_file {
                        app.code_editor.as_ref().map(|e| e.cursor)
                    } else {
                        None
                    };
                    app.clear_inline_edit_state();
                    if !loaded.pair.is_binary {
                        let mut ed = CodeEditorBuffer::from_text(&loaded.pair.new_text);
                        if let Some(c) = prev_cursor {
                            ed.set_cursor(c, false);
                        }
                        app.code_editor = Some(ed);
                    }
                    let first_hunk = loaded.diff.hunks.first().cloned();
                    app.active_hunk = if loaded.diff.hunks.is_empty() {
                        None
                    } else if same_file {
                        Some(app.active_hunk.unwrap_or(0).min(loaded.diff.hunks.len() - 1))
                    } else {
                        Some(0)
                    };
                    app.diff_loaded = Some(loaded);
                    // Detect when AI has edited anchored lines of Copied notes -> auto-collapse to 1-line Updated bar
                    if let (Some(sel_key), Some(loaded_ref)) =
                        (app.selected_file_path.clone(), app.diff_loaded.as_ref())
                        && !loaded_ref.pair.is_binary
                        && !app.review_comments.is_empty()
                    {
                        let wt_lines: Vec<String> =
                            loaded_ref.pair.new_text.lines().map(str::to_string).collect();
                        if detect_updated_comments_for_file(
                            &mut app.review_comments,
                            &sel_key,
                            &wt_lines,
                        ) {
                            app.persist_reviews();
                        }
                    }
                    app.recompute_commit_search(cx);
                    if app.blame_enabled {
                        app.load_commit_blame_async(cx);
                    } else {
                        app.commit_blame_lines = None;
                    }
                    if !same_file {
                        if let Some(h) = first_hunk {
                            app.scroll_commit_diff_to_hunk(&h, ScrollStrategy::Top);
                        } else {
                            app.diff_left_scroll.scroll_to_item(0, ScrollStrategy::Top);
                            app.diff_right_scroll.scroll_to_item(0, ScrollStrategy::Top);
                            app.diff_unified_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recompute_commit_diff_from_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.diff_loaded.clone() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.expanded_folds.clone();
        self.diff_gen = self.diff_gen.wrapping_add(1);
        let epoch = self.diff_gen;

        cx.spawn(async move |this, cx| {
            let new_diff = cx
                .background_executor()
                .spawn(async move {
                    Arc::new(compute_diff(
                        &loaded.pair.old_text,
                        &loaded.pair.new_text,
                        opts,
                        &expanded,
                    ))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.diff_gen != epoch {
                    return;
                }
                if let Some(curr) = &mut app.diff_loaded {
                    let new_count = new_diff.hunks.len();
                    curr.update_diff(new_diff);
                    app.active_hunk = if new_count == 0 {
                        None
                    } else {
                        Some(app.active_hunk.unwrap_or(0).min(new_count - 1))
                    };
                }
                app.recompute_commit_search(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn scroll_commit_diff_to_hunk(
        &self,
        h: &jetdiff_diff_engine::DiffHunk,
        strategy: ScrollStrategy,
    ) {
        self.diff_left_scroll
            .scroll_to_item(h.left_side_rows.start.saturating_sub(3), strategy);
        self.diff_right_scroll
            .scroll_to_item(h.right_side_rows.start.saturating_sub(3), strategy);
        self.diff_unified_scroll
            .scroll_to_item(h.unified_row_start.saturating_sub(3), strategy);
    }

    fn scroll_log_diff_to_hunk(
        &self,
        h: &jetdiff_diff_engine::DiffHunk,
        strategy: ScrollStrategy,
    ) {
        self.log_diff_left_scroll
            .scroll_to_item(h.left_side_rows.start.saturating_sub(3), strategy);
        self.log_diff_right_scroll
            .scroll_to_item(h.right_side_rows.start.saturating_sub(3), strategy);
        self.log_diff_unified_scroll
            .scroll_to_item(h.unified_row_start.saturating_sub(3), strategy);
    }

    fn scroll_commit_search_hit(&self, hit: &SearchHit) {
        match self.diff_mode {
            DiffViewMode::SideBySide => {
                if hit.is_right {
                    self.diff_right_scroll
                        .scroll_to_item(hit.row_index, ScrollStrategy::Center);
                    if let Some(loaded) = &self.diff_loaded {
                        let mapped = loaded.diff.map_right_to_left_row(hit.row_index as f32) as usize;
                        self.diff_left_scroll
                            .scroll_to_item(mapped, ScrollStrategy::Center);
                    }
                } else {
                    self.diff_left_scroll
                        .scroll_to_item(hit.row_index, ScrollStrategy::Center);
                    if let Some(loaded) = &self.diff_loaded {
                        let mapped = loaded.diff.map_left_to_right_row(hit.row_index as f32) as usize;
                        self.diff_right_scroll
                            .scroll_to_item(mapped, ScrollStrategy::Center);
                    }
                }
            }
            DiffViewMode::Unified => {
                self.diff_unified_scroll
                    .scroll_to_item(hit.row_index, ScrollStrategy::Center);
            }
        }
    }

    fn scroll_log_search_hit(&self, hit: &SearchHit) {
        match self.diff_mode {
            DiffViewMode::SideBySide => {
                if hit.is_right {
                    self.log_diff_right_scroll
                        .scroll_to_item(hit.row_index, ScrollStrategy::Center);
                    if let Some(loaded) = &self.log_diff_loaded {
                        let mapped = loaded.diff.map_right_to_left_row(hit.row_index as f32) as usize;
                        self.log_diff_left_scroll
                            .scroll_to_item(mapped, ScrollStrategy::Center);
                    }
                } else {
                    self.log_diff_left_scroll
                        .scroll_to_item(hit.row_index, ScrollStrategy::Center);
                    if let Some(loaded) = &self.log_diff_loaded {
                        let mapped = loaded.diff.map_left_to_right_row(hit.row_index as f32) as usize;
                        self.log_diff_right_scroll
                            .scroll_to_item(mapped, ScrollStrategy::Center);
                    }
                }
            }
            DiffViewMode::Unified => {
                self.log_diff_unified_scroll
                    .scroll_to_item(hit.row_index, ScrollStrategy::Center);
            }
        }
    }

    fn recompute_commit_search(&mut self, cx: &mut Context<Self>) {
        let query = self.diff_search_input.read(cx).text().to_string();
        if let Some(loaded) = &self.diff_loaded {
            self.diff_search_hits = compute_search_hits(&loaded.diff, self.diff_mode, &query);
        } else {
            self.diff_search_hits.clear();
        }
        self.diff_search_idx = 0;
        if let Some(hit) = self.diff_search_hits.first().cloned() {
            self.scroll_commit_search_hit(&hit);
        }
        cx.notify();
    }

    fn jump_commit_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        let len = self.diff_search_hits.len();
        if len == 0 {
            return;
        }
        self.diff_search_idx = if forward {
            (self.diff_search_idx + 1) % len
        } else if self.diff_search_idx == 0 {
            len - 1
        } else {
            self.diff_search_idx - 1
        };
        if let Some(hit) = self.diff_search_hits.get(self.diff_search_idx).cloned() {
            self.scroll_commit_search_hit(&hit);
        }
        cx.notify();
    }

    fn recompute_log_search(&mut self, cx: &mut Context<Self>) {
        let query = self.log_search_input.read(cx).text().to_string();
        if let Some(loaded) = &self.log_diff_loaded {
            self.log_search_hits = compute_search_hits(&loaded.diff, self.diff_mode, &query);
        } else {
            self.log_search_hits.clear();
        }
        self.log_search_idx = 0;
        if let Some(hit) = self.log_search_hits.first().cloned() {
            self.scroll_log_search_hit(&hit);
        }
        cx.notify();
    }

    fn jump_log_search(&mut self, forward: bool, cx: &mut Context<Self>) {
        let len = self.log_search_hits.len();
        if len == 0 {
            return;
        }
        self.log_search_idx = if forward {
            (self.log_search_idx + 1) % len
        } else if self.log_search_idx == 0 {
            len - 1
        } else {
            self.log_search_idx - 1
        };
        if let Some(hit) = self.log_search_hits.get(self.log_search_idx).cloned() {
            self.scroll_log_search_hit(&hit);
        }
        cx.notify();
    }

    /// Navigate to next/prev diff hunk, automatically advancing across changed files at boundaries (`F7` / `Shift+F7`).
    fn navigate_diff_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.active_view == ActiveView::Log {
            let Some(loaded) = &self.log_diff_loaded else {
                return;
            };
            let count = loaded.diff.hunks.len();
            if count == 0 {
                self.log_active_hunk = None;
                return;
            }
            let clamped = self.log_active_hunk.map(|i| i.min(count - 1));
            let next = match clamped {
                None => 0,
                Some(i) if forward => (i + 1) % count,
                Some(0) => count - 1,
                Some(i) => i - 1,
            };
            self.log_active_hunk = Some(next);
            if let Some(h) = loaded.diff.hunks.get(next).cloned() {
                self.scroll_log_diff_to_hunk(&h, ScrollStrategy::Center);
            }
            cx.notify();
            return;
        }

        if self.diff_loading {
            return;
        }

        let hunk_count = self
            .diff_loaded
            .as_ref()
            .map(|l| l.diff.hunks.len())
            .unwrap_or(0);

        if hunk_count > 0 {
            let clamped = self.active_hunk.map(|i| i.min(hunk_count - 1));
            match clamped {
                Some(idx) if forward && idx + 1 < hunk_count => {
                    let target = idx + 1;
                    self.active_hunk = Some(target);
                    if let Some(h) = self
                        .diff_loaded
                        .as_ref()
                        .and_then(|l| l.diff.hunks.get(target))
                        .cloned()
                    {
                        self.scroll_commit_diff_to_hunk(&h, ScrollStrategy::Center);
                    }
                    cx.notify();
                    return;
                }
                Some(idx) if !forward && idx > 0 => {
                    let target = idx - 1;
                    self.active_hunk = Some(target);
                    if let Some(h) = self
                        .diff_loaded
                        .as_ref()
                        .and_then(|l| l.diff.hunks.get(target))
                        .cloned()
                    {
                        self.scroll_commit_diff_to_hunk(&h, ScrollStrategy::Center);
                    }
                    cx.notify();
                    return;
                }
                None => {
                    let target = if forward { 0 } else { hunk_count - 1 };
                    self.active_hunk = Some(target);
                    if let Some(h) = self
                        .diff_loaded
                        .as_ref()
                        .and_then(|l| l.diff.hunks.get(target))
                        .cloned()
                    {
                        self.scroll_commit_diff_to_hunk(&h, ScrollStrategy::Center);
                    }
                    cx.notify();
                    return;
                }
                _ => {}
            }
        }

        // Boundary reached: seamlessly advance to the next / previous changed file in sidebar visual order!
        let all_keys = self.ordered_commit_file_keys();
        if all_keys.len() <= 1 {
            return;
        }
        let cur_idx = self
            .selected_file_path
            .as_deref()
            .and_then(|p| all_keys.iter().position(|k| k == p))
            .unwrap_or(0);
        let next_idx = if forward {
            (cur_idx + 1) % all_keys.len()
        } else if cur_idx == 0 {
            all_keys.len() - 1
        } else {
            cur_idx - 1
        };
        let next_key = all_keys[next_idx].clone();
        self.select_commit_file_key(next_key, cx);
    }

    fn selected_hunks_for_current_file(&self) -> Option<HashSet<usize>> {
        let path = self.selected_file_path.as_deref()?;
        let loaded = self.diff_loaded.as_ref()?;
        if let Some(partial) = self.partial_hunk_selections.get(path) {
            return Some(partial.clone());
        }
        if self.checked_files.contains(path) {
            Some(loaded.diff.hunks.iter().map(|h| h.id).collect())
        } else {
            Some(HashSet::new())
        }
    }

    fn toggle_hunk_for_commit(&mut self, hunk_id: usize, cx: &mut Context<Self>) {
        let Some(path) = self.selected_file_path.clone() else {
            return;
        };
        let Some(loaded) = &self.diff_loaded else {
            return;
        };
        let all_ids: HashSet<usize> = loaded.diff.hunks.iter().map(|h| h.id).collect();
        let mut current = self
            .partial_hunk_selections
            .get(&path)
            .cloned()
            .unwrap_or_else(|| {
                if self.checked_files.contains(&path) {
                    all_ids.clone()
                } else {
                    HashSet::new()
                }
            });

        if current.contains(&hunk_id) {
            current.remove(&hunk_id);
        } else {
            current.insert(hunk_id);
        }

        if current.is_empty() {
            self.checked_files.remove(&path);
            self.partial_hunk_selections.remove(&path);
        } else if current.len() == all_ids.len() {
            self.checked_files.insert(path.clone());
            self.partial_hunk_selections.remove(&path);
        } else {
            self.checked_files.insert(path.clone());
            self.partial_hunk_selections.insert(path, current);
        }
        cx.notify();
    }

    fn toggle_file_check(&mut self, path: &str, cx: &mut Context<Self>) {
        let was_checked =
            self.checked_files.contains(path) || self.partial_hunk_selections.contains_key(path);
        self.partial_hunk_selections.remove(path);
        if was_checked {
            self.checked_files.remove(path);
        } else {
            self.checked_files.insert(path.to_string());
        }
        cx.notify();
    }

    fn toggle_paths_group_check(&mut self, paths: &[String], cx: &mut Context<Self>) {
        let partial_keys: HashSet<String> = self.partial_hunk_selections.keys().cloned().collect();
        let state = compute_group_check_state(paths, &self.checked_files, &partial_keys);
        let check = state != CheckState::Checked;
        for p in paths {
            self.partial_hunk_selections.remove(p);
            if check {
                self.checked_files.insert(p.clone());
            } else {
                self.checked_files.remove(p);
            }
        }
        cx.notify();
    }

    fn file_check_state(&self, path: &str) -> CheckState {
        if self.partial_hunk_selections.contains_key(path) {
            CheckState::Indeterminate
        } else if self.checked_files.contains(path) {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        }
    }

    fn trigger_commit(&mut self, push_after: bool, _window: &mut Window, cx: &mut Context<Self>) {
        if self.committing {
            return;
        }
        let Some(main_root) = self.repo_root.clone() else {
            return;
        };
        let message = self.commit_input.read(cx).text().to_string();
        if message.trim().is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: "Please enter a commit message.".to_string(),
            });
            cx.notify();
            return;
        }

        let ignore_ws = self.ignore_whitespace;
        // Group checked files by repository (sub-repositories commit FIRST, root repository LAST!)
        let mut repo_batches: Vec<(String, PathBuf, String, Vec<PartialFileCommit>)> = Vec::new();
        for sr in &self.sub_repos {
            let Some(files) = self.sub_repo_files.get(&sr.rel_path) else {
                continue;
            };
            let items: Vec<PartialFileCommit> = files
                .iter()
                .filter_map(|f| {
                    let key = make_file_key(&sr.rel_path, &f.path);
                    if self.checked_files.contains(&key)
                        || self.partial_hunk_selections.contains_key(&key)
                    {
                        Some(PartialFileCommit {
                            file: f.clone(),
                            selected_hunks: self.partial_hunk_selections.get(&key).cloned(),
                            ignore_whitespace: ignore_ws,
                        })
                    } else {
                        None
                    }
                })
                .collect();
            if !items.is_empty() {
                repo_batches.push((sr.rel_path.clone(), sr.root.clone(), sr.name.clone(), items));
            }
        }

        // Bottom-up ordering: nested sub-repos first (longest rel_path first), root repo (`""`) last!
        repo_batches.sort_by(|a, b| {
            let a_is_root = a.0.is_empty();
            let b_is_root = b.0.is_empty();
            a_is_root
                .cmp(&b_is_root)
                .then_with(|| b.0.len().cmp(&a.0.len()))
        });

        if repo_batches.is_empty() && self.amend_checked {
            repo_batches.push((String::new(), main_root.clone(), "root".to_string(), Vec::new()));
        }

        if repo_batches.is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: "Check at least one file or hunk to commit.".to_string(),
            });
            cx.notify();
            return;
        }

        // Auto-save dirty right-pane edits before committing (JetBrains UX).
        let pending_save = if self.is_code_editor_dirty()
            && let Some((save_root, _, file)) = self.selected_file_and_repo()
            && let Some(ed) = &self.code_editor
        {
            Some((save_root, file.path, ed.assemble_text()))
        } else {
            None
        };

        let amend = self.amend_checked;
        self.committing = true;
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: "Committing…".to_string(),
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    if let Some((save_root, path, content)) = pending_save {
                        write_working_file_on_disk(&save_root, &path, &content)?;
                    }
                    let mut committed_sub_rels: Vec<String> = Vec::new();
                    let mut committed_rels: Vec<String> = Vec::new();
                    let mut summaries: Vec<String> = Vec::new();

                    for (rel, r_root, name, mut items) in repo_batches {
                        // If committing root repo after committing sub-repos in the same action,
                        // automatically include updated submodule gitlink pointers if tracked!
                        if rel.is_empty()
                            && !committed_sub_rels.is_empty()
                            && let Ok(fresh_root_status) = status(&r_root)
                        {
                            for sub_rel in &committed_sub_rels {
                                if let Some(gitlink) =
                                    fresh_root_status.iter().find(|f| f.path == *sub_rel)
                                    && !items.iter().any(|it| it.file.path == *sub_rel)
                                {
                                    items.push(PartialFileCommit {
                                        file: gitlink.clone(),
                                        selected_hunks: None,
                                        ignore_whitespace: ignore_ws,
                                    });
                                }
                            }
                        }

                        // Always commit locally first; when `push_after` is true, open the
                        // JetBrains-style Push Commits confirmation dialog immediately after.
                        let outcome = commit_partial(&r_root, &message, &items, amend, false)?;
                        committed_rels.push(rel.clone());
                        if !rel.is_empty() {
                            committed_sub_rels.push(rel);
                            summaries.push(format!("{name} ({})", outcome.hash));
                        } else {
                            summaries.push(outcome.hash);
                        }
                    }

                    anyhow::Ok((summaries, committed_rels))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                app.committing = false;
                if let Some(ed) = &mut app.code_editor {
                    ed.mark_saved();
                }
                match result {
                    Ok((summaries, committed_rels)) => {
                        app.commit_input.update(cx, |inp, cx| inp.clear(cx));
                        app.amend_checked = false;
                        app.partial_hunk_selections.clear();
                        let joined = summaries.join(", ");
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Committed {joined}"),
                        });
                        app.refresh_repo_async(true, cx);
                        app.load_log_async(cx);
                        if push_after {
                            app.open_push_modal(Some(committed_rels), cx);
                        }
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                        app.refresh_repo_async(true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_confirmed_action(&mut self, action: ConfirmAction, cx: &mut Context<Self>) {
        match action {
            ConfirmAction::RollbackFile {
                repo_rel,
                repo_root,
                file,
            } => {
                let path_label = file.path.clone();
                // Instant optimistic removal (< 1ms) so sidebar reacts immediately
                self.optimistic_remove_file(&repo_rel, &file.path, cx);
                self.suppress_watcher_until =
                    Some(std::time::Instant::now() + Duration::from_millis(650));
                let target_rel = repo_rel.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { rollback_file(&repo_root, &file) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Rolled back {path_label}"),
                                });
                                app.refresh_status_fast_async(Some(target_rel), false, cx);
                            }
                            Err(err) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                                app.refresh_status_fast_async(Some(target_rel), true, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::RollbackFiles { items } => {
                let count = items.len();
                for (repo_rel, _, file) in &items {
                    self.optimistic_remove_file(repo_rel, &file.path, cx);
                }
                self.selected_file_keys.clear();
                self.suppress_watcher_until =
                    Some(std::time::Instant::now() + Duration::from_millis(750));
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            for (_, repo_root, file) in items {
                                rollback_file(&repo_root, &file)?;
                            }
                            anyhow::Ok(())
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Rolled back {count} files"),
                                });
                                app.refresh_status_fast_async(None, false, cx);
                            }
                            Err(err) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                                app.refresh_status_fast_async(None, true, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteFile {
                repo_rel,
                repo_root,
                file,
            } => {
                let path_label = file.path.clone();
                let removes_from_list =
                    file.status.is_unversioned() || file.status == FileStatus::Added;
                if removes_from_list {
                    self.optimistic_remove_file(&repo_rel, &file.path, cx);
                } else {
                    self.optimistic_update_file_status(
                        &repo_rel,
                        &file.path,
                        FileStatus::Deleted,
                        false,
                        cx,
                    );
                }
                self.suppress_watcher_until =
                    Some(std::time::Instant::now() + Duration::from_millis(650));
                let target_rel = repo_rel.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { delete_file_from_repo(&repo_root, &file) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Deleted {path_label}"),
                                });
                                app.refresh_status_fast_async(
                                    Some(target_rel),
                                    !removes_from_list,
                                    cx,
                                );
                            }
                            Err(err) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                                app.refresh_status_fast_async(Some(target_rel), true, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteFiles { items } => {
                let count = items.len();
                for (repo_rel, _, file) in &items {
                    let removes = file.status.is_unversioned() || file.status == FileStatus::Added;
                    if removes {
                        self.optimistic_remove_file(repo_rel, &file.path, cx);
                    } else {
                        self.optimistic_update_file_status(
                            repo_rel,
                            &file.path,
                            FileStatus::Deleted,
                            false,
                            cx,
                        );
                    }
                }
                self.selected_file_keys.clear();
                self.suppress_watcher_until =
                    Some(std::time::Instant::now() + Duration::from_millis(750));
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            for (_, repo_root, file) in items {
                                delete_file_from_repo(&repo_root, &file)?;
                            }
                            anyhow::Ok(())
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Deleted {count} files"),
                                });
                                app.refresh_status_fast_async(None, true, cx);
                            }
                            Err(err) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                                app.refresh_status_fast_async(None, true, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::DropStash {
                repo_root,
                stash_ref,
                ..
            } => {
                let ref_label = stash_ref.clone();
                // Instant optimistic removal from Stash sidebar
                self.stashes.retain(|s| {
                    !(s.repo_root == repo_root && s.entry.reference == stash_ref)
                });
                self.active_stash_key = None;
                self.expanded_stashes.clear();
                self.stash_files_cache.clear();
                self.selected_stash_file = None;
                self.stash_diff_loaded = None;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { stash_drop(&repo_root, &stash_ref) })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Dropped {ref_label}"),
                                });
                                app.refresh_repo_async(false, cx);
                            }
                            Err(err) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                                app.refresh_repo_async(false, cx);
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteLocalBranch {
                repo_root,
                branch,
                force,
            } => {
                let br_display = branch.clone();
                let root_retry = repo_root.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { delete_local_branch(&repo_root, &branch, force) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            if app.log_selected_branch.as_deref() == Some(br_display.as_str()) {
                                app.log_selected_branch = None;
                            }
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Deleted branch '{br_display}'"),
                            });
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            let err_str = err.to_string();
                            if !force && err_str.contains("not fully merged") {
                                app.confirm_modal = Some(ConfirmAction::DeleteLocalBranch {
                                    repo_root: root_retry,
                                    branch: br_display,
                                    force: true,
                                });
                            } else {
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: format!("Delete branch failed: {err_str}"),
                                });
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteRemoteBranch {
                repo_root,
                remote_branch,
            } => {
                let rb_display = remote_branch.clone();
                self.status_banner = Some(StatusBanner {
                    is_error: false,
                    message: format!("Deleting remote branch '{rb_display}'…"),
                });
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { delete_remote_branch(&repo_root, &remote_branch) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok((rem, br)) => {
                            if app.log_selected_branch.as_deref() == Some(rb_display.as_str()) {
                                app.log_selected_branch = None;
                            }
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Deleted remote branch '{br}' on {rem}"),
                            });
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!("Delete remote branch failed: {err}"),
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteLocalTag { repo_root, tag } => {
                let tag_display = tag.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { delete_local_tag(&repo_root, &tag) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            if app.log_selected_branch.as_deref() == Some(tag_display.as_str()) {
                                app.log_selected_branch = None;
                            }
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Deleted local tag '{tag_display}'"),
                            });
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!("Delete tag failed: {err}"),
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ConfirmAction::DeleteRemoteTag { repo_root, tag } => {
                let tag_display = tag.clone();
                self.status_banner = Some(StatusBanner {
                    is_error: false,
                    message: format!("Deleting remote tag '{tag_display}'…"),
                });
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { delete_remote_tag(&repo_root, &tag) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(rem) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Deleted tag '{tag_display}' on {rem}"),
                            });
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!("Delete remote tag failed: {err}"),
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ConfirmAction::RestoreFileFromCommit {
                repo_root,
                repo_rel,
                hash,
                short_hash,
                path,
            } => {
                let path_display = path.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { restore_file_from_commit(&repo_root, &hash, &path) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Restored {path_display} from {short_hash}"),
                            });
                            app.suppress_watcher_until =
                                Some(std::time::Instant::now() + Duration::from_millis(500));
                            app.refresh_status_fast_async(Some(repo_rel), true, cx);
                        }
                        Err(err) => {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!("Restore file failed: {err}"),
                            });
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            ConfirmAction::RevertHunk {
                repo_root,
                file_key,
                file,
                hunk_id,
            } => {
                let Some(loaded) = self.diff_loaded.clone() else {
                    return;
                };
                let Some(hunk) = loaded.diff.hunks.iter().find(|h| h.id == hunk_id).cloned() else {
                    return;
                };
                let prev_content = loaded.pair.new_text.clone();
                let opts = DiffOptions {
                    ignore_whitespace: self.ignore_whitespace,
                    fold_unchanged: self.fold_unchanged,
                    context_lines: 3,
                };
                let expanded = self.expanded_folds.clone();
                let old_text_clone = loaded.pair.old_text.clone();
                let undo_root = repo_root.clone();
                let rel_path = file.path.clone();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let updated = revert_hunk_on_disk(
                                &repo_root,
                                &file,
                                &old_text_clone,
                                &loaded.pair.new_text,
                                &hunk,
                            )?;
                            let new_diff =
                                Arc::new(compute_diff(&old_text_clone, &updated, opts, &expanded));
                            let right_hl = Arc::new(highlight_file(&file.path, &updated));
                            anyhow::Ok((updated, new_diff, right_hl))
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok((updated, new_diff, right_hl)) => {
                                if app.hunk_revert_undo.len() >= 30 {
                                    app.hunk_revert_undo.remove(0);
                                }
                                app.hunk_revert_undo.push((
                                    undo_root,
                                    file_key.clone(),
                                    rel_path,
                                    prev_content,
                                ));
                                app.partial_hunk_selections.remove(&file_key);

                                if app.selected_file_path.as_deref() == Some(file_key.as_str())
                                    && let Some(curr) = &mut app.diff_loaded
                                {
                                    curr.pair.new_text = updated.clone();
                                    curr.right_highlights = right_hl;
                                    curr.update_diff(new_diff);
                                    app.code_editor = Some(CodeEditorBuffer::from_text(&updated));
                                    let hc = curr.diff.hunks.len();
                                    app.active_hunk = if hc == 0 {
                                        None
                                    } else {
                                        Some(app.active_hunk.unwrap_or(0).min(hc - 1))
                                    };
                                    app.recompute_commit_search(cx);
                                }

                                let undo_key = crate::ui_helpers::platform_shortcut("⌘Z", "Ctrl+Z");
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!(
                                        "Reverted hunk #{} ({undo_key} to undo)",
                                        hunk_id + 1
                                    ),
                                });
                                app.suppress_watcher_until =
                                    Some(std::time::Instant::now() + Duration::from_millis(500));
                                let (rel, _) = split_file_key(&file_key);
                                app.refresh_status_fast_async(Some(rel.to_string()), false, cx);
                            }
                            Err(err) => {
                                let msg = err.to_string();
                                let (rel, _) = split_file_key(&file_key);
                                let rel_owned = rel.to_string();
                                if msg.contains("changed on disk") {
                                    app.status_banner = Some(StatusBanner {
                                        is_error: false,
                                        message: "File updated externally — diff refreshed"
                                            .to_string(),
                                    });
                                    app.refresh_status_fast_async(Some(rel_owned), true, cx);
                                } else {
                                    app.status_banner = Some(StatusBanner {
                                        is_error: true,
                                        message: msg,
                                    });
                                    app.refresh_status_fast_async(Some(rel_owned), true, cx);
                                }
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            ConfirmAction::RemoveWorktree {
                main_root,
                wt,
                delete_branch,
            } => {
                let wt_label = wt.short_label();
                let wt_path = wt.path.clone();
                let force = wt.dirty_count > 0 || wt.is_missing;
                let branch_del = delete_branch
                    .then(|| wt.branch.clone())
                    .flatten();
                let viewing_removed = self.repo_root.as_ref() == Some(&wt_path);
                let main_for_switch = main_root.clone();
                if viewing_removed {
                    // Release directory watch handles before `git worktree remove` (required on Windows
                    // where `ReadDirectoryChangesW` locks the directory against deletion).
                    self._watcher = None;
                }
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            if wt.is_missing {
                                prune_worktrees(&main_root)?;
                                if let Some(b) = branch_del.as_deref() {
                                    let _ = remove_worktree(&main_root, &wt_path, true, Some(b));
                                }
                                Ok(())
                            } else {
                                remove_worktree(&main_root, &wt_path, force, branch_del.as_deref())
                            }
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| {
                        match res {
                            Ok(()) => {
                                app.status_banner = Some(StatusBanner {
                                    is_error: false,
                                    message: format!("Removed worktree “{wt_label}”"),
                                });
                                if viewing_removed {
                                    app.open_repository_path(main_for_switch, cx);
                                } else {
                                    app.refresh_repo_async(false, cx);
                                }
                            }
                            Err(err) => {
                                if viewing_removed {
                                    app.resume_watcher_if_missing();
                                }
                                app.status_banner = Some(StatusBanner {
                                    is_error: true,
                                    message: err.to_string(),
                                });
                            }
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
        }
    }

    fn checkout_local_branch_async(&mut self, branch: String, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        self.branch_menu_open = false;
        self.branch_new_mode = false;
        let label = branch.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Checking out {label}…"),
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { checkout_branch(&root, &branch) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Switched to branch {label}"),
                        });
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(650));
                        app.refresh_repo_async(true, cx);
                        app.load_log_async(cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn checkout_remote_branch_async(&mut self, remote_branch: String, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        self.branch_menu_open = false;
        self.branch_new_mode = false;
        let label = remote_branch.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Checking out {label}…"),
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { checkout_remote_branch(&root, &remote_branch) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(local_name) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Switched to branch {local_name}"),
                        });
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(650));
                        app.refresh_repo_async(true, cx);
                        app.load_log_async(cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn submit_create_branch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let name = self.branch_new_input.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.branch_menu_open = false;
        self.branch_new_mode = false;
        self.branch_new_input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.focus_handle, cx);

        let label = name.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Creating branch {label}…"),
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { create_and_checkout_branch(&root, &name) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Created & switched to {label}"),
                        });
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(650));
                        app.refresh_repo_async(true, cx);
                        app.load_log_async(cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn run_remote_action(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let sub_repos = self.sub_repos.clone();
        let targets: Vec<SubRepoInfo> = if sub_repos.len() > 1 {
            match action {
                "push" => {
                    // Bottom-up order: push sub-repositories with unpushed commits FIRST, then root repo.
                    let mut ahead_repos: Vec<SubRepoInfo> = sub_repos
                        .iter()
                        .filter(|r| !r.is_root && r.ahead > 0)
                        .cloned()
                        .collect();
                    if let Some(root_sr) = sub_repos.iter().find(|r| r.is_root && r.ahead > 0) {
                        ahead_repos.push(root_sr.clone());
                    }
                    if ahead_repos.is_empty() {
                        // Fallback when branch has no upstream yet: push root repo.
                        sub_repos
                            .iter()
                            .filter(|r| r.is_root)
                            .cloned()
                            .collect()
                    } else {
                        ahead_repos
                    }
                }
                "pull" => {
                    let is_on_branch =
                        |r: &SubRepoInfo| !r.branch.starts_with("detached@") && r.branch != "HEAD";
                    let behind_repos: Vec<SubRepoInfo> = sub_repos
                        .iter()
                        .filter(|r| r.behind > 0 && is_on_branch(r))
                        .cloned()
                        .collect();
                    if behind_repos.is_empty() {
                        sub_repos
                            .into_iter()
                            .filter(|r| is_on_branch(r))
                            .collect()
                    } else {
                        behind_repos
                    }
                }
                _ => sub_repos,
            }
        } else {
            vec![SubRepoInfo {
                rel_path: String::new(),
                name: root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("repo")
                    .to_string(),
                root: root.clone(),
                branch: self
                    .repo_info
                    .as_ref()
                    .map(|i| i.branch.clone())
                    .unwrap_or_default(),
                ahead: self.repo_info.as_ref().map(|i| i.ahead).unwrap_or(0),
                behind: self.repo_info.as_ref().map(|i| i.behind).unwrap_or(0),
                is_root: true,
            }]
        };

        let running_msg = if targets.len() > 1 {
            format!("Running git {action} across {} repos…", targets.len())
        } else {
            format!("Running git {action}…")
        };
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: running_msg,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            let outcomes = cx
                .background_executor()
                .spawn(async move {
                    let mut pushed_rels: Vec<String> = Vec::new();
                    let mut ok_names: Vec<String> = Vec::new();
                    let mut ok_msgs: Vec<String> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();

                    for sr in &targets {
                        let res = match action {
                            "fetch" => fetch(&sr.root),
                            "pull" => pull(&sr.root),
                            "push" => push(&sr.root),
                            _ => Ok(String::new()),
                        };
                        match res {
                            Ok(msg) => {
                                pushed_rels.push(sr.rel_path.clone());
                                ok_names.push(sr.name.clone());
                                ok_msgs.push(msg);
                            }
                            Err(err) => {
                                errors.push(format!("{}: {err}", sr.name));
                            }
                        }
                    }
                    (pushed_rels, ok_names, ok_msgs, errors)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let (done_rels, ok_names, ok_msgs, errors) = outcomes;
                if action == "push" && !done_rels.is_empty() {
                    // Optimistically clear `ahead` on repos that succeeded so the badge disappears immediately.
                    for sr in &mut app.sub_repos {
                        if done_rels.contains(&sr.rel_path) {
                            sr.ahead = 0;
                        }
                    }
                    if done_rels.iter().any(|r| r.is_empty())
                        && let Some(info) = &mut app.repo_info
                    {
                        info.ahead = 0;
                    }
                } else if action == "pull" && !done_rels.is_empty() {
                    for sr in &mut app.sub_repos {
                        if done_rels.contains(&sr.rel_path) {
                            sr.behind = 0;
                        }
                    }
                    if done_rels.iter().any(|r| r.is_empty())
                        && let Some(info) = &mut app.repo_info
                    {
                        info.behind = 0;
                    }
                }

                if errors.is_empty() {
                    let message = if ok_names.len() > 1 {
                        let verb = match action {
                            "push" => "Pushed",
                            "pull" => "Pulled",
                            _ => "Fetched",
                        };
                        format!("{verb} {} repos ({})", ok_names.len(), ok_names.join(", "))
                    } else {
                        ok_msgs
                            .into_iter()
                            .next()
                            .unwrap_or_else(|| format!("git {action} completed"))
                    };
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message,
                    });
                } else {
                    let prefix = if !ok_names.is_empty() {
                        format!("Succeeded ({}), failed: ", ok_names.join(", "))
                    } else {
                        String::new()
                    };
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("{prefix}{}", errors.join(" | ")),
                    });
                }

                app.suppress_watcher_until =
                    Some(std::time::Instant::now() + Duration::from_millis(650));
                app.refresh_repo_async(false, cx);
                app.load_log_async(cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ─── Right-Pane Live IDE Code Editing & Drag Selection ───────────────────

    fn is_code_editor_dirty(&self) -> bool {
        self.code_editor.as_ref().is_some_and(CodeEditorBuffer::is_dirty)
    }

    fn clear_inline_edit_state(&mut self) {
        self.code_editor = None;
        self.readonly_selection = None;
    }

    fn ensure_code_editor(&mut self) -> bool {
        if self.code_editor.is_some() {
            return true;
        }
        let Some(loaded) = &self.diff_loaded else {
            return false;
        };
        if loaded.pair.is_binary {
            return false;
        }
        self.code_editor = Some(CodeEditorBuffer::from_text(&loaded.pair.new_text));
        true
    }

    fn apply_code_editor_live_update(&mut self, cx: &mut Context<Self>) {
        let Some(new_text) = self.code_editor.as_ref().map(CodeEditorBuffer::assemble_text) else {
            return;
        };
        let Some(loaded) = &mut self.diff_loaded else {
            return;
        };
        if loaded.pair.new_text == new_text {
            cx.notify();
            return;
        }
        loaded.pair.new_text = new_text.clone();
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let new_diff = Arc::new(compute_diff(
            &loaded.pair.old_text,
            &loaded.pair.new_text,
            opts,
            &self.expanded_folds,
        ));
        let path_for_hl = loaded.pair.path.clone();
        let line_count = new_diff.new_line_count;
        let run_inline_hl = line_count <= 220 && is_fast_inline_highlight(&path_for_hl);
        if run_inline_hl {
            let new_hl = Arc::new(highlight_file(&path_for_hl, &new_text));
            loaded.right_highlights = new_hl;
        }
        loaded.update_diff(new_diff);
        if !run_inline_hl {
            let selected_key = self.selected_file_path.clone().unwrap_or_default();
            self.live_hl_gen = self.live_hl_gen.wrapping_add(1);
            let epoch = self.live_hl_gen;
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(55))
                    .await;
                let hl = cx
                    .background_executor()
                    .spawn(async move { Arc::new(highlight_file(&path_for_hl, &new_text)) })
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.live_hl_gen != epoch {
                        return;
                    }
                    if app.selected_file_path.as_deref() == Some(selected_key.as_str())
                        && let Some(curr) = &mut app.diff_loaded
                    {
                        curr.right_highlights = hl;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        self.ensure_right_caret_visible();
        self.schedule_silent_auto_save(cx);
        cx.notify();
    }

    fn schedule_silent_auto_save(&mut self, cx: &mut Context<Self>) {
        if !self.is_code_editor_dirty() {
            return;
        }
        self.auto_save_gen = self.auto_save_gen.wrapping_add(1);
        let epoch = self.auto_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(400))
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.auto_save_gen == epoch && app.is_code_editor_dirty() {
                    app.save_inline_edits(cx);
                }
            });
        })
        .detach();
    }

    fn ensure_right_caret_visible(&self) {
        let (Some(ed), Some(loaded)) = (&self.code_editor, &self.diff_loaded) else {
            return;
        };
        let target_line = ed.cursor.line;
        if let Some(row_idx) = loaded.diff.right_rows.iter().position(|r| {
            matches!(r, SideRow::Line { cell, .. } if cell.line_index == Some(target_line))
        }) {
            self.diff_right_scroll
                .scroll_to_item(row_idx, ScrollStrategy::Nearest);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_commit_code_mouse_down(
        &mut self,
        is_right: bool,
        editable: bool,
        line_idx: usize,
        col: usize,
        click_count: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.context_menu = None;
        self.worktree_menu_open = false;

        if is_right && editable {
            if !self.ensure_code_editor() {
                return;
            }
            self.readonly_selection = None;
            if let Some(ed) = &mut self.code_editor {
                let pos = TextPos::new(line_idx, col);
                if click_count >= 3 {
                    ed.select_line_at(line_idx);
                    ed.dragging = false;
                } else if click_count == 2 {
                    ed.select_word_at(pos);
                    ed.dragging = false;
                } else {
                    ed.set_cursor(pos, shift);
                    ed.dragging = true;
                }
            }
            window.focus(&self.right_editor_focus, cx);
            cx.notify();
        } else {
            let pos = TextPos::new(line_idx, col);
            let line_text = self
                .diff_loaded
                .as_ref()
                .and_then(|l| {
                    let src = if is_right {
                        &l.pair.new_text
                    } else {
                        &l.pair.old_text
                    };
                    src.split('\n')
                        .nth(line_idx)
                        .map(|l| l.strip_suffix('\r').unwrap_or(l))
                })
                .unwrap_or("");
            if click_count >= 3 {
                self.readonly_selection = Some(ReadOnlySelection {
                    is_right,
                    anchor: TextPos::new(line_idx, 0),
                    head: TextPos::new(line_idx, line_text.len()),
                    dragging: false,
                });
            } else if click_count == 2 {
                let wr = word_range_at(line_text, col);
                self.readonly_selection = Some(ReadOnlySelection {
                    is_right,
                    anchor: TextPos::new(line_idx, wr.start),
                    head: TextPos::new(line_idx, wr.end),
                    dragging: false,
                });
            } else if shift
                && let Some(prev) = &mut self.readonly_selection
                && prev.is_right == is_right
            {
                prev.head = pos;
                prev.dragging = true;
            } else {
                self.readonly_selection = Some(ReadOnlySelection {
                    is_right,
                    anchor: pos,
                    head: pos,
                    dragging: true,
                });
            }
            window.focus(&self.focus_handle, cx);
            cx.notify();
        }
    }

    fn on_commit_code_mouse_drag(
        &mut self,
        is_right: bool,
        editable: bool,
        line_idx: usize,
        col: usize,
        cx: &mut Context<Self>,
    ) {
        if is_right && editable {
            if let Some(ed) = &mut self.code_editor
                && ed.dragging
            {
                let next = TextPos::new(line_idx, col);
                if ed.cursor != next {
                    ed.set_cursor(next, true);
                    cx.notify();
                }
            }
        } else if let Some(sel) = &mut self.readonly_selection
            && sel.dragging
            && sel.is_right == is_right
        {
            let next = TextPos::new(line_idx, col);
            if sel.head != next {
                sel.head = next;
                cx.notify();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_log_code_mouse_down(
        &mut self,
        is_right: bool,
        line_idx: usize,
        col: usize,
        click_count: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pos = TextPos::new(line_idx, col);
        let line_text = self
            .log_diff_loaded
            .as_ref()
            .and_then(|l| {
                let src = if is_right {
                    &l.pair.new_text
                } else {
                    &l.pair.old_text
                };
                src.split('\n')
                    .nth(line_idx)
                    .map(|l| l.strip_suffix('\r').unwrap_or(l))
            })
            .unwrap_or("");
        if click_count >= 3 {
            self.log_readonly_selection = Some(ReadOnlySelection {
                is_right,
                anchor: TextPos::new(line_idx, 0),
                head: TextPos::new(line_idx, line_text.len()),
                dragging: false,
            });
        } else if click_count == 2 {
            let wr = word_range_at(line_text, col);
            self.log_readonly_selection = Some(ReadOnlySelection {
                is_right,
                anchor: TextPos::new(line_idx, wr.start),
                head: TextPos::new(line_idx, wr.end),
                dragging: false,
            });
        } else if shift
            && let Some(prev) = &mut self.log_readonly_selection
            && prev.is_right == is_right
        {
            prev.head = pos;
            prev.dragging = true;
        } else {
            self.log_readonly_selection = Some(ReadOnlySelection {
                is_right,
                anchor: pos,
                head: pos,
                dragging: true,
            });
        }
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_log_code_mouse_drag(
        &mut self,
        is_right: bool,
        line_idx: usize,
        col: usize,
        cx: &mut Context<Self>,
    ) {
        if let Some(sel) = &mut self.log_readonly_selection
            && sel.dragging
            && sel.is_right == is_right
        {
            let next = TextPos::new(line_idx, col);
            if sel.head != next {
                sel.head = next;
                cx.notify();
            }
        }
    }

    fn handle_root_mouse_move(
        &mut self,
        ev: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let left_down = ev.pressed_button == Some(MouseButton::Left);

        if self.dragging_sidebar {
            if !left_down {
                self.dragging_sidebar = false;
                cx.notify();
                return;
            }
            let x: f32 = ev.position.x.into();
            self.sidebar_width = x.clamp(metrics::MIN_SIDEBAR_WIDTH, metrics::MAX_SIDEBAR_WIDTH);
            cx.notify();
            return;
        }

        if let Some(edge) = self.dragging_diff_split {
            if !left_down {
                self.dragging_diff_split = None;
                cx.notify();
                return;
            }
            let layout = match self.active_view {
                ActiveView::Commit if self.sidebar_tab == CommitSidebarTab::Stash => {
                    &self.stash_diff_layout
                }
                ActiveView::Commit => &self.commit_diff_layout,
                ActiveView::Log => &self.log_diff_layout,
            };
            if let Some(ratio) = layout.compute_split_ratio(edge, ev.position.x)
                && (self.diff_split_ratio - ratio).abs() > 0.0005
            {
                self.diff_split_ratio = ratio;
                cx.notify();
            }
            return;
        }

        if self.forward_text_input_drag_move(ev, cx) {
            return;
        }

        if !left_down {
            let mut cleared = false;
            if let Some(ed) = &mut self.code_editor
                && ed.dragging
            {
                ed.dragging = false;
                cleared = true;
            }
            if let Some(sel) = &mut self.readonly_selection
                && sel.dragging
            {
                sel.dragging = false;
                cleared = true;
            }
            if let Some(sel) = &mut self.log_readonly_selection
                && sel.dragging
            {
                sel.dragging = false;
                cleared = true;
            }
            if self.finish_text_input_drags(cx) {
                cleared = true;
            }
            if cleared {
                cx.notify();
            }
            return;
        }

        if self.diff_mode != DiffViewMode::SideBySide {
            return;
        }

        match self.active_view {
            ActiveView::Commit if self.sidebar_tab == CommitSidebarTab::Changes => {
                let editor_dragging = self.code_editor.as_ref().is_some_and(|e| e.dragging);
                let ro_dragging = self
                    .readonly_selection
                    .as_ref()
                    .filter(|s| s.dragging)
                    .map(|s| s.is_right);

                if !editor_dragging && ro_dragging.is_none() {
                    return;
                }
                let Some(diff) = self.diff_loaded.as_ref().map(|l| l.diff.clone()) else {
                    return;
                };
                let is_right = if editor_dragging {
                    true
                } else {
                    ro_dragging.unwrap_or(false)
                };
                if let Some((line_idx, col, scrolled)) =
                    self.commit_diff_layout.resolve_drag_position(
                        is_right,
                        ev.position,
                        &diff,
                        &self.diff_left_scroll,
                        &self.diff_right_scroll,
                        self.code_font_size,
                        self.blame_enabled,
                        window,
                    )
                {
                    self.on_commit_code_mouse_drag(is_right, editor_dragging, line_idx, col, cx);
                    if scrolled {
                        window.refresh();
                        cx.notify();
                    }
                }
            }
            ActiveView::Log => {
                let Some(is_right) = self
                    .log_readonly_selection
                    .as_ref()
                    .filter(|s| s.dragging)
                    .map(|s| s.is_right)
                else {
                    return;
                };
                let Some(diff) = self.log_diff_loaded.as_ref().map(|l| l.diff.clone()) else {
                    return;
                };
                if let Some((line_idx, col, scrolled)) =
                    self.log_diff_layout.resolve_drag_position(
                        is_right,
                        ev.position,
                        &diff,
                        &self.log_diff_left_scroll,
                        &self.log_diff_right_scroll,
                        self.code_font_size,
                        self.blame_enabled,
                        window,
                    )
                {
                    self.on_log_code_mouse_drag(is_right, line_idx, col, cx);
                    if scrolled {
                        window.refresh();
                        cx.notify();
                    }
                }
            }
            _ => {}
        }
    }

    fn on_right_editor_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.ensure_code_editor() {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let cmd = mods.platform || mods.control;

        if cmd {
            match key {
                "a" => {
                    if let Some(ed) = &mut self.code_editor {
                        ed.select_all();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    if let Some(ed) = &self.code_editor {
                        let txt = ed.copy_text();
                        if !txt.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if let Some(ed) = &mut self.code_editor
                        && let Some(txt) = ed.cut()
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        self.apply_code_editor_live_update(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(txt) = item.text()
                        && let Some(ed) = &mut self.code_editor
                    {
                        ed.insert_text(&txt);
                        self.apply_code_editor_live_update(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "s" => {
                    self.save_inline_edits(cx);
                    cx.stop_propagation();
                    return;
                }
                "z" if mods.shift => {
                    if let Some(ed) = &mut self.code_editor
                        && ed.redo()
                    {
                        self.apply_code_editor_live_update(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" => {
                    if let Some(ed) = &mut self.code_editor
                        && ed.redo()
                    {
                        self.apply_code_editor_live_update(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    if let Some(ed) = &mut self.code_editor
                        && ed.undo()
                    {
                        self.apply_code_editor_live_update(cx);
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    if let Some(ed) = &mut self.code_editor {
                        if cfg!(target_os = "macos") {
                            ed.move_line_start_smart(mods.shift);
                        } else {
                            ed.move_word_left(mods.shift);
                        }
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    if let Some(ed) = &mut self.code_editor {
                        if cfg!(target_os = "macos") {
                            ed.move_line_end(mods.shift);
                        } else {
                            ed.move_word_right(mods.shift);
                        }
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "home" => {
                    if let Some(ed) = &mut self.code_editor {
                        ed.move_doc_start(mods.shift);
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "end" => {
                    if let Some(ed) = &mut self.code_editor {
                        ed.move_doc_end(mods.shift);
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "up" => {
                    if let Some(ed) = &mut self.code_editor {
                        ed.move_doc_start(mods.shift);
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "down" => {
                    if let Some(ed) = &mut self.code_editor {
                        ed.move_doc_end(mods.shift);
                        self.ensure_right_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if let Some(ed) = &mut self.code_editor {
                        let changed = if cfg!(target_os = "macos") {
                            ed.delete_to_line_start()
                        } else {
                            ed.delete_word_backward()
                        };
                        if changed {
                            self.apply_code_editor_live_update(cx);
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        let mut text_changed = false;
        let mut moved = false;

        match key {
            "left" => {
                if let Some(ed) = &mut self.code_editor {
                    if mods.alt {
                        ed.move_word_left(mods.shift);
                    } else {
                        ed.move_left(mods.shift);
                    }
                    moved = true;
                }
            }
            "right" => {
                if let Some(ed) = &mut self.code_editor {
                    if mods.alt {
                        ed.move_word_right(mods.shift);
                    } else {
                        ed.move_right(mods.shift);
                    }
                    moved = true;
                }
            }
            "up" => {
                if let Some(ed) = &mut self.code_editor {
                    ed.move_up(mods.shift);
                    moved = true;
                }
            }
            "down" => {
                if let Some(ed) = &mut self.code_editor {
                    ed.move_down(mods.shift);
                    moved = true;
                }
            }
            "home" => {
                if let Some(ed) = &mut self.code_editor {
                    ed.move_line_start_smart(mods.shift);
                    moved = true;
                }
            }
            "end" => {
                if let Some(ed) = &mut self.code_editor {
                    ed.move_line_end(mods.shift);
                    moved = true;
                }
            }
            "enter" => {
                if let Some(ed) = &mut self.code_editor {
                    ed.insert_newline_auto_indent();
                    text_changed = true;
                }
            }
            "tab" => {
                if let Some(ed) = &mut self.code_editor {
                    if mods.shift {
                        text_changed = ed.unindent();
                    } else {
                        ed.indent_or_tab();
                        text_changed = true;
                    }
                }
            }
            "backspace" => {
                if let Some(ed) = &mut self.code_editor {
                    text_changed = if mods.alt {
                        ed.delete_word_backward()
                    } else {
                        ed.delete_backward()
                    };
                }
            }
            "delete" => {
                if let Some(ed) = &mut self.code_editor {
                    text_changed = ed.delete_forward();
                }
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char
                    && !ch.is_empty()
                    && !ch.chars().all(|c| c.is_control())
                    && let Some(ed) = &mut self.code_editor
                {
                    ed.insert_text(ch);
                    text_changed = true;
                }
            }
        }

        if text_changed {
            self.apply_code_editor_live_update(cx);
            cx.stop_propagation();
        } else if moved {
            self.ensure_right_caret_visible();
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn all_text_inputs(&self) -> [&Entity<TextInput>; 18] {
        [
            &self.commit_input,
            &self.review_input,
            &self.wt_merge_message_input,
            &self.stash_message_input,
            &self.diff_search_input,
            &self.log_search_input,
            &self.log_author_input,
            &self.log_query_input,
            &self.log_path_input,
            &self.branch_filter_input,
            &self.branch_new_input,
            &self.ai_cli_model_input,
            &self.ai_api_url_input,
            &self.ai_api_key_input,
            &self.ai_api_model_input,
            &self.log_modal_primary_input,
            &self.log_modal_secondary_input,
            &self.push_target_input,
        ]
    }

    fn forward_text_input_drag_move(&self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        for input in self.all_text_inputs() {
            if input.read(cx).is_dragging() {
                input.update(cx, |inp, cx| inp.handle_window_mouse_move(ev, cx));
                return true;
            }
        }
        false
    }

    fn finish_text_input_drags(&self, cx: &mut Context<Self>) -> bool {
        let mut ended = false;
        for input in self.all_text_inputs() {
            if input.read(cx).is_dragging() {
                input.update(cx, |inp, cx| inp.handle_window_mouse_up(cx));
                ended = true;
            }
        }
        ended
    }

    fn handle_undo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // 1. Focused UI TextInput (Commit message / Review / Search / Log filters / Modals)
        for input in self.all_text_inputs() {
            if input.focus_handle(cx).is_focused(window) {
                input.update(cx, |inp, cx| {
                    inp.undo(cx);
                });
                return;
            }
        }

        // 2. 3-Way Merge Result editor & gutter actions (unified undo)
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && let Some(merge) = &mut self.merge_loaded
        {
            if merge.undo() {
                cx.notify();
            }
            return;
        }

        // 3. Right-pane CodeEditorBuffer (active focus OR has pending edit undo steps)
        if self.active_view == ActiveView::Commit
            && let Some(ed) = &mut self.code_editor
            && (self.right_editor_focus.is_focused(window) || !ed.undo_stack.is_empty())
            && ed.undo()
        {
            self.apply_code_editor_live_update(cx);
            return;
        }

        // 4. Fallback: undo last instant single-hunk revert
        self.undo_last_hunk_revert(cx);
    }

    fn handle_redo_action(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for input in self.all_text_inputs() {
            if input.focus_handle(cx).is_focused(window) {
                input.update(cx, |inp, cx| {
                    inp.redo(cx);
                });
                return;
            }
        }

        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && let Some(merge) = &mut self.merge_loaded
        {
            if merge.redo() {
                cx.notify();
            }
            return;
        }

        if self.active_view == ActiveView::Commit
            && let Some(ed) = &mut self.code_editor
            && ed.redo()
        {
            self.apply_code_editor_live_update(cx);
        }
    }

    fn copy_readonly_selection(&self, cx: &mut Context<Self>) -> bool {
        match self.active_view {
            ActiveView::Commit => {
                if !self.merge_raw_diff_override
                    && let Some(merge) = &self.merge_loaded
                {
                    let side_txt = merge.copy_side_selection();
                    if !side_txt.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(side_txt));
                        return true;
                    }
                    let center_txt = merge.copy_selected_text();
                    if !center_txt.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(center_txt));
                        return true;
                    }
                }
                if let (Some(sel), Some(loaded)) = (&self.readonly_selection, &self.diff_loaded)
                    && !sel.is_empty()
                {
                    let src = if sel.is_right {
                        &loaded.pair.new_text
                    } else {
                        &loaded.pair.old_text
                    };
                    let txt = sel.extract_text(src);
                    if !txt.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        return true;
                    }
                }
            }
            ActiveView::Log => {
                if let (Some(sel), Some(loaded)) =
                    (&self.log_readonly_selection, &self.log_diff_loaded)
                    && !sel.is_empty()
                {
                    let src = if sel.is_right {
                        &loaded.pair.new_text
                    } else {
                        &loaded.pair.old_text
                    };
                    let txt = sel.extract_text(src);
                    if !txt.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        return true;
                    }
                }
            }
        }
        false
    }

    fn save_inline_edits(&mut self, cx: &mut Context<Self>) {
        if !self.is_code_editor_dirty() {
            return;
        }
        let Some((root, _, file)) = self.selected_file_and_repo() else {
            return;
        };
        let Some(selected_key) = self.selected_file_path.clone() else {
            return;
        };
        let Some(content) = self.code_editor.as_ref().map(CodeEditorBuffer::assemble_text) else {
            return;
        };
        let rel_path = file.path;

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { write_working_file_on_disk(&root, &rel_path, &content) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        if app.selected_file_path.as_deref() == Some(selected_key.as_str())
                            && let Some(ed) = &mut app.code_editor
                        {
                            ed.mark_saved();
                            if app.blame_enabled {
                                app.load_commit_blame_async(cx);
                            }
                        }
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(500));
                        let (rel, _) = split_file_key(&selected_key);
                        app.refresh_status_fast_async(Some(rel.to_string()), false, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Save failed: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn discard_inline_edits(&mut self, cx: &mut Context<Self>) {
        self.clear_inline_edit_state();
        self.load_selected_commit_diff_async(cx);
        cx.notify();
    }

    fn undo_last_hunk_revert(&mut self, cx: &mut Context<Self>) {
        let Some((root, file_key, path, prev_content)) = self.hunk_revert_undo.pop() else {
            return;
        };
        let path_label = path.clone();
        let restored_copy = prev_content.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { write_working_file_on_disk(&root, &path, &prev_content) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        if app.selected_file_path.as_deref() == Some(file_key.as_str())
                            && app.diff_loaded.is_some()
                        {
                            app.code_editor = Some(CodeEditorBuffer::from_text(&restored_copy));
                            app.apply_code_editor_live_update(cx);
                        }
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Undid revert on {path_label}"),
                        });
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(500));
                        let (rel, _) = split_file_key(&file_key);
                        app.refresh_status_fast_async(Some(rel.to_string()), false, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Undo failed: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_commit_file_externally(
        &mut self,
        mode: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some((root, _, file)) = self.selected_file_and_repo() else {
            return;
        };
        let disk_path = root.join(&file.path);
        let is_deleted = file.status == FileStatus::Deleted || !disk_path.exists();
        let rel = file.old_path.clone().unwrap_or_else(|| file.path.clone());

        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<()> = cx
                .background_executor()
                .spawn(async move {
                    let target_path = if is_deleted {
                        extract_blob_to_preview_file(&root, "HEAD", &rel)?
                    } else {
                        disk_path
                    };
                    launch_macos_preview(&target_path, mode)
                })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |app, cx| {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Failed to open file: {err}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn open_log_file_externally(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        let Some(root) = self.active_log_repo_root() else {
            return;
        };
        let Some(file) = self.log_selected_file.clone() else {
            return;
        };
        let rev = self
            .log_multi_files
            .iter()
            .find(|m| m.file.path == file.path)
            .map(|m| m.target_rev.clone())
            .or_else(|| {
                self.log_selected_indices
                    .first()
                    .and_then(|&i| self.log_commits.get(i))
                    .map(|c| c.hash.clone())
            });
        let Some(rev) = rev else {
            return;
        };
        let rel = file.path.clone();

        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<()> = cx
                .background_executor()
                .spawn(async move {
                    let tmp = extract_blob_to_preview_file(&root, &rev, &rel)?;
                    launch_macos_preview(&tmp, mode)
                })
                .await;
            if let Err(err) = res {
                let _ = this.update(cx, |app, cx| {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Failed to open revision file: {err}"),
                    });
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn refresh_detected_editors_async(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { detect_installed_editors() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.detected_editors = detected;
                cx.notify();
            });
        })
        .detach();
    }

    fn cache_missing_project_kinds_async(&mut self, cx: &mut Context<Self>) {
        let mut missing: Vec<PathBuf> = self
            .sub_repos
            .iter()
            .map(|sr| sr.root.clone())
            .filter(|p| !self.repo_project_kinds.contains_key(p))
            .collect();
        if let Some(root) = &self.repo_root
            && !self.repo_project_kinds.contains_key(root)
            && !missing.contains(root)
        {
            missing.push(root.clone());
        }
        if missing.is_empty() {
            return;
        }
        cx.spawn(async move |this, cx| {
            let computed: Vec<(PathBuf, ProjectKind)> = cx
                .background_executor()
                .spawn(async move {
                    missing
                        .into_iter()
                        .map(|p| {
                            let kind = detect_project_kind(&p);
                            (p, kind)
                        })
                        .collect()
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                for (path, kind) in computed {
                    app.repo_project_kinds.insert(path, kind);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn project_kind_for_repo(&self, repo_root: Option<&std::path::Path>) -> ProjectKind {
        repo_root
            .and_then(|r| self.repo_project_kinds.get(r).copied())
            .unwrap_or(ProjectKind::Generic)
    }

    fn active_editor_for_repo(
        &self,
        repo_root: Option<&std::path::Path>,
    ) -> Option<DetectedEditor> {
        let kind = self.project_kind_for_repo(repo_root);
        resolve_preferred_editor_for_kind(self.preferred_editor, &self.detected_editors, kind)
            .cloned()
    }

    fn active_editor_display_label(&self, repo_root: Option<&std::path::Path>) -> String {
        match self.preferred_editor {
            ExternalEditorId::SystemDefault => {
                ExternalEditorId::SystemDefault.display_name().to_string()
            }
            ExternalEditorId::Auto => self
                .active_editor_for_repo(repo_root)
                .map(|e| e.id.display_name().to_string())
                .unwrap_or_else(|| "External Editor".to_string()),
            explicit => self
                .active_editor_for_repo(repo_root)
                .map(|e| e.id.display_name().to_string())
                .unwrap_or_else(|| explicit.display_name().to_string()),
        }
    }

    fn select_preferred_editor(&mut self, id: ExternalEditorId, cx: &mut Context<Self>) {
        self.preferred_editor = id;
        self.editor_picker_open = false;
        save_gitty_config(
            self.theme_pref,
            &self.recent_repos,
            self.window_geometry,
            self.last_seen_version.as_deref(),
            self.preferred_editor,
        );
        let my_entity = cx.entity_id();
        cx.defer(move |cx| {
            for handle in cx.windows() {
                if let Some(wh) = handle.downcast::<JetDiffApp>() {
                    let _ = wh.update(cx, |other, _, cx| {
                        if cx.entity_id() != my_entity && other.preferred_editor != id {
                            other.preferred_editor = id;
                            cx.notify();
                        }
                    });
                }
            }
        });
        let label = self.active_editor_display_label(self.repo_root.as_deref());
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("External editor set to {label}"),
        });
        cx.notify();
    }

    fn current_jump_line_and_col(&self) -> (Option<usize>, Option<usize>) {
        match self.active_view {
            ActiveView::Commit => {
                if self.sidebar_tab == CommitSidebarTab::Stash {
                    if let Some(loaded) = &self.stash_diff_loaded {
                        let hunk = self
                            .stash_active_hunk
                            .and_then(|i| loaded.diff.hunks.get(i))
                            .or_else(|| loaded.diff.hunks.first());
                        if let Some(h) = hunk {
                            let line = h.new_lines.start + 1;
                            return (Some(line.max(1)), None);
                        }
                    }
                    return (None, None);
                }

                if !self.merge_raw_diff_override
                    && let Some(merge) = &self.merge_loaded
                {
                    if let Some(caret) = merge.caret {
                        for row in merge.rows.iter() {
                            if let MergeDisplayRow::Code {
                                chunk_index,
                                center_chunk_line,
                                center,
                                left,
                                ..
                            } = row
                                && *chunk_index == caret.chunk_index
                                && *center_chunk_line == Some(caret.line_in_chunk)
                            {
                                let line = center.line_no.or(left.line_no).unwrap_or(1);
                                return (Some(line), Some(caret.col + 1));
                            }
                        }
                    }
                    for row in merge.rows.iter() {
                        if let MergeDisplayRow::Code {
                            conflict_id: Some(cid),
                            center,
                            left,
                            ..
                        } = row
                            && *cid == merge.active_conflict
                        {
                            let line = center.line_no.or(left.line_no).unwrap_or(1);
                            return (Some(line), None);
                        }
                    }
                    return (Some(1), None);
                }

                if let Some(ed) = &self.code_editor
                    && (ed.cursor.line > 0 || ed.cursor.col > 0 || ed.has_selection())
                {
                    return (Some(ed.cursor.line + 1), Some(ed.cursor.col + 1));
                }
                if let Some(sel) = &self.readonly_selection {
                    return (Some(sel.head.line + 1), Some(sel.head.col + 1));
                }
                if let Some(loaded) = &self.diff_loaded {
                    let hunk = self
                        .active_hunk
                        .and_then(|i| loaded.diff.hunks.get(i))
                        .or_else(|| loaded.diff.hunks.first());
                    if let Some(h) = hunk {
                        let line = h.new_lines.start + 1;
                        return (Some(line.max(1)), None);
                    }
                }
                (None, None)
            }
            ActiveView::Log => {
                if let Some(sel) = &self.log_readonly_selection {
                    return (Some(sel.head.line + 1), Some(sel.head.col + 1));
                }
                if let Some(loaded) = &self.log_diff_loaded {
                    let hunk = self
                        .log_active_hunk
                        .and_then(|i| loaded.diff.hunks.get(i))
                        .or_else(|| loaded.diff.hunks.first());
                    if let Some(h) = hunk {
                        let line = h.new_lines.start + 1;
                        return (Some(line.max(1)), None);
                    }
                }
                (None, None)
            }
        }
    }

    fn has_active_code_selection(&self) -> bool {
        match self.active_view {
            ActiveView::Commit => {
                if self.code_editor.as_ref().is_some_and(|ed| ed.has_selection()) {
                    return true;
                }
                self.readonly_selection
                    .as_ref()
                    .is_some_and(|s| !s.is_empty())
            }
            ActiveView::Log => self
                .log_readonly_selection
                .as_ref()
                .is_some_and(|s| !s.is_empty()),
        }
    }

    fn open_specific_file_in_ide_async(
        &mut self,
        repo_root: PathBuf,
        rel_path: String,
        fallback_rev: Option<String>,
        line: Option<usize>,
        col: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let editor = self.active_editor_for_repo(Some(&repo_root));
        let disk_path = repo_root.join(&rel_path);
        let file_name = std::path::Path::new(&rel_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&rel_path)
            .to_string();

        cx.spawn(async move |this, cx| {
            let res: anyhow::Result<String> = cx
                .background_executor()
                .spawn(async move {
                    let target_path = if disk_path.exists() {
                        disk_path
                    } else if let Some(ref rev) = fallback_rev {
                        extract_blob_to_preview_file(&repo_root, rev, &rel_path)?
                    } else {
                        anyhow::bail!("File does not exist on disk: {}", disk_path.display());
                    };
                    open_file_in_editor(editor.as_ref(), &target_path, line, col)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(editor_name) => {
                        let loc = match line {
                            Some(l) if l > 0 => format!("{file_name}:{l}"),
                            _ => file_name,
                        };
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Opened {loc} in {editor_name}"),
                        });
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Failed to open in IDE: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_current_file_in_ide_async(
        &mut self,
        override_line: Option<usize>,
        override_col: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let (auto_line, auto_col) = self.current_jump_line_and_col();
        let line = override_line.or(auto_line);
        let col = if override_line.is_some() {
            override_col
        } else {
            override_col.or(auto_col)
        };

        match self.active_view {
            ActiveView::Commit => {
                if self.sidebar_tab == CommitSidebarTab::Stash {
                    if let Some((repo_rel, stash_ref, file)) = self.selected_stash_file.clone()
                        && let Some(root) = self.repo_root_for_rel(&repo_rel)
                    {
                        self.open_specific_file_in_ide_async(
                            root,
                            file.path,
                            Some(stash_ref),
                            line,
                            col,
                            cx,
                        );
                    }
                    return;
                }
                if !self.merge_raw_diff_override
                    && let Some(merge) = &self.merge_loaded
                {
                    let root = merge.repo_root.clone();
                    let rel = merge.stages.path.clone();
                    self.open_specific_file_in_ide_async(root, rel, None, line, col, cx);
                    return;
                }
                if let Some((root, _, file)) = self.selected_file_and_repo() {
                    let rel = if file.status == FileStatus::Deleted {
                        file.old_path.clone().unwrap_or(file.path)
                    } else {
                        file.path
                    };
                    let fallback = Some("HEAD".to_string());
                    self.open_specific_file_in_ide_async(root, rel, fallback, line, col, cx);
                }
            }
            ActiveView::Log => {
                let Some(root) = self.active_log_repo_root() else {
                    return;
                };
                let Some(file) = self.log_selected_file.clone() else {
                    return;
                };
                let rev = self
                    .log_multi_files
                    .iter()
                    .find(|m| m.file.path == file.path)
                    .map(|m| m.target_rev.clone())
                    .or_else(|| {
                        self.log_selected_indices
                            .first()
                            .and_then(|&i| self.log_commits.get(i))
                            .map(|c| c.hash.clone())
                    });
                self.open_specific_file_in_ide_async(root, file.path, rev, line, col, cx);
            }
        }
    }

    fn install_cli_command(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { install_gitty_cli() })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(outcome) => {
                        app.cli_installed = true;
                        let suffix = if outcome.updated_shell_profile {
                            " (open a new terminal to use `gitty`)"
                        } else {
                            ""
                        };
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!(
                                "Installed `gitty` CLI → {}{suffix}",
                                outcome.dest.display()
                            ),
                        });
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("CLI install failed: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ─── Log View Async Methods ──────────────────────────────────────────────

    fn switch_log_repo(&mut self, rel: String, cx: &mut Context<Self>) {
        self.switch_log_repo_with_path(rel, None, cx);
    }

    fn switch_log_repo_with_path(
        &mut self,
        rel: String,
        initial_path: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.log_repo_rel = rel;
        self.log_selected_branch = None;
        self.log_selected_authors.clear();
        self.log_selected_indices.clear();
        self.log_last_clicked_idx = None;
        self.log_selected_file = None;
        self.log_diff_loaded = None;
        self.log_open_filter_menu = None;
        self.log_tracked_dirs.clear();
        self.log_tracked_files.clear();
        self.log_path_input.update(cx, |i, cx| i.clear(cx));
        if let Some(p) = initial_path {
            let trimmed = p.trim().trim_end_matches('/').to_string();
            let is_dir = self
                .active_log_repo_root()
                .is_some_and(|r| r.join(&trimmed).is_dir());
            self.log_path_filter_is_dir = is_dir;
            self.log_auto_open_history_file = !trimmed.is_empty() && !is_dir;
            self.log_path_filter = trimmed;
        } else {
            self.log_path_filter.clear();
            self.log_path_filter_is_dir = false;
            self.log_auto_open_history_file = false;
        }

        let Some(log_root) = self.active_log_repo_root() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let meta = cx
                .background_executor()
                .spawn(async move {
                    let branches = list_branches(&log_root).unwrap_or(BranchList {
                        current: None,
                        local: Vec::new(),
                        remote: Vec::new(),
                        tags: Vec::new(),
                    });
                    let (authors, git_me) = list_authors(&log_root);
                    let top_dirs = list_top_level_dirs(&log_root);
                    let tracked_files = list_tracked_files(&log_root);
                    (branches, authors, git_me, top_dirs, tracked_files)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.branches = meta.0;
                app.log_authors = meta.1;
                app.log_git_me = meta.2;
                app.log_top_level_dirs = meta.3;
                app.log_tracked_dirs = extract_tracked_dirs(&meta.4);
                app.log_tracked_files = meta.4;
                app.load_log_async(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_log_path_filter(&mut self, path: String, cx: &mut Context<Self>) {
        let trimmed = path
            .trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_string();
        let is_dir = !trimmed.is_empty()
            && (self
                .active_log_repo_root()
                .is_some_and(|r| r.join(&trimmed).is_dir())
                || self.log_tracked_dirs.binary_search(&trimmed).is_ok());
        self.log_path_filter = trimmed.clone();
        self.log_path_filter_is_dir = is_dir;
        self.log_auto_open_history_file = !trimmed.is_empty() && !is_dir;
        self.log_open_filter_menu = None;
        self.log_path_input.update(cx, |i, cx| i.clear(cx));
        self.log_selected_indices.clear();
        self.log_last_clicked_idx = None;
        if is_dir || trimmed.is_empty() {
            self.log_selected_file = None;
            self.log_diff_loaded = None;
        }
        self.load_log_async(cx);
        cx.notify();
    }

    fn load_log_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.active_log_repo_root() else {
            return;
        };
        self.log_gen = self.log_gen.wrapping_add(1);
        let epoch = self.log_gen;
        self.log_loading = true;

        let filter = LogFilter {
            branch: self.log_selected_branch.clone(),
            author: String::new(),
            authors: self.log_selected_authors.iter().cloned().collect(),
            since: self.log_selected_date.git_since().map(str::to_string),
            query: self.log_query_input.read(cx).text().to_string(),
            path: self.log_path_filter.clone(),
            limit: self.log_limit,
        };

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { git_log(&root, &filter) })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.log_gen != epoch {
                    return;
                }
                app.log_loading = false;
                match res {
                    Ok(commits) => {
                        let count = commits.len();
                        app.log_commits = Arc::new(commits);
                        if count > 0 {
                            if let Some(target_hash) = app.pending_jump_commit_hash.take() {
                                if let Some(idx) = app
                                    .log_commits
                                    .iter()
                                    .position(|c| c.hash.starts_with(&target_hash))
                                {
                                    app.log_selected_indices = vec![idx];
                                    app.log_last_clicked_idx = Some(idx);
                                    app.log_scroll.scroll_to_item(idx, ScrollStrategy::Center);
                                } else {
                                    app.status_banner = Some(StatusBanner {
                                        is_error: false,
                                        message: format!(
                                            "Commit {} not in recent 300 entries",
                                            &target_hash[..target_hash.len().min(7)]
                                        ),
                                    });
                                }
                            } else if app.initial_compare_top_two && count >= 2 {
                                app.initial_compare_top_two = false;
                                app.log_selected_indices = vec![0, 1];
                                app.log_last_clicked_idx = Some(1);
                            } else if app.log_selected_indices.is_empty()
                                || app.log_selected_indices.iter().any(|&i| i >= count)
                            {
                                app.log_selected_indices = vec![0];
                                app.log_last_clicked_idx = Some(0);
                            }
                            app.load_log_commit_files_async(cx);
                        } else {
                            app.log_selected_indices.clear();
                            app.log_last_clicked_idx = None;
                            app.log_multi_files.clear();
                            app.log_commit_files.clear();
                            app.log_commit_tree.clear();
                            app.log_selected_file = None;
                            app.log_diff_loaded = None;
                        }
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_log_commit_files_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.active_log_repo_root() else {
            return;
        };
        let mut sorted_indices = self.log_selected_indices.clone();
        sorted_indices.sort_unstable();
        sorted_indices.dedup();

        let commits_newest_first: Vec<(String, Option<String>)> = sorted_indices
            .iter()
            .filter_map(|&i| {
                self.log_commits
                    .get(i)
                    .map(|c| (c.hash.clone(), c.parents.first().cloned()))
            })
            .collect();
        if commits_newest_first.is_empty() {
            return;
        }

        let single_hash = if commits_newest_first.len() == 1 {
            Some(commits_newest_first[0].0.clone())
        } else {
            None
        };
        if single_hash.is_none() {
            self.log_selected_full_message = None;
        }

        self.log_files_gen = self.log_files_gen.wrapping_add(1);
        let epoch = self.log_files_gen;
        cx.spawn(async move |this, cx| {
            let (res, full_msg) = cx
                .background_executor()
                .spawn(async move {
                    let files_res = multi_commit_changed_files(&root, &commits_newest_first);
                    let msg = single_hash
                        .as_deref()
                        .and_then(|h| full_commit_message(&root, h).ok());
                    (files_res, msg)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.log_files_gen != epoch {
                    return;
                }
                app.log_selected_full_message = full_msg;
                if let Ok(multi_files) = res {
                    let files: Vec<ChangedFile> =
                        multi_files.iter().map(|m| m.file.clone()).collect();
                    app.log_commit_tree = build_file_tree(&files, true);
                    app.log_commit_files = files;
                    app.log_multi_files = multi_files;
                    if app.log_auto_open_history_file
                        || app.log_selected_indices.len() >= 2
                        || app.log_diff_loaded.is_some()
                    {
                        if let Some(target) =
                            pick_history_target_file(&app.log_commit_files, &app.log_path_filter)
                        {
                            app.select_log_file(target, cx);
                        } else {
                            app.log_selected_file = None;
                            app.log_diff_loaded = None;
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn select_log_file(&mut self, file: ChangedFile, cx: &mut Context<Self>) {
        let Some(root) = self.active_log_repo_root() else {
            return;
        };
        self.log_selected_file = Some(file.clone());
        self.log_expanded_folds.clear();
        self.log_diff_gen = self.log_diff_gen.wrapping_add(1);
        let epoch = self.log_diff_gen;
        self.log_diff_loading = true;

        let (base_ref, target_ref) = if let Some(entry) = self
            .log_multi_files
            .iter()
            .find(|m| m.file.path == file.path)
        {
            (entry.base_rev.clone(), entry.target_rev.clone())
        } else if let Some(&idx) = self.log_selected_indices.first()
            && let Some(c) = self.log_commits.get(idx)
        {
            (c.parents.first().cloned(), c.hash.clone())
        } else {
            return;
        };

        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.log_expanded_folds.clone();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let pair =
                        read_commit_diff_contents(&root, base_ref.as_deref(), &target_ref, &file)?;
                    let (diff, lhl, rhl) = if pair.is_binary {
                        (compute_diff("", "", opts, &expanded), Vec::new(), Vec::new())
                    } else {
                        std::thread::scope(|s| {
                            let h_diff =
                                s.spawn(|| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded));
                            let h_left = s.spawn(|| highlight_file(&pair.path, &pair.old_text));
                            let h_right = s.spawn(|| highlight_file(&pair.path, &pair.new_text));
                            (
                                h_diff
                                    .join()
                                    .unwrap_or_else(|_| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded)),
                                h_left.join().unwrap_or_default(),
                                h_right.join().unwrap_or_default(),
                            )
                        })
                    };
                    anyhow::Ok(LoadedDiff::from_parts(
                        pair,
                        Arc::new(diff),
                        Arc::new(lhl),
                        Arc::new(rhl),
                    ))
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.log_diff_gen != epoch {
                    return;
                }
                app.log_diff_loading = false;
                if let Ok(loaded) = res {
                    let first_hunk = loaded.diff.hunks.first().cloned();
                    app.log_active_hunk = if loaded.diff.hunks.is_empty() {
                        None
                    } else {
                        Some(0)
                    };
                    app.log_diff_loaded = Some(loaded);
                    app.recompute_log_search(cx);
                    if app.blame_enabled {
                        app.load_log_blame_async(cx);
                    } else {
                        app.log_blame_lines = None;
                    }
                    if let Some(h) = first_hunk {
                        app.scroll_log_diff_to_hunk(&h, ScrollStrategy::Top);
                    } else {
                        app.log_diff_left_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        app.log_diff_right_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        app.log_diff_unified_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recompute_log_diff_from_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.log_diff_loaded.clone() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.log_expanded_folds.clone();
        self.log_diff_gen = self.log_diff_gen.wrapping_add(1);
        let epoch = self.log_diff_gen;

        cx.spawn(async move |this, cx| {
            let new_diff = cx
                .background_executor()
                .spawn(async move {
                    Arc::new(compute_diff(
                        &loaded.pair.old_text,
                        &loaded.pair.new_text,
                        opts,
                        &expanded,
                    ))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.log_diff_gen != epoch {
                    return;
                }
                if let Some(curr) = &mut app.log_diff_loaded {
                    let new_count = new_diff.hunks.len();
                    curr.update_diff(new_diff);
                    app.log_active_hunk = if new_count == 0 {
                        None
                    } else {
                        Some(app.log_active_hunk.unwrap_or(0).min(new_count - 1))
                    };
                }
                app.recompute_log_search(cx);
                cx.notify();
            });
        })
        .detach();
    }

    // ─── Git Blame & Jump-to-Commit in Log ───────────────────────────────────

    fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        self.blame_enabled = !self.blame_enabled;
        if self.blame_enabled {
            match self.active_view {
                ActiveView::Commit => self.load_commit_blame_async(cx),
                ActiveView::Log => self.load_log_blame_async(cx),
            }
        } else {
            self.commit_blame_lines = None;
            self.log_blame_lines = None;
            self.commit_blame_loading = false;
            self.log_blame_loading = false;
        }
        cx.notify();
    }

    fn load_commit_blame_async(&mut self, cx: &mut Context<Self>) {
        let Some((root, _, file)) = self.selected_file_and_repo() else {
            self.commit_blame_lines = None;
            return;
        };
        if file.status.is_unversioned() || file.status == FileStatus::Deleted {
            self.commit_blame_lines = Some(Arc::new(Vec::new()));
            self.commit_blame_loading = false;
            return;
        }
        self.commit_blame_gen = self.commit_blame_gen.wrapping_add(1);
        let epoch = self.commit_blame_gen;
        self.commit_blame_loading = true;
        let rel_path = file.path;

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { git_blame(&root, None, &rel_path) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.commit_blame_gen != epoch {
                    return;
                }
                app.commit_blame_loading = false;
                if let Ok(lines) = res {
                    app.commit_blame_lines = Some(Arc::new(lines));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_log_blame_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.active_log_repo_root() else {
            self.log_blame_lines = None;
            return;
        };
        let Some(file) = self.log_selected_file.clone() else {
            self.log_blame_lines = None;
            return;
        };
        if file.status == FileStatus::Deleted {
            self.log_blame_lines = Some(Arc::new(Vec::new()));
            self.log_blame_loading = false;
            return;
        }
        let target_rev = self
            .log_multi_files
            .iter()
            .find(|m| m.file.path == file.path)
            .map(|m| m.target_rev.clone())
            .or_else(|| {
                self.log_selected_indices
                    .first()
                    .and_then(|&i| self.log_commits.get(i))
                    .map(|c| c.hash.clone())
            });
        let Some(rev) = target_rev else {
            return;
        };

        self.log_blame_gen = self.log_blame_gen.wrapping_add(1);
        let epoch = self.log_blame_gen;
        self.log_blame_loading = true;
        let rel_path = file.path;

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { git_blame(&root, Some(&rev), &rel_path) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.log_blame_gen != epoch {
                    return;
                }
                app.log_blame_loading = false;
                if let Ok(lines) = res {
                    app.log_blame_lines = Some(Arc::new(lines));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn jump_to_commit_in_log(&mut self, repo_rel: String, hash: String, cx: &mut Context<Self>) {
        self.active_view = ActiveView::Log;
        self.log_diff_maximized = false;
        self.log_open_filter_menu = None;
        self.log_selected_branch = None;
        self.log_selected_authors.clear();
        self.log_selected_date = DateRangePreset::All;
        self.log_query_input.update(cx, |i, cx| i.clear(cx));
        self.log_path_input.update(cx, |i, cx| i.clear(cx));
        self.log_path_filter.clear();
        self.log_path_filter_is_dir = false;
        self.log_auto_open_history_file = false;
        self.log_author_input.update(cx, |i, cx| i.clear(cx));
        self.pending_jump_commit_hash = Some(hash.clone());

        if self.log_repo_rel != repo_rel {
            self.switch_log_repo(repo_rel, cx);
        } else if let Some(idx) = self
            .log_commits
            .iter()
            .position(|c| c.hash.starts_with(&hash))
        {
            self.pending_jump_commit_hash = None;
            self.log_selected_indices = vec![idx];
            self.log_last_clicked_idx = Some(idx);
            self.log_scroll.scroll_to_item(idx, ScrollStrategy::Center);
            self.load_log_commit_files_async(cx);
        } else {
            self.load_log_async(cx);
        }
        cx.notify();
    }

    fn show_file_history_in_log(
        &mut self,
        repo_rel: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        let trimmed = rel_path.trim().to_string();
        if trimmed.is_empty() {
            return;
        }
        self.active_view = ActiveView::Log;
        self.log_diff_maximized = false;
        self.log_open_filter_menu = None;
        self.log_selected_branch = None;
        self.log_selected_authors.clear();
        self.log_selected_date = DateRangePreset::All;
        self.log_selected_indices.clear();
        self.log_last_clicked_idx = None;
        self.log_query_input.update(cx, |i, cx| i.clear(cx));
        self.log_path_input.update(cx, |i, cx| i.clear(cx));
        self.log_author_input.update(cx, |i, cx| i.clear(cx));

        if self.log_repo_rel != repo_rel {
            self.switch_log_repo_with_path(repo_rel, Some(trimmed), cx);
        } else {
            self.log_path_filter = trimmed;
            self.log_path_filter_is_dir = false;
            self.log_auto_open_history_file = true;
            self.load_log_async(cx);
        }
        cx.notify();
    }

    // ─── Context Menu File Actions (Add to Git, Copy Patch, Stash File) ──────

    fn add_file_to_git_async(
        &mut self,
        repo_rel: String,
        repo_root: PathBuf,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        let label = rel_path.clone();
        // Instant optimistic move from Unversioned Files -> Changes (Added + checked)
        self.optimistic_update_file_status(&repo_rel, &rel_path, FileStatus::Added, true, cx);
        self.suppress_watcher_until =
            Some(std::time::Instant::now() + Duration::from_millis(650));
        let target_rel = repo_rel.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { add_file_to_git(&repo_root, &rel_path) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Added to Git: {label}"),
                        });
                        app.refresh_status_fast_async(Some(target_rel), false, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                        app.refresh_status_fast_async(Some(target_rel), true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn copy_file_patch_async(
        &mut self,
        repo_root: PathBuf,
        file: ChangedFile,
        cx: &mut Context<Self>,
    ) {
        let label = file.path.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { file_patch_text(&repo_root, &file) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(patch) if !patch.trim().is_empty() => {
                        cx.write_to_clipboard(ClipboardItem::new_string(patch));
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Copied patch: {label}"),
                        });
                    }
                    Ok(_) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: "No diff patch to copy".to_string(),
                        });
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn add_multiple_files_to_git_async(
        &mut self,
        items: Vec<(String, PathBuf, String)>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        let count = items.len();
        for (repo_rel, _, path) in &items {
            self.optimistic_update_file_status(repo_rel, path, FileStatus::Added, true, cx);
        }
        self.suppress_watcher_until =
            Some(std::time::Instant::now() + Duration::from_millis(750));
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    for (_, repo_root, path) in items {
                        add_file_to_git(&repo_root, &path)?;
                    }
                    anyhow::Ok(())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Added {count} files to Git"),
                        });
                        app.refresh_status_fast_async(None, false, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                        app.refresh_status_fast_async(None, true, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stash_selected_files_direct_async(
        &mut self,
        items: Vec<(PathBuf, String, ChangedFile)>,
        cx: &mut Context<Self>,
    ) {
        if items.is_empty() {
            return;
        }
        self.save_inline_edits(cx);
        let count = items.len();
        let mut by_repo: std::collections::BTreeMap<PathBuf, Vec<String>> =
            std::collections::BTreeMap::new();
        for (root, _, file) in items {
            by_repo.entry(root).or_default().push(file.path);
        }
        let msg = format!("Stash {count} files");
        let batches: Vec<(PathBuf, Vec<String>)> = by_repo.into_iter().collect();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    for (root, paths) in batches {
                        stash_push(&root, Some(&msg), &paths, true)?;
                    }
                    anyhow::Ok(())
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.selected_file_keys.clear();
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Stashed {count} selected files"),
                        });
                        app.active_stash_key = None;
                        app.expanded_stashes.clear();
                        app.stash_files_cache.clear();
                        app.refresh_repo_async(true, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn stash_single_file_async(
        &mut self,
        repo_root: PathBuf,
        file: ChangedFile,
        cx: &mut Context<Self>,
    ) {
        let fname = std::path::Path::new(&file.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&file.path)
            .to_string();
        let msg = format!("Stash {fname}");
        let paths = vec![file.path.clone()];
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { stash_push(&repo_root, Some(&msg), &paths, true) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Stashed {fname}"),
                        });
                        app.refresh_repo_async(true, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    // ─── Native Git Stash Workflow ───────────────────────────────────────────

    fn stash_checked_or_all_async(&mut self, cx: &mut Context<Self>) {
        self.save_inline_edits(cx);
        let msg = self.stash_message_input.read(cx).text().trim().to_string();
        let msg_opt = (!msg.is_empty()).then_some(msg);

        // Priority: 1) Multi-selected files (Cmd/Shift+Click) > 2) Checked files > 3) All dirty repos!
        let mut batches: Vec<(PathBuf, String, Vec<String>)> = Vec::new();
        if self.selected_file_keys.len() > 1 {
            for sr in &self.sub_repos {
                let files = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let sel: Vec<String> = files
                    .iter()
                    .filter(|f| {
                        let fk = make_file_key(&sr.rel_path, &f.path);
                        self.selected_file_keys.contains(&fk)
                    })
                    .map(|f| f.path.clone())
                    .collect();
                if !sel.is_empty() {
                    batches.push((sr.root.clone(), sr.name.clone(), sel));
                }
            }
        }
        if batches.is_empty() {
            for sr in &self.sub_repos {
                let files = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                let checked: Vec<String> = files
                    .iter()
                    .filter(|f| {
                        let fk = make_file_key(&sr.rel_path, &f.path);
                        self.checked_files.contains(&fk)
                    })
                    .map(|f| f.path.clone())
                    .collect();
                if !checked.is_empty() {
                    batches.push((sr.root.clone(), sr.name.clone(), checked));
                }
            }
        }
        if batches.is_empty() {
            for sr in &self.sub_repos {
                let has_changes = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .is_some_and(|v| !v.is_empty());
                if has_changes {
                    batches.push((sr.root.clone(), sr.name.clone(), Vec::new()));
                }
            }
        }
        if batches.is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: "No local changes to stash".to_string(),
            });
            cx.notify();
            return;
        }

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let mut stashed_names = Vec::new();
                    for (root, name, paths) in batches {
                        stash_push(&root, msg_opt.as_deref(), &paths, true)?;
                        stashed_names.push(name);
                    }
                    anyhow::Ok(stashed_names)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(names) => {
                        app.stash_message_input.update(cx, |i, cx| i.clear(cx));
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Stashed changes ({})", names.join(", ")),
                        });
                        app.active_stash_key = None;
                        app.expanded_stashes.clear();
                        app.stash_files_cache.clear();
                        app.refresh_repo_async(true, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Compute human-clear description of exactly what files will be stashed.
    fn stash_scope_summary(&self) -> (usize, String) {
        if self.selected_file_keys.len() > 1 {
            let sel = self.selected_files_with_repos();
            if sel.len() > 1 {
                let n = sel.len();
                return (n, format!("{n} selected files"));
            }
        }
        let mut checked_count = 0usize;
        let mut checked_repos = Vec::new();
        for sr in &self.sub_repos {
            let files = self
                .sub_repo_files
                .get(&sr.rel_path)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let c = files
                .iter()
                .filter(|f| {
                    let fk = make_file_key(&sr.rel_path, &f.path);
                    self.checked_files.contains(&fk)
                })
                .count();
            if c > 0 {
                checked_count += c;
                checked_repos.push(sr.name.clone());
            }
        }
        if checked_count > 0 {
            let suffix = if checked_repos.len() > 1 {
                format!(" across {} repos", checked_repos.len())
            } else {
                String::new()
            };
            let noun = if checked_count == 1 { "file" } else { "files" };
            (checked_count, format!("{checked_count} checked {noun}{suffix}"))
        } else {
            let total = self.total_changed_file_count();
            let noun = if total == 1 { "file" } else { "files" };
            (total, format!("All {total} changed {noun}"))
        }
    }

    fn toggle_stash_expand(&mut self, item: RepoStashEntry, cx: &mut Context<Self>) {
        let key = (item.repo_rel.clone(), item.entry.reference.clone());
        self.active_stash_key = Some(key.clone());
        if self.expanded_stashes.contains(&key) {
            self.expanded_stashes.remove(&key);
        } else {
            self.expanded_stashes.insert(key.clone());
            if !self.stash_files_cache.contains_key(&key) {
                self.fetch_stash_files_async(item, cx);
            }
        }
        cx.notify();
    }

    fn expand_all_stashes(&mut self, cx: &mut Context<Self>) {
        let items = self.stashes.clone();
        for st in items {
            let key = (st.repo_rel.clone(), st.entry.reference.clone());
            self.expanded_stashes.insert(key.clone());
            if !self.stash_files_cache.contains_key(&key) {
                self.fetch_stash_files_async(st, cx);
            }
        }
        cx.notify();
    }

    fn collapse_all_stashes(&mut self, cx: &mut Context<Self>) {
        self.expanded_stashes.clear();
        cx.notify();
    }

    fn fetch_stash_files_async(&mut self, item: RepoStashEntry, cx: &mut Context<Self>) {
        let key = (item.repo_rel.clone(), item.entry.reference.clone());
        let root = item.repo_root;
        let stash_ref = item.entry.reference;
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { stash_changed_files(&root, &stash_ref) })
                .await;
            let _ = this.update(cx, |app, cx| {
                if let Ok(files) = res {
                    app.stash_files_cache.insert(key, files);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn selected_stash_entry(&self) -> Option<&RepoStashEntry> {
        let (rr, sr) = self.active_stash_key.as_ref()?;
        self.stashes
            .iter()
            .find(|s| &s.repo_rel == rr && &s.entry.reference == sr)
    }

    fn select_stash_file_for(
        &mut self,
        stash: RepoStashEntry,
        file: ChangedFile,
        cx: &mut Context<Self>,
    ) {
        let key = (stash.repo_rel.clone(), stash.entry.reference.clone());
        self.active_stash_key = Some(key);
        self.selected_stash_file =
            Some((stash.repo_rel.clone(), stash.entry.reference.clone(), file.clone()));
        self.stash_expanded_folds.clear();
        self.stash_diff_gen = self.stash_diff_gen.wrapping_add(1);
        let epoch = self.stash_diff_gen;
        self.stash_diff_loading = true;
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.stash_expanded_folds.clone();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let pair =
                        read_stash_file_contents(&stash.repo_root, &stash.entry.reference, &file)?;
                    let (diff, lhl, rhl) = if pair.is_binary {
                        (compute_diff("", "", opts, &expanded), Vec::new(), Vec::new())
                    } else {
                        std::thread::scope(|s| {
                            let h_diff =
                                s.spawn(|| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded));
                            let h_left = s.spawn(|| highlight_file(&pair.path, &pair.old_text));
                            let h_right = s.spawn(|| highlight_file(&pair.path, &pair.new_text));
                            (
                                h_diff
                                    .join()
                                    .unwrap_or_else(|_| compute_diff(&pair.old_text, &pair.new_text, opts, &expanded)),
                                h_left.join().unwrap_or_default(),
                                h_right.join().unwrap_or_default(),
                            )
                        })
                    };
                    anyhow::Ok(LoadedDiff::from_parts(
                        pair,
                        Arc::new(diff),
                        Arc::new(lhl),
                        Arc::new(rhl),
                    ))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.stash_diff_gen != epoch {
                    return;
                }
                app.stash_diff_loading = false;
                if let Ok(loaded) = res {
                    let first_hunk = loaded.diff.hunks.first().cloned();
                    app.stash_active_hunk = if loaded.diff.hunks.is_empty() {
                        None
                    } else {
                        Some(0)
                    };
                    app.stash_diff_loaded = Some(loaded);
                    if let Some(h) = first_hunk {
                        app.stash_diff_left_scroll
                            .scroll_to_item(h.left_side_rows.start.saturating_sub(3), ScrollStrategy::Top);
                        app.stash_diff_right_scroll
                            .scroll_to_item(h.right_side_rows.start.saturating_sub(3), ScrollStrategy::Top);
                    } else {
                        app.stash_diff_left_scroll.scroll_to_item(0, ScrollStrategy::Top);
                        app.stash_diff_right_scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn recompute_stash_diff_from_loaded(&mut self, cx: &mut Context<Self>) {
        let Some(loaded) = self.stash_diff_loaded.clone() else {
            return;
        };
        let opts = DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            fold_unchanged: self.fold_unchanged,
            context_lines: 3,
        };
        let expanded = self.stash_expanded_folds.clone();
        self.stash_diff_gen = self.stash_diff_gen.wrapping_add(1);
        let epoch = self.stash_diff_gen;

        cx.spawn(async move |this, cx| {
            let new_diff = cx
                .background_executor()
                .spawn(async move {
                    Arc::new(compute_diff(
                        &loaded.pair.old_text,
                        &loaded.pair.new_text,
                        opts,
                        &expanded,
                    ))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.stash_diff_gen != epoch {
                    return;
                }
                if let Some(curr) = &mut app.stash_diff_loaded {
                    curr.update_diff(new_diff);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_or_pop_stash_async(&mut self, pop: bool, cx: &mut Context<Self>) {
        let Some(stash) = self.selected_stash_entry().cloned() else {
            return;
        };
        let ref_label = stash.entry.reference.clone();
        let root = stash.repo_root.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if pop {
                        stash_pop(&root, &ref_label)
                    } else {
                        stash_apply(&root, &ref_label)
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: if pop {
                                format!("Popped {}", stash.entry.reference)
                            } else {
                                format!("Applied {}", stash.entry.reference)
                            },
                        });
                        if pop {
                            app.active_stash_key = None;
                            app.expanded_stashes.clear();
                            app.stash_files_cache.clear();
                            app.selected_stash_file = None;
                            app.stash_diff_loaded = None;
                        }
                        app.sidebar_tab = CommitSidebarTab::Changes;
                        app.refresh_repo_async(true, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn schedule_update_check(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // Wait briefly after startup so initial UI paint & repo load stay instant.
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let res = cx
                .background_executor()
                .spawn(async move { crate::updater::check_for_update() })
                .await;
            if let Ok(Some(release)) = res {
                let _ = this.update(cx, |app, cx| {
                    if matches!(app.update_state, UpdateState::Idle) {
                        app.update_state = UpdateState::Available(release);
                        cx.notify();
                    }
                });
            }
        })
        .detach();
    }

    fn check_for_update_manual_async(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.update_state, UpdateState::Idle) {
            return;
        }
        self.update_state = UpdateState::Checking;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::updater::check_for_update() })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(Some(release)) => {
                        let tag = release.tag.clone();
                        app.update_state = UpdateState::Available(release);
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Update available: {tag}"),
                        });
                    }
                    Ok(None) => {
                        app.update_state = UpdateState::Idle;
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!(
                                "Gitty v{} is up to date",
                                crate::updater::CURRENT_VERSION
                            ),
                        });
                    }
                    Err(err) => {
                        app.update_state = UpdateState::Idle;
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Update check failed: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_update_download_async(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Available(release) = self.update_state.clone() else {
            return;
        };
        let tag = release.tag.clone();
        self.update_state = UpdateState::Downloading(release.clone());
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Downloading Gitty {tag}…"),
        });
        cx.notify();

        let fallback_release = release.clone();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { crate::updater::download_and_prepare_update(&release) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(prepared) => {
                        let ready_tag = prepared.tag.clone();
                        app.update_state = UpdateState::Ready(prepared);
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!(
                                "Gitty {ready_tag} ready — click Restart to install"
                            ),
                        });
                    }
                    Err(err) => {
                        app.update_state = UpdateState::Available(fallback_release);
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Update failed: {err}"),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_update_and_restart(&mut self, cx: &mut Context<Self>) {
        let UpdateState::Ready(prepared) = self.update_state.clone() else {
            return;
        };
        match crate::updater::spawn_apply_and_restart(&prepared, self.repo_root.as_deref()) {
            Ok(()) => {
                cx.quit();
            }
            Err(err) => {
                self.status_banner = Some(StatusBanner {
                    is_error: true,
                    message: format!("Restart update failed: {err}"),
                });
                cx.notify();
            }
        }
    }

    // ─── Top Bar Rendering ───────────────────────────────────────────────────

    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let theme_btn = icon_button(
            "top-theme-toggle",
            self.theme_pref.icon(),
            false,
            self.theme_pref.tooltip(),
            None,
            &theme,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.cycle_theme_preference(window, cx);
                cx.stop_propagation();
            }),
        );

        let mut right = div()
            .pr(px(12.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .flex_shrink_0();

        // Compact AI Review Notes & Copy Capsule (only visible when repo has ≥ 1 review note).
        // Uses nested inner rounded buttons inside a 2.5px-padded pill (matching Changes | Log)
        // so inner button backgrounds never bleed past the outer border radius.
        if self.repo_root.is_some() && !self.review_comments.is_empty() {
            let pending_count = self
                .review_comments
                .iter()
                .filter(|c| c.status == ReviewStatus::Pending)
                .count();
            let active_count = self
                .review_comments
                .iter()
                .filter(|c| !matches!(c.status, ReviewStatus::Resolved | ReviewStatus::Updated))
                .count();
            let total_count = self.review_comments.len();
            let count_display = if pending_count > 0 {
                pending_count
            } else {
                total_count
            };
            let has_pending = pending_count > 0;
            let copy_tip = if has_pending {
                format!(
                    "Copy {pending_count} pending AI review {} to clipboard",
                    if pending_count == 1 { "note" } else { "notes" }
                )
            } else if active_count > 0 {
                format!("Copy {active_count} AI review notes to clipboard")
            } else {
                format!("Copy all {total_count} AI review notes to clipboard")
            };

            let review_capsule = div()
                .h(px(28.0))
                .p(px(2.5))
                .rounded(px(8.0))
                .bg(if theme.is_dark {
                    theme.editor_bg
                } else {
                    gpui::rgb(0xe5e8f0).into()
                })
                .border_1()
                .border_color(if has_pending {
                    theme.border_focus.opacity(0.42)
                } else {
                    theme.border
                })
                .flex()
                .items_center()
                .gap(px(2.5))
                .child(
                    div()
                        .id("top-review-popover-btn")
                        .h(px(21.0))
                        .px(px(7.5))
                        .rounded(px(5.5))
                        .bg(if self.review_popover_open {
                            theme.surface_elevated
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(theme.button_hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .tooltip(move |_, cx| {
                            cx.new(move |_| {
                                crate::ui_helpers::GittyTooltip::new(
                                    format!(
                                        "AI Review Notes ({pending_count} pending · {total_count} total)"
                                    ),
                                    None,
                                )
                            })
                            .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.review_popover_open = !this.review_popover_open;
                                this.worktree_menu_open = false;
                                this.branch_menu_open = false;
                                this.context_menu = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .data(icons::SPARKLES)
                                .size(px(12.5))
                                .text_color(if has_pending {
                                    theme.border_focus
                                } else {
                                    theme.git_added
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if has_pending {
                                    theme.text_bright
                                } else {
                                    theme.text_secondary
                                })
                                .child(count_display.to_string()),
                        ),
                )
                .child(
                    div()
                        .id("top-review-copy-btn")
                        .h(px(21.0))
                        .px(px(8.5))
                        .rounded(px(5.5))
                        .bg(if has_pending {
                            theme.button_primary
                        } else {
                            theme.surface_elevated
                        })
                        .hover(|s| {
                            s.bg(if has_pending {
                                theme.button_primary_hover
                            } else {
                                theme.button_hover
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .tooltip(move |_, cx| {
                            let tip = copy_tip.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, None))
                                .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.copy_reviews_for_ai(false, cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .data(icons::COPY)
                                .size(px(11.5))
                                .text_color(if has_pending {
                                    gpui::white()
                                } else {
                                    theme.text_secondary
                                }),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if has_pending {
                                    gpui::white()
                                } else {
                                    theme.text_secondary
                                })
                                .child("Copy"),
                        ),
                );

            right = right
                .child(review_capsule)
                .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(theme.border));
        }

        if !self.cli_installed {
            right = right.child(
                div()
                    .id("top-install-cli")
                    .relative()
                    .w(px(26.0))
                    .h(px(24.0))
                    .rounded(px(5.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|s| s.bg(theme.button_hover))
                    .tooltip(|_, cx| {
                        cx.new(|_| {
                            crate::ui_helpers::GittyTooltip::new(
                                "Install `gitty` CLI (click to enable `gitty .` in terminal)",
                                None,
                            )
                        })
                        .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.install_cli_command(cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::TERMINAL)
                            .size(px(14.5))
                            .text_color(theme.text_secondary),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(3.0))
                            .right(px(3.0))
                            .w(px(5.0))
                            .h(px(5.0))
                            .rounded_full()
                            .bg(theme.border_focus),
                    ),
            );
        }
        right = right
            .child(theme_btn)
            .child(div().w(px(1.0)).h(px(14.0)).mx(px(2.0)).bg(theme.border));

        match &self.update_state {
            UpdateState::Idle => {
                let ver_label = format!("v{}", crate::updater::CURRENT_VERSION);
                let tip = format!(
                    "Gitty v{} · Click to check for updates",
                    crate::updater::CURRENT_VERSION
                );
                right = right.child(
                    div()
                        .id("top-version-check-update")
                        .h(px(22.0))
                        .px(px(6.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.button_hover).text_color(theme.text_bright))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .tooltip(move |_, cx| {
                            let tip_text = tip.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip_text, None))
                                .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.check_for_update_manual_async(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(ver_label),
                );
            }
            UpdateState::Checking => {
                right = right.child(
                    div()
                        .id("top-update-checking")
                        .h(px(22.0))
                        .px(px(7.0))
                        .rounded(px(5.0))
                        .flex()
                        .items_center()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("Checking…"),
                );
            }
            UpdateState::Available(release) => {
                let tag = release.tag.clone();
                let tip = format!(
                    "Update available: {} (current v{}) — Click to download & install",
                    release.tag,
                    crate::updater::CURRENT_VERSION
                );
                right = right.child(
                    div()
                        .id("top-update-available")
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(11.0))
                        .bg(theme.border_focus.opacity(0.15))
                        .border_1()
                        .border_color(theme.border_focus.opacity(0.40))
                        .hover(|s| s.bg(theme.border_focus.opacity(0.26)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.border_focus)
                        .tooltip(move |_, cx| {
                            let tip_text = tip.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip_text, None))
                                .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.start_update_download_async(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .data(icons::PULL)
                                .size(px(12.0))
                                .text_color(theme.border_focus),
                        )
                        .child(tag),
                );
            }
            UpdateState::Downloading(release) => {
                let tip = format!("Downloading & verifying {}…", release.tag);
                right = right.child(
                    div()
                        .id("top-update-downloading")
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(11.0))
                        .bg(theme.surface_elevated)
                        .border_1()
                        .border_color(theme.border)
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .tooltip(move |_, cx| {
                            let tip_text = tip.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip_text, None))
                                .into()
                        })
                        .child("Updating…"),
                );
            }
            UpdateState::Ready(prepared) => {
                let tip = format!("Restart Gitty to finish installing {}", prepared.tag);
                right = right.child(
                    div()
                        .id("top-update-restart")
                        .h(px(22.0))
                        .px(px(9.0))
                        .rounded(px(11.0))
                        .bg(theme.git_added.opacity(0.18))
                        .border_1()
                        .border_color(theme.git_added.opacity(0.48))
                        .hover(|s| s.bg(theme.git_added.opacity(0.28)))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(4.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.git_added)
                        .tooltip(move |_, cx| {
                            let tip_text = tip.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip_text, None))
                                .into()
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.apply_update_and_restart(cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .data(icons::REFRESH)
                                .size(px(12.0))
                                .text_color(theme.git_added),
                        )
                        .child("Restart"),
                );
            }
        }

        // Welcome mode (no repository open yet): clean minimal titlebar
        if self.repo_root.is_none() {
            let left_pad = if cfg!(target_os = "macos") { 78.0 } else { 14.0 };
            let left_empty = div()
                .pl(px(left_pad))
                .flex()
                .items_center()
                .gap(px(6.0))
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_secondary)
                        .child("Gitty"),
                );

            let drag_spacer = div()
                .id("gitty-titlebar-drag-welcome")
                .flex_1()
                .h_full()
                .window_control_area(WindowControlArea::Drag)
                .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _cx| {
                    if ev.click_count >= 2 {
                        window.titlebar_double_click();
                    }
                });

            return div()
                .id("gitty-titlebar")
                .h(px(metrics::TOP_BAR_HEIGHT))
                .w_full()
                .flex_shrink_0()
                .bg(theme.titlebar_bg)
                .border_b_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .child(left_empty)
                .child(drag_spacer)
                .child(right)
                .into_any_element();
        }

        let active_name = self
            .repo_root
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("Gitty")
            .to_string();

        let branch_name = self
            .repo_info
            .as_ref()
            .map(|i| i.branch.clone())
            .unwrap_or_default();
        let ahead: usize = if self.sub_repos.is_empty() {
            self.repo_info.as_ref().map(|i| i.ahead).unwrap_or(0)
        } else {
            self.sub_repos.iter().map(|r| r.ahead).sum()
        };
        let behind: usize = if self.sub_repos.is_empty() {
            self.repo_info.as_ref().map(|i| i.behind).unwrap_or(0)
        } else {
            self.sub_repos.iter().map(|r| r.behind).sum()
        };

        let push_tooltip: String = if self.sub_repos.len() > 1 && ahead > 0 {
            let parts: Vec<String> = self
                .sub_repos
                .iter()
                .filter(|r| r.ahead > 0)
                .map(|r| format!("{}: {}", r.name, r.ahead))
                .collect();
            format!("Git Push · {} unpushed ({})", ahead, parts.join(", "))
        } else if ahead > 0 {
            format!("Git Push · {ahead} unpushed")
        } else {
            "Git Push".to_string()
        };

        let pull_tooltip: String = if self.sub_repos.len() > 1 && behind > 0 {
            let parts: Vec<String> = self
                .sub_repos
                .iter()
                .filter(|r| r.behind > 0)
                .map(|r| format!("{}: {}", r.name, r.behind))
                .collect();
            format!("Git Pull · {} behind ({})", behind, parts.join(", "))
        } else if behind > 0 {
            format!("Git Pull · {behind} behind")
        } else {
            "Git Pull".to_string()
        };

        // Left: macOS traffic-light margin + distinct Repo switcher & Branch checkout switcher
        let left_pad = if cfg!(target_os = "macos") { 76.0 } else { 12.0 };
        let mut left = div()
            .pl(px(left_pad))
            .flex()
            .items_center()
            .gap(px(4.0))
            .min_w_0();

        let wt_count = self.worktrees.len();
        let has_linked_wts = wt_count > 1;
        let in_linked_wt = has_linked_wts && self.current_worktree().is_some_and(|w| !w.is_main);
        let active_linked_count = if has_linked_wts {
            self.worktrees
                .iter()
                .filter(|w| !w.is_main && !w.is_missing && (w.dirty_count > 0 || w.ahead_of_main > 0))
                .count()
        } else {
            0
        };
        let repo_btn_tooltip = if has_linked_wts {
            format!("Switch Worktrees ({wt_count}) or Repositories")
        } else {
            "Switch / Open Repository".to_string()
        };

        left = left
            .child(
                div()
                    .id("worktree-switcher-btn")
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(if self.worktree_menu_open {
                        theme.button_hover
                    } else if in_linked_wt {
                        theme.border_focus.opacity(0.14)
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| {
                        s.bg(if in_linked_wt {
                            theme.border_focus.opacity(0.22)
                        } else {
                            theme.button_hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .tooltip(move |_, cx| {
                        let tip = repo_btn_tooltip.clone();
                        cx.new(move |_| {
                            crate::ui_helpers::GittyTooltip::new(
                                tip,
                                Some(crate::ui_helpers::platform_shortcut("⌘O", "Ctrl+O")),
                            )
                        })
                        .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.worktree_menu_open = !this.worktree_menu_open;
                            this.branch_menu_open = false;
                            this.branch_new_mode = false;
                            this.review_popover_open = false;
                            this.context_menu = None;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(if in_linked_wt {
                                icons::GIT_GRAPH
                            } else {
                                icons::FOLDER
                            })
                            .size(px(13.5))
                            .text_color(if in_linked_wt {
                                theme.border_focus
                            } else {
                                theme.text_secondary
                            }),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_bright)
                            .child(active_name),
                    )
                    .when(has_linked_wts, |el| {
                        el.child(
                            div()
                                .h(px(16.0))
                                .px(px(5.0))
                                .rounded_full()
                                .bg(if in_linked_wt || active_linked_count > 0 {
                                    theme.border_focus.opacity(0.18)
                                } else {
                                    theme.surface_elevated
                                })
                                .flex()
                                .items_center()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(if in_linked_wt || active_linked_count > 0 {
                                            theme.border_focus
                                        } else {
                                            theme.text_muted
                                        })
                                        .child(wt_count.to_string()),
                                )
                                .when(active_linked_count > 0, |dot_el| {
                                    dot_el.child(
                                        div()
                                            .w(px(4.5))
                                            .h(px(4.5))
                                            .rounded_full()
                                            .bg(theme.border_focus),
                                    )
                                }),
                        )
                    })
                    .child(
                        svg()
                            .data(icons::CHEVRON_DOWN)
                            .size(px(11.0))
                            .text_color(theme.text_muted),
                    ),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.border_strong)
                    .child("/"),
            )
            .child(
                div()
                    .id("branch-switcher-btn")
                    .h(px(26.0))
                    .px(px(7.0))
                    .rounded(px(6.0))
                    .bg(if self.branch_menu_open {
                        theme.button_hover
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| s.bg(theme.button_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .tooltip(|_, cx| {
                        cx.new(|_| {
                            crate::ui_helpers::GittyTooltip::new(
                                "Git Branches (Checkout / New Branch)",
                                None,
                            )
                        })
                        .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.branch_menu_open = !this.branch_menu_open;
                            this.branch_new_mode = false;
                            this.worktree_menu_open = false;
                            this.context_menu = None;
                            if this.branch_menu_open {
                                this.branch_filter_input.update(cx, |i, cx| i.clear(cx));
                                let fh = this.branch_filter_input.focus_handle(cx);
                                window.focus(&fh, cx);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::BRANCH)
                            .size(px(13.5))
                            .text_color(theme.border_focus),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.badge_branch_fg)
                            .child(branch_name),
                    )
                    .child(
                        svg()
                            .data(icons::CHEVRON_DOWN)
                            .size(px(11.0))
                            .text_color(theme.text_muted),
                    ),
            );

        // Unified Top-Left Controls: [Repo / Branch] | [Changes (N) | Log] | [↓ Pull  ↑ Push]
        // Leaving the entire right half of the titlebar open for natural macOS drag & double-click zoom!
        let in_changes = self.active_view == ActiveView::Commit;
        let in_log = self.active_view == ActiveView::Log;
        let total_changes = self.total_changed_file_count();
        let pull_badge = (behind > 0).then(|| behind.to_string());
        let push_badge = (ahead > 0).then(|| ahead.to_string());

        let view_switcher = div()
            .h(px(28.0))
            .p(px(2.5))
            .rounded(px(8.0))
            .bg(if theme.is_dark {
                theme.editor_bg
            } else {
                gpui::rgb(0xe5e8f0).into()
            })
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(2.0))
            .child(
                div()
                    .id("top-nav-changes")
                    .h(px(21.0))
                    .px(px(9.0))
                    .rounded(px(5.5))
                    .bg(if in_changes {
                        theme.surface_elevated
                    } else {
                        gpui::transparent_black()
                    })
                    .when(in_changes, |el| {
                        el.border_1().border_color(if theme.is_dark {
                            theme.border_strong
                        } else {
                            theme.border
                        })
                    })
                    .hover(|s| {
                        s.bg(if in_changes {
                            theme.surface_elevated
                        } else {
                            theme.list_hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(if in_changes {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if in_changes {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.active_view = ActiveView::Commit;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child("Changes")
                    .when(total_changes > 0, |el| {
                        el.child(
                            div()
                                .px(px(5.0))
                                .rounded_full()
                                .bg(if in_changes {
                                    theme.badge_branch_bg
                                } else {
                                    theme.panel_bg
                                })
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(if in_changes {
                                    theme.badge_branch_fg
                                } else {
                                    theme.text_muted
                                })
                                .child(total_changes.to_string()),
                        )
                    }),
            )
            .child(
                div()
                    .id("top-nav-log")
                    .h(px(21.0))
                    .px(px(9.0))
                    .rounded(px(5.5))
                    .bg(if in_log {
                        theme.surface_elevated
                    } else {
                        gpui::transparent_black()
                    })
                    .when(in_log, |el| {
                        el.border_1().border_color(if theme.is_dark {
                            theme.border_strong
                        } else {
                            theme.border
                        })
                    })
                    .hover(|s| {
                        s.bg(if in_log {
                            theme.surface_elevated
                        } else {
                            theme.list_hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(if in_log {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if in_log {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.active_view = ActiveView::Log;
                            if this.log_commits.is_empty() {
                                this.load_log_async(cx);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::GIT_GRAPH)
                            .size(px(13.0))
                            .text_color(if in_log {
                                theme.border_focus
                            } else {
                                theme.text_secondary
                            }),
                    )
                    .child("Log"),
            );

        left = left
            .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(theme.border))
            .child(view_switcher)
            .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(theme.border))
            .child(
                header_icon_action_button(
                    "top-pull",
                    icons::PULL,
                    pull_badge,
                    false,
                    Some(theme.git_modified),
                    pull_tooltip,
                    None,
                    &theme,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.run_remote_action("pull", cx);
                        cx.stop_propagation();
                    }),
                ),
            )
            .child(
                header_icon_action_button(
                    "top-push",
                    icons::PUSH,
                    push_badge,
                    false,
                    Some(theme.git_added),
                    push_tooltip,
                    Some(crate::ui_helpers::platform_shortcut("⌘⇧K", "Ctrl+Shift+K")),
                    &theme,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.open_push_modal(None, cx);
                        cx.stop_propagation();
                    }),
                ),
            );

        // Dedicated drag spacer between left & right controls so macOS WindowControlArea::Drag
        // never swallows hover or pointer feedback on interactive titlebar buttons!
        let drag_spacer = div()
            .id("gitty-titlebar-drag")
            .flex_1()
            .h_full()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _cx| {
                if ev.click_count >= 2 {
                    window.titlebar_double_click();
                }
            });

        div()
            .id("gitty-titlebar")
            .h(px(metrics::TOP_BAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(theme.titlebar_bg)
            .border_b_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .child(left)
            .child(drag_spacer)
            .child(right)
            .into_any_element()
    }

    // ─── Welcome / Open Repository View (when launched without a Git repo) ───

    fn render_welcome_view(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let mut card = div()
            .w(px(460.0))
            .p(px(28.0))
            .rounded(px(12.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(18.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        div()
                            .w(px(40.0))
                            .h(px(40.0))
                            .rounded(px(10.0))
                            .bg(theme.button_primary)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                svg()
                                    .data(icons::GIT_GRAPH)
                                    .size(px(22.0))
                                    .text_color(gpui::white()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(18.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_bright)
                                            .child("Welcome to Gitty"),
                                    )
                                    .child(
                                        div()
                                            .px(px(6.0))
                                            .py(px(1.5))
                                            .rounded(px(4.0))
                                            .bg(theme.surface_elevated)
                                            .border_1()
                                            .border_color(theme.border)
                                            .text_size(px(11.0))
                                            .text_color(theme.text_muted)
                                            .child(format!("v{}", crate::updater::CURRENT_VERSION)),
                                    ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_secondary)
                                    .child("Choose a Git repository to review diffs, commits, and history."),
                            ),
                    ),
            )
            .child(
                div()
                    .id("welcome-open-repo-btn")
                    .h(px(36.0))
                    .w_full()
                    .rounded(px(7.0))
                    .bg(theme.button_primary)
                    .hover(|s| s.bg(theme.button_primary_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.0))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(gpui::white())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.prompt_open_repository(window, cx);
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::FOLDER_OPEN)
                            .size(px(15.0))
                            .text_color(gpui::white()),
                    )
                    .child("Open Git Repository…")
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(gpui::rgba(0xffffff28))
                            .text_size(px(11.0))
                            .text_color(gpui::white())
                            .child(crate::ui_helpers::platform_shortcut("⌘O", "Ctrl+O")),
                    ),
            );

        if let Some(err) = &self.welcome_error {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(6.0))
                    .bg(theme.error_bg)
                    .border_1()
                    .border_color(theme.error_fg)
                    .text_size(px(12.0))
                    .text_color(theme.error_fg)
                    .child(err.clone()),
            );
        }

        if !self.recent_repos.is_empty() {
            let mut list = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(
                    div()
                        .pb(px(4.0))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child("RECENT REPOSITORIES"),
                );

            for (idx, repo) in self.recent_repos.iter().take(6).enumerate() {
                let open_p = repo.clone();
                let rem_p = repo.clone();
                let name = repo
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("repository")
                    .to_string();
                let short_path = shorten_home_path(repo);

                list = list.child(
                    div()
                        .id(SharedString::from(format!("welcome-recent-{idx}")))
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded(px(6.0))
                        .hover(|s| s.bg(theme.list_hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, _, window, cx| {
                                let req = Some(window.window_handle().window_id());
                                crate::open_or_focus_project(open_p.clone(), req, cx);
                            }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap(px(8.0))
                                .child(
                                    svg()
                                        .data(icons::BRANCH)
                                        .size(px(14.0))
                                        .flex_shrink_0()
                                        .text_color(theme.border_focus),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(theme.text_bright)
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(name),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .child(short_path),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("welcome-recent-rm-{idx}")))
                                .w(px(20.0))
                                .h(px(20.0))
                                .rounded(px(4.0))
                                .hover(|s| s.bg(theme.surface_elevated).text_color(theme.text_bright))
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.remove_recent_repo(&rem_p, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("✕"),
                        ),
                );
            }
            card = card.child(list);
        }

        card = card.child(
            div()
                .pt(px(6.0))
                .border_t_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .justify_between()
                .text_size(px(11.5))
                .text_color(theme.text_muted)
                .child("Tip: Run `gitty .` in any terminal repository folder"),
        );

        div()
            .flex_1()
            .size_full()
            .bg(theme.editor_bg)
            .flex()
            .items_center()
            .justify_center()
            .child(card)
            .into_any_element()
    }

    // ─── Commit View Rendering ───────────────────────────────────────────────

    fn render_commit_view(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let diff_pane = match self.sidebar_tab {
            CommitSidebarTab::Changes => self.build_commit_diff_pane(window, cx),
            CommitSidebarTab::Stash => self.build_stash_diff_pane(cx),
        };

        if self.diff_maximized {
            return div()
                .flex_1()
                .size_full()
                .flex()
                .child(diff_pane)
                .into_any_element();
        }

        let sidebar = self.render_commit_sidebar(window, cx);

        // Draggable 4px resize splitter handle
        let splitter = div()
            .id("sidebar-splitter")
            .w(px(4.0))
            .h_full()
            .flex_shrink_0()
            .cursor(CursorStyle::ResizeLeftRight)
            .bg(theme.panel_bg)
            .border_r_1()
            .border_color(if self.dragging_sidebar {
                theme.border_focus
            } else {
                theme.border
            })
            .hover(|s| s.border_color(theme.border_focus))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _, cx| {
                    if ev.click_count >= 2 {
                        this.sidebar_width = metrics::DEFAULT_SIDEBAR_WIDTH;
                        this.dragging_sidebar = false;
                    } else {
                        this.dragging_sidebar = true;
                    }
                    cx.notify();
                }),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .overflow_hidden()
            .child(sidebar)
            .child(splitter)
            .child(diff_pane)
            .into_any_element()
    }

    fn render_commit_sidebar(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;

        // 0. Modern Refined Sidebar Header Tabs: [ Changes (N) | Stash (M) ]
        let total_changes = self.total_changed_file_count();
        let stash_count = self.stashes.len();
        let in_changes_tab = self.sidebar_tab == CommitSidebarTab::Changes;
        let in_stash_tab = self.sidebar_tab == CommitSidebarTab::Stash;

        let sidebar_tabs = div()
            .h(px(34.0))
            .w_full()
            .flex_shrink_0()
            .bg(theme.titlebar_bg)
            .border_b_1()
            .border_color(theme.border)
            .px(px(12.0))
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .id("sidebar-tab-changes")
                    .h_full()
                    .px(px(2.0))
                    .border_b_2()
                    .border_color(if in_changes_tab {
                        theme.border_focus
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(if in_changes_tab {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if in_changes_tab {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .hover(|s| s.text_color(theme.text_bright))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.sidebar_tab = CommitSidebarTab::Changes;
                            cx.notify();
                        }),
                    )
                    .child("Changes")
                    .when(total_changes > 0, |el| {
                        el.child(
                            div()
                                .px(px(4.5))
                                .rounded(px(7.0))
                                .bg(if in_changes_tab {
                                    theme.badge_branch_bg
                                } else {
                                    theme.surface_elevated
                                })
                                .text_size(px(10.0))
                                .text_color(if in_changes_tab {
                                    theme.badge_branch_fg
                                } else {
                                    theme.text_muted
                                })
                                .child(total_changes.to_string()),
                        )
                    }),
            )
            .child(
                div()
                    .id("sidebar-tab-stash")
                    .h_full()
                    .px(px(2.0))
                    .border_b_2()
                    .border_color(if in_stash_tab {
                        theme.border_focus
                    } else {
                        gpui::transparent_black()
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .text_size(px(12.0))
                    .font_weight(if in_stash_tab {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if in_stash_tab {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .hover(|s| s.text_color(theme.text_bright))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.sidebar_tab = CommitSidebarTab::Stash;
                            cx.notify();
                        }),
                    )
                    .child("Stash")
                    .when(stash_count > 0, |el| {
                        el.child(
                            div()
                                .px(px(4.5))
                                .rounded(px(7.0))
                                .bg(if in_stash_tab {
                                    theme.badge_branch_bg
                                } else {
                                    theme.surface_elevated
                                })
                                .text_size(px(10.0))
                                .text_color(if in_stash_tab {
                                    theme.badge_branch_fg
                                } else {
                                    theme.text_muted
                                })
                                .child(stash_count.to_string()),
                        )
                    }),
            );

        if in_stash_tab {
            return div()
                .w(px(self.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .bg(theme.panel_bg)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(sidebar_tabs)
                .child(self.render_stash_sidebar_body(cx))
                .into_any_element();
        }

        // Optional Merge-in-Progress Conflict Banner (appears on main worktree after a conflict)
        let merge_banner: Option<AnyElement> = if self.merge_in_progress {
            let conflict_n = self
                .changed_files
                .iter()
                .filter(|f| f.status == FileStatus::Conflicted)
                .count();
            let msg = if conflict_n > 0 {
                format!(
                    "Merge conflict ({conflict_n} file{})",
                    if conflict_n == 1 { "" } else { "s" }
                )
            } else {
                "Merge in progress".to_string()
            };
            Some(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .px(px(10.0))
                    .py(px(6.0))
                    .bg(gpui::rgba(0xd9434f24))
                    .border_b_1()
                    .border_color(gpui::rgba(0xd9434f55))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.git_deleted)
                            .child(msg),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .flex_shrink_0()
                            .when(conflict_n > 0, |el| {
                                el.child(
                                    div()
                                        .id("resolve-first-conflict-btn")
                                        .h(px(22.0))
                                        .px(px(8.0))
                                        .rounded(px(5.0))
                                        .bg(theme.button_primary)
                                        .hover(|s| s.bg(theme.button_primary_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui::white())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.open_first_conflicted_file(cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child("Resolve"),
                                )
                            })
                            .child(
                                div()
                                    .id("abort-merge-btn")
                                    .h(px(22.0))
                                    .px(px(8.0))
                                    .rounded(px(5.0))
                                    .bg(gpui::rgb(0xd9434f))
                                    .hover(|s| s.bg(gpui::rgb(0xe5535f)))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.abort_current_merge_async(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("Abort Merge"),
                            ),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        // Unified Scope Toggle Bar (shown inside linked worktrees and/or whenever a review snapshot is pinned)
        let scope_bar: Option<AnyElement> =
            if self.branch_review_base_branch.is_some() || self.review_snapshot.is_some() {
                let in_working =
                    !self.is_branch_review_mode() && !self.is_snapshot_review_mode();
                let in_branch_review = self.is_branch_review_mode();
                let in_snapshot = self.is_snapshot_review_mode();
                let working_count = self.total_changed_file_count();
                let has_branch_tab = self.branch_review_base_branch.is_some();
                let has_snap_tab = self.review_snapshot.is_some();
                let three_tabs = has_branch_tab && has_snap_tab;

                let mut seg = div()
                    .flex_1()
                    .min_w_0()
                    .h(px(24.0))
                    .p(px(2.0))
                    .rounded(px(6.0))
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
                    .child({
                        let working_label = if three_tabs {
                            format!("Changes ({working_count})")
                        } else {
                            format!("Uncommitted ({working_count})")
                        };
                        div()
                            .id("scope-working-btn")
                            .flex_1()
                            .min_w_0()
                            .h(px(20.0))
                            .px(px(5.0))
                            .rounded(px(4.5))
                            .bg(if in_working {
                                theme.button_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| {
                                if in_working {
                                    s.bg(theme.button_bg)
                                } else {
                                    s.bg(theme.list_hover)
                                }
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .text_size(px(11.0))
                            .whitespace_nowrap()
                            .font_weight(if in_working {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if in_working {
                                theme.text_bright
                            } else {
                                theme.text_secondary
                            })
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    crate::ui_helpers::GittyTooltip::new(
                                        "Uncommitted files vs HEAD (staging & commit workflow)",
                                        None,
                                    )
                                })
                                .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.switch_changes_scope(ChangesScope::Working, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(working_label)
                    });

                if let Some(base_br) = self.branch_review_base_branch.as_ref() {
                    let review_count = self.branch_review_files.len();
                    let review_tab_label = if !three_tabs && base_br.len() <= 8 {
                        format!("All vs {base_br} ({review_count})")
                    } else if base_br.len() <= 6 {
                        format!("vs {base_br} ({review_count})")
                    } else {
                        format!("vs base ({review_count})")
                    };
                    let review_tip = format!(
                        "All files changed since {base_br} (committed + uncommitted)"
                    );
                    seg = seg.child(
                        div()
                            .id("scope-branch-review-btn")
                            .flex_1()
                            .min_w_0()
                            .h(px(20.0))
                            .px(px(5.0))
                            .rounded(px(4.5))
                            .bg(if in_branch_review {
                                theme.button_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| {
                                if in_branch_review {
                                    s.bg(theme.button_bg)
                                } else {
                                    s.bg(theme.list_hover)
                                }
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .overflow_hidden()
                            .text_size(px(11.0))
                            .whitespace_nowrap()
                            .font_weight(if in_branch_review {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if in_branch_review {
                                theme.text_bright
                            } else {
                                theme.text_secondary
                            })
                            .tooltip(move |_, cx| {
                                let tip = review_tip.clone();
                                cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, None))
                                    .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.switch_changes_scope(ChangesScope::BranchReview, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(review_tab_label),
                    );
                }

                if let Some(snap) = self.review_snapshot.as_ref() {
                    let snap_count = snap.total_changed_count();
                    let snap_label = if three_tabs {
                        format!("Since ({snap_count})")
                    } else {
                        format!("Since {} ({snap_count})", snap.time_label)
                    };
                    let snap_tip = format!(
                        "Incremental review: {snap_count} file{} changed since {} ({})",
                        if snap_count == 1 { "" } else { "s" },
                        snap.origin_label(),
                        snap.time_label
                    );
                    let show_dot = snap_count > 0 && !in_snapshot;
                    seg = seg.child(
                        div()
                            .id("scope-snapshot-btn")
                            .flex_1()
                            .min_w_0()
                            .h(px(20.0))
                            .px(px(5.0))
                            .rounded(px(4.5))
                            .bg(if in_snapshot {
                                theme.button_bg
                            } else {
                                gpui::transparent_black()
                            })
                            .hover(|s| {
                                if in_snapshot {
                                    s.bg(theme.button_bg)
                                } else {
                                    s.bg(theme.list_hover)
                                }
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(4.0))
                            .overflow_hidden()
                            .text_size(px(11.0))
                            .whitespace_nowrap()
                            .font_weight(if in_snapshot || show_dot {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(if in_snapshot {
                                theme.text_bright
                            } else if show_dot {
                                theme.border_focus
                            } else {
                                theme.text_secondary
                            })
                            .tooltip(move |_, cx| {
                                let tip = snap_tip.clone();
                                cx.new(move |_| crate::ui_helpers::GittyTooltip::new(tip, None))
                                    .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.switch_changes_scope(ChangesScope::Snapshot, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .when(show_dot, |el| {
                                el.child(
                                    div()
                                        .w(px(5.0))
                                        .h(px(5.0))
                                        .rounded_full()
                                        .flex_shrink_0()
                                        .bg(theme.border_focus),
                                )
                            })
                            .child(snap_label),
                    );
                }

                let mut bar = div()
                    .h(px(34.0))
                    .w_full()
                    .flex_shrink_0()
                    .bg(theme.toolbar_bg)
                    .border_b_1()
                    .border_color(theme.border)
                    .px(px(8.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(seg);

                if has_snap_tab {
                    bar = bar.child(
                        icon_button(
                            "scope-snapshot-clear",
                            icons::CLOSE,
                            false,
                            "Clear Review Snapshot",
                            None,
                            &theme,
                        )
                        .w(px(20.0))
                        .h(px(20.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.clear_review_snapshot(cx);
                                cx.stop_propagation();
                            }),
                        ),
                    );
                }

                Some(bar.into_any_element())
            } else {
                None
            };

        if self.is_snapshot_review_mode() {
            let mut sidebar = div()
                .w(px(self.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .bg(theme.panel_bg)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(sidebar_tabs);
            if let Some(b) = merge_banner {
                sidebar = sidebar.child(b);
            }
            if let Some(s) = scope_bar {
                sidebar = sidebar.child(s);
            }
            return sidebar
                .child(self.render_snapshot_review_sidebar_body(cx))
                .into_any_element();
        }

        if self.is_branch_review_mode() {
            let mut sidebar = div()
                .w(px(self.sidebar_width))
                .h_full()
                .flex_shrink_0()
                .bg(theme.panel_bg)
                .flex()
                .flex_col()
                .overflow_hidden()
                .child(sidebar_tabs);
            if let Some(b) = merge_banner {
                sidebar = sidebar.child(b);
            }
            if let Some(s) = scope_bar {
                sidebar = sidebar.child(s);
            }
            return sidebar
                .child(self.render_branch_review_sidebar_body(cx))
                .into_any_element();
        }

        // 1. Clean Icon-Only Sidebar Toolbar (34px) with consistent radius tokens
        let view_switch = div()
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
                    "sidebar-mode-tree",
                    icons::TREE,
                    self.tree_view_mode,
                    "Tree View",
                    None,
                    &theme,
                )
                .h(px(20.0))
                .w(px(24.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = true;
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    "sidebar-mode-flat",
                    icons::LIST,
                    !self.tree_view_mode,
                    "Flat List View",
                    None,
                    &theme,
                )
                .h(px(20.0))
                .w(px(24.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = false;
                        cx.notify();
                    }),
                ),
            );

        let toolbar = div()
            .h(px(metrics::SUB_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.border)
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(view_switch)
                    .child(
                        icon_button(
                            "sidebar-expand",
                            icons::EXPAND_ALL,
                            false,
                            "Expand All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.collapsed_dirs.clear();
                                this.collapsed_repos.clear();
                                this.changes_group_collapsed = false;
                                this.unversioned_group_collapsed = false;
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "sidebar-collapse",
                            icons::COLLAPSE_ALL,
                            false,
                            "Collapse All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if this.sub_repos.len() > 1 {
                                    for (rel, (tracked, unv)) in &this.sub_repo_trees {
                                        let mut keys = Vec::new();
                                        collect_dir_keys(tracked, &mut keys);
                                        collect_dir_keys(unv, &mut keys);
                                        for k in keys {
                                            this.collapsed_dirs.insert(make_file_key(rel, &k));
                                        }
                                    }
                                } else {
                                    let mut keys = Vec::new();
                                    collect_dir_keys(&this.changes_tree, &mut keys);
                                    collect_dir_keys(&this.unversioned_tree, &mut keys);
                                    for k in keys {
                                        this.collapsed_dirs.insert(k);
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        icon_button(
                            "sidebar-pin-snapshot",
                            icons::PIN,
                            self.review_snapshot.is_some(),
                            if self.review_snapshot.is_some() {
                                "Update Review Snapshot to Current State"
                            } else {
                                "Pin Baseline Snapshot (review only subsequent edits)"
                            },
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.capture_review_snapshot_async(
                                    SnapshotOrigin::ManualPin,
                                    false,
                                    None,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "sidebar-stash-quick",
                            icons::STASH,
                            false,
                            if self.selected_file_keys.len() > 1 {
                                "Stash Selected Files…"
                            } else if !self.checked_files.is_empty() {
                                "Stash Checked Files…"
                            } else {
                                "Stash All Changes…"
                            },
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if this.total_changed_file_count() == 0 {
                                    this.status_banner = Some(StatusBanner {
                                        is_error: false,
                                        message: "No local changes to stash".to_string(),
                                    });
                                    cx.notify();
                                    return;
                                }
                                this.stash_dialog_open = true;
                                let fh = this.stash_message_input.focus_handle(cx);
                                window.focus(&fh, cx);
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "sidebar-refresh",
                            icons::REFRESH,
                            false,
                            "Refresh Changes",
                            Some(crate::ui_helpers::platform_shortcut("⌘R", "Ctrl+R")),
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.refresh_repo_async(true, cx)),
                        ),
                    )
                    .child(
                        icon_button(
                            "sidebar-rollback",
                            icons::ROLLBACK,
                            false,
                            if self.selected_file_keys.len() > 1 {
                                "Rollback Selected Files"
                            } else {
                                "Rollback Selected File"
                            },
                            Some(crate::ui_helpers::platform_shortcut("⌘⌥Z", "Ctrl+Alt+Z")),
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.request_rollback_selected(cx);
                            }),
                        ),
                    ),
            );

        // 2. Virtualized Scrollable File Tree (single repo OR multi-repo with sub-repositories!)
        let partial_keys: HashSet<String> = self.partial_hunk_selections.keys().cloned().collect();
        let mut flat_rows: Vec<FlatCommitRow> = Vec::new();
        let multi_repo_mode = self.sub_repos.len() > 1;

        if !multi_repo_mode {
            let tracked_files: Vec<&ChangedFile> = self
                .changed_files
                .iter()
                .filter(|f| !f.status.is_unversioned())
                .collect();
            let unversioned_files: Vec<&ChangedFile> = self
                .changed_files
                .iter()
                .filter(|f| f.status.is_unversioned())
                .collect();

            if !tracked_files.is_empty() {
                let paths: Vec<String> = tracked_files.iter().map(|f| f.path.clone()).collect();
                let state = compute_group_check_state(&paths, &self.checked_files, &partial_keys);
                flat_rows.push(FlatCommitRow::Group {
                    is_unversioned: false,
                    title: "Changes",
                    count: tracked_files.len(),
                    collapsed: self.changes_group_collapsed,
                    check_state: state,
                    paths,
                });
                if !self.changes_group_collapsed {
                    if self.tree_view_mode {
                        flatten_commit_tree_rows(
                            "",
                            &self.changes_tree,
                            1,
                            &self.collapsed_dirs,
                            &self.checked_files,
                            &partial_keys,
                            &mut flat_rows,
                        );
                    } else {
                        for f in &tracked_files {
                            flat_rows.push(FlatCommitRow::File {
                                repo_rel: String::new(),
                                file_key: f.path.clone(),
                                display_name: f.path.clone(),
                                file: (*f).clone(),
                                depth: 1,
                                check_state: self.file_check_state(&f.path),
                            });
                        }
                    }
                }
            }

            if !unversioned_files.is_empty() {
                let paths: Vec<String> = unversioned_files.iter().map(|f| f.path.clone()).collect();
                let state = compute_group_check_state(&paths, &self.checked_files, &partial_keys);
                flat_rows.push(FlatCommitRow::Group {
                    is_unversioned: true,
                    title: "Unversioned Files",
                    count: unversioned_files.len(),
                    collapsed: self.unversioned_group_collapsed,
                    check_state: state,
                    paths,
                });
                if !self.unversioned_group_collapsed {
                    if self.tree_view_mode {
                        flatten_commit_tree_rows(
                            "",
                            &self.unversioned_tree,
                            1,
                            &self.collapsed_dirs,
                            &self.checked_files,
                            &partial_keys,
                            &mut flat_rows,
                        );
                    } else {
                        for f in &unversioned_files {
                            flat_rows.push(FlatCommitRow::File {
                                repo_rel: String::new(),
                                file_key: f.path.clone(),
                                display_name: f.path.clone(),
                                file: (*f).clone(),
                                depth: 1,
                                check_state: self.file_check_state(&f.path),
                            });
                        }
                    }
                }
            }
        } else {
            // Multi-repo / Submodule mode: show each repository with changes as a clear Repo Group!
            for sr in &self.sub_repos {
                let files = self
                    .sub_repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if files.is_empty() {
                    continue;
                }
                let all_keys: Vec<String> = files
                    .iter()
                    .map(|f| make_file_key(&sr.rel_path, &f.path))
                    .collect();
                let state = compute_group_check_state(&all_keys, &self.checked_files, &partial_keys);
                let collapsed = self.collapsed_repos.contains(&sr.rel_path);
                flat_rows.push(FlatCommitRow::Repo {
                    rel_path: sr.rel_path.clone(),
                    name: sr.name.clone(),
                    branch: sr.branch.clone(),
                    count: files.len(),
                    collapsed,
                    check_state: state,
                    all_keys,
                });
                if !collapsed {
                    if self.tree_view_mode {
                        if let Some((tracked_tree, unv_tree)) = self.sub_repo_trees.get(&sr.rel_path)
                        {
                            flatten_commit_tree_rows(
                                &sr.rel_path,
                                tracked_tree,
                                1,
                                &self.collapsed_dirs,
                                &self.checked_files,
                                &partial_keys,
                                &mut flat_rows,
                            );
                            flatten_commit_tree_rows(
                                &sr.rel_path,
                                unv_tree,
                                1,
                                &self.collapsed_dirs,
                                &self.checked_files,
                                &partial_keys,
                                &mut flat_rows,
                            );
                        }
                    } else {
                        for f in files {
                            let fk = make_file_key(&sr.rel_path, &f.path);
                            flat_rows.push(FlatCommitRow::File {
                                repo_rel: sr.rel_path.clone(),
                                file_key: fk.clone(),
                                display_name: f.path.clone(),
                                file: f.clone(),
                                depth: 1,
                                check_state: self.file_check_state(&fk),
                            });
                        }
                    }
                }
            }
        }

        let tree_container: AnyElement = if self.total_changed_file_count() == 0 {
            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .p(px(16.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child("Working tree is clean — no local changes.")
                .into_any_element()
        } else {
            let visible_file_keys: Arc<Vec<String>> = Arc::new(
                flat_rows
                    .iter()
                    .filter_map(|r| match r {
                        FlatCommitRow::File { file_key, .. } => Some(file_key.clone()),
                        _ => None,
                    })
                    .collect(),
            );
            let rows_arc = Arc::new(flat_rows);
            let row_count = rows_arc.len();
            let selected_path = self.selected_file_path.clone();
            let selected_keys = Arc::new(self.selected_file_keys.clone());
            let mut file_review_counts: HashMap<String, (usize, usize)> = HashMap::new();
            for c in &self.review_comments {
                if c.status == ReviewStatus::Resolved {
                    continue;
                }
                let entry = file_review_counts.entry(c.file_path.clone()).or_insert((0, 0));
                if c.status == ReviewStatus::Pending {
                    entry.0 += 1;
                }
                entry.1 += 1;
            }
            let file_review_counts = Arc::new(file_review_counts);
            let entity = cx.entity().clone();

            let list = uniform_list("commit-file-tree-list", row_count, move |range, _window, _cx| {
                range
                    .map(|idx| match &rows_arc[idx] {
                        FlatCommitRow::Repo {
                            rel_path,
                            name,
                            branch,
                            count,
                            collapsed,
                            check_state,
                            all_keys,
                        } => {
                            let rp_col = rel_path.clone();
                            let keys_chk = all_keys.clone();
                            let e_col = entity.clone();
                            let e_chk = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .px(px(6.0))
                                        .rounded(px(6.0))
                                        .bg(theme.toolbar_bg)
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let rk = rp_col.clone();
                                            e_col.update(cx, |this, cx| {
                                                if !this.collapsed_repos.remove(&rk) {
                                                    this.collapsed_repos.insert(rk);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                    e_chk.update(cx, |this, cx| {
                                                        this.toggle_paths_group_check(&keys_chk, cx);
                                                    });
                                                    cx.stop_propagation();
                                                })
                                                .child(checkbox_visual(*check_state, &theme)),
                                        )
                                        .child(
                                            svg()
                                                .data(icons::BRANCH)
                                                .size(px(13.0))
                                                .flex_shrink_0()
                                                .text_color(theme.border_focus),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_bright)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .px(px(5.5))
                                                .rounded(px(4.0))
                                                .bg(theme.badge_branch_bg)
                                                .text_size(px(10.5))
                                                .text_color(theme.badge_branch_fg)
                                                .child(branch.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(format!("({count})")),
                                        ),
                                )
                                .into_any_element()
                        }
                        FlatCommitRow::Group {
                            is_unversioned,
                            title,
                            count,
                            collapsed,
                            check_state,
                            paths,
                        } => {
                            let is_unv = *is_unversioned;
                            let e_col = entity.clone();
                            let e_chk = entity.clone();
                            let paths_chk = paths.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .px(px(6.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            e_col.update(cx, |this, cx| {
                                                if is_unv {
                                                    this.unversioned_group_collapsed =
                                                        !this.unversioned_group_collapsed;
                                                } else {
                                                    this.changes_group_collapsed =
                                                        !this.changes_group_collapsed;
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                    e_chk.update(cx, |this, cx| {
                                                        this.toggle_paths_group_check(&paths_chk, cx);
                                                    });
                                                    cx.stop_propagation();
                                                })
                                                .child(checkbox_visual(*check_state, &theme)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_bright)
                                                .child(*title),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_muted)
                                                .child(format!("({count})")),
                                        ),
                                )
                                .into_any_element()
                        }
                        FlatCommitRow::Dir {
                            name,
                            full_path,
                            file_count,
                            depth,
                            collapsed,
                            check_state,
                            nested_paths,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0;
                            let dir_key = full_path.clone();
                            let nested_chk = nested_paths.clone();
                            let e_dir = entity.clone();
                            let e_chk = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let dk = dir_key.clone();
                                            e_dir.update(cx, |this, cx| {
                                                if !this.collapsed_dirs.remove(&dk) {
                                                    this.collapsed_dirs.insert(dk);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                    e_chk.update(cx, |this, cx| {
                                                        this.toggle_paths_group_check(&nested_chk, cx);
                                                    });
                                                    cx.stop_propagation();
                                                })
                                                .child(checkbox_visual(*check_state, &theme)),
                                        )
                                        .child(folder_icon(*collapsed, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.5))
                                                .text_color(theme.text_secondary)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(file_count.to_string()),
                                        ),
                                )
                                .into_any_element()
                        }
                        FlatCommitRow::File {
                            repo_rel,
                            file_key,
                            display_name,
                            file,
                            depth,
                            check_state,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0 + 12.0;
                            let is_primary = selected_path.as_deref() == Some(file_key.as_str());
                            let is_selected = is_primary || selected_keys.contains(file_key.as_str());
                            let status_color = file_status_color(file.status, &theme);
                            let path_sel = file_key.clone();
                            let path_chk = file_key.clone();
                            let repo_rel_ctx = repo_rel.clone();
                            let file_key_ctx = file_key.clone();
                            let file_ctx = file.clone();
                            let visible_keys_sel = visible_file_keys.clone();
                            let e_sel = entity.clone();
                            let e_chk = entity.clone();
                            let e_ctx = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(if is_primary {
                                            theme.list_selected
                                        } else if is_selected {
                                            theme.list_selected.opacity(0.82)
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|s| {
                                            s.bg(if is_selected {
                                                theme.list_selected
                                            } else {
                                                theme.list_hover
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |ev: &MouseDownEvent, _, cx| {
                                            let ps = path_sel.clone();
                                            let vis = visible_keys_sel.clone();
                                            let cmd_held = ev.modifiers.platform || ev.modifiers.control;
                                            let shift_held = ev.modifiers.shift;
                                            e_sel.update(cx, |this, cx| {
                                                this.context_menu = None;
                                                this.worktree_menu_open = false;
                                                let prev_selected = this.selected_file_path.clone();
                                                if cmd_held {
                                                    if this.selected_file_keys.is_empty()
                                                        && let Some(cur) = &this.selected_file_path
                                                    {
                                                        this.selected_file_keys.insert(cur.clone());
                                                    }
                                                    if this.selected_file_keys.contains(&ps) {
                                                        if this.selected_file_keys.len() > 1 {
                                                            this.selected_file_keys.remove(&ps);
                                                            if this.selected_file_path.as_deref() == Some(ps.as_str()) {
                                                                let next = vis
                                                                    .iter()
                                                                    .find(|k| this.selected_file_keys.contains(*k))
                                                                    .cloned();
                                                                if let Some(nk) = next {
                                                                    this.save_inline_edits(cx);
                                                                    this.selected_file_path = Some(nk);
                                                                    this.expanded_folds.clear();
                                                                    this.load_selected_commit_diff_async(cx);
                                                                }
                                                            }
                                                        }
                                                    } else {
                                                        this.selected_file_keys.insert(ps.clone());
                                                        if prev_selected.as_deref() != Some(ps.as_str()) {
                                                            this.save_inline_edits(cx);
                                                            this.selected_file_path = Some(ps);
                                                            this.expanded_folds.clear();
                                                            this.load_selected_commit_diff_async(cx);
                                                        }
                                                    }
                                                } else if shift_held
                                                    && let Some(anchor) = &this.selected_file_path
                                                    && let (Some(a), Some(b)) = (
                                                        vis.iter().position(|k| k == anchor),
                                                        vis.iter().position(|k| k == &ps),
                                                    )
                                                {
                                                    let lo = a.min(b);
                                                    let hi = a.max(b);
                                                    this.selected_file_keys.clear();
                                                    for k in &vis[lo..=hi] {
                                                        this.selected_file_keys.insert(k.clone());
                                                    }
                                                    if prev_selected.as_deref() != Some(ps.as_str()) {
                                                        this.save_inline_edits(cx);
                                                        this.selected_file_path = Some(ps);
                                                        this.expanded_folds.clear();
                                                        this.load_selected_commit_diff_async(cx);
                                                    }
                                                } else {
                                                    this.selected_file_keys.clear();
                                                    this.selected_file_keys.insert(ps.clone());
                                                    if prev_selected.as_deref() != Some(ps.as_str()) {
                                                        this.save_inline_edits(cx);
                                                        this.selected_file_path = Some(ps);
                                                        this.expanded_folds.clear();
                                                        this.load_selected_commit_diff_async(cx);
                                                    }
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .on_mouse_down(
                                            MouseButton::Right,
                                            move |ev: &MouseDownEvent, _, cx| {
                                                let fc = file_ctx.clone();
                                                let rr = repo_rel_ctx.clone();
                                                let fk = file_key_ctx.clone();
                                                let pos = ev.position;
                                                e_ctx.update(cx, |this, cx| {
                                                    if !this.selected_file_keys.contains(&fk) {
                                                        this.selected_file_keys.clear();
                                                        this.selected_file_keys.insert(fk.clone());
                                                        if this.selected_file_path.as_deref() != Some(fk.as_str()) {
                                                            this.save_inline_edits(cx);
                                                            this.selected_file_path = Some(fk);
                                                            this.expanded_folds.clear();
                                                            this.load_selected_commit_diff_async(cx);
                                                        }
                                                    }
                                                    if let Some(root) = this.repo_root_for_rel(&rr) {
                                                        this.context_menu = Some(ContextMenuState {
                                                            repo_rel: rr,
                                                            repo_root: root,
                                                            file: fc,
                                                            position: pos,
                                                        });
                                                    }
                                                    cx.notify();
                                                });
                                            },
                                        )
                                        .child(
                                            div()
                                                .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                                    e_chk.update(cx, |this, cx| {
                                                        this.toggle_file_check(&path_chk, cx);
                                                    });
                                                    cx.stop_propagation();
                                                })
                                                .child(checkbox_visual(*check_state, &theme)),
                                        )
                                        .child(file_type_icon(&file.path, &theme))
                                         .child(
                                             div()
                                                 .flex_1()
                                                 .min_w_0()
                                                 .overflow_hidden()
                                                 .whitespace_nowrap()
                                                 .text_size(px(13.0))
                                                 .text_color(if is_selected {
                                                     theme.text_bright
                                                 } else {
                                                     status_color
                                                 })
                                                 .child(display_name.clone()),
                                         )
                                         .when_some(
                                             file_review_counts.get(file_key.as_str()).copied(),
                                             |el, (pending_n, active_n)| {
                                                 let has_pending = pending_n > 0;
                                                 el.child(
                                                     div()
                                                         .flex_shrink_0()
                                                         .px(px(4.5))
                                                         .py(px(0.5))
                                                         .rounded(px(4.0))
                                                         .bg(if has_pending {
                                                             theme.border_focus.opacity(0.18)
                                                         } else {
                                                             theme.surface_elevated
                                                         })
                                                         .flex()
                                                         .items_center()
                                                         .gap(px(2.5))
                                                         .child(
                                                             svg()
                                                                 .data(icons::SPARKLES)
                                                                 .size(px(10.5))
                                                                 .text_color(if has_pending {
                                                                     theme.border_focus
                                                                 } else {
                                                                     theme.text_muted
                                                                 }),
                                                         )
                                                         .child(
                                                             div()
                                                                 .text_size(px(10.0))
                                                                 .font_weight(FontWeight::MEDIUM)
                                                                 .text_color(if has_pending {
                                                                     theme.border_focus
                                                                 } else {
                                                                     theme.text_muted
                                                                 })
                                                                 .child(active_n.to_string()),
                                                         ),
                                                 )
                                             },
                                         )
                                         .child(
                                             div()
                                                 .flex_shrink_0()
                                                 .text_size(px(11.0))
                                                 .font_weight(FontWeight::SEMIBOLD)
                                                 .text_color(status_color)
                                                 .child(file.status.short_label()),
                                         ),
                                )
                                .into_any_element()
                        }
                    })
                    .collect()
            })
            .track_scroll(&self.file_tree_scroll)
            .size_full();

            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .py(px(4.0))
                .child(list)
                .into_any_element()
        };

        // 3. Compact Bottom Commit Box (shows exact checked repos + file count!)
        let all_keys = self.all_changed_file_keys();
        let selected_count = all_keys
            .iter()
            .filter(|k| {
                self.checked_files.contains(*k) || self.partial_hunk_selections.contains_key(*k)
            })
            .count();
        let checked_repo_names: Vec<String> = self
            .sub_repos
            .iter()
            .filter(|sr| {
                self.sub_repo_files
                    .get(&sr.rel_path)
                    .is_some_and(|list| {
                        list.iter().any(|f| {
                            let k = make_file_key(&sr.rel_path, &f.path);
                            self.checked_files.contains(&k)
                                || self.partial_hunk_selections.contains_key(&k)
                        })
                    })
            })
            .map(|sr| sr.name.clone())
            .collect();
        let commit_scope_summary = if self.sub_repos.len() > 1 {
            match checked_repo_names.len() {
                0 => format!("0/{} files", all_keys.len()),
                1 => format!("{} · {selected_count}/{}", checked_repo_names[0], all_keys.len()),
                n => format!("{n} repos · {selected_count}/{}", all_keys.len()),
            }
        } else {
            format!("{selected_count}/{} files", all_keys.len())
        };

        let amend_state = if self.amend_checked {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        };

        let commit_focused = self.commit_input.focus_handle(cx).is_focused(window);
        let commit_shortcut = if cfg!(target_os = "macos") {
            "⌘↵"
        } else {
            "Ctrl↵"
        };
        let commit_box = div()
            .w_full()
            .flex_shrink_0()
            .bg(theme.panel_bg)
            .border_t_1()
            .border_color(theme.border)
            .px(px(10.0))
            .py(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .w_full()
                    .rounded(px(8.0))
                    .bg(theme.input_bg)
                    .border_1()
                    .border_color(if commit_focused {
                        theme.border_focus
                    } else {
                        theme.border_strong
                    })
                    .overflow_hidden()
                    .child(self.commit_input.clone()),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("amend-toggle")
                            .px(px(2.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.list_hover))
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.amend_checked = !this.amend_checked;
                                    if this.amend_checked
                                        && this.commit_input.read(cx).text().trim().is_empty()
                                        && let Some(root) = this.repo_root.clone()
                                    {
                                        cx.spawn(async move |entity, cx| {
                                            let msg = cx
                                                .background_executor()
                                                .spawn(async move { last_commit_message(&root) })
                                                .await;
                                            if let Ok(m) = msg {
                                                let _ = entity.update(cx, |app, cx| {
                                                    if app.amend_checked
                                                        && app
                                                            .commit_input
                                                            .read(cx)
                                                            .text()
                                                            .trim()
                                                            .is_empty()
                                                    {
                                                        app.commit_input
                                                            .update(cx, |i, cx| i.set_text(m, cx));
                                                    }
                                                });
                                            }
                                        })
                                        .detach();
                                    }
                                    cx.notify();
                                }),
                            )
                            .child(checkbox_visual(amend_state, &theme))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_secondary)
                                    .child("Amend"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(theme.text_muted)
                                    .child(commit_scope_summary),
                            )
                            .child(self.render_ai_commit_trigger(cx)),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("btn-commit")
                            .flex_1()
                            .h(px(31.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.button_primary)
                            .hover(|s| s.bg(theme.button_primary_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(6.0))
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    crate::ui_helpers::GittyTooltip::new(
                                        "Commit selected changes",
                                        Some(crate::ui_helpers::platform_shortcut("⌘↵", "Ctrl+Enter")),
                                    )
                                })
                                .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.trigger_commit(false, window, cx);
                                }),
                            )
                            .child(if self.amend_checked { "Amend" } else { "Commit" })
                            .child(
                                div()
                                    .px(px(4.5))
                                    .py(px(0.5))
                                    .rounded(px(4.0))
                                    .bg(gpui::rgba(0xffffff24))
                                    .text_size(px(10.0))
                                    .text_color(gpui::rgba(0xffffffdc))
                                    .child(commit_shortcut),
                            ),
                    )
                    .child(
                        div()
                            .id("btn-commit-push")
                            .flex_1()
                            .h(px(31.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .bg(theme.button_bg)
                            .border_1()
                            .border_color(theme.border_strong)
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_primary)
                            .whitespace_nowrap()
                            .tooltip(|_, cx| {
                                cx.new(|_| {
                                    crate::ui_helpers::GittyTooltip::new(
                                        "Commit and Push to remote",
                                        None,
                                    )
                                })
                                .into()
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.trigger_commit(true, window, cx);
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::PUSH)
                                    .size(px(13.0))
                                    .text_color(theme.git_added),
                            )
                            .child("Commit & Push"),
                    ),
            );

        let mut sidebar = div()
            .w(px(self.sidebar_width))
            .h_full()
            .flex_shrink_0()
            .bg(theme.panel_bg)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(sidebar_tabs);
        if let Some(b) = merge_banner {
            sidebar = sidebar.child(b);
        }
        if let Some(s) = scope_bar {
            sidebar = sidebar.child(s);
        }
        sidebar
            .child(toolbar)
            .child(tree_container)
            .child(commit_box)
            .into_any_element()
    }

    fn render_stash_sidebar_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let multi_repo = self.sub_repos.len() > 1;
        let stash_count = self.stashes.len();

        // Clean 32px Stash Toolbar (no ambiguous "Stash Changes" button here — stashing happens in Changes!)
        let toolbar = div()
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
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme.text_secondary)
                    .child(if stash_count == 0 {
                        "No stashes".to_string()
                    } else if stash_count == 1 {
                        "1 stash".to_string()
                    } else {
                        format!("{stash_count} stashes")
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        icon_button(
                            "stash-expand-all",
                            icons::EXPAND_ALL,
                            false,
                            "Expand All Stashes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.expand_all_stashes(cx)),
                        ),
                    )
                    .child(
                        icon_button(
                            "stash-collapse-all",
                            icons::COLLAPSE_ALL,
                            false,
                            "Collapse All Stashes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.collapse_all_stashes(cx)),
                        ),
                    )
                    .child(
                        icon_button(
                            "stash-refresh-btn",
                            icons::REFRESH,
                            false,
                            "Refresh Stashes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.refresh_repo_async(false, cx)),
                        ),
                    ),
            );

        let mut list_body = div()
            .id("stash-list-scroll")
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_y_scroll()
            .track_scroll(&self.stash_scroll)
            .flex()
            .flex_col()
            .py(px(2.0));

        if self.stashes.is_empty() {
            list_body = list_body.child(
                div()
                    .p(px(16.0))
                    .text_size(px(12.5))
                    .text_color(theme.text_muted)
                    .child("No stashes saved yet. Use the Stash icon in the Changes tab or right-click a file."),
            );
        } else {
            for (s_idx, st) in self.stashes.iter().enumerate() {
                let key = (st.repo_rel.clone(), st.entry.reference.clone());
                let is_expanded = self.expanded_stashes.contains(&key);
                let is_active = self.active_stash_key.as_ref() == Some(&key);
                let st_click = st.clone();

                let mut meta = div().flex().items_center().gap(px(5.0)).overflow_hidden();
                meta = meta.child(
                    div()
                        .font_family(jetdiff_theme::CODE_FONT_FAMILY)
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .child(st.entry.reference.clone()),
                );
                if !st.entry.branch.is_empty() {
                    meta = meta.child(
                        div()
                            .px(px(4.5))
                            .rounded(px(3.0))
                            .bg(theme.badge_branch_bg)
                            .text_size(px(10.0))
                            .text_color(theme.badge_branch_fg)
                            .child(st.entry.branch.clone()),
                    );
                }
                if multi_repo {
                    meta = meta.child(
                        div()
                            .px(px(4.5))
                            .rounded(px(3.0))
                            .bg(theme.surface_elevated)
                            .text_size(px(10.0))
                            .text_color(theme.text_secondary)
                            .child(st.repo_name.clone()),
                    );
                }

                let card = div()
                    .id(SharedString::from(format!("stash-row-{s_idx}")))
                    .mx(px(6.0))
                    .my(px(2.5))
                    .px(px(8.0))
                    .py(px(7.5))
                    .rounded(px(7.0))
                    .bg(if is_active {
                        theme.list_selected
                    } else {
                        gpui::transparent_black()
                    })
                    .border_1()
                    .border_color(if is_active {
                        theme.border_focus
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| {
                        s.bg(if is_active {
                            theme.list_selected
                        } else {
                            theme.list_hover
                        })
                    })
                    .flex()
                    .items_start()
                    .gap(px(5.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_stash_expand(st_click.clone(), cx);
                        }),
                    )
                    .child(div().pt(px(1.5)).child(tree_chevron(!is_expanded, &theme)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_bright)
                                            .child(st.entry.message.clone()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_size(px(10.5))
                                            .text_color(theme.text_muted)
                                            .child(st.entry.relative_time.clone()),
                                    ),
                            )
                            .child(meta),
                    );

                list_body = list_body.child(card);

                // Independently expanded file list (opening one stash never collapses others!)
                if is_expanded {
                    let mut files_box = div()
                        .w_full()
                        .bg(theme.editor_bg)
                        .border_b_1()
                        .border_color(theme.border)
                        .py(px(3.0))
                        .flex()
                        .flex_col();

                    match self.stash_files_cache.get(&key) {
                        None => {
                            files_box = files_box.child(
                                div()
                                    .px(px(24.0))
                                    .py(px(4.0))
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child("Loading files…"),
                            );
                        }
                        Some(files) if files.is_empty() => {
                            files_box = files_box.child(
                                div()
                                    .px(px(24.0))
                                    .py(px(4.0))
                                    .text_size(px(11.5))
                                    .text_color(theme.text_muted)
                                    .child("No files in stash"),
                            );
                        }
                        Some(files) => {
                            for (fi, f) in files.iter().enumerate() {
                                let f_sel = self.selected_stash_file.as_ref().is_some_and(
                                    |(rr, sr, sf)| {
                                        rr == &st.repo_rel
                                            && sr == &st.entry.reference
                                            && sf.path == f.path
                                    },
                                );
                                let st_for_file = st.clone();
                                let f_click = f.clone();
                                let st_color = file_status_color(f.status, &theme);
                                files_box = files_box.child(
                                    div()
                                        .id(SharedString::from(format!("stash-file-{s_idx}-{fi}")))
                                        .h(px(24.0))
                                        .w_full()
                                        .pl(px(22.0))
                                        .pr(px(10.0))
                                        .bg(if f_sel {
                                            theme.list_selected
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|s| {
                                            s.bg(if f_sel {
                                                theme.list_selected
                                            } else {
                                                theme.list_hover
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.select_stash_file_for(
                                                    st_for_file.clone(),
                                                    f_click.clone(),
                                                    cx,
                                                );
                                            }),
                                        )
                                        .child(file_type_icon(&f.path, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .flex()
                                                .items_center()
                                                .gap(px(5.0))
                                                .child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .text_size(px(12.5))
                                                        .text_color(st_color)
                                                        .child(f.file_name().to_string()),
                                                )
                                                .when(!f.parent_dir().is_empty(), |el| {
                                                    el.child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .overflow_hidden()
                                                            .whitespace_nowrap()
                                                            .text_size(px(11.0))
                                                            .text_color(theme.text_muted)
                                                            .child(f.parent_dir().to_string()),
                                                    )
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(st_color)
                                                .child(f.status.short_label()),
                                        ),
                                );
                            }
                        }
                    }
                    list_body = list_body.child(files_box);
                }
            }
        }

        let mut container = div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(list_body);

        if let Some(sel_st) = self.selected_stash_entry().cloned() {
            let root_drop = sel_st.repo_root.clone();
            let ref_drop = sel_st.entry.reference.clone();
            let msg_drop = sel_st.entry.message.clone();
            let target_lbl = sel_st.entry.reference.clone();

            container = container.child(
                div()
                    .w_full()
                    .flex_shrink_0()
                    .p(px(8.0))
                    .bg(theme.toolbar_bg)
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(format!("Selected: {target_lbl}"))
                            .child(sel_st.entry.relative_time),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("stash-pop-btn")
                                    .flex_1()
                                    .h(px(30.0))
                                    .rounded(px(7.0))
                                    .bg(theme.button_primary)
                                    .border_1()
                                    .border_color(gpui::rgba(0xffffff22))
                                    .hover(|s| s.bg(theme.button_primary_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(gpui::white())
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_or_pop_stash_async(true, cx);
                                        }),
                                    )
                                    .child("Pop"),
                            )
                            .child(
                                div()
                                    .id("stash-apply-btn")
                                    .flex_1()
                                    .h(px(30.0))
                                    .rounded(px(7.0))
                                    .bg(theme.button_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                                    .hover(|s| s.bg(theme.button_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .text_color(theme.text_primary)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.apply_or_pop_stash_async(false, cx);
                                        }),
                                    )
                                    .child("Apply"),
                            )
                            .child(
                                div()
                                    .id("stash-drop-btn")
                                    .h(px(30.0))
                                    .px(px(11.0))
                                    .rounded(px(7.0))
                                    .bg(theme.button_bg)
                                    .border_1()
                                    .border_color(theme.border_strong)
                                    .hover(|s| s.bg(theme.error_bg))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_size(px(12.5))
                                    .text_color(theme.error_fg)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.confirm_modal = Some(ConfirmAction::DropStash {
                                                repo_root: root_drop.clone(),
                                                stash_ref: ref_drop.clone(),
                                                message: msg_drop.clone(),
                                            });
                                            cx.notify();
                                        }),
                                    )
                                    .child("Drop"),
                            ),
                    ),
            );
        }

        container.into_any_element()
    }

    fn navigate_commit_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let keys = self.ordered_commit_file_keys();
        if keys.is_empty() {
            return;
        }
        let cur = self
            .selected_file_path
            .as_deref()
            .and_then(|k| keys.iter().position(|x| x == k))
            .unwrap_or(0);
        let next_idx = if forward {
            if cur + 1 < keys.len() { cur + 1 } else { return }
        } else if cur > 0 {
            cur - 1
        } else {
            return;
        };
        let next_key = keys[next_idx].clone();
        self.select_commit_file_key(next_key, cx);
    }

    fn navigate_stash_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(stash) = self.selected_stash_entry().cloned() else {
            return;
        };
        let key = (stash.repo_rel.clone(), stash.entry.reference.clone());
        let Some(files) = self.stash_files_cache.get(&key).cloned() else {
            return;
        };
        if files.is_empty() {
            return;
        }
        let cur = self
            .selected_stash_file
            .as_ref()
            .and_then(|(_, _, sf)| files.iter().position(|f| f.path == sf.path))
            .unwrap_or(0);
        let next_idx = if forward {
            if cur + 1 < files.len() { cur + 1 } else { return }
        } else if cur > 0 {
            cur - 1
        } else {
            return;
        };
        self.select_stash_file_for(stash, files[next_idx].clone(), cx);
    }

    fn navigate_stash_hunk(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(loaded) = &self.stash_diff_loaded else {
            return;
        };
        let total = loaded.diff.hunks.len();
        if total == 0 {
            return;
        }
        let cur = self.stash_active_hunk.unwrap_or(0);
        let next = if forward {
            (cur + 1).min(total - 1)
        } else {
            cur.saturating_sub(1)
        };
        self.stash_active_hunk = Some(next);
        if let Some(h) = loaded.diff.hunks.get(next) {
            self.stash_diff_left_scroll
                .scroll_to_item(h.left_side_rows.start.saturating_sub(3), ScrollStrategy::Top);
            self.stash_diff_right_scroll
                .scroll_to_item(h.right_side_rows.start.saturating_sub(3), ScrollStrategy::Top);
            self.stash_diff_unified_scroll
                .scroll_to_item(h.unified_row_start.saturating_sub(3), ScrollStrategy::Top);
        }
        cx.notify();
    }

    fn navigate_log_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let files = self.ordered_log_commit_files();
        if files.is_empty() {
            return;
        }
        let cur = self
            .log_selected_file
            .as_ref()
            .and_then(|sf| files.iter().position(|f| f.path == sf.path))
            .unwrap_or(0);
        let next_idx = if forward {
            if cur + 1 < files.len() {
                cur + 1
            } else {
                return;
            }
        } else if cur > 0 {
            cur - 1
        } else {
            return;
        };
        let next_file = files[next_idx].clone();
        self.select_log_file(next_file, cx);
    }

    fn build_stash_diff_pane(&self, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().clone();
        let search_query = self.diff_search_input.read(cx).text().to_string();
        let stash_meta = self.selected_stash_entry();
        let stash_file_pos = stash_meta.and_then(|s| {
            let key = (s.repo_rel.clone(), s.entry.reference.clone());
            let files = self.stash_files_cache.get(&key)?;
            let (_, _, sf) = self.selected_stash_file.as_ref()?;
            let idx = files.iter().position(|f| f.path == sf.path)?;
            Some((idx + 1, files.len()))
        });
        let (left_lbl, right_lbl, sub) = if let Some(s) = stash_meta {
            (
                format!("{}^1", s.entry.reference),
                s.entry.reference.clone(),
                Some(s.entry.message.clone()),
            )
        } else {
            ("Base".to_string(), "Stash".to_string(), None)
        };

        let callbacks = DiffCallbacks {
            on_set_mode: Arc::new({
                let e = entity.clone();
                move |mode, _, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_mode = mode;
                        cx.notify();
                    });
                }
            }),
            on_prev_hunk: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_stash_hunk(false, cx));
                }
            }),
            on_next_hunk: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_stash_hunk(true, cx));
                }
            }),
            on_prev_file: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_stash_file(false, cx));
                }
            })),
            on_next_file: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_stash_file(true, cx));
                }
            })),
            on_toggle_fold: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.fold_unchanged = !this.fold_unchanged;
                        this.stash_expanded_folds.clear();
                        this.recompute_stash_diff_from_loaded(cx);
                        cx.notify();
                    });
                }
            }),
            on_toggle_ignore_ws: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.ignore_whitespace = !this.ignore_whitespace;
                        this.recompute_stash_diff_from_loaded(cx);
                        cx.notify();
                    });
                }
            }),
            on_toggle_blame: None,
            on_show_file_history: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        if let Some((repo_rel, _, file)) = this.selected_stash_file.clone() {
                            this.show_file_history_in_log(repo_rel, file.path, cx);
                        }
                    });
                }
            })),
            on_open_in_ide: Some(Arc::new({
                let e = entity.clone();
                move |line, col, _, cx| {
                    e.update(cx, |this, cx| {
                        this.open_current_file_in_ide_async(line, col, cx);
                    });
                }
            })),
            on_toggle_editor_picker: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.editor_picker_open = !this.editor_picker_open;
                        cx.notify();
                    });
                }
            })),
            on_code_context_menu: Some(Arc::new({
                let e = entity.clone();
                move |line, pos, _, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_line_menu = Some(DiffLineMenuState {
                            line,
                            is_commit_view: false,
                            position: pos,
                        });
                        cx.notify();
                    });
                }
            })),
            on_click_blame_commit: None,
            on_toggle_search: Arc::new(|_, _| {}),
            on_toggle_maximize: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_maximized = !this.diff_maximized;
                        cx.notify();
                    });
                }
            }),
            on_expand_fold: Arc::new({
                let e = entity.clone();
                move |fid, _, cx| {
                    e.update(cx, |this, cx| {
                        this.stash_expanded_folds.insert(fid);
                        this.recompute_stash_diff_from_loaded(cx);
                    });
                }
            }),
            on_toggle_hunk_commit: None,
            on_revert_hunk: None,
            on_code_mouse_down: None,
            on_split_drag_start: Some(Arc::new({
                let e = entity.clone();
                move |edge, is_double_click, _, cx| {
                    e.update(cx, |this, cx| {
                        if is_double_click {
                            this.diff_split_ratio = 0.5;
                            this.dragging_diff_split = None;
                        } else {
                            this.dragging_diff_split = Some(edge);
                        }
                        cx.notify();
                    });
                }
            })),
            on_right_key_down: None,
            on_register_right_ime: None,
            on_save_edits: None,
            on_discard_edits: None,
            on_search_prev: Arc::new(|_, _| {}),
            on_search_next: Arc::new(|_, _| {}),
            on_close_search: Arc::new(|_, _| {}),
            on_close_panel: None,
            on_open_external: None,
            on_quick_look: None,
            on_reveal_in_finder: None,
        };

        render_diff_pane(DiffRenderProps {
            id_prefix: "stash",
            loaded: self.stash_diff_loaded.as_ref(),
            loading: self.stash_diff_loading,
            mode: self.diff_mode,
            fold_unchanged: self.fold_unchanged,
            ignore_whitespace: self.ignore_whitespace,
            blame_enabled: false,
            blame_loading: false,
            blame_lines: None,
            maximized: self.diff_maximized,
            font_size: self.code_font_size,
            active_hunk: self.stash_active_hunk,
            selected_hunks: None,
            left_scroll: &self.stash_diff_left_scroll,
            right_scroll: &self.stash_diff_right_scroll,
            unified_scroll: &self.stash_diff_unified_scroll,
            left_label: &left_lbl,
            right_label: &right_lbl,
            editable: false,
            right_editor_focus: None,
            right_caret: None,
            right_selection: None,
            left_selection: None,
            layout_cache: self.stash_diff_layout.clone(),
            split_ratio: self.diff_split_ratio,
            dragging_split: self.dragging_diff_split,
            dirty_edits: false,
            search_open: false,
            search_input: &self.diff_search_input,
            search_query: &search_query,
            search_hits: &[],
            active_search_idx: 0,
            header_subtitle: sub,
            file_position: stash_file_pos,
            preferred_editor_label: Some(
                self.active_editor_display_label(self.repo_root.as_deref()),
            ),
            editor_picker_open: self.editor_picker_open,
            review: None,
            theme: self.theme,
            callbacks,
        })
    }

    fn build_commit_diff_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if self.merge_loaded.is_some() && !self.merge_raw_diff_override {
            return self.build_merge_3way_pane(window, cx);
        }

        let entity = cx.entity().clone();
        let selected_hunks = self.selected_hunks_for_current_file();
        let search_query = self.diff_search_input.read(cx).text().to_string();
        let selected_file = self.selected_changed_file();

        let editable = selected_file
            .as_ref()
            .is_some_and(|f| f.status != FileStatus::Deleted)
            && self
                .diff_loaded
                .as_ref()
                .is_some_and(|l| !l.pair.is_binary);

        let right_focused = editable && self.right_editor_focus.is_focused(window);
        let right_caret = if right_focused {
            self.code_editor.as_ref().map(|ed| ed.cursor)
        } else {
            None
        };
        let right_selection = if editable {
            self.code_editor
                .as_ref()
                .filter(|ed| ed.has_selection())
                .map(CodeEditorBuffer::ordered_selection)
        } else {
            self.readonly_selection
                .as_ref()
                .filter(|s| s.is_right && !s.is_empty())
                .map(ReadOnlySelection::ordered)
        };
        let left_selection = self
            .readonly_selection
            .as_ref()
            .filter(|s| !s.is_right && !s.is_empty())
            .map(ReadOnlySelection::ordered);

        let callbacks = DiffCallbacks {
            on_set_mode: Arc::new({
                let e = entity.clone();
                move |mode, _, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_mode = mode;
                        this.recompute_commit_search(cx);
                        cx.notify();
                    });
                }
            }),
            on_prev_hunk: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_diff_hunk(false, cx));
                }
            }),
            on_next_hunk: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_diff_hunk(true, cx));
                }
            }),
            on_prev_file: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_commit_file(false, cx));
                }
            })),
            on_next_file: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.navigate_commit_file(true, cx));
                }
            })),
            on_toggle_fold: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.fold_unchanged = !this.fold_unchanged;
                        this.expanded_folds.clear();
                        this.recompute_commit_diff_from_loaded(cx);
                        cx.notify();
                    });
                }
            }),
            on_toggle_ignore_ws: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.ignore_whitespace = !this.ignore_whitespace;
                        this.recompute_commit_diff_from_loaded(cx);
                        cx.notify();
                    });
                }
            }),
            on_toggle_blame: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.toggle_blame(cx));
                }
            })),
            on_show_file_history: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        if let Some((_, file_key, file)) = this.selected_file_and_repo() {
                            let (repo_rel, _) = split_file_key(&file_key);
                            this.show_file_history_in_log(repo_rel.to_string(), file.path, cx);
                        }
                    });
                }
            })),
            on_open_in_ide: Some(Arc::new({
                let e = entity.clone();
                move |line, col, _, cx| {
                    e.update(cx, |this, cx| {
                        this.open_current_file_in_ide_async(line, col, cx);
                    });
                }
            })),
            on_toggle_editor_picker: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.editor_picker_open = !this.editor_picker_open;
                        cx.notify();
                    });
                }
            })),
            on_code_context_menu: Some(Arc::new({
                let e = entity.clone();
                move |line, pos, _, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_line_menu = Some(DiffLineMenuState {
                            line,
                            is_commit_view: true,
                            position: pos,
                        });
                        cx.notify();
                    });
                }
            })),
            on_click_blame_commit: Some(Arc::new({
                let e = entity.clone();
                move |hash, _, cx| {
                    e.update(cx, |this, cx| {
                        let repo_rel = this
                            .selected_file_path
                            .as_deref()
                            .map(|k| split_file_key(k).0.to_string())
                            .unwrap_or_default();
                        this.jump_to_commit_in_log(repo_rel, hash, cx);
                    });
                }
            })),
            on_toggle_search: Arc::new({
                let e = entity.clone();
                move |window, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_search_open = !this.diff_search_open;
                        if this.diff_search_open {
                            let fh = this.diff_search_input.focus_handle(cx);
                            window.focus(&fh, cx);
                        }
                        cx.notify();
                    });
                }
            }),
            on_toggle_maximize: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_maximized = !this.diff_maximized;
                        cx.notify();
                    });
                }
            }),
            on_expand_fold: Arc::new({
                let e = entity.clone();
                move |fold_id, _, cx| {
                    e.update(cx, |this, cx| {
                        this.expanded_folds.insert(fold_id);
                        this.recompute_commit_diff_from_loaded(cx);
                    });
                }
            }),
            on_toggle_hunk_commit: if self.is_branch_review_mode() || self.is_snapshot_review_mode()
            {
                None
            } else {
                Some(Arc::new({
                    let e = entity.clone();
                    move |hunk_id, _, cx| {
                        e.update(cx, |this, cx| this.toggle_hunk_for_commit(hunk_id, cx));
                    }
                }))
            },
            on_revert_hunk: if self.is_branch_review_mode() {
                None
            } else {
                Some(Arc::new({
                    let e = entity.clone();
                    move |hunk_id, _, cx| {
                        e.update(cx, |this, cx| {
                            if let Some((repo_root, file_key, file)) = this.selected_file_and_repo()
                            {
                                // Instant one-click revert (zero modal friction, ⌘Z to undo!)
                                this.execute_confirmed_action(
                                    ConfirmAction::RevertHunk {
                                        repo_root,
                                        file_key,
                                        file,
                                        hunk_id,
                                    },
                                    cx,
                                );
                            }
                        });
                    }
                }))
            },
            on_code_mouse_down: Some(Arc::new({
                let e = entity.clone();
                move |is_right, line_idx, col, click_count, shift, window, cx| {
                    e.update(cx, |this, cx| {
                        this.on_commit_code_mouse_down(
                            is_right,
                            editable,
                            line_idx,
                            col,
                            click_count,
                            shift,
                            window,
                            cx,
                        );
                    });
                }
            })),
            on_split_drag_start: Some(Arc::new({
                let e = entity.clone();
                move |edge, is_double_click, _, cx| {
                    e.update(cx, |this, cx| {
                        if is_double_click {
                            this.diff_split_ratio = 0.5;
                            this.dragging_diff_split = None;
                        } else {
                            this.dragging_diff_split = Some(edge);
                        }
                        cx.notify();
                    });
                }
            })),
            on_right_key_down: Some(Arc::new({
                let e = entity.clone();
                move |ev, window, cx| {
                    e.update(cx, |this, cx| {
                        this.on_right_editor_key_down(ev, window, cx);
                    });
                }
            })),
            on_register_right_ime: Some(Arc::new({
                let e = entity.clone();
                let fh = self.right_editor_focus.clone();
                move |bounds, window, cx| {
                    window.handle_input(&fh, ElementInputHandler::new(bounds, e.clone()), cx);
                }
            })),
            on_save_edits: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.save_inline_edits(cx));
                }
            })),
            on_discard_edits: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.discard_inline_edits(cx));
                }
            })),
            on_search_prev: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.jump_commit_search(false, cx));
                }
            }),
            on_search_next: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.jump_commit_search(true, cx));
                }
            }),
            on_close_search: Arc::new({
                let e = entity.clone();
                move |window, cx| {
                    e.update(cx, |this, cx| {
                        this.diff_search_open = false;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    });
                }
            }),
            on_close_panel: None,
            on_open_external: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.open_commit_file_externally("open", cx));
                }
            })),
            on_quick_look: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.open_commit_file_externally("quicklook", cx);
                    });
                }
            })),
            on_reveal_in_finder: Some(Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.open_commit_file_externally("reveal", cx);
                    });
                }
            })),
        };

        let current_file_key = self.selected_file_path.clone();
        let current_file_comments: Vec<ReviewComment> = current_file_key
            .as_deref()
            .map(|fk| {
                self.review_comments
                    .iter()
                    .filter(|c| c.file_path == fk)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let current_file_draft = self.review_draft.as_ref().filter(|d| {
            current_file_key
                .as_deref()
                .is_some_and(|fk| d.file_path == fk)
        });
        let review_props = current_file_key.as_ref().map(|_| DiffReviewProps {
            comments: &current_file_comments,
            draft: current_file_draft,
            input: &self.review_input,
            on_start_line_comment: Arc::new({
                let e = entity.clone();
                move |line_no, window, cx| {
                    e.update(cx, |this, cx| {
                        this.open_review_draft_for_line(line_no, window, cx);
                    });
                }
            }),
            on_start_file_comment: Arc::new({
                let e = entity.clone();
                move |window, cx| {
                    e.update(cx, |this, cx| {
                        this.open_review_draft_from_selection_or_file(window, cx);
                    });
                }
            }),
            on_save_draft: Arc::new({
                let e = entity.clone();
                move |window, cx| {
                    e.update(cx, |this, cx| {
                        this.save_review_draft(window, cx);
                    });
                }
            }),
            on_cancel_draft: Arc::new({
                let e = entity.clone();
                move |window, cx| {
                    e.update(cx, |this, cx| {
                        this.cancel_review_draft(window, cx);
                    });
                }
            }),
            on_edit_comment: Arc::new({
                let e = entity.clone();
                move |id, window, cx| {
                    e.update(cx, |this, cx| {
                        this.edit_review_comment(&id, window, cx);
                    });
                }
            }),
            on_toggle_expand: Arc::new({
                let e = entity.clone();
                move |id, _, cx| {
                    e.update(cx, |this, cx| {
                        this.toggle_review_expanded(&id, cx);
                    });
                }
            }),
            on_toggle_resolve: Arc::new({
                let e = entity.clone();
                move |id, _, cx| {
                    e.update(cx, |this, cx| {
                        this.toggle_review_resolved(&id, cx);
                    });
                }
            }),
            on_delete_comment: Arc::new({
                let e = entity.clone();
                move |id, _, cx| {
                    e.update(cx, |this, cx| {
                        this.delete_review_comment(&id, cx);
                    });
                }
            }),
        });

        let diff_left_label_owned = if self.is_snapshot_review_mode() {
            self.review_snapshot
                .as_ref()
                .map(ReviewSnapshot::diff_left_label)
                .unwrap_or_else(|| "Snapshot".to_string())
        } else if self.is_branch_review_mode() {
            format!(
                "{} (base)",
                self.branch_review_base_branch
                    .as_deref()
                    .unwrap_or("main")
            )
        } else {
            "HEAD".to_string()
        };
        let diff_header_subtitle = if self.is_snapshot_review_mode() {
            let snap_sub = self
                .review_snapshot
                .as_ref()
                .map(ReviewSnapshot::diff_subtitle);
            let repo_sub = self
                .selected_file_path
                .as_deref()
                .map(split_file_key)
                .and_then(|(repo_rel, _)| {
                    if repo_rel.is_empty() {
                        None
                    } else {
                        Some(repo_rel.to_string())
                    }
                });
            match (repo_sub, snap_sub) {
                (Some(r), Some(s)) => Some(format!("{r} · {s}")),
                (None, Some(s)) => Some(s),
                (Some(r), None) => Some(r),
                (None, None) => None,
            }
        } else if self.is_branch_review_mode() {
            self.branch_review_base_branch
                .as_ref()
                .map(|b| format!("vs {b}"))
        } else {
            self.selected_file_path
                .as_deref()
                .map(split_file_key)
                .and_then(|(repo_rel, _)| {
                    if repo_rel.is_empty() {
                        None
                    } else {
                        Some(repo_rel.to_string())
                    }
                })
        };

        let raw_diff = render_diff_pane(DiffRenderProps {
            id_prefix: "commit",
            loaded: self.diff_loaded.as_ref(),
            loading: self.diff_loading,
            mode: self.diff_mode,
            fold_unchanged: self.fold_unchanged,
            ignore_whitespace: self.ignore_whitespace,
            blame_enabled: self.blame_enabled,
            blame_loading: self.commit_blame_loading,
            blame_lines: self.commit_blame_lines.as_ref(),
            maximized: self.diff_maximized,
            font_size: self.code_font_size,
            active_hunk: self.active_hunk,
            selected_hunks: selected_hunks.as_ref(),
            left_scroll: &self.diff_left_scroll,
            right_scroll: &self.diff_right_scroll,
            unified_scroll: &self.diff_unified_scroll,
            left_label: &diff_left_label_owned,
            right_label: "Working Tree",
            editable,
            right_editor_focus: Some(&self.right_editor_focus),
            right_caret,
            right_selection,
            left_selection,
            layout_cache: self.commit_diff_layout.clone(),
            split_ratio: self.diff_split_ratio,
            dragging_split: self.dragging_diff_split,
            dirty_edits: self.is_code_editor_dirty(),
            search_open: self.diff_search_open,
            search_input: &self.diff_search_input,
            search_query: &search_query,
            search_hits: &self.diff_search_hits,
            active_search_idx: self.diff_search_idx,
            header_subtitle: diff_header_subtitle,
            file_position: {
                let keys = self.ordered_commit_file_keys();
                self.selected_file_path
                    .as_deref()
                    .and_then(|k| keys.iter().position(|x| x == k))
                    .map(|idx| (idx + 1, keys.len()))
            },
            preferred_editor_label: Some(
                self.active_editor_display_label(
                    self.selected_file_and_repo()
                        .as_ref()
                        .map(|(r, _, _)| r.as_path())
                        .or(self.repo_root.as_deref()),
                ),
            ),
            editor_picker_open: self.editor_picker_open,
            review: review_props,
            theme: self.theme,
            callbacks,
        });

        if self.merge_loaded.is_some() && self.merge_raw_diff_override {
            let theme = self.theme;
            return div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(28.0))
                        .w_full()
                        .flex_shrink_0()
                        .px(px(10.0))
                        .bg(theme.git_conflict.opacity(0.14))
                        .border_b_1()
                        .border_color(theme.git_conflict.opacity(0.35))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(theme.text_primary)
                                .child("Viewing raw conflict markers"),
                        )
                        .child(
                            div()
                                .id("back-to-3way-merge-btn")
                                .h(px(20.0))
                                .px(px(8.0))
                                .rounded(px(5.0))
                                .bg(theme.button_primary)
                                .hover(|s| s.bg(theme.button_primary_hover))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(gpui::white())
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.merge_raw_diff_override = false;
                                        cx.notify();
                                    }),
                                )
                                .child("Switch to 3-Way Merge"),
                        ),
                )
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .w_full()
                        .flex()
                        .child(raw_diff),
                )
                .into_any_element();
        }
        raw_diff
    }

    // ─── JetBrains-Style 3-Way Merge Conflict Resolver ───────────────────────

    fn open_first_conflicted_file(&mut self, cx: &mut Context<Self>) {
        self.active_view = ActiveView::Commit;
        self.sidebar_tab = CommitSidebarTab::Changes;
        if self.changes_scope != ChangesScope::Working {
            self.changes_scope = ChangesScope::Working;
            self.changes_scope_user_pinned = true;
        }
        self.merge_raw_diff_override = false;

        let mut first_key: Option<String> = None;
        for sr in &self.sub_repos {
            if let Some(files) = self.sub_repo_files.get(&sr.rel_path)
                && let Some(f) = files.iter().find(|f| f.status == FileStatus::Conflicted)
            {
                first_key = Some(make_file_key(&sr.rel_path, &f.path));
                break;
            }
        }
        if first_key.is_none()
            && let Some(f) = self
                .changed_files
                .iter()
                .find(|f| f.status == FileStatus::Conflicted)
        {
            first_key = Some(f.path.clone());
        }

        if let Some(key) = first_key {
            self.select_commit_file_key(key, cx);
        }
    }

    fn load_selected_merge_3way_async(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        file_key: String,
        rel_path: String,
        cx: &mut Context<Self>,
    ) {
        self.merge_gen = self.merge_gen.wrapping_add(1);
        let epoch = self.merge_gen;
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let stages = read_merge_stages(&repo_root, &rel_path)?;
                    anyhow::Ok(LoadedMerge3::from_stages(
                        repo_root, repo_rel, file_key, stages,
                    ))
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.merge_gen != epoch {
                    return;
                }
                match loaded {
                    Ok(m) => {
                        let first_row = m.row_index_for_conflict(0);
                        app.merge_loaded = Some(m);
                        if let Some(r) = first_row {
                            app.merge_scroll.scroll_to_item(r, ScrollStrategy::Center);
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        app.merge_loaded = None;
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: format!("Failed to load 3-way merge stages: {err}"),
                        });
                        cx.notify();
                    }
                }
            });
        })
        .detach();
    }

    fn resolve_merge_conflict_chunk(
        &mut self,
        conflict_id: usize,
        resolution: ConflictResolution,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let snapshot = merge.doc.chunks.clone();
        let prev_caret = merge.caret;
        if merge.doc.resolve_conflict(conflict_id, resolution) {
            merge.undo_stack.push((snapshot, prev_caret));
            if merge.undo_stack.len() > 100 {
                merge.undo_stack.remove(0);
            }
            merge.redo_stack.clear();
            merge.active_conflict = conflict_id;
            merge.rebuild_rows_and_center_highlights();
            cx.notify();
        }
    }

    fn apply_merge_gutter_action(
        &mut self,
        chunk_index: usize,
        is_left: bool,
        is_apply: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let snapshot = merge.doc.chunks.clone();
        let prev_caret = merge.caret;
        let changed = match (is_left, is_apply) {
            (true, true) => merge.doc.apply_left_chunk(chunk_index),
            (true, false) => merge.doc.ignore_left_chunk(chunk_index),
            (false, true) => merge.doc.apply_right_chunk(chunk_index),
            (false, false) => merge.doc.ignore_right_chunk(chunk_index),
        };
        if changed {
            merge.undo_stack.push((snapshot, prev_caret));
            if merge.undo_stack.len() > 100 {
                merge.undo_stack.remove(0);
            }
            merge.redo_stack.clear();
            merge.rebuild_rows_and_center_highlights();
            cx.notify();
        }
    }

    fn apply_non_conflicting_changes(&mut self, mode: u8, cx: &mut Context<Self>) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let snapshot = merge.doc.chunks.clone();
        let prev_caret = merge.caret;
        let count = match mode {
            0 => merge.doc.apply_all_non_conflicting(),
            1 => merge.doc.apply_all_non_conflicting_ours(),
            _ => merge.doc.apply_all_non_conflicting_theirs(),
        };
        if count > 0 {
            merge.undo_stack.push((snapshot, prev_caret));
            if merge.undo_stack.len() > 100 {
                merge.undo_stack.remove(0);
            }
            merge.redo_stack.clear();
            merge.rebuild_rows_and_center_highlights();
            let rem = merge.doc.unresolved_count();
            let scope = match mode {
                0 => "non-conflicting",
                1 => "non-conflicting left",
                _ => "non-conflicting right",
            };
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: if rem > 0 {
                    format!(
                        "Applied {count} {scope} change{} — {rem} conflict{} remaining",
                        if count == 1 { "" } else { "s" },
                        if rem == 1 { "" } else { "s" }
                    )
                } else {
                    format!(
                        "Applied {count} {scope} change{} — ready to apply!",
                        if count == 1 { "" } else { "s" }
                    )
                },
            });
            cx.notify();
        } else {
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: "No pending non-conflicting changes left.".to_string(),
            });
            cx.notify();
        }
    }

    fn resolve_binary_merge_side(&mut self, use_ours: bool, cx: &mut Context<Self>) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let root = merge.repo_root.clone();
        let rel_path = merge.stages.path.clone();
        let repo_rel = merge.repo_rel.clone();
        merge.applying = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { resolve_conflict_side(&root, &rel_path, use_ours) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(()) => {
                    app.merge_loaded = None;
                    app.merge_raw_diff_override = false;
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!(
                            "Resolved binary conflict ({}) & staged",
                            if use_ours { "Local" } else { "Incoming" }
                        ),
                    });
                    app.refresh_status_fast_async(Some(repo_rel), true, cx);
                }
                Err(err) => {
                    if let Some(m) = &mut app.merge_loaded {
                        m.applying = false;
                    }
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Failed to resolve binary conflict: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn step_merge_conflict(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let total = merge.doc.conflict_count();
        if total == 0 {
            return;
        }
        let next = if delta >= 0 {
            (merge.active_conflict + 1) % total
        } else {
            (merge.active_conflict + total - 1) % total
        };
        merge.active_conflict = next;
        if let Some(row) = merge.row_index_for_conflict(next) {
            self.merge_scroll
                .scroll_to_item(row, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn ensure_merge_caret_visible(&self) {
        if let Some(merge) = &self.merge_loaded
            && let Some(row) = merge.row_index_for_caret()
        {
            self.merge_scroll
                .scroll_to_item(row, ScrollStrategy::Nearest);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_merge_center_mouse_down(
        &mut self,
        chunk_index: usize,
        line_in_chunk: usize,
        col: usize,
        click_count: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        let pos = MergeCaret {
            chunk_index,
            line_in_chunk,
            col,
        };
        if click_count >= 3 {
            merge.select_line_at(pos);
        } else if click_count == 2 {
            merge.select_word_at(pos);
        } else {
            merge.set_caret(pos, shift);
        }
        window.focus(&self.merge_editor_focus, cx);
        cx.notify();
    }

    fn on_merge_center_mouse_drag(
        &mut self,
        chunk_index: usize,
        line_in_chunk: usize,
        col: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        merge.set_caret(
            MergeCaret {
                chunk_index,
                line_in_chunk,
                col,
            },
            true,
        );
        cx.notify();
    }

    #[allow(clippy::too_many_arguments)]
    fn on_merge_side_mouse_down(
        &mut self,
        is_left: bool,
        line_index: usize,
        col: usize,
        click_count: usize,
        shift: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        merge.start_side_selection(is_left, line_index, col, click_count, shift);
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn on_merge_side_mouse_drag(
        &mut self,
        is_left: bool,
        line_index: usize,
        col: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        merge.extend_side_selection(is_left, line_index, col);
        cx.notify();
    }

    fn on_merge_center_key_down(
        &mut self,
        event: &KeyDownEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.merge_loaded.is_none() || self.merge_raw_diff_override {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        let cmd = mods.platform || mods.control;

        if cmd {
            match key {
                "a" => {
                    if let Some(m) = &mut self.merge_loaded {
                        m.select_all();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "c" => {
                    if let Some(m) = &self.merge_loaded {
                        let txt = m.copy_selected_text();
                        if !txt.is_empty() {
                            cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        } else {
                            let side_txt = m.copy_side_selection();
                            if !side_txt.is_empty() {
                                cx.write_to_clipboard(ClipboardItem::new_string(side_txt));
                            }
                        }
                    }
                    cx.stop_propagation();
                    return;
                }
                "x" => {
                    if let Some(m) = &mut self.merge_loaded
                        && let Some(txt) = m.cut_selected_text()
                    {
                        cx.write_to_clipboard(ClipboardItem::new_string(txt));
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard()
                        && let Some(txt) = item.text()
                        && let Some(m) = &mut self.merge_loaded
                        && m.insert_text(&txt)
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" if mods.shift => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.redo()
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "y" => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.redo()
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "z" => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.undo()
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "left" => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.move_line_start(mods.shift)
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "right" => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.move_line_end(mods.shift)
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                "backspace" => {
                    if let Some(m) = &mut self.merge_loaded
                        && m.delete_to_line_start()
                    {
                        self.ensure_merge_caret_visible();
                        cx.notify();
                    }
                    cx.stop_propagation();
                    return;
                }
                _ => return,
            }
        }

        let mut changed = false;
        let mut moved = false;

        match key {
            "left" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_left(mods.shift);
                }
            }
            "right" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_right(mods.shift);
                }
            }
            "up" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_vertical(-1, mods.shift);
                }
            }
            "down" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_vertical(1, mods.shift);
                }
            }
            "home" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_line_start(mods.shift);
                }
            }
            "end" => {
                if let Some(m) = &mut self.merge_loaded {
                    moved = m.move_line_end(mods.shift);
                }
            }
            "enter" => {
                if let Some(m) = &mut self.merge_loaded {
                    changed = m.insert_newline_auto_indent();
                }
            }
            "tab" => {
                if let Some(m) = &mut self.merge_loaded {
                    changed = m.insert_text("    ");
                }
            }
            "backspace" => {
                if let Some(m) = &mut self.merge_loaded {
                    changed = m.backspace();
                }
            }
            "delete" => {
                if let Some(m) = &mut self.merge_loaded {
                    changed = m.delete_forward();
                }
            }
            _ => {
                if let Some(ch) = &event.keystroke.key_char
                    && !ch.is_empty()
                    && !ch.chars().all(|c| c.is_control())
                    && let Some(m) = &mut self.merge_loaded
                {
                    changed = m.insert_text(ch);
                }
            }
        }

        if changed || moved {
            self.ensure_merge_caret_visible();
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn ai_resolve_all_merge_conflicts_async(&mut self, cx: &mut Context<Self>) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        if merge.ai_resolving_all {
            return;
        }
        let ids = merge.doc.unresolved_conflict_ids();
        if ids.is_empty() {
            return;
        }
        let contexts: Vec<_> = ids
            .iter()
            .filter_map(|&id| merge.doc.conflict_context(id, 6))
            .collect();
        if contexts.is_empty() {
            return;
        }
        let file_path = merge.stages.path.clone();
        let ours_label = merge.stages.ours_label.clone();
        let theirs_label = merge.stages.theirs_label.clone();
        let file_key = merge.file_key.clone();
        let ai_cfg = self.ai_config.clone();
        let detected = self.ai_detected.clone();

        merge.ai_resolving_all = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            // Run AI conflict resolution in parallel across all remaining conflicts for faster turnaround.
            let results = cx
                .background_executor()
                .spawn(async move {
                    std::thread::scope(|s| {
                        let handles: Vec<_> = contexts
                            .iter()
                            .map(|ctx| {
                                let fp = &file_path;
                                let ol = &ours_label;
                                let tl = &theirs_label;
                                let cfg = &ai_cfg;
                                let det = &detected;
                                s.spawn(move || {
                                    (
                                        ctx.conflict_id,
                                        resolve_conflict_with_ai(fp, ctx, ol, tl, cfg, det),
                                    )
                                })
                            })
                            .collect();
                        handles
                            .into_iter()
                            .map(|h| match h.join() {
                                Ok(pair) => pair,
                                Err(_) => (0, Err(anyhow::anyhow!("AI worker thread panicked"))),
                            })
                            .collect::<Vec<_>>()
                    })
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let Some(m) = &mut app.merge_loaded else {
                    return;
                };
                if m.file_key != file_key {
                    return;
                }
                m.ai_resolving_all = false;

                let mut solved = Vec::new();
                let mut first_err: Option<String> = None;
                let mut backend_name = String::new();
                let mut failed_count = 0usize;

                for (cid, outcome) in results {
                    match outcome {
                        Ok((lines, backend)) => {
                            backend_name = backend;
                            solved.push((cid, lines));
                        }
                        Err(err) => {
                            failed_count += 1;
                            if first_err.is_none() {
                                first_err = Some(err.to_string());
                            }
                        }
                    }
                }

                if !solved.is_empty() {
                    m.push_undo_snapshot();
                    let n = solved.len();
                    for (cid, lines) in solved {
                        m.doc
                            .resolve_conflict(cid, ConflictResolution::AiResolved(lines));
                    }
                    m.rebuild_rows_and_center_highlights();
                    app.status_banner = Some(StatusBanner {
                        is_error: failed_count > 0,
                        message: if failed_count > 0 {
                            format!(
                                "Resolved {n} conflict{} via {backend_name}, {failed_count} failed: {}",
                                if n == 1 { "" } else { "s" },
                                first_err.unwrap_or_default()
                            )
                        } else {
                            format!(
                                "Resolved {n} conflict{} via {backend_name}",
                                if n == 1 { "" } else { "s" }
                            )
                        },
                    });
                } else if let Some(err) = first_err {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("AI conflict resolve failed: {err}"),
                    });
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_merge_resolution_async(&mut self, cx: &mut Context<Self>) {
        let Some(merge) = &self.merge_loaded else {
            return;
        };
        if merge.applying {
            return;
        }
        let rem = merge.doc.unresolved_count();
        if rem > 0 {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: format!(
                    "Resolve {rem} remaining conflict{} first (click » / «, AI, or edit directly in Result).",
                    if rem == 1 { "" } else { "s" }
                ),
            });
            cx.notify();
            return;
        }
        let resolved_text = merge.doc.assemble_result();

        let root = merge.repo_root.clone();
        let rel_path = merge.stages.path.clone();
        let repo_rel = merge.repo_rel.clone();
        let file_key = merge.file_key.clone();

        if let Some(m) = &mut self.merge_loaded {
            m.applying = true;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { resolve_conflict_file(&root, &rel_path, &resolved_text) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(()) => {
                    app.merge_loaded = None;
                    app.merge_raw_diff_override = false;
                    // Look for any remaining conflicted file to auto-advance smoothly
                    let next_conflict = app
                        .changed_files
                        .iter()
                        .find(|f| f.status == FileStatus::Conflicted && f.path != file_key)
                        .map(|f| f.path.clone());
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: if next_conflict.is_some() {
                            format!("Resolved {file_key} & staged — opened next conflict")
                        } else {
                            format!("Resolved {file_key} & staged — all conflicts resolved!")
                        },
                    });
                    if let Some(next_k) = next_conflict {
                        app.selected_file_path = Some(next_k);
                    }
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.refresh_status_fast_async(Some(repo_rel), true, cx);
                }
                Err(err) => {
                    if let Some(m) = &mut app.merge_loaded {
                        m.applying = false;
                    }
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Failed to apply resolution: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn accept_merge_deletion_async(&mut self, cx: &mut Context<Self>) {
        let Some(merge) = &mut self.merge_loaded else {
            return;
        };
        if merge.applying {
            return;
        }
        let root = merge.repo_root.clone();
        let rel_path = merge.stages.path.clone();
        let repo_rel = merge.repo_rel.clone();
        let display = rel_path.clone();
        merge.applying = true;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { resolve_conflict_delete(&root, &rel_path) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(()) => {
                    app.merge_loaded = None;
                    app.merge_raw_diff_override = false;
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Accepted deletion of {display} & marked resolved"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.refresh_status_fast_async(Some(repo_rel), true, cx);
                }
                Err(err) => {
                    if let Some(m) = &mut app.merge_loaded {
                        m.applying = false;
                    }
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Failed to remove conflicted file: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn build_merge_3way_pane(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(merge) = &self.merge_loaded else {
            return div().flex_1().into_any_element();
        };
        let entity = cx.entity().clone();
        let center_focused = self.merge_editor_focus.is_focused(window);
        let callbacks = MergePaneCallbacks {
            on_apply_left_chunk: Arc::new({
                let e = entity.clone();
                move |cidx, _, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_merge_gutter_action(cidx, true, true, cx);
                    });
                }
            }),
            on_ignore_left_chunk: Arc::new({
                let e = entity.clone();
                move |cidx, _, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_merge_gutter_action(cidx, true, false, cx);
                    });
                }
            }),
            on_apply_right_chunk: Arc::new({
                let e = entity.clone();
                move |cidx, _, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_merge_gutter_action(cidx, false, true, cx);
                    });
                }
            }),
            on_ignore_right_chunk: Arc::new({
                let e = entity.clone();
                move |cidx, _, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_merge_gutter_action(cidx, false, false, cx);
                    });
                }
            }),
            on_resolve_conflict: Arc::new({
                let e = entity.clone();
                move |cid, res, _, cx| {
                    e.update(cx, |this, cx| {
                        this.resolve_merge_conflict_chunk(cid, res, cx);
                    });
                }
            }),
            on_ai_resolve_all: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.ai_resolve_all_merge_conflicts_async(cx);
                    });
                }
            }),
            on_apply_all_non_conflicting: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.apply_non_conflicting_changes(0, cx));
                }
            }),
            on_apply_all_non_conflicting_ours: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.apply_non_conflicting_changes(1, cx));
                }
            }),
            on_apply_all_non_conflicting_theirs: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.apply_non_conflicting_changes(2, cx));
                }
            }),
            on_binary_keep_ours: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.resolve_binary_merge_side(true, cx));
                }
            }),
            on_binary_keep_theirs: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.resolve_binary_merge_side(false, cx));
                }
            }),
            on_prev_conflict: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.step_merge_conflict(-1, cx));
                }
            }),
            on_next_conflict: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.step_merge_conflict(1, cx));
                }
            }),
            on_apply_resolved: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.apply_merge_resolution_async(cx));
                }
            }),
            on_accept_delete: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| this.accept_merge_deletion_async(cx));
                }
            }),
            on_toggle_raw_diff: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.merge_raw_diff_override = true;
                        cx.notify();
                    });
                }
            }),
            on_center_mouse_down: Arc::new({
                let e = entity.clone();
                move |cidx, lidx, col, clicks, shift, window, cx| {
                    e.update(cx, |this, cx| {
                        this.on_merge_center_mouse_down(
                            cidx, lidx, col, clicks, shift, window, cx,
                        );
                    });
                }
            }),
            on_center_mouse_drag: Arc::new({
                let e = entity.clone();
                move |cidx, lidx, col, _, cx| {
                    e.update(cx, |this, cx| {
                        this.on_merge_center_mouse_drag(cidx, lidx, col, cx);
                    });
                }
            }),
            on_side_mouse_down: Arc::new({
                let e = entity.clone();
                move |is_left, lidx, col, clicks, shift, window, cx| {
                    e.update(cx, |this, cx| {
                        this.on_merge_side_mouse_down(
                            is_left, lidx, col, clicks, shift, window, cx,
                        );
                    });
                }
            }),
            on_side_mouse_drag: Arc::new({
                let e = entity.clone();
                move |is_left, lidx, col, _, cx| {
                    e.update(cx, |this, cx| {
                        this.on_merge_side_mouse_drag(is_left, lidx, col, cx);
                    });
                }
            }),
            on_center_key_down: Arc::new({
                let e = entity.clone();
                move |ev, window, cx| {
                    e.update(cx, |this, cx| {
                        this.on_merge_center_key_down(ev, window, cx);
                    });
                }
            }),
            on_register_center_ime: Arc::new({
                let e = entity.clone();
                let fh = self.merge_editor_focus.clone();
                move |bounds, window, cx| {
                    window.handle_input(&fh, ElementInputHandler::new(bounds, e.clone()), cx);
                }
            }),
        };

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .child(render_merge_pane(MergePaneProps {
                merge,
                scroll: &self.merge_scroll,
                center_focus: &self.merge_editor_focus,
                center_focused,
                code_font_size: self.code_font_size,
                theme: &self.theme,
                callbacks,
            }))
            .into_any_element()
    }

    // ─── Log View Rendering ──────────────────────────────────────────────────

    fn render_log_view_wrapper(&self, cx: &mut Context<Self>) -> AnyElement {
        let entity = cx.entity().clone();

        let log_diff_el = if let Some(sel_file) = &self.log_selected_file {
            let multi_entry = self
                .log_multi_files
                .iter()
                .find(|m| m.file.path == sel_file.path);

            let (left_lbl, right_lbl, subtitle) = if let Some(entry) = multi_entry {
                let l = entry
                    .base_rev
                    .as_deref()
                    .map(|h| h.chars().take(7).collect::<String>())
                    .unwrap_or_else(|| "Empty".to_string());
                let r: String = entry.target_rev.chars().take(7).collect();
                let sub = if self.log_selected_indices.len() >= 2 {
                    format!(
                        "{} commits · {l} → {r}",
                        self.log_selected_indices.len()
                    )
                } else {
                    format!("Commit {r}")
                };
                (l, r, Some(sub))
            } else if let Some(&idx) = self.log_selected_indices.first() {
                let c = self.log_commits.get(idx);
                let p = c
                    .and_then(|e| e.parents.first())
                    .map(|h| h.chars().take(7).collect::<String>())
                    .unwrap_or_else(|| "Empty".to_string());
                let h = c
                    .map(|e| e.short_hash.clone())
                    .unwrap_or_else(|| "Commit".to_string());
                let sub = Some(format!("Commit {h}"));
                (p, h, sub)
            } else {
                ("Before".to_string(), "After".to_string(), None)
            };

            let log_query = self.log_search_input.read(cx).text().to_string();
            let diff_callbacks = DiffCallbacks {
                on_set_mode: Arc::new({
                    let e = entity.clone();
                    move |mode, _, cx| {
                        e.update(cx, |this, cx| {
                            this.diff_mode = mode;
                            this.recompute_log_search(cx);
                            cx.notify();
                        });
                    }
                }),
                on_prev_hunk: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.navigate_diff_hunk(false, cx));
                    }
                }),
                on_next_hunk: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.navigate_diff_hunk(true, cx));
                    }
                }),
                on_prev_file: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.navigate_log_file(false, cx));
                    }
                })),
                on_next_file: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.navigate_log_file(true, cx));
                    }
                })),
                on_toggle_fold: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.fold_unchanged = !this.fold_unchanged;
                            this.log_expanded_folds.clear();
                            this.recompute_log_diff_from_loaded(cx);
                            cx.notify();
                        });
                    }
                }),
                on_toggle_ignore_ws: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.ignore_whitespace = !this.ignore_whitespace;
                            this.recompute_log_diff_from_loaded(cx);
                            cx.notify();
                        });
                    }
                }),
                on_toggle_blame: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.toggle_blame(cx));
                    }
                })),
                on_show_file_history: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            if let Some(file) = this.log_selected_file.clone() {
                                let repo_rel = this.log_repo_rel.clone();
                                this.show_file_history_in_log(repo_rel, file.path, cx);
                            }
                        });
                    }
                })),
                on_open_in_ide: Some(Arc::new({
                    let e = entity.clone();
                    move |line, col, _, cx| {
                        e.update(cx, |this, cx| {
                            this.open_current_file_in_ide_async(line, col, cx);
                        });
                    }
                })),
                on_toggle_editor_picker: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.editor_picker_open = !this.editor_picker_open;
                            cx.notify();
                        });
                    }
                })),
                on_code_context_menu: Some(Arc::new({
                    let e = entity.clone();
                    move |line, pos, _, cx| {
                        e.update(cx, |this, cx| {
                            this.diff_line_menu = Some(DiffLineMenuState {
                                line,
                                is_commit_view: false,
                                position: pos,
                            });
                            cx.notify();
                        });
                    }
                })),
                on_click_blame_commit: Some(Arc::new({
                    let e = entity.clone();
                    move |hash, _, cx| {
                        e.update(cx, |this, cx| {
                            let repo_rel = this.log_repo_rel.clone();
                            this.jump_to_commit_in_log(repo_rel, hash, cx);
                        });
                    }
                })),
                on_toggle_search: Arc::new({
                    let e = entity.clone();
                    move |window, cx| {
                        e.update(cx, |this, cx| {
                            this.log_search_open = !this.log_search_open;
                            if this.log_search_open {
                                let fh = this.log_search_input.focus_handle(cx);
                                window.focus(&fh, cx);
                            }
                            cx.notify();
                        });
                    }
                }),
                on_toggle_maximize: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.log_diff_maximized = !this.log_diff_maximized;
                            cx.notify();
                        });
                    }
                }),
                on_expand_fold: Arc::new({
                    let e = entity.clone();
                    move |fid, _, cx| {
                        e.update(cx, |this, cx| {
                            this.log_expanded_folds.insert(fid);
                            this.recompute_log_diff_from_loaded(cx);
                        });
                    }
                }),
                on_toggle_hunk_commit: None,
                on_revert_hunk: None,
                on_code_mouse_down: Some(Arc::new({
                    let e = entity.clone();
                    move |is_right, line_idx, col, click_count, shift, window, cx| {
                        e.update(cx, |this, cx| {
                            this.on_log_code_mouse_down(
                                is_right,
                                line_idx,
                                col,
                                click_count,
                                shift,
                                window,
                                cx,
                            );
                        });
                    }
                })),
                on_split_drag_start: Some(Arc::new({
                    let e = entity.clone();
                    move |edge, is_double_click, _, cx| {
                        e.update(cx, |this, cx| {
                            if is_double_click {
                                this.diff_split_ratio = 0.5;
                                this.dragging_diff_split = None;
                            } else {
                                this.dragging_diff_split = Some(edge);
                            }
                            cx.notify();
                        });
                    }
                })),
                on_right_key_down: None,
                on_register_right_ime: None,
                on_save_edits: None,
                on_discard_edits: None,
                on_search_prev: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.jump_log_search(false, cx));
                    }
                }),
                on_search_next: Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.jump_log_search(true, cx));
                    }
                }),
                on_close_search: Arc::new({
                    let e = entity.clone();
                    move |window, cx| {
                        e.update(cx, |this, cx| {
                            this.log_search_open = false;
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        });
                    }
                }),
                on_close_panel: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.log_selected_file = None;
                            this.log_diff_loaded = None;
                            this.log_diff_maximized = false;
                            this.log_auto_open_history_file = false;
                            cx.notify();
                        });
                    }
                })),
                on_open_external: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| this.open_log_file_externally("open", cx));
                    }
                })),
                on_quick_look: Some(Arc::new({
                    let e = entity.clone();
                    move |_, cx| {
                        e.update(cx, |this, cx| {
                            this.open_log_file_externally("quicklook", cx);
                        });
                    }
                })),
                on_reveal_in_finder: None,
            };

            Some(render_diff_pane(DiffRenderProps {
                id_prefix: "log",
                loaded: self.log_diff_loaded.as_ref(),
                loading: self.log_diff_loading,
                mode: self.diff_mode,
                fold_unchanged: self.fold_unchanged,
                ignore_whitespace: self.ignore_whitespace,
                blame_enabled: self.blame_enabled,
                blame_loading: self.log_blame_loading,
                blame_lines: self.log_blame_lines.as_ref(),
                maximized: self.log_diff_maximized,
                font_size: self.code_font_size,
                active_hunk: self.log_active_hunk,
                selected_hunks: None,
                left_scroll: &self.log_diff_left_scroll,
                right_scroll: &self.log_diff_right_scroll,
                unified_scroll: &self.log_diff_unified_scroll,
                left_label: &left_lbl,
                right_label: &right_lbl,
                editable: false,
                right_editor_focus: None,
                right_caret: None,
                right_selection: self
                    .log_readonly_selection
                    .as_ref()
                    .filter(|s| s.is_right && !s.is_empty())
                    .map(ReadOnlySelection::ordered),
                left_selection: self
                    .log_readonly_selection
                    .as_ref()
                    .filter(|s| !s.is_right && !s.is_empty())
                    .map(ReadOnlySelection::ordered),
                layout_cache: self.log_diff_layout.clone(),
                split_ratio: self.diff_split_ratio,
                dragging_split: self.dragging_diff_split,
                dirty_edits: false,
                search_open: self.log_search_open,
                search_input: &self.log_search_input,
                search_query: &log_query,
                search_hits: &self.log_search_hits,
                active_search_idx: self.log_search_idx,
                header_subtitle: subtitle,
                file_position: {
                    let ordered = self.ordered_log_commit_files();
                    ordered
                        .iter()
                        .position(|f| f.path == sel_file.path)
                        .map(|idx| (idx + 1, ordered.len()))
                },
                preferred_editor_label: Some(
                    self.active_editor_display_label(
                        self.active_log_repo_root()
                            .as_deref()
                            .or(self.repo_root.as_deref()),
                    ),
                ),
                editor_picker_open: self.editor_picker_open,
                review: None,
                theme: self.theme,
                callbacks: diff_callbacks,
            }))
        } else {
            None
        };

        let author_search_query = self.log_author_input.read(cx).text().to_string();
        let path_query = self.log_path_input.read(cx).text().to_string();

        let callbacks = LogCallbacks {
            on_toggle_branches: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.show_branches_panel = !this.show_branches_panel;
                        cx.notify();
                    });
                }
            }),
            on_select_branch: Arc::new({
                let e = entity.clone();
                move |branch, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_selected_branch = branch;
                        this.log_limit = 400;
                        this.log_selected_indices.clear();
                        this.log_last_clicked_idx = None;
                        this.log_open_filter_menu = None;
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_ref_context_menu: Arc::new({
                let e = entity.clone();
                move |kind, name, is_head, pos, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_open_filter_menu = None;
                        this.context_menu = None;
                        this.log_commit_menu = None;
                        this.log_file_menu = None;
                        if let Some(repo_root) = this.active_log_repo_root() {
                            this.log_ref_menu = Some(LogRefMenuState {
                                repo_root,
                                repo_rel: this.log_repo_rel.clone(),
                                kind,
                                name,
                                is_head,
                                current_branch: this.branches.current.clone(),
                                position: pos,
                            });
                            cx.notify();
                        }
                    });
                }
            }),
            on_select_log_repo: Arc::new({
                let e = entity.clone();
                move |rel, _, cx| {
                    e.update(cx, |this, cx| {
                        this.switch_log_repo(rel, cx);
                    });
                }
            }),
            on_toggle_author: Arc::new({
                let e = entity.clone();
                move |author, _, cx| {
                    e.update(cx, |this, cx| {
                        if !this.log_selected_authors.remove(&author) {
                            this.log_selected_authors.insert(author);
                        }
                        this.log_selected_indices.clear();
                        this.log_last_clicked_idx = None;
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_clear_authors: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.log_selected_authors.clear();
                        this.log_author_input.update(cx, |i, cx| i.clear(cx));
                        this.log_selected_indices.clear();
                        this.log_last_clicked_idx = None;
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_select_date: Arc::new({
                let e = entity.clone();
                move |preset, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_selected_date = preset;
                        this.log_open_filter_menu = None;
                        this.log_selected_indices.clear();
                        this.log_last_clicked_idx = None;
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_set_path_quick: Arc::new({
                let e = entity.clone();
                move |path, _, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_log_path_filter(path, cx);
                    });
                }
            }),
            on_clear_path: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.apply_log_path_filter(String::new(), cx);
                    });
                }
            }),
            on_toggle_filter_menu: Arc::new({
                let e = entity.clone();
                move |menu, window, cx| {
                    e.update(cx, |this, cx| {
                        this.log_open_filter_menu = menu;
                        match menu {
                            Some(LogFilterMenu::User) => {
                                let fh = this.log_author_input.focus_handle(cx);
                                window.focus(&fh, cx);
                            }
                            Some(LogFilterMenu::Paths) => {
                                this.log_path_input.update(cx, |i, cx| i.clear(cx));
                                let fh = this.log_path_input.focus_handle(cx);
                                window.focus(&fh, cx);
                            }
                            _ => {}
                        }
                        cx.notify();
                    });
                }
            }),
            on_clear_filters: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.log_selected_branch = None;
                        this.log_selected_authors.clear();
                        this.log_selected_date = DateRangePreset::All;
                        this.log_open_filter_menu = None;
                        this.log_path_filter.clear();
                        this.log_path_filter_is_dir = false;
                        this.log_auto_open_history_file = false;
                        this.log_selected_indices.clear();
                        this.log_last_clicked_idx = None;
                        this.log_author_input.update(cx, |i, cx| i.clear(cx));
                        this.log_query_input.update(cx, |i, cx| i.clear(cx));
                        this.log_path_input.update(cx, |i, cx| i.clear(cx));
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_click_commit: Arc::new({
                let e = entity.clone();
                move |idx, cmd_held, shift_held, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_open_filter_menu = None;
                        if shift_held {
                            let anchor = this
                                .log_last_clicked_idx
                                .or_else(|| this.log_selected_indices.first().copied())
                                .unwrap_or(idx);
                            let (lo, hi) = if anchor <= idx {
                                (anchor, idx)
                            } else {
                                (idx, anchor)
                            };
                            this.log_selected_indices = (lo..=hi).collect();
                        } else if cmd_held {
                            if this.log_selected_indices.contains(&idx) {
                                if this.log_selected_indices.len() > 1 {
                                    this.log_selected_indices.retain(|&i| i != idx);
                                }
                            } else {
                                this.log_selected_indices.push(idx);
                                this.log_selected_indices.sort_unstable();
                                this.log_selected_indices.dedup();
                            }
                            this.log_last_clicked_idx = Some(idx);
                        } else {
                            this.log_selected_indices = vec![idx];
                            this.log_last_clicked_idx = Some(idx);
                        }
                        this.load_log_commit_files_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_commit_context_menu: Arc::new({
                let e = entity.clone();
                move |idx, pos, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_open_filter_menu = None;
                        this.context_menu = None;
                        if let Some(commit) = this.log_commits.get(idx).cloned()
                            && let Some(repo_root) = this.active_log_repo_root()
                        {
                            if !this.log_selected_indices.contains(&idx) {
                                this.log_selected_indices = vec![idx];
                                this.log_last_clicked_idx = Some(idx);
                                this.load_log_commit_files_async(cx);
                            }
                            this.log_commit_menu = Some(LogCommitMenuState {
                                repo_root,
                                repo_rel: this.log_repo_rel.clone(),
                                commit,
                                position: pos,
                            });
                            cx.notify();
                        }
                    });
                }
            }),
            on_copy_commit_hash: Arc::new({
                let e = entity.clone();
                move |full_hash, _, cx| {
                    e.update(cx, |this, cx| {
                        let short: String = full_hash.chars().take(7).collect();
                        cx.write_to_clipboard(ClipboardItem::new_string(full_hash));
                        this.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Copied commit hash {short}"),
                        });
                        cx.notify();
                    });
                }
            }),
            on_load_more: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        this.log_limit = this.log_limit.saturating_add(400);
                        this.load_log_async(cx);
                        cx.notify();
                    });
                }
            }),
            on_clear_selection: Arc::new({
                let e = entity.clone();
                move |_, cx| {
                    e.update(cx, |this, cx| {
                        if let Some(&first) = this.log_selected_indices.first() {
                            this.log_selected_indices = vec![first];
                            this.log_last_clicked_idx = Some(first);
                            this.load_log_commit_files_async(cx);
                        }
                        cx.notify();
                    });
                }
            }),
            on_toggle_log_dir: Arc::new({
                let e = entity.clone();
                move |dir_key, _, cx| {
                    e.update(cx, |this, cx| {
                        if !this.log_collapsed_dirs.remove(&dir_key) {
                            this.log_collapsed_dirs.insert(dir_key);
                        }
                        cx.notify();
                    });
                }
            }),
            on_select_log_file: Arc::new({
                let e = entity.clone();
                move |file, _, cx| {
                    e.update(cx, |this, cx| {
                        this.select_log_file(file, cx);
                    });
                }
            }),
            on_log_file_context_menu: Arc::new({
                let e = entity.clone();
                move |file, pos, _, cx| {
                    e.update(cx, |this, cx| {
                        this.log_open_filter_menu = None;
                        this.context_menu = None;
                        this.log_commit_menu = None;
                        this.log_ref_menu = None;
                        if let Some(repo_root) = this.active_log_repo_root()
                            && let Some(&first_idx) = this.log_selected_indices.first()
                            && let Some(commit) = this.log_commits.get(first_idx)
                        {
                            this.log_file_menu = Some(LogFileMenuState {
                                repo_root,
                                repo_rel: this.log_repo_rel.clone(),
                                commit_hash: commit.hash.clone(),
                                commit_short: commit.short_hash.clone(),
                                file,
                                position: pos,
                            });
                            cx.notify();
                        }
                    });
                }
            }),
        };

        let can_load_more = self.log_commits.len() >= self.log_limit;
        render_log_view(LogRenderProps {
            show_branches: self.show_branches_panel,
            sub_repos: &self.sub_repos,
            active_log_repo_rel: &self.log_repo_rel,
            branches: &self.branches,
            selected_branch: self.log_selected_branch.as_deref(),
            authors: &self.log_authors,
            current_git_user: self.log_git_me.as_deref(),
            selected_authors: &self.log_selected_authors,
            author_search_input: &self.log_author_input,
            author_search_query: &author_search_query,
            selected_date: self.log_selected_date,
            query_input: &self.log_query_input,
            path_input: &self.log_path_input,
            path_filter: &self.log_path_filter,
            path_filter_is_dir: self.log_path_filter_is_dir,
            path_search_query: &path_query,
            top_level_dirs: &self.log_top_level_dirs,
            tracked_dirs: &self.log_tracked_dirs,
            tracked_files: &self.log_tracked_files,
            open_filter_menu: self.log_open_filter_menu,
            commits: &self.log_commits,
            loading: self.log_loading,
            can_load_more,
            selected_commit_indices: &self.log_selected_indices,
            selected_commit_full_message: self.log_selected_full_message.as_deref(),
            scroll_handle: &self.log_scroll,
            branches_scroll: &self.log_branches_scroll,
            files_scroll: &self.log_files_scroll,
            commit_files: &self.log_commit_files,
            commit_file_tree: &self.log_commit_tree,
            collapsed_dirs: &self.log_collapsed_dirs,
            selected_log_file: self.log_selected_file.as_ref().map(|f| f.path.as_str()),
            diff_element: log_diff_el,
            maximized_diff: self.log_diff_maximized,
            theme: self.theme,
            callbacks,
        })
    }

    // ─── Overlays (Worktree Switcher, Context Menu, Confirmation Modal) ──────

    fn render_worktree_dropdown(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.worktree_menu_open {
            return None;
        }
        let theme = self.theme;
        let mut items = Vec::new();

        if self.worktrees.len() > 1 {
            let has_missing = self.worktrees.iter().any(|w| w.is_missing);
            let main_root = self
                .main_worktree()
                .map(|m| m.path.clone())
                .or_else(|| self.repo_root.clone());

            items.push(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child(format!("WORKTREES ({})", self.worktrees.len())),
                    )
                    .when(has_missing, |el| {
                        el.child(
                            div()
                                .id("wt-prune-btn")
                                .px(px(6.0))
                                .py(px(1.5))
                                .rounded(px(4.0))
                                .bg(theme.button_bg)
                                .border_1()
                                .border_color(theme.border_strong)
                                .hover(|s| s.bg(theme.button_hover))
                                .cursor_pointer()
                                .text_size(px(10.0))
                                .text_color(theme.text_secondary)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.prune_worktrees_async(cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("Prune Missing"),
                        )
                    })
                    .into_any_element(),
            );

            for (wi, wt) in self.worktrees.iter().enumerate() {
                let is_cur = self.repo_root.as_ref() == Some(&wt.path);
                let path = wt.path.clone();
                let label = wt.short_label();
                let path_str = shorten_home_path(&wt.path);
                let wt_for_rm = wt.clone();
                let main_for_rm = main_root.clone();

                let mut badges = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
                if wt.is_main {
                    badges = badges.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(theme.badge_branch_bg)
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.badge_branch_fg)
                            .child("Main"),
                    );
                }
                if wt.is_missing {
                    badges = badges.child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(gpui::rgba(0xd9434f24))
                            .text_size(px(10.0))
                            .text_color(theme.git_deleted)
                            .child("Missing"),
                    );
                } else {
                    if wt.dirty_count > 0 {
                        badges = badges.child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.git_modified.opacity(0.18))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.git_modified)
                                .child(format!("{} uncommitted", wt.dirty_count)),
                        );
                    }
                    if !wt.is_main && wt.ahead_of_main > 0 {
                        badges = badges.child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.border_focus.opacity(0.18))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.border_focus)
                                .child(format!(
                                    "{} commit{}",
                                    wt.ahead_of_main,
                                    if wt.ahead_of_main == 1 { "" } else { "s" }
                                )),
                        );
                    } else if !wt.is_main && wt.is_merged {
                        badges = badges.child(
                            div()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.git_added.opacity(0.18))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.git_added)
                                .child("Merged"),
                        );
                    }
                }

                let mut bottom_row = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.5))
                            .text_color(theme.text_muted)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(path_str),
                    );

                if !wt.is_main
                    && let Some(m_root) = main_for_rm
                {
                    bottom_row = bottom_row.child(
                        div()
                            .id(SharedString::from(format!("wt-drop-rm-{wi}")))
                            .w(px(20.0))
                            .h(px(20.0))
                            .flex_shrink_0()
                            .rounded(px(4.0))
                            .hover(|s| s.bg(gpui::rgba(0xd9434f28)))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.worktree_menu_open = false;
                                    let del_br = wt_for_rm.branch.is_some();
                                    this.confirm_modal = Some(ConfirmAction::RemoveWorktree {
                                        main_root: m_root.clone(),
                                        wt: wt_for_rm.clone(),
                                        delete_branch: del_br,
                                    });
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::TRASH)
                                    .size(px(11.0))
                                    .text_color(theme.text_muted),
                            ),
                    );
                }

                items.push(
                    div()
                        .id(SharedString::from(format!("wt-drop-{wi}")))
                        .mx(px(4.0))
                        .px(px(8.0))
                        .py(px(6.5))
                        .rounded(px(6.0))
                        .bg(if is_cur {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| {
                            s.bg(if is_cur {
                                theme.list_selected
                            } else {
                                theme.button_hover
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(3.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.worktree_menu_open = false;
                                if !wt_is_missing_path(&path) {
                                    this.open_repository_path(path.clone(), cx);
                                } else {
                                    this.status_banner = Some(StatusBanner {
                                        is_error: true,
                                        message: "Worktree directory is missing on disk — click Prune Missing to clean up.".to_string(),
                                    });
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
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
                                        .gap(px(5.0))
                                        .child(
                                            svg()
                                                .data(icons::BRANCH)
                                                .size(px(12.0))
                                                .flex_shrink_0()
                                                .text_color(if is_cur {
                                                    theme.border_focus
                                                } else {
                                                    theme.text_muted
                                                }),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.0))
                                                .font_weight(if is_cur {
                                                    FontWeight::SEMIBOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(theme.text_bright)
                                                .child(label),
                                        ),
                                )
                                .child(badges),
                        )
                        .child(bottom_row)
                        .into_any_element(),
                );
            }
        }

        let recent_list: Vec<&PathBuf> = self
            .recent_repos
            .iter()
            .filter(|t| !self.worktrees.iter().any(|w| &w.path == *t && self.worktrees.len() > 1))
            .take(6)
            .collect();
        if !recent_list.is_empty() {
            if !items.is_empty() {
                items.push(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border).into_any_element());
            }
            items.push(
                div()
                    .px(px(10.0))
                    .py(px(4.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child("RECENT REPOSITORIES")
                    .into_any_element(),
            );
            for (ri, tab) in recent_list.into_iter().enumerate() {
                let is_cur = self.repo_root.as_ref() == Some(tab);
                let path = tab.clone();
                let name = tab
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("repo")
                    .to_string();
                let short_p = shorten_home_path(tab);
                items.push(
                    div()
                        .id(SharedString::from(format!("recent-drop-{ri}")))
                        .mx(px(4.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .bg(if is_cur {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(theme.list_hover))
                        .cursor_pointer()
                        .flex()
                        .flex_col()
                        .gap(px(1.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.worktree_menu_open = false;
                                let req = Some(window.window_handle().window_id());
                                crate::open_or_focus_project(path.clone(), req, cx);
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_bright)
                                .child(name),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(theme.text_muted)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(short_p),
                        )
                        .into_any_element(),
                );
            }
        }

        if !items.is_empty() {
            items.push(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border).into_any_element());
        }
        items.push(
            div()
                .id("repo-drop-open-new")
                .mx(px(4.0))
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(5.0))
                .hover(|s| s.bg(theme.list_selected))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_between()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.prompt_open_repository(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            svg()
                                .data(icons::FOLDER_OPEN)
                                .size(px(13.5))
                                .text_color(theme.border_focus),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_bright)
                                .child("Open Repository…"),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(crate::ui_helpers::platform_shortcut("⌘O", "Ctrl+O")),
                )
                .into_any_element(),
        );

        let panel_left = if cfg!(target_os = "macos") { 76.0 } else { 12.0 };
        let panel = div()
            .id("repo-switcher-panel")
            .absolute()
            .top(px(metrics::TOP_BAR_HEIGHT + 2.0))
            .left(px(panel_left))
            .w(px(410.0))
            .max_h(px(520.0))
            .overflow_y_scroll()
            .track_scroll(&self.wt_dropdown_scroll)
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(items);

        Some(
            div()
                .id("repo-switcher-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.worktree_menu_open = false;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_branch_dropdown(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.branch_menu_open {
            return None;
        }
        let theme = self.theme;
        let query = self
            .branch_filter_input
            .read(cx)
            .text()
            .trim()
            .to_ascii_lowercase();
        let current_branch = self
            .repo_info
            .as_ref()
            .map(|i| i.branch.as_str())
            .unwrap_or("");

        let local_branches: Vec<&String> = self
            .branches
            .local
            .iter()
            .filter(|b| query.is_empty() || b.to_ascii_lowercase().contains(&query))
            .collect();
        let remote_branches: Vec<&String> = self
            .branches
            .remote
            .iter()
            .filter(|b| {
                !b.ends_with("/HEAD")
                    && (query.is_empty() || b.to_ascii_lowercase().contains(&query))
            })
            .collect();

        let mut list_items: Vec<AnyElement> = Vec::new();

        // Action row: + New Branch… (or inline input when active)
        if self.branch_new_mode {
            list_items.push(
                div()
                    .mx(px(6.0))
                    .my(px(4.0))
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .child(div().flex_1().child(self.branch_new_input.clone()))
                    .child(
                        div()
                            .id("branch-create-confirm")
                            .h(px(26.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme.button_primary)
                            .hover(|s| s.bg(theme.button_primary_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.submit_create_branch(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("Create"),
                    )
                    .into_any_element(),
            );
        } else {
            list_items.push(
                div()
                    .id("branch-new-trigger")
                    .mx(px(4.0))
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(5.0))
                    .hover(|s| s.bg(theme.button_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.branch_new_mode = true;
                            this.branch_new_input.update(cx, |i, cx| i.clear(cx));
                            let fh = this.branch_new_input.focus_handle(cx);
                            window.focus(&fh, cx);
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::ADD_VCS)
                            .size(px(13.0))
                            .text_color(theme.border_focus),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_bright)
                            .child("New Branch…"),
                    )
                    .into_any_element(),
            );
        }

        list_items.push(
            div()
                .h(px(1.0))
                .my(px(4.0))
                .mx(px(6.0))
                .bg(theme.border)
                .into_any_element(),
        );

        // Local branches
        if !local_branches.is_empty() {
            list_items.push(
                div()
                    .px(px(10.0))
                    .py(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(format!("LOCAL ({})", local_branches.len()))
                    .into_any_element(),
            );
            for (bi, br) in local_branches.into_iter().enumerate() {
                let is_cur = br.as_str() == current_branch;
                let branch_owned = br.clone();
                list_items.push(
                    div()
                        .id(SharedString::from(format!("branch-local-{bi}")))
                        .mx(px(4.0))
                        .px(px(8.0))
                        .py(px(5.5))
                        .rounded(px(5.0))
                        .bg(if is_cur {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| {
                            s.bg(if is_cur {
                                theme.list_selected
                            } else {
                                theme.button_hover
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if !is_cur {
                                    this.checkout_local_branch_async(branch_owned.clone(), cx);
                                } else {
                                    this.branch_menu_open = false;
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .min_w_0()
                                .child(
                                    svg()
                                        .data(icons::BRANCH)
                                        .size(px(12.5))
                                        .text_color(if is_cur {
                                            theme.border_focus
                                        } else {
                                            theme.text_muted
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if is_cur {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::NORMAL
                                        })
                                        .text_color(if is_cur {
                                            theme.text_bright
                                        } else {
                                            theme.text_primary
                                        })
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(br.clone()),
                                ),
                        )
                        .when(is_cur, |el| {
                            el.child(
                                div()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.border_focus)
                                    .child("HEAD"),
                            )
                        })
                        .into_any_element(),
                );
            }
        }

        // Remote branches
        if !remote_branches.is_empty() {
            list_items.push(
                div()
                    .h(px(1.0))
                    .my(px(4.0))
                    .mx(px(6.0))
                    .bg(theme.border)
                    .into_any_element(),
            );
            list_items.push(
                div()
                    .px(px(10.0))
                    .py(px(3.0))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text_muted)
                    .child(format!("REMOTE ({})", remote_branches.len()))
                    .into_any_element(),
            );
            for (ri, rbr) in remote_branches.into_iter().take(60).enumerate() {
                let remote_owned = rbr.clone();
                list_items.push(
                    div()
                        .id(SharedString::from(format!("branch-remote-{ri}")))
                        .mx(px(4.0))
                        .px(px(8.0))
                        .py(px(5.0))
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.button_hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.checkout_remote_branch_async(remote_owned.clone(), cx);
                                cx.stop_propagation();
                            }),
                        )
                        .child(
                            svg()
                                .data(icons::BRANCH)
                                .size(px(12.0))
                                .text_color(theme.badge_remote_fg),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_secondary)
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .child(rbr.clone()),
                        )
                        .into_any_element(),
                );
            }
        }

        let left_offset = if cfg!(target_os = "macos") { 172.0 } else { 112.0 };
        let panel = div()
            .id("branch-switcher-panel")
            .absolute()
            .top(px(metrics::TOP_BAR_HEIGHT + 2.0))
            .left(px(left_offset))
            .w(px(310.0))
            .max_h(px(420.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(6.0))
                    .pb(px(6.0))
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(div().flex_1().child(self.branch_filter_input.clone()))
                    .child(
                        icon_button(
                            "branch-menu-fetch",
                            icons::REFRESH,
                            false,
                            "Fetch All Remotes",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.run_remote_action("fetch", cx);
                                cx.stop_propagation();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .id("branch-switcher-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.branch_scroll)
                    .flex()
                    .flex_col()
                    .children(list_items),
            );

        Some(
            div()
                .id("branch-switcher-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.branch_menu_open = false;
                        this.branch_new_mode = false;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_stash_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.stash_dialog_open {
            return None;
        }
        let theme = self.theme;
        let (_count, scope_desc) = self.stash_scope_summary();

        Some(
            div()
                .id("stash-modal-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000077))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.stash_dialog_open = false;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(410.0))
                        .p(px(16.0))
                        .rounded(px(8.0))
                        .bg(theme.panel_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(12.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(theme.text_bright)
                                        .child("Stash Changes"),
                                )
                                .child(
                                    div()
                                        .px(px(7.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .bg(theme.badge_branch_bg)
                                        .text_size(px(11.0))
                                        .text_color(theme.badge_branch_fg)
                                        .child(scope_desc),
                                ),
                        )
                        .child(self.stash_message_input.clone())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("stash-modal-cancel")
                                        .h(px(27.0))
                                        .px(px(12.0))
                                        .rounded(px(5.0))
                                        .bg(theme.button_bg)
                                        .border_1()
                                        .border_color(theme.border_strong)
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.0))
                                        .text_color(theme.text_primary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.stash_dialog_open = false;
                                                cx.notify();
                                            }),
                                        )
                                        .child("Cancel"),
                                )
                                .child(
                                    div()
                                        .id("stash-modal-confirm")
                                        .h(px(27.0))
                                        .px(px(14.0))
                                        .rounded(px(5.0))
                                        .bg(theme.button_primary)
                                        .hover(|s| s.bg(theme.button_primary_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui::white())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.stash_dialog_open = false;
                                                this.stash_checked_or_all_async(cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child("Stash"),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    fn render_context_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let theme = self.theme;
        let is_unversioned = menu.file.status.is_unversioned();
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 234.0f32;
        let menu_h = 268.0f32;
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let clamped_x = raw_x.min((vw - menu_w - 8.0).max(8.0)).max(8.0);
        let clamped_y = raw_y
            .min((vh - menu_h - 8.0).max(metrics::TOP_BAR_HEIGHT + 4.0))
            .max(metrics::TOP_BAR_HEIGHT + 4.0);

        let rel_add = menu.repo_rel.clone();
        let root_add = menu.repo_root.clone();
        let path_add = menu.file.path.clone();
        let rel_rb = menu.repo_rel.clone();
        let root_rb = menu.repo_root.clone();
        let file_rb = menu.file.clone();
        let rel_del = menu.repo_rel.clone();
        let root_del = menu.repo_root.clone();
        let file_del = menu.file.clone();
        let root_stash = menu.repo_root.clone();
        let file_stash = menu.file.clone();
        let file_copy = menu.file.clone();
        let root_patch = menu.repo_root.clone();
        let file_patch = menu.file.clone();
        let rel_hist = menu.repo_rel.clone();
        let path_hist = menu.file.path.clone();
        let root_open = menu.repo_root.clone();
        let file_open = menu.file.clone();
        let root_reveal = menu.repo_root.clone();
        let file_reveal = menu.file.clone();

        let menu_item =
            |id: &'static str,
             icon: &'static [u8],
             label: String,
             shortcut: Option<&'static str>,
             accent_color: Option<gpui::Hsla>| {
                let fg = accent_color.unwrap_or(theme.text_primary);
                let icon_fg = accent_color.unwrap_or(theme.text_secondary);
                div()
                    .id(id)
                    .h(px(27.0))
                    .mx(px(4.0))
                    .px(px(8.0))
                    .rounded(px(4.5))
                    .hover(|s| s.bg(theme.list_selected))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .data(icon)
                                    .size(px(13.5))
                                    .flex_shrink_0()
                                    .text_color(icon_fg),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(fg)
                                    .child(label),
                            ),
                    )
                    .when_some(shortcut, |el, sc| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(sc),
                        )
                    })
            };

        let multi_items = self.selected_files_with_repos();
        let multi_count = multi_items.len();

        let mut panel = div()
            .id("file-context-menu-panel")
            .absolute()
            .left(px(clamped_x))
            .top(px(clamped_y))
            .w(px(menu_w))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());

        if multi_count > 1 {
            let untracked_batch: Vec<(String, PathBuf, String)> = multi_items
                .iter()
                .filter(|(_, _, f)| f.status.is_unversioned())
                .map(|(root, rel, f)| (rel.clone(), root.clone(), f.path.clone()))
                .collect();
            let tracked_batch: Vec<(String, PathBuf, ChangedFile)> = multi_items
                .iter()
                .filter(|(_, _, f)| !f.status.is_unversioned())
                .map(|(root, rel, f)| (rel.clone(), root.clone(), f.clone()))
                .collect();
            let delete_batch: Vec<(String, PathBuf, ChangedFile)> = multi_items
                .iter()
                .map(|(root, rel, f)| (rel.clone(), root.clone(), f.clone()))
                .collect();
            let stash_batch = multi_items.clone();
            let paths_joined = multi_items
                .iter()
                .map(|(_, _, f)| f.path.as_str())
                .collect::<Vec<_>>()
                .join("\n");

            if !untracked_batch.is_empty() {
                let n_add = untracked_batch.len();
                panel = panel.child(
                    menu_item(
                        "ctx-add-multi",
                        icons::ADD_VCS,
                        format!("Add {n_add} Files to Git"),
                        None,
                        Some(theme.git_added),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.add_multiple_files_to_git_async(untracked_batch.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ),
                );
            }
            if !tracked_batch.is_empty() {
                let n_rb = tracked_batch.len();
                panel = panel.child(
                    menu_item(
                        "ctx-rollback-multi",
                        icons::ROLLBACK,
                        format!("Rollback {n_rb} Files…"),
                        Some(crate::ui_helpers::platform_shortcut("⌘⌥Z", "Ctrl+Alt+Z")),
                        Some(theme.error_fg),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.confirm_modal = Some(ConfirmAction::RollbackFiles {
                                items: tracked_batch.clone(),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                );
            }
            panel = panel
                .child(
                    menu_item(
                        "ctx-delete-multi",
                        icons::TRASH,
                        format!("Delete {multi_count} Files…"),
                        None,
                        Some(theme.error_fg),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.confirm_modal = Some(ConfirmAction::DeleteFiles {
                                items: delete_batch.clone(),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    menu_item(
                        "ctx-stash-multi",
                        icons::STASH,
                        format!("Stash {multi_count} Files"),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.stash_selected_files_direct_async(stash_batch.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border))
                .child(
                    menu_item(
                        "ctx-copy-paths-multi",
                        icons::COPY,
                        format!("Copy {multi_count} Paths"),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(paths_joined.clone()));
                            this.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Copied {multi_count} file paths"),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                );
        } else {
            if is_unversioned {
                panel = panel.child(
                    menu_item(
                        "ctx-add-to-git",
                        icons::ADD_VCS,
                        "Add to Git".to_string(),
                        None,
                        Some(theme.git_added),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.add_file_to_git_async(
                                rel_add.clone(),
                                root_add.clone(),
                                path_add.clone(),
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
                );
            } else {
                panel = panel.child(
                    menu_item(
                        "ctx-rollback",
                        icons::ROLLBACK,
                        "Rollback…".to_string(),
                        Some(crate::ui_helpers::platform_shortcut("⌘⌥Z", "Ctrl+Alt+Z")),
                        Some(theme.error_fg),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.confirm_modal = Some(ConfirmAction::RollbackFile {
                                repo_rel: rel_rb.clone(),
                                repo_root: root_rb.clone(),
                                file: file_rb.clone(),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                );
            }

            panel = panel
                .child(
                    menu_item(
                        "ctx-delete",
                        icons::TRASH,
                        "Delete…".to_string(),
                        None,
                        Some(theme.error_fg),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.confirm_modal = Some(ConfirmAction::DeleteFile {
                                repo_rel: rel_del.clone(),
                                repo_root: root_del.clone(),
                                file: file_del.clone(),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    menu_item("ctx-stash-file", icons::STASH, "Stash File".to_string(), None, None)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.context_menu = None;
                                this.stash_single_file_async(
                                    root_stash.clone(),
                                    file_stash.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                )
                .child(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border))
                .child(
                    menu_item(
                        "ctx-copy-path",
                        icons::COPY,
                        "Copy Relative Path".to_string(),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(
                                file_copy.path.clone(),
                            ));
                            this.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Copied: {}", file_copy.path),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    menu_item(
                        "ctx-copy-patch",
                        icons::FILE_CODE,
                        "Copy as Patch".to_string(),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.copy_file_patch_async(root_patch.clone(), file_patch.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border))
                .child(
                    menu_item(
                        "ctx-file-history",
                        icons::HISTORY,
                        "Show File History".to_string(),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            this.show_file_history_in_log(rel_hist.clone(), path_hist.clone(), cx);
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    menu_item(
                        "ctx-open-external",
                        icons::EXTERNAL_OPEN,
                        format!(
                            "Open in {}",
                            self.active_editor_display_label(Some(root_open.as_path()))
                        ),
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            let rel = if file_open.status == FileStatus::Deleted {
                                file_open
                                    .old_path
                                    .clone()
                                    .unwrap_or_else(|| file_open.path.clone())
                            } else {
                                file_open.path.clone()
                            };
                            this.open_specific_file_in_ide_async(
                                root_open.clone(),
                                rel,
                                Some("HEAD".to_string()),
                                None,
                                None,
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
                )
                .child(
                    menu_item(
                        "ctx-reveal-finder",
                        icons::FOLDER,
                        if cfg!(target_os = "windows") {
                            "Reveal in Explorer".to_string()
                        } else {
                            "Reveal in Finder".to_string()
                        },
                        None,
                        None,
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.context_menu = None;
                            let full = root_reveal.join(&file_reveal.path);
                            cx.background_executor()
                                .spawn(async move {
                                    let _ = launch_macos_preview(&full, "reveal");
                                })
                                .detach();
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                );
        }

        // Full-window transparent click-outside backdrop guarantees instant dismissal on any outside click!
        Some(
            div()
                .id("file-context-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.context_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn dismiss_release_notes_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.release_notes_modal = None;
        let merged = pick_higher_version(
            self.last_seen_version.as_deref(),
            Some(crate::updater::CURRENT_VERSION),
        );
        if let Some(ref ver) = merged {
            persist_last_seen_version_monotonic(ver);
        }
        self.last_seen_version = merged;
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    // ─── Log Commit Context Menu & Action Modals ─────────────────────────────

    fn open_log_commit_modal(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        commit: CommitEntry,
        kind: LogCommitModalKind,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.log_commit_menu = None;
        self.log_ref_menu = None;
        self.log_file_menu = None;
        self.diff_line_menu = None;
        self.editor_picker_open = false;
        self.log_modal_primary_input.update(cx, |inp, cx| {
            inp.clear(cx);
            match &kind {
                LogCommitModalKind::NewBranch { .. } => {
                    inp.set_placeholder("e.g. feat/hotfix-login", cx);
                }
                LogCommitModalKind::RenameBranch { old_name } => {
                    inp.set_placeholder("New branch name…", cx);
                    inp.set_text(old_name.clone(), cx);
                }
                LogCommitModalKind::CreateTag => {
                    inp.set_placeholder("e.g. v1.0.0", cx);
                }
                LogCommitModalKind::Reset { .. } => {}
            }
        });
        self.log_modal_secondary_input
            .update(cx, |inp, cx| inp.clear(cx));
        let focus_primary = matches!(
            kind,
            LogCommitModalKind::NewBranch { .. }
                | LogCommitModalKind::RenameBranch { .. }
                | LogCommitModalKind::CreateTag
        );
        self.log_commit_modal = Some(LogCommitModal {
            repo_root,
            repo_rel,
            commit,
            kind,
            running: false,
            error: None,
        });
        if focus_primary {
            let fh = self.log_modal_primary_input.focus_handle(cx);
            window.focus(&fh, cx);
        }
        cx.notify();
    }

    fn synthetic_ref_commit_entry(ref_name: &str, subtitle: &str) -> CommitEntry {
        CommitEntry {
            hash: ref_name.to_string(),
            short_hash: ref_name.to_string(),
            parents: Vec::new(),
            author_name: String::new(),
            author_email: String::new(),
            timestamp: 0,
            relative_time: String::new(),
            subject: subtitle.to_string(),
            refs: Vec::new(),
            graph: jetdiff_git_core::GraphRow {
                lane: 0,
                lane_color: 0,
                pass_through_lanes: Vec::new(),
                outgoing_edges: Vec::new(),
                incoming_edges: Vec::new(),
                max_lanes: 1,
            },
        }
    }

    fn handle_log_commit_conflict_transition(
        &mut self,
        op_name: &str,
        target_label: &str,
        repo_root: PathBuf,
        repo_rel: &str,
        conflicts: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        self.merge_in_progress = true;
        self.merge_raw_diff_override = false;
        self.active_view = ActiveView::Commit;
        self.sidebar_tab = CommitSidebarTab::Changes;
        if self.changes_scope != ChangesScope::Working {
            self.changes_scope = ChangesScope::Working;
            self.changes_scope_user_pinned = true;
        }
        if let Some(first) = conflicts.first() {
            let key = make_file_key(repo_rel, first);
            self.selected_file_path = Some(key.clone());
            self.load_selected_merge_3way_async(
                repo_root,
                repo_rel.to_string(),
                key,
                first.clone(),
                cx,
            );
        }
        let n = conflicts.len();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!(
                "{op_name} of {target_label} has {n} conflict{} — resolve in 3-Way Merge",
                if n == 1 { "" } else { "s" }
            ),
        });
        self.refresh_status_fast_async(Some(repo_rel.to_string()), true, cx);
        self.load_log_async(cx);
    }

    fn reveal_new_head_commit_in_log(&mut self, cx: &mut Context<Self>) {
        // If Log was filtered to another branch/tag, show All Branches so the newly created HEAD commit is visible immediately!
        if let Some(sel_br) = self.log_selected_branch.as_deref()
            && self.branches.current.as_deref() != Some(sel_br)
        {
            self.log_selected_branch = None;
        }
        self.log_selected_indices = vec![0];
        self.log_last_clicked_idx = Some(0);
        self.log_scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.refresh_repo_async(true, cx);
        self.load_log_async(cx);
    }

    fn cherry_pick_log_commit_async(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        commit: CommitEntry,
        cx: &mut Context<Self>,
    ) {
        let hash = commit.hash.clone();
        let short = commit.short_hash.clone();
        let subject = commit.subject.clone();
        let root_for_conflict = repo_root.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Cherry-picking {short}…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { cherry_pick_commit(&repo_root, &hash) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(GitOpOutcome::Clean) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Cherry-picked {short} ({subject})"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.reveal_new_head_commit_in_log(cx);
                }
                Ok(GitOpOutcome::Conflicts(files)) => {
                    app.handle_log_commit_conflict_transition(
                        "Cherry-pick",
                        &short,
                        root_for_conflict,
                        &repo_rel,
                        files,
                        cx,
                    );
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Cherry-pick {short} failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn revert_log_commit_async(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        commit: CommitEntry,
        cx: &mut Context<Self>,
    ) {
        let hash = commit.hash.clone();
        let short = commit.short_hash.clone();
        let subject = commit.subject.clone();
        let root_for_conflict = repo_root.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Reverting {short}…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { revert_commit(&repo_root, &hash) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(GitOpOutcome::Clean) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Reverted {short} ({subject})"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.reveal_new_head_commit_in_log(cx);
                }
                Ok(GitOpOutcome::Conflicts(files)) => {
                    app.handle_log_commit_conflict_transition(
                        "Revert",
                        &short,
                        root_for_conflict,
                        &repo_rel,
                        files,
                        cx,
                    );
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Revert {short} failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn push_log_branch_async(&mut self, repo_root: PathBuf, branch: String, cx: &mut Context<Self>) {
        let display = branch.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Pushing branch '{display}'…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { push_branch(&repo_root, &branch) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(remote) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Pushed '{display}' to {remote}"),
                    });
                    app.refresh_repo_async(true, cx);
                    app.load_log_async(cx);
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Push '{display}' failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn push_log_tag_async(&mut self, repo_root: PathBuf, tag: String, cx: &mut Context<Self>) {
        let display = tag.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Pushing tag '{display}'…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { push_tag(&repo_root, &tag) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(remote) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Pushed tag '{display}' to {remote}"),
                    });
                    app.refresh_repo_async(true, cx);
                    app.load_log_async(cx);
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Push tag '{display}' failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn checkout_log_ref_async(
        &mut self,
        repo_root: PathBuf,
        kind: LogRefKind,
        name: String,
        cx: &mut Context<Self>,
    ) {
        let display = name.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Switching to '{display}'…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    match kind {
                        LogRefKind::Remote => checkout_remote_branch(&repo_root, &name),
                        _ => checkout_branch(&repo_root, &name).map(|()| name),
                    }
                })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(local_name) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Checked out '{local_name}'"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.refresh_repo_async(true, cx);
                    app.load_log_async(cx);
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Checkout '{display}' failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn merge_log_ref_async(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        target_ref: String,
        cx: &mut Context<Self>,
    ) {
        let display = target_ref.clone();
        let root_for_conflict = repo_root.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Merging '{display}'…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { merge_ref_into_head(&repo_root, &target_ref) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(GitOpOutcome::Clean) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Merged '{display}' into current branch"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.reveal_new_head_commit_in_log(cx);
                }
                Ok(GitOpOutcome::Conflicts(files)) => {
                    app.handle_log_commit_conflict_transition(
                        "Merge",
                        &display,
                        root_for_conflict,
                        &repo_rel,
                        files,
                        cx,
                    );
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Merge '{display}' failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn rebase_log_ref_async(
        &mut self,
        repo_root: PathBuf,
        repo_rel: String,
        onto_ref: String,
        cx: &mut Context<Self>,
    ) {
        let display = onto_ref.clone();
        let root_for_conflict = repo_root.clone();
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("Rebasing onto '{display}'…"),
        });
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { rebase_head_onto(&repo_root, &onto_ref) })
                .await;
            let _ = this.update(cx, |app, cx| match res {
                Ok(GitOpOutcome::Clean) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Rebased current branch onto '{display}'"),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(500));
                    app.reveal_new_head_commit_in_log(cx);
                }
                Ok(GitOpOutcome::Conflicts(files)) => {
                    app.handle_log_commit_conflict_transition(
                        "Rebase",
                        &display,
                        root_for_conflict,
                        &repo_rel,
                        files,
                        cx,
                    );
                }
                Err(err) => {
                    app.status_banner = Some(StatusBanner {
                        is_error: true,
                        message: format!("Rebase onto '{display}' failed: {err}"),
                    });
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn copy_log_commit_message_async(
        &mut self,
        repo_root: PathBuf,
        commit: CommitEntry,
        cx: &mut Context<Self>,
    ) {
        let hash = commit.hash.clone();
        let short = commit.short_hash.clone();
        let fallback = commit.subject.clone();
        cx.spawn(async move |this, cx| {
            let msg = cx
                .background_executor()
                .spawn(async move { full_commit_message(&repo_root, &hash) })
                .await
                .unwrap_or(fallback);
            let _ = this.update(cx, |app, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(msg));
                app.status_banner = Some(StatusBanner {
                    is_error: false,
                    message: format!("Copied commit message of {short}"),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_log_commit_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.log_commit_modal.as_mut() else {
            return;
        };
        if modal.running {
            return;
        }
        let repo_root = modal.repo_root.clone();
        let repo_rel = modal.repo_rel.clone();
        let hash = modal.commit.hash.clone();
        let short = modal.commit.short_hash.clone();
        let kind = modal.kind.clone();

        match kind {
            LogCommitModalKind::RenameBranch { old_name } => {
                let new_name = self
                    .log_modal_primary_input
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                if new_name.is_empty()
                    || new_name.starts_with('-')
                    || new_name.contains(char::is_whitespace)
                {
                    modal.error = Some("Enter a valid branch name without spaces.".to_string());
                    let fh = self.log_modal_primary_input.focus_handle(cx);
                    window.focus(&fh, cx);
                    cx.notify();
                    return;
                }
                if new_name == old_name {
                    self.log_commit_modal = None;
                    cx.notify();
                    return;
                }
                modal.running = true;
                modal.error = None;
                let old_disp = old_name.clone();
                let new_disp = new_name.clone();
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { rename_branch(&repo_root, &old_name, &new_name) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            if app.log_selected_branch.as_deref() == Some(old_disp.as_str()) {
                                app.log_selected_branch = Some(new_disp.clone());
                            }
                            app.log_commit_modal = None;
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Renamed branch '{old_disp}' → '{new_disp}'"),
                            });
                            app.suppress_watcher_until =
                                Some(std::time::Instant::now() + Duration::from_millis(500));
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            if let Some(m) = &mut app.log_commit_modal {
                                m.running = false;
                                m.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            LogCommitModalKind::Reset { mode } => {
                modal.running = true;
                modal.error = None;
                window.focus(&self.focus_handle, cx);
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move { reset_branch_to_commit(&repo_root, &hash, mode) })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            app.log_commit_modal = None;
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Reset ({}) to {short}", mode.label()),
                            });
                            app.suppress_watcher_until =
                                Some(std::time::Instant::now() + Duration::from_millis(500));
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            if let Some(m) = &mut app.log_commit_modal {
                                m.running = false;
                                m.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            LogCommitModalKind::NewBranch { checkout } => {
                let name = self.log_modal_primary_input.read(cx).text().trim().to_string();
                if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
                    modal.error = Some("Enter a valid branch name without spaces.".to_string());
                    let fh = self.log_modal_primary_input.focus_handle(cx);
                    window.focus(&fh, cx);
                    cx.notify();
                    return;
                }
                modal.running = true;
                modal.error = None;
                let branch_display = name.clone();
                let _ = repo_rel;
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            create_branch_at_commit(&repo_root, &name, &hash, checkout)
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            app.log_commit_modal = None;
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: if checkout {
                                    format!(
                                        "Created & switched to branch '{branch_display}' at {short}"
                                    )
                                } else {
                                    format!("Created branch '{branch_display}' at {short}")
                                },
                            });
                            app.suppress_watcher_until =
                                Some(std::time::Instant::now() + Duration::from_millis(500));
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            if let Some(m) = &mut app.log_commit_modal {
                                m.running = false;
                                m.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            LogCommitModalKind::CreateTag => {
                let tag_name = self.log_modal_primary_input.read(cx).text().trim().to_string();
                if tag_name.is_empty()
                    || tag_name.starts_with('-')
                    || tag_name.contains(char::is_whitespace)
                {
                    modal.error = Some("Enter a valid tag name without spaces.".to_string());
                    let fh = self.log_modal_primary_input.focus_handle(cx);
                    window.focus(&fh, cx);
                    cx.notify();
                    return;
                }
                let tag_msg = self
                    .log_modal_secondary_input
                    .read(cx)
                    .text()
                    .trim()
                    .to_string();
                modal.running = true;
                modal.error = None;
                let tag_display = tag_name.clone();
                cx.notify();
                cx.spawn(async move |this, cx| {
                    let res = cx
                        .background_executor()
                        .spawn(async move {
                            let msg_opt = (!tag_msg.is_empty()).then_some(tag_msg.as_str());
                            create_tag_at_commit(&repo_root, &tag_name, &hash, msg_opt)
                        })
                        .await;
                    let _ = this.update(cx, |app, cx| match res {
                        Ok(()) => {
                            app.log_commit_modal = None;
                            app.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Created tag '{tag_display}' on {short}"),
                            });
                            app.suppress_watcher_until =
                                Some(std::time::Instant::now() + Duration::from_millis(500));
                            app.refresh_repo_async(true, cx);
                            app.load_log_async(cx);
                        }
                        Err(err) => {
                            if let Some(m) = &mut app.log_commit_modal {
                                m.running = false;
                                m.error = Some(err.to_string());
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
    }

    fn render_log_commit_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.log_commit_menu.as_ref()?;
        let theme = self.theme;
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 248.0f32;
        let menu_h = 266.0f32;
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let clamped_x = raw_x.min((vw - menu_w - 8.0).max(8.0)).max(8.0);
        let clamped_y = raw_y
            .min((vh - menu_h - 8.0).max(metrics::TOP_BAR_HEIGHT + 4.0))
            .max(metrics::TOP_BAR_HEIGHT + 4.0);

        let menu_item =
            |id: &'static str,
             icon: &'static [u8],
             label: &'static str,
             accent_color: Option<gpui::Hsla>| {
                let fg = accent_color.unwrap_or(theme.text_primary);
                let icon_fg = accent_color.unwrap_or(theme.text_secondary);
                div()
                    .id(id)
                    .h(px(27.0))
                    .mx(px(4.0))
                    .px(px(8.0))
                    .rounded(px(4.5))
                    .hover(|s| s.bg(theme.list_selected))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg()
                            .data(icon)
                            .size(px(13.5))
                            .flex_shrink_0()
                            .text_color(icon_fg),
                    )
                    .child(div().text_size(px(12.5)).text_color(fg).child(label))
            };

        let sep = || {
            div()
                .h(px(1.0))
                .mx(px(8.0))
                .my(px(3.5))
                .bg(theme.border)
        };

        let rr_cp = menu.repo_root.clone();
        let rel_cp = menu.repo_rel.clone();
        let c_cp = menu.commit.clone();

        let rr_rev = menu.repo_root.clone();
        let rel_rev = menu.repo_rel.clone();
        let c_rev = menu.commit.clone();

        let rr_rst = menu.repo_root.clone();
        let rel_rst = menu.repo_rel.clone();
        let c_rst = menu.commit.clone();

        let rr_br = menu.repo_root.clone();
        let rel_br = menu.repo_rel.clone();
        let c_br = menu.commit.clone();

        let rr_tag = menu.repo_root.clone();
        let rel_tag = menu.repo_rel.clone();
        let c_tag = menu.commit.clone();

        let hash_copy = menu.commit.hash.clone();
        let short_copy = menu.commit.short_hash.clone();
        let rr_msg = menu.repo_root.clone();
        let c_msg = menu.commit.clone();

        let panel = div()
            .id("log-commit-context-menu-panel")
            .absolute()
            .left(px(clamped_x))
            .top(px(clamped_y))
            .w(px(menu_w))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            // Compact target commit header
            .child(
                div()
                    .px(px(10.0))
                    .py(px(4.5))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.5))
                            .py(px(0.5))
                            .rounded(px(3.5))
                            .bg(theme.badge_branch_bg)
                            .font(crate::ui_helpers::code_font(
                                FontWeight::MEDIUM,
                                gpui::FontStyle::Normal,
                            ))
                            .text_size(px(10.5))
                            .text_color(theme.badge_branch_fg)
                            .child(menu.commit.short_hash.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(menu.commit.subject.clone()),
                    ),
            )
            .child(sep())
            .child(
                menu_item("log-ctx-cherry-pick", icons::CHERRY_PICK, "Cherry-Pick", None)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.log_commit_menu = None;
                            this.cherry_pick_log_commit_async(
                                rr_cp.clone(),
                                rel_cp.clone(),
                                c_cp.clone(),
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                menu_item("log-ctx-revert", icons::ROLLBACK, "Revert Commit", None)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.log_commit_menu = None;
                            this.revert_log_commit_async(
                                rr_rev.clone(),
                                rel_rev.clone(),
                                c_rev.clone(),
                                cx,
                            );
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                menu_item(
                    "log-ctx-reset",
                    icons::HISTORY,
                    "Reset Current Branch to Here…",
                    Some(theme.git_conflict),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_log_commit_modal(
                            rr_rst.clone(),
                            rel_rst.clone(),
                            c_rst.clone(),
                            LogCommitModalKind::Reset {
                                mode: GitResetMode::Mixed,
                            },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ),
            )
            .child(sep())
            .child(
                menu_item(
                    "log-ctx-new-branch",
                    icons::BRANCH,
                    "New Branch from Commit…",
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_log_commit_modal(
                            rr_br.clone(),
                            rel_br.clone(),
                            c_br.clone(),
                            LogCommitModalKind::NewBranch { checkout: true },
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ),
            )
            .child(
                menu_item("log-ctx-create-tag", icons::TAG, "Create Tag…", None).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.open_log_commit_modal(
                            rr_tag.clone(),
                            rel_tag.clone(),
                            c_tag.clone(),
                            LogCommitModalKind::CreateTag,
                            window,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ),
            )
            .child(sep())
            .child(
                menu_item("log-ctx-copy-hash", icons::COPY, "Copy Commit Hash", None)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.log_commit_menu = None;
                            cx.write_to_clipboard(ClipboardItem::new_string(hash_copy.clone()));
                            this.status_banner = Some(StatusBanner {
                                is_error: false,
                                message: format!("Copied commit hash {short_copy}"),
                            });
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
            )
            .child(
                menu_item(
                    "log-ctx-copy-msg",
                    icons::COMMENT,
                    "Copy Commit Message",
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.log_commit_menu = None;
                        this.copy_log_commit_message_async(rr_msg.clone(), c_msg.clone(), cx);
                        cx.stop_propagation();
                    }),
                ),
            );

        Some(
            div()
                .id("log-commit-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.log_commit_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.log_commit_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_log_ref_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.log_ref_menu.as_ref()?;
        let theme = self.theme;
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 248.0f32;
        let menu_h = match menu.kind {
            LogRefKind::Local => 270.0f32,
            LogRefKind::Remote => 210.0f32,
            LogRefKind::Tag => 215.0f32,
        };
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let clamped_x = raw_x.min((vw - menu_w - 8.0).max(8.0)).max(8.0);
        let clamped_y = raw_y
            .min((vh - menu_h - 8.0).max(metrics::TOP_BAR_HEIGHT + 4.0))
            .max(metrics::TOP_BAR_HEIGHT + 4.0);

        let menu_item =
            |id: &'static str,
             icon: &'static [u8],
             label: String,
             accent_color: Option<gpui::Hsla>| {
                let fg = accent_color.unwrap_or(theme.text_primary);
                let icon_fg = accent_color.unwrap_or(theme.text_secondary);
                div()
                    .id(id)
                    .h(px(27.0))
                    .mx(px(4.0))
                    .px(px(8.0))
                    .rounded(px(4.5))
                    .hover(|s| s.bg(theme.list_selected))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .overflow_hidden()
                    .child(
                        svg()
                            .data(icon)
                            .size(px(13.5))
                            .flex_shrink_0()
                            .text_color(icon_fg),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.5))
                            .text_color(fg)
                            .child(label),
                    )
            };

        let sep = || {
            div()
                .h(px(1.0))
                .mx(px(8.0))
                .my(px(3.5))
                .bg(theme.border)
        };

        let (kind_tag, badge_bg, badge_fg) = match menu.kind {
            LogRefKind::Local => ("LOCAL", theme.badge_branch_bg, theme.badge_branch_fg),
            LogRefKind::Remote => ("REMOTE", theme.badge_remote_bg, theme.badge_remote_fg),
            LogRefKind::Tag => ("TAG", theme.badge_tag_bg, theme.badge_tag_fg),
        };

        let mut panel = div()
            .id("log-ref-context-menu-panel")
            .absolute()
            .left(px(clamped_x))
            .top(px(clamped_y))
            .w(px(menu_w))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(10.0))
                    .py(px(4.5))
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(4.5))
                            .py(px(0.5))
                            .rounded(px(3.5))
                            .bg(badge_bg)
                            .text_size(px(9.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(badge_fg)
                            .child(kind_tag),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_bright)
                            .child(menu.name.clone()),
                    ),
            )
            .child(sep());

        let cur_br = menu
            .current_branch
            .clone()
            .unwrap_or_else(|| "HEAD".to_string());
        let root = menu.repo_root.clone();
        let rel = menu.repo_rel.clone();
        let name = menu.name.clone();

        match menu.kind {
            LogRefKind::Local => {
                if !menu.is_head {
                    let r_co = root.clone();
                    let n_co = name.clone();
                    panel = panel.child(
                        menu_item("log-ref-checkout", icons::CHECK, "Checkout".to_string(), None)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.log_ref_menu = None;
                                    this.checkout_log_ref_async(
                                        r_co.clone(),
                                        LogRefKind::Local,
                                        n_co.clone(),
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }),
                            ),
                    );
                    let r_m = root.clone();
                    let rel_m = rel.clone();
                    let n_m = name.clone();
                    panel = panel.child(
                        menu_item(
                            "log-ref-merge",
                            icons::BRANCH,
                            format!("Merge into '{cur_br}'"),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.merge_log_ref_async(
                                    r_m.clone(),
                                    rel_m.clone(),
                                    n_m.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    );
                    let r_rb = root.clone();
                    let rel_rb = rel.clone();
                    let n_rb = name.clone();
                    panel = panel.child(
                        menu_item(
                            "log-ref-rebase",
                            icons::GIT_GRAPH,
                            format!("Rebase '{cur_br}' onto"),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.rebase_log_ref_async(
                                    r_rb.clone(),
                                    rel_rb.clone(),
                                    n_rb.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    );
                }

                let r_push = root.clone();
                let n_push = name.clone();
                panel = panel
                    .child(
                        menu_item(
                            "log-ref-push",
                            icons::PUSH,
                            "Push to Remote".to_string(),
                            Some(theme.border_focus),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.push_log_branch_async(r_push.clone(), n_push.clone(), cx);
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(sep());

                let r_nb = root.clone();
                let rel_nb = rel.clone();
                let n_nb = name.clone();
                let r_rn = root.clone();
                let rel_rn = rel.clone();
                let n_rn = name.clone();
                panel = panel
                    .child(
                        menu_item(
                            "log-ref-new-branch",
                            icons::ADD_VCS,
                            "New Branch from Here…".to_string(),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                let c = Self::synthetic_ref_commit_entry(
                                    &n_nb,
                                    "Create branch from local branch",
                                );
                                this.open_log_commit_modal(
                                    r_nb.clone(),
                                    rel_nb.clone(),
                                    c,
                                    LogCommitModalKind::NewBranch { checkout: true },
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        menu_item("log-ref-rename", icons::EDIT, "Rename…".to_string(), None)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    let c = Self::synthetic_ref_commit_entry(
                                        &n_rn,
                                        "Rename local branch",
                                    );
                                    this.open_log_commit_modal(
                                        r_rn.clone(),
                                        rel_rn.clone(),
                                        c,
                                        LogCommitModalKind::RenameBranch {
                                            old_name: n_rn.clone(),
                                        },
                                        window,
                                        cx,
                                    );
                                    cx.stop_propagation();
                                }),
                            ),
                    );

                if !menu.is_head {
                    let r_del = root.clone();
                    let n_del = name.clone();
                    panel = panel.child(
                        menu_item(
                            "log-ref-delete",
                            icons::TRASH,
                            "Delete Branch".to_string(),
                            Some(theme.git_conflict),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.confirm_modal = Some(ConfirmAction::DeleteLocalBranch {
                                    repo_root: r_del.clone(),
                                    branch: n_del.clone(),
                                    force: false,
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    );
                }
            }
            LogRefKind::Remote => {
                let r_co = root.clone();
                let n_co = name.clone();
                let r_m = root.clone();
                let rel_m = rel.clone();
                let n_m = name.clone();
                let r_rb = root.clone();
                let rel_rb = rel.clone();
                let n_rb = name.clone();
                let r_del = root.clone();
                let n_del = name.clone();
                panel = panel
                    .child(
                        menu_item(
                            "log-ref-checkout-remote",
                            icons::CHECK,
                            "Checkout".to_string(),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.checkout_log_ref_async(
                                    r_co.clone(),
                                    LogRefKind::Remote,
                                    n_co.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        menu_item(
                            "log-ref-merge-remote",
                            icons::BRANCH,
                            format!("Merge into '{cur_br}'"),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.merge_log_ref_async(
                                    r_m.clone(),
                                    rel_m.clone(),
                                    n_m.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        menu_item(
                            "log-ref-rebase-remote",
                            icons::GIT_GRAPH,
                            format!("Rebase '{cur_br}' onto"),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.rebase_log_ref_async(
                                    r_rb.clone(),
                                    rel_rb.clone(),
                                    n_rb.clone(),
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(sep())
                    .child(
                        menu_item(
                            "log-ref-delete-remote",
                            icons::TRASH,
                            "Delete Remote Branch".to_string(),
                            Some(theme.git_conflict),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.confirm_modal = Some(ConfirmAction::DeleteRemoteBranch {
                                    repo_root: r_del.clone(),
                                    remote_branch: n_del.clone(),
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    );
            }
            LogRefKind::Tag => {
                let r_push = root.clone();
                let n_push = name.clone();
                let r_nb = root.clone();
                let rel_nb = rel.clone();
                let n_nb = name.clone();
                let r_dl = root.clone();
                let n_dl = name.clone();
                let r_dr = root.clone();
                let n_dr = name.clone();
                panel = panel
                    .child(
                        menu_item(
                            "log-ref-push-tag",
                            icons::PUSH,
                            "Push Tag to Remote".to_string(),
                            Some(theme.border_focus),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.push_log_tag_async(r_push.clone(), n_push.clone(), cx);
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        menu_item(
                            "log-ref-branch-from-tag",
                            icons::BRANCH,
                            "New Branch from Tag…".to_string(),
                            None,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                let c =
                                    Self::synthetic_ref_commit_entry(&n_nb, "Create branch from tag");
                                this.open_log_commit_modal(
                                    r_nb.clone(),
                                    rel_nb.clone(),
                                    c,
                                    LogCommitModalKind::NewBranch { checkout: true },
                                    window,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(sep())
                    .child(
                        menu_item(
                            "log-ref-del-local-tag",
                            icons::TRASH,
                            "Delete Local Tag".to_string(),
                            Some(theme.git_conflict),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.confirm_modal = Some(ConfirmAction::DeleteLocalTag {
                                    repo_root: r_dl.clone(),
                                    tag: n_dl.clone(),
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        menu_item(
                            "log-ref-del-remote-tag",
                            icons::TRASH,
                            "Delete Remote Tag".to_string(),
                            Some(theme.git_conflict),
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.log_ref_menu = None;
                                this.confirm_modal = Some(ConfirmAction::DeleteRemoteTag {
                                    repo_root: r_dr.clone(),
                                    tag: n_dr.clone(),
                                });
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        ),
                    );
            }
        }

        let n_copy = name;
        panel = panel.child(sep()).child(
            menu_item("log-ref-copy-name", icons::COPY, "Copy Name".to_string(), None)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.log_ref_menu = None;
                        cx.write_to_clipboard(ClipboardItem::new_string(n_copy.clone()));
                        this.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Copied '{n_copy}'"),
                        });
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ),
        );

        Some(
            div()
                .id("log-ref-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.log_ref_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.log_ref_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_log_file_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.log_file_menu.as_ref()?;
        let theme = self.theme;
        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 240.0f32;
        let menu_h = 142.0f32;
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let clamped_x = raw_x.min((vw - menu_w - 8.0).max(8.0)).max(8.0);
        let clamped_y = raw_y
            .min((vh - menu_h - 8.0).max(metrics::TOP_BAR_HEIGHT + 4.0))
            .max(metrics::TOP_BAR_HEIGHT + 4.0);

        let menu_item =
            |id: &'static str, icon: &'static [u8], label: String, accent: Option<gpui::Hsla>| {
                let fg = accent.unwrap_or(theme.text_primary);
                let icon_fg = accent.unwrap_or(theme.text_secondary);
                div()
                    .id(id)
                    .h(px(27.0))
                    .mx(px(4.0))
                    .px(px(8.0))
                    .rounded(px(4.5))
                    .hover(|s| s.bg(theme.list_selected))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        svg()
                            .data(icon)
                            .size(px(13.5))
                            .flex_shrink_0()
                            .text_color(icon_fg),
                    )
                    .child(div().text_size(px(12.5)).text_color(fg).child(label))
            };

        let root_open = menu.repo_root.clone();
        let path_open = menu.file.path.clone();
        let hash_open = menu.commit_hash.clone();
        let ide_label = self.active_editor_display_label(Some(menu.repo_root.as_path()));
        let rel_h = menu.repo_rel.clone();
        let path_h = menu.file.path.clone();
        let root_r = menu.repo_root.clone();
        let rel_r = menu.repo_rel.clone();
        let hash_r = menu.commit_hash.clone();
        let short_r = menu.commit_short.clone();
        let path_r = menu.file.path.clone();
        let path_c = menu.file.path.clone();
        let is_deleted = menu.file.status == FileStatus::Deleted;

        let mut panel = div()
            .id("log-file-context-menu-panel")
            .absolute()
            .left(px(clamped_x))
            .top(px(clamped_y))
            .w(px(menu_w))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                menu_item(
                    "log-file-ctx-open-ide",
                    icons::EXTERNAL_OPEN,
                    format!("Open in {ide_label}"),
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.log_file_menu = None;
                        this.open_specific_file_in_ide_async(
                            root_open.clone(),
                            path_open.clone(),
                            Some(hash_open.clone()),
                            None,
                            None,
                            cx,
                        );
                        cx.stop_propagation();
                    }),
                ),
            )
            .child(
                menu_item(
                    "log-file-ctx-history",
                    icons::HISTORY,
                    "Show File History".to_string(),
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.log_file_menu = None;
                        this.show_file_history_in_log(rel_h.clone(), path_h.clone(), cx);
                        cx.stop_propagation();
                    }),
                ),
            );

        if !is_deleted {
            panel = panel.child(
                menu_item(
                    "log-file-ctx-restore",
                    icons::ROLLBACK,
                    format!("Restore from {}", short_r),
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.log_file_menu = None;
                        this.confirm_modal = Some(ConfirmAction::RestoreFileFromCommit {
                            repo_root: root_r.clone(),
                            repo_rel: rel_r.clone(),
                            hash: hash_r.clone(),
                            short_hash: short_r.clone(),
                            path: path_r.clone(),
                        });
                        cx.notify();
                        cx.stop_propagation();
                    }),
                ),
            );
        }

        panel = panel.child(
            menu_item(
                "log-file-ctx-copy",
                icons::COPY,
                "Copy File Path".to_string(),
                None,
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    this.log_file_menu = None;
                    cx.write_to_clipboard(ClipboardItem::new_string(path_c.clone()));
                    this.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format!("Copied {path_c}"),
                    });
                    cx.notify();
                    cx.stop_propagation();
                }),
            ),
        );

        Some(
            div()
                .id("log-file-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.log_file_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.log_file_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_editor_picker_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.editor_picker_open {
            return None;
        }
        let theme = self.theme;
        let current_repo_root = match self.active_view {
            ActiveView::Commit => self
                .selected_file_and_repo()
                .map(|(r, _, _)| r)
                .or_else(|| self.repo_root.clone()),
            ActiveView::Log => self
                .active_log_repo_root()
                .or_else(|| self.repo_root.clone()),
        };
        let auto_resolved = resolve_preferred_editor_for_kind(
            ExternalEditorId::Auto,
            &self.detected_editors,
            self.project_kind_for_repo(current_repo_root.as_deref()),
        )
        .map(|e| e.id.display_name())
        .unwrap_or("System Default");

        let picker_row = |id: SharedString,
                          label: String,
                          subtitle: Option<String>,
                          selected: bool,
                          editor_id: ExternalEditorId,
                          cx: &mut Context<Self>| {
            div()
                .id(id)
                .h(px(28.0))
                .mx(px(4.0))
                .px(px(8.0))
                .rounded(px(4.5))
                .hover(|s| s.bg(theme.list_selected))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.select_preferred_editor(editor_id, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    div()
                        .w(px(14.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(selected, |d| {
                            d.child(
                                svg()
                                    .data(icons::CHECK)
                                    .size(px(12.5))
                                    .text_color(theme.border_focus),
                            )
                        }),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(if selected {
                            theme.text_primary
                        } else {
                            theme.text_secondary
                        })
                        .truncate()
                        .child(label),
                )
                .when_some(subtitle, |d, sub| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .flex_shrink_0()
                            .child(sub),
                    )
                })
        };

        let mut panel = div()
            .id("editor-picker-panel")
            .absolute()
            .top(px(metrics::TOP_BAR_HEIGHT + metrics::SUB_TOOLBAR_HEIGHT + 6.0))
            .right(px(12.0))
            .w(px(244.0))
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(12.0))
                    .py(px(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child("EXTERNAL EDITOR"),
                    )
                    .child(
                        div()
                            .px(px(5.0))
                            .py(px(1.0))
                            .rounded(px(3.5))
                            .bg(theme.panel_bg)
                            .border_1()
                            .border_color(theme.border)
                            .text_size(px(10.0))
                            .text_color(theme.text_muted)
                            .child("F4"),
                    ),
            )
            .child(picker_row(
                SharedString::from("editor-opt-auto"),
                "Auto".to_string(),
                Some(auto_resolved.to_string()),
                self.preferred_editor == ExternalEditorId::Auto,
                ExternalEditorId::Auto,
                cx,
            ))
            .child(div().h(px(1.0)).my(px(4.0)).mx(px(8.0)).bg(theme.border));

        if self.detected_editors.is_empty() {
            panel = panel.child(
                div()
                    .px(px(12.0))
                    .py(px(6.0))
                    .text_size(px(11.5))
                    .text_color(theme.text_muted)
                    .child("No supported IDEs detected"),
            );
        } else {
            for ed in &self.detected_editors {
                let id = ed.id;
                panel = panel.child(picker_row(
                    SharedString::from(format!("editor-opt-{}", id.config_key())),
                    id.display_name().to_string(),
                    None,
                    self.preferred_editor == id,
                    id,
                    cx,
                ));
            }
        }

        panel = panel
            .child(div().h(px(1.0)).my(px(4.0)).mx(px(8.0)).bg(theme.border))
            .child(picker_row(
                SharedString::from("editor-opt-system"),
                ExternalEditorId::SystemDefault.display_name().to_string(),
                None,
                self.preferred_editor == ExternalEditorId::SystemDefault,
                ExternalEditorId::SystemDefault,
                cx,
            ));

        Some(
            div()
                .id("editor-picker-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.editor_picker_open = false;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.editor_picker_open = false;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_diff_line_menu(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.diff_line_menu.as_ref()?;
        let theme = self.theme;
        let line = menu.line;
        let is_commit_view = menu.is_commit_view;
        let has_sel = self.has_active_code_selection();

        let current_repo_root = match self.active_view {
            ActiveView::Commit => self
                .selected_file_and_repo()
                .map(|(r, _, _)| r)
                .or_else(|| self.repo_root.clone()),
            ActiveView::Log => self
                .active_log_repo_root()
                .or_else(|| self.repo_root.clone()),
        };
        let ide_label = self.active_editor_display_label(current_repo_root.as_deref());

        let vp = window.viewport_size();
        let vw: f32 = vp.width.into();
        let vh: f32 = vp.height.into();
        let menu_w = 248.0f32;
        let item_count = 1 + usize::from(is_commit_view) + usize::from(has_sel);
        let menu_h = (item_count as f32) * 28.0 + 18.0;
        let raw_x: f32 = menu.position.x.into();
        let raw_y: f32 = menu.position.y.into();
        let clamped_x = raw_x.min((vw - menu_w - 8.0).max(8.0)).max(8.0);
        let clamped_y = raw_y
            .min((vh - menu_h - 8.0).max(metrics::TOP_BAR_HEIGHT + 4.0))
            .max(metrics::TOP_BAR_HEIGHT + 4.0);

        let menu_item = |id: &'static str,
                         icon: &'static [u8],
                         label: String,
                         shortcut: Option<&'static str>| {
            div()
                .id(id)
                .h(px(27.0))
                .mx(px(4.0))
                .px(px(8.0))
                .rounded(px(4.5))
                .hover(|s| s.bg(theme.list_selected))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    svg()
                        .data(icon)
                        .size(px(13.5))
                        .flex_shrink_0()
                        .text_color(theme.text_secondary),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(px(12.5))
                        .text_color(theme.text_primary)
                        .truncate()
                        .child(label),
                )
                .when_some(shortcut, |d, sc| {
                    d.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .flex_shrink_0()
                            .child(sc),
                    )
                })
        };

        let mut panel = div()
            .id("diff-line-context-menu-panel")
            .absolute()
            .left(px(clamped_x))
            .top(px(clamped_y))
            .w(px(menu_w))
            .py(px(4.0))
            .rounded(px(7.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .child(
                menu_item(
                    "diff-line-ctx-open-ide",
                    icons::EXTERNAL_OPEN,
                    format!("Open in {ide_label} (Line {line})"),
                    Some("F4"),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.diff_line_menu = None;
                        this.open_current_file_in_ide_async(Some(line), None, cx);
                        cx.stop_propagation();
                    }),
                ),
            );

        if is_commit_view {
            panel = panel.child(
                menu_item(
                    "diff-line-ctx-review-note",
                    icons::COMMENT_ADD,
                    format!("Add AI Review Note (Line {line})"),
                    None,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.diff_line_menu = None;
                        this.open_review_draft_for_line(line, window, cx);
                        cx.stop_propagation();
                    }),
                ),
            );
        }

        if has_sel {
            panel = panel
                .child(div().h(px(1.0)).my(px(4.0)).mx(px(6.0)).bg(theme.border))
                .child(
                    menu_item(
                        "diff-line-ctx-copy",
                        icons::COPY,
                        "Copy".to_string(),
                        Some(if cfg!(target_os = "macos") {
                            "⌘C"
                        } else {
                            "Ctrl+C"
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.diff_line_menu = None;
                            if let Some(ed) = &this.code_editor
                                && ed.has_selection()
                            {
                                let txt = ed.selected_text();
                                if !txt.is_empty() {
                                    cx.write_to_clipboard(ClipboardItem::new_string(txt));
                                }
                            } else {
                                this.copy_readonly_selection(cx);
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    ),
                );
        }

        Some(
            div()
                .id("diff-line-menu-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.diff_line_menu = None;
                        cx.notify();
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, _, _, cx| {
                        this.diff_line_menu = None;
                        cx.notify();
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_log_commit_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.log_commit_modal.as_ref()?;
        let theme = self.theme;
        let running = modal.running;
        let (title, submit_label, is_danger) = match &modal.kind {
            LogCommitModalKind::Reset { mode } => (
                "Reset Current Branch",
                if running {
                    "Resetting…"
                } else {
                    match mode {
                        GitResetMode::Soft => "Reset (Soft)",
                        GitResetMode::Mixed => "Reset (Mixed)",
                        GitResetMode::Hard => "Reset (Hard)",
                    }
                },
                *mode == GitResetMode::Hard,
            ),
            LogCommitModalKind::NewBranch { .. } => (
                "New Branch",
                if running { "Creating…" } else { "Create Branch" },
                false,
            ),
            LogCommitModalKind::RenameBranch { .. } => (
                "Rename Branch",
                if running { "Renaming…" } else { "Rename" },
                false,
            ),
            LogCommitModalKind::CreateTag => (
                "Create Tag",
                if running { "Creating…" } else { "Create Tag" },
                false,
            ),
        };

        let commit_summary = div()
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .rounded(px(6.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(8.0))
            .overflow_hidden()
            .child(
                div()
                    .flex_shrink_0()
                    .px(px(5.5))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(theme.badge_branch_bg)
                    .font(crate::ui_helpers::code_font(
                        FontWeight::SEMIBOLD,
                        gpui::FontStyle::Normal,
                    ))
                    .text_size(px(11.0))
                    .text_color(theme.badge_branch_fg)
                    .child(modal.commit.short_hash.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(12.0))
                    .text_color(theme.text_primary)
                    .child(modal.commit.subject.clone()),
            );

        let body_el: AnyElement = match &modal.kind {
            LogCommitModalKind::Reset { mode } => {
                let mode = *mode;
                let option_card = |id: &'static str,
                                   target: GitResetMode,
                                   name: &'static str,
                                   desc: &'static str,
                                   danger: bool| {
                    let active = mode == target;
                    let border_col = if active {
                        if danger {
                            theme.git_conflict
                        } else {
                            theme.border_focus
                        }
                    } else {
                        theme.border
                    };
                    let bg_col = if active {
                        if danger {
                            theme.git_conflict.opacity(0.14)
                        } else {
                            theme.border_focus.opacity(0.12)
                        }
                    } else {
                        theme.panel_bg
                    };
                    div()
                        .id(id)
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(6.5))
                        .bg(bg_col)
                        .border_1()
                        .border_color(border_col)
                        .hover(|s| {
                            if active {
                                s.bg(bg_col)
                            } else {
                                s.bg(theme.list_hover)
                            }
                        })
                        .cursor_pointer()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                if let Some(m) = &mut this.log_commit_modal
                                    && !m.running
                                {
                                    m.kind = LogCommitModalKind::Reset { mode: target };
                                    m.error = None;
                                    cx.notify();
                                }
                            }),
                        )
                        .child(
                            div()
                                .mt(px(3.0))
                                .w(px(12.0))
                                .h(px(12.0))
                                .rounded_full()
                                .border_1()
                                .border_color(if active {
                                    border_col
                                } else {
                                    theme.text_muted
                                })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(active, |el| {
                                    el.child(
                                        div()
                                            .w(px(6.0))
                                            .h(px(6.0))
                                            .rounded_full()
                                            .bg(border_col),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .text_size(px(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if danger && active {
                                                    theme.git_conflict
                                                } else {
                                                    theme.text_bright
                                                })
                                                .child(name),
                                        )
                                        .when(danger, |el| {
                                            el.child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(0.5))
                                                    .rounded(px(4.0))
                                                    .bg(theme.git_conflict.opacity(0.18))
                                                    .text_size(px(10.0))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(theme.git_conflict)
                                                    .child("Destructive"),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child(desc),
                                ),
                        )
                };

                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(option_card(
                        "log-reset-soft",
                        GitResetMode::Soft,
                        "Soft",
                        "Move HEAD here; keep all changes staged in index and working tree.",
                        false,
                    ))
                    .child(option_card(
                        "log-reset-mixed",
                        GitResetMode::Mixed,
                        "Mixed (Default)",
                        "Move HEAD here; keep changes unstaged in your working tree.",
                        false,
                    ))
                    .child(option_card(
                        "log-reset-hard",
                        GitResetMode::Hard,
                        "Hard",
                        "Discard ALL subsequent commits and uncommitted working tree edits permanently.",
                        true,
                    ))
                    .into_any_element()
            }
            LogCommitModalKind::NewBranch { checkout } => {
                let checkout = *checkout;
                let state = if checkout {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                };
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.0))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child("Branch name"),
                            )
                            .child(self.log_modal_primary_input.clone()),
                    )
                    .child(
                        div()
                            .id("log-branch-checkout-toggle")
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .cursor_pointer()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    if let Some(m) = &mut this.log_commit_modal
                                        && !m.running
                                        && let LogCommitModalKind::NewBranch { checkout } =
                                            &mut m.kind
                                    {
                                        *checkout = !*checkout;
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(checkbox_visual(state, &theme))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .child("Checkout new branch immediately"),
                            ),
                    )
                    .into_any_element()
            }
            LogCommitModalKind::RenameBranch { .. } => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child("New branch name"),
                )
                .child(self.log_modal_primary_input.clone())
                .into_any_element(),
            LogCommitModalKind::CreateTag => div()
                .w_full()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child("Tag name"),
                        )
                        .child(self.log_modal_primary_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_secondary)
                                .child("Message (optional — leave blank for lightweight tag)"),
                        )
                        .child(self.log_modal_secondary_input.clone()),
                )
                .into_any_element(),
        };

        let mut card = div()
            .id("log-commit-modal-card")
            .w(px(440.0))
            .p(px(18.0))
            .rounded(px(10.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_bright)
                            .child(title),
                    )
                    .child(
                        div()
                            .id("log-commit-modal-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.list_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    if !this.log_commit_modal.as_ref().is_some_and(|m| m.running) {
                                        this.log_commit_modal = None;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::CLOSE)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    ),
            )
            .child(commit_summary)
            .child(body_el);

        if let Some(err) = &modal.error {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(theme.git_conflict.opacity(0.14))
                    .border_1()
                    .border_color(theme.git_conflict.opacity(0.45))
                    .text_size(px(11.5))
                    .text_color(theme.git_conflict)
                    .child(err.clone()),
            );
        }

        let btn_bg = if is_danger {
            gpui::rgb(0xd9434f).into()
        } else {
            theme.button_primary
        };
        let btn_hover = if is_danger {
            gpui::rgb(0xe5535f).into()
        } else {
            theme.button_primary_hover
        };

        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(8.0))
                .mt(px(2.0))
                .child(
                    div()
                        .id("log-commit-modal-cancel")
                        .h(px(30.0))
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
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                if !this.log_commit_modal.as_ref().is_some_and(|m| m.running) {
                                    this.log_commit_modal = None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                }
                            }),
                        )
                        .child("Cancel"),
                )
                .child(
                    div()
                        .id("log-commit-modal-submit")
                        .h(px(30.0))
                        .px(px(14.0))
                        .rounded(px(7.0))
                        .bg(btn_bg)
                        .hover(|s| s.bg(btn_hover))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(gpui::white())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.execute_log_commit_modal(window, cx);
                            }),
                        )
                        .child(submit_label),
                ),
        );

        Some(
            div()
                .id("log-commit-modal-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000080))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        if !this.log_commit_modal.as_ref().is_some_and(|m| m.running) {
                            this.log_commit_modal = None;
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    // ─── JetBrains-style Push Commits Confirmation Dialog ────────────────────

    fn open_push_modal(&mut self, preferred_rels: Option<Vec<String>>, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };

        // Close transient menus so the modal is cleanly isolated.
        self.context_menu = None;
        self.branch_menu_open = false;
        self.branch_new_mode = false;
        self.worktree_menu_open = false;
        self.log_commit_menu = None;
        self.log_ref_menu = None;
        self.log_file_menu = None;
        self.diff_line_menu = None;
        self.editor_picker_open = false;

        // Build target repository list in bottom-up order (sub-repos first, root repo last).
        let mut sub_repos: Vec<SubRepoInfo> = if self.sub_repos.len() > 1 {
            let mut list = self.sub_repos.clone();
            list.sort_by(|a, b| {
                a.is_root
                    .cmp(&b.is_root)
                    .then_with(|| b.rel_path.len().cmp(&a.rel_path.len()))
                    .then_with(|| a.rel_path.cmp(&b.rel_path))
            });
            list
        } else if let Some(single) = self.sub_repos.first() {
            vec![single.clone()]
        } else {
            vec![SubRepoInfo {
                rel_path: String::new(),
                name: root
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("repo")
                    .to_string(),
                root: root.clone(),
                branch: self
                    .repo_info
                    .as_ref()
                    .map(|i| i.branch.clone())
                    .unwrap_or_default(),
                ahead: self.repo_info.as_ref().map(|i| i.ahead).unwrap_or(0),
                behind: self.repo_info.as_ref().map(|i| i.behind).unwrap_or(0),
                is_root: true,
            }]
        };

        if sub_repos.is_empty() {
            return;
        }

        let is_multi = sub_repos.len() > 1;
        let has_any_ahead = sub_repos.iter().any(|r| r.ahead > 0);
        let preferred_set: Option<HashSet<&str>> = preferred_rels
            .as_ref()
            .map(|rels| rels.iter().map(String::as_str).collect());

        let mut repos: Vec<PushRepoItem> = sub_repos
            .drain(..)
            .map(|sr| {
                let checked = if !is_multi {
                    true
                } else if let Some(pref) = &preferred_set {
                    pref.contains(sr.rel_path.as_str())
                } else if has_any_ahead {
                    sr.ahead > 0
                } else {
                    sr.is_root
                };
                PushRepoItem {
                    repo_rel: sr.rel_path,
                    repo_name: sr.name,
                    repo_root: sr.root,
                    is_root: sr.is_root,
                    loading: true,
                    inspect_gen: 0,
                    plan: None,
                    inspect_error: None,
                    selected_remote: None,
                    target_branch: String::new(),
                    set_upstream: false,
                    set_upstream_user_overridden: false,
                    checked,
                }
            })
            .collect();

        // Ensure at least one repo is checked in multi-repo mode.
        if is_multi && !repos.iter().any(|r| r.checked) {
            if let Some(root_item) = repos.iter_mut().find(|r| r.is_root) {
                root_item.checked = true;
            } else if let Some(first) = repos.first_mut() {
                first.checked = true;
            }
        }

        let active_index = repos.iter().position(|r| r.checked).unwrap_or(0);
        let repo_count = repos.len();

        self.push_target_input
            .update(cx, |inp, cx| inp.set_text(String::new(), cx));
        self.push_modal = Some(PushModalState {
            repos,
            active_index,
            pushing: false,
            error: None,
            commits_scroll: ScrollHandle::new(),
        });
        cx.notify();

        for idx in 0..repo_count {
            self.inspect_push_repo_async(idx, false, true, cx);
        }
    }

    fn inspect_push_repo_async(
        &mut self,
        repo_idx: usize,
        debounce: bool,
        sync_defaults: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(modal) = &mut self.push_modal else {
            return;
        };
        let Some(item) = modal.repos.get_mut(repo_idx) else {
            return;
        };
        item.inspect_gen = item.inspect_gen.wrapping_add(1);
        item.loading = true;
        let inspect_gen = item.inspect_gen;
        let repo_root = item.repo_root.clone();
        let remote_override = if sync_defaults {
            None
        } else {
            item.selected_remote.clone()
        };
        let target_override = if sync_defaults {
            None
        } else {
            let trimmed = item.target_branch.trim().to_string();
            (!trimmed.is_empty()).then_some(trimmed)
        };
        cx.notify();

        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor()
                    .timer(Duration::from_millis(180))
                    .await;
                let still_current = this
                    .read_with(cx, |app, _| {
                        app.push_modal
                            .as_ref()
                            .and_then(|m| m.repos.get(repo_idx))
                            .is_some_and(|r| r.inspect_gen == inspect_gen)
                    })
                    .unwrap_or(false);
                if !still_current {
                    return;
                }
            }

            let res = cx
                .background_executor()
                .spawn(async move {
                    inspect_push_plan(
                        &repo_root,
                        remote_override.as_deref(),
                        target_override.as_deref(),
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                let mut sync_input_text: Option<String> = None;
                {
                    let Some(modal) = &mut app.push_modal else {
                        return;
                    };
                    let Some(item) = modal.repos.get_mut(repo_idx) else {
                        return;
                    };
                    if item.inspect_gen != inspect_gen {
                        return;
                    }
                    item.loading = false;
                    match res {
                        Ok(plan) => {
                            item.inspect_error = None;
                            if sync_defaults {
                                item.selected_remote = plan.selected_remote.clone();
                                item.target_branch = plan.target_branch.clone();
                                item.set_upstream = default_set_upstream(
                                    &plan,
                                    item.selected_remote.as_deref(),
                                    &item.target_branch,
                                );
                                item.set_upstream_user_overridden = false;
                                if modal.active_index == repo_idx {
                                    sync_input_text = Some(item.target_branch.clone());
                                }
                            } else if !item.set_upstream_user_overridden {
                                item.set_upstream = default_set_upstream(
                                    &plan,
                                    item.selected_remote.as_deref(),
                                    &item.target_branch,
                                );
                            }
                            item.plan = Some(plan);
                        }
                        Err(err) => {
                            item.inspect_error = Some(err.to_string());
                        }
                    }
                }
                if let Some(text) = sync_input_text {
                    app.push_target_input
                        .update(cx, |inp, cx| inp.set_text(text, cx));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn on_push_target_branch_changed(&mut self, cx: &mut Context<Self>) {
        let text = self.push_target_input.read(cx).text().to_string();
        let active_idx = {
            let Some(modal) = &mut self.push_modal else {
                return;
            };
            if modal.pushing {
                return;
            }
            let idx = modal.active_index;
            let Some(item) = modal.repos.get_mut(idx) else {
                return;
            };
            if item.target_branch == text {
                return;
            }
            item.target_branch = text;
            modal.error = None;
            if let Some(plan) = &item.plan
                && !item.set_upstream_user_overridden
            {
                item.set_upstream = default_set_upstream(
                    plan,
                    item.selected_remote.as_deref(),
                    &item.target_branch,
                );
            }
            let trimmed = item.target_branch.trim().to_string();
            if trimmed.is_empty() || validate_push_ref_name("target branch", &trimmed).is_err() {
                item.inspect_gen = item.inspect_gen.wrapping_add(1);
                item.loading = false;
                if let Some(plan) = &mut item.plan {
                    plan.target_exists_on_remote = false;
                    plan.commits.clear();
                }
                cx.notify();
                return;
            }
            idx
        };
        self.inspect_push_repo_async(active_idx, true, false, cx);
    }

    fn cycle_push_remote(&mut self, cx: &mut Context<Self>) {
        let active_idx = {
            let Some(modal) = &mut self.push_modal else {
                return;
            };
            if modal.pushing {
                return;
            }
            let idx = modal.active_index;
            let Some(item) = modal.repos.get_mut(idx) else {
                return;
            };
            let Some(plan) = &item.plan else {
                return;
            };
            if plan.remotes.len() <= 1 {
                return;
            }
            let cur_pos = item
                .selected_remote
                .as_deref()
                .and_then(|cur| plan.remotes.iter().position(|r| r == cur))
                .unwrap_or(0);
            let next_remote = plan.remotes[(cur_pos + 1) % plan.remotes.len()].clone();
            item.selected_remote = Some(next_remote);
            modal.error = None;
            if !item.set_upstream_user_overridden {
                item.set_upstream = default_set_upstream(
                    plan,
                    item.selected_remote.as_deref(),
                    &item.target_branch,
                );
            }
            idx
        };
        self.inspect_push_repo_async(active_idx, false, false, cx);
    }

    fn select_push_repo_tab(&mut self, idx: usize, cx: &mut Context<Self>) {
        let next_text = {
            let Some(modal) = &mut self.push_modal else {
                return;
            };
            if modal.pushing || idx >= modal.repos.len() || modal.active_index == idx {
                return;
            }
            modal.active_index = idx;
            modal.commits_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
            modal.repos[idx].target_branch.clone()
        };
        self.push_target_input
            .update(cx, |inp, cx| inp.set_text(next_text, cx));
        cx.notify();
    }

    fn execute_push_modal(&mut self, cx: &mut Context<Self>) {
        struct PushJob {
            idx: usize,
            repo_rel: String,
            repo_name: String,
            repo_root: PathBuf,
            local_branch: String,
            remote: String,
            target_branch: String,
            set_upstream: bool,
        }

        let jobs: Vec<PushJob> = {
            let Some(modal) = &mut self.push_modal else {
                return;
            };
            if modal.pushing {
                return;
            }
            let is_multi = modal.repos.len() > 1;
            let target_indices: Vec<usize> = if is_multi {
                modal
                    .repos
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| r.checked.then_some(i))
                    .collect()
            } else {
                vec![0]
            };

            if target_indices.is_empty() {
                modal.error = Some("Select at least one repository to push.".to_string());
                cx.notify();
                return;
            }

            let mut out = Vec::with_capacity(target_indices.len());
            for idx in target_indices {
                let item = &modal.repos[idx];
                if item.loading {
                    return;
                }
                if let Err(reason) = validate_repo_push_readiness(item) {
                    modal.error = Some(if is_multi {
                        format!("{}: {reason}", item.repo_name)
                    } else {
                        reason
                    });
                    cx.notify();
                    return;
                }
                let Some(plan) = &item.plan else {
                    return;
                };
                let Some(remote) = item.selected_remote.clone() else {
                    return;
                };
                out.push(PushJob {
                    idx,
                    repo_rel: item.repo_rel.clone(),
                    repo_name: item.repo_name.clone(),
                    repo_root: item.repo_root.clone(),
                    local_branch: plan.local_branch.clone(),
                    remote,
                    target_branch: item.target_branch.trim().to_string(),
                    set_upstream: item.set_upstream,
                });
            }
            modal.pushing = true;
            modal.error = None;
            out
        };
        cx.notify();

        let is_multi_job = jobs.len() > 1;
        cx.spawn(async move |this, cx| {
            let (succeeded, succeeded_indices, errors) = cx
                .background_executor()
                .spawn(async move {
                    let mut succeeded: Vec<PushOutcomeSummary> = Vec::new();
                    let mut succeeded_indices: Vec<usize> = Vec::new();
                    let mut errors: Vec<String> = Vec::new();

                    for job in jobs {
                        match push_to_target(
                            &job.repo_root,
                            &job.local_branch,
                            &job.remote,
                            &job.target_branch,
                            job.set_upstream,
                        ) {
                            Ok(_) => {
                                succeeded_indices.push(job.idx);
                                succeeded.push(PushOutcomeSummary {
                                    repo_rel: job.repo_rel,
                                    repo_name: job.repo_name,
                                    local_branch: job.local_branch,
                                    remote: job.remote,
                                    target_branch: job.target_branch,
                                    set_upstream: job.set_upstream,
                                });
                            }
                            Err(err) => {
                                if is_multi_job {
                                    errors.push(format!("{}: {err}", job.repo_name));
                                } else {
                                    errors.push(err.to_string());
                                }
                            }
                        }
                    }
                    (succeeded, succeeded_indices, errors)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if !succeeded.is_empty() {
                    let pushed_rels: HashSet<&str> =
                        succeeded.iter().map(|s| s.repo_rel.as_str()).collect();
                    for sr in &mut app.sub_repos {
                        if pushed_rels.contains(sr.rel_path.as_str()) {
                            sr.ahead = 0;
                        }
                    }
                    if pushed_rels.contains("")
                        && let Some(info) = &mut app.repo_info
                    {
                        info.ahead = 0;
                    }
                }

                if errors.is_empty() {
                    app.push_modal = None;
                    app.status_banner = Some(StatusBanner {
                        is_error: false,
                        message: format_push_success_banner(&succeeded),
                    });
                    app.suppress_watcher_until =
                        Some(std::time::Instant::now() + Duration::from_millis(650));
                    app.refresh_repo_async(false, cx);
                    app.load_log_async(cx);
                } else {
                    let err_msg = if !succeeded.is_empty() {
                        let ok_names: Vec<&str> =
                            succeeded.iter().map(|s| s.repo_name.as_str()).collect();
                        format!(
                            "Pushed ({}), failed: {}",
                            ok_names.join(", "),
                            errors.join(" | ")
                        )
                    } else {
                        errors.join(" | ")
                    };
                    let mut to_reinspect: Vec<usize> = Vec::new();
                    if let Some(modal) = &mut app.push_modal {
                        let is_multi_modal = modal.repos.len() > 1;
                        modal.pushing = false;
                        modal.error = Some(err_msg);
                        for idx in &succeeded_indices {
                            if let Some(r) = modal.repos.get_mut(*idx) {
                                if is_multi_modal {
                                    r.checked = false;
                                }
                                to_reinspect.push(*idx);
                            }
                        }
                    }
                    for idx in to_reinspect {
                        app.inspect_push_repo_async(idx, false, false, cx);
                    }
                    if !succeeded.is_empty() {
                        app.suppress_watcher_until =
                            Some(std::time::Instant::now() + Duration::from_millis(650));
                        app.refresh_repo_async(false, cx);
                        app.load_log_async(cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_push_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.push_modal.as_ref()?;
        let active = modal.repos.get(modal.active_index)?;
        let theme = self.theme;
        let is_multi = modal.repos.len() > 1;
        let pushing = modal.pushing;

        let target_repos: Vec<&PushRepoItem> = if is_multi {
            modal.repos.iter().filter(|r| r.checked).collect()
        } else {
            vec![active]
        };

        let can_push = !pushing
            && !target_repos.is_empty()
            && target_repos
                .iter()
                .all(|r| !r.loading && validate_repo_push_readiness(r).is_ok());

        let active_warning = if !active.loading {
            validate_repo_push_readiness(active).err()
        } else {
            None
        };

        let local_branch_label = active
            .plan
            .as_ref()
            .map(|p| p.local_branch.clone())
            .unwrap_or_else(|| "…".to_string());
        let is_detached = active.plan.as_ref().is_some_and(|p| p.is_detached);
        let remotes: Vec<String> = active
            .plan
            .as_ref()
            .map(|p| p.remotes.clone())
            .unwrap_or_default();
        let target_exists = active
            .plan
            .as_ref()
            .is_some_and(|p| p.target_exists_on_remote);
        let commits_count = active.plan.as_ref().map(|p| p.commits.len()).unwrap_or(0);
        let trimmed_target = active.target_branch.trim();
        let target_valid = !trimmed_target.is_empty()
            && validate_push_ref_name("target branch", trimmed_target).is_ok();

        // Status pill on the branch mapping card
        let status_pill: Option<AnyElement> = if let Some(plan) = &active.plan {
            if plan.is_detached {
                Some(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(theme.git_conflict.opacity(0.16))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.git_conflict)
                        .child("Detached HEAD")
                        .into_any_element(),
                )
            } else if plan.remotes.is_empty() || active.selected_remote.is_none() {
                Some(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(theme.git_conflict.opacity(0.16))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.git_conflict)
                        .child("No Remote")
                        .into_any_element(),
                )
            } else if target_valid && !plan.target_exists_on_remote {
                Some(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(theme.git_added.opacity(0.16))
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.git_added)
                        .child("New")
                        .into_any_element(),
                )
            } else if matches_existing_upstream(
                plan,
                active.selected_remote.as_deref(),
                &active.target_branch,
            ) {
                let remote_name = active.selected_remote.as_deref().unwrap_or("origin");
                Some(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(theme.badge_branch_bg)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.badge_branch_fg)
                        .child(format!("Tracks {remote_name}/{trimmed_target}"))
                        .into_any_element(),
                )
            } else if target_valid && plan.target_exists_on_remote {
                Some(
                    div()
                        .px(px(6.0))
                        .py(px(1.5))
                        .rounded(px(4.0))
                        .bg(theme.button_bg)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child("Existing")
                        .into_any_element(),
                )
            } else {
                None
            }
        } else {
            None
        };

        // Remote selector element (clickable cycle if >1 remote)
        let remote_el: AnyElement = if remotes.len() > 1 {
            let cur_remote = active
                .selected_remote
                .clone()
                .unwrap_or_else(|| remotes[0].clone());
            let tooltip_text = format!("Click to switch remote ({})", remotes.join(", "));
            div()
                .id("push-modal-remote-selector")
                .flex_shrink_0()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(theme.button_bg)
                .border_1()
                .border_color(theme.border_strong)
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(5.0))
                .tooltip(move |_, cx| {
                    cx.new(|_| crate::ui_helpers::GittyTooltip::new(tooltip_text.clone(), None))
                        .into()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.cycle_push_remote(cx);
                    }),
                )
                .child(
                    div()
                        .font(crate::ui_helpers::code_font(
                            FontWeight::SEMIBOLD,
                            gpui::FontStyle::Normal,
                        ))
                        .text_size(px(12.0))
                        .text_color(theme.badge_remote_fg)
                        .child(cur_remote),
                )
                .child(
                    svg()
                        .data(icons::CHEVRON_DOWN)
                        .size(px(11.0))
                        .text_color(theme.text_muted),
                )
                .into_any_element()
        } else if let Some(remote) = &active.selected_remote {
            div()
                .flex_shrink_0()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(theme.badge_remote_bg)
                .flex()
                .items_center()
                .font(crate::ui_helpers::code_font(
                    FontWeight::SEMIBOLD,
                    gpui::FontStyle::Normal,
                ))
                .text_size(px(12.0))
                .text_color(theme.badge_remote_fg)
                .child(remote.clone())
                .into_any_element()
        } else {
            div()
                .flex_shrink_0()
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(6.0))
                .bg(theme.button_bg)
                .flex()
                .items_center()
                .text_size(px(11.5))
                .text_color(theme.text_muted)
                .child("no remote")
                .into_any_element()
        };

        let branch_mapping_card = div()
            .w_full()
            .p(px(10.0))
            .rounded(px(7.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("Target Branch"),
                    )
                    .when_some(status_pill, |el, pill| el.child(pill)),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w(px(180.0))
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .bg(if is_detached {
                                theme.git_conflict.opacity(0.16)
                            } else {
                                theme.badge_branch_bg
                            })
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .overflow_hidden()
                            .child(
                                svg()
                                    .data(icons::BRANCH)
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(if is_detached {
                                        theme.git_conflict
                                    } else {
                                        theme.badge_branch_fg
                                    }),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .font(crate::ui_helpers::code_font(
                                        FontWeight::SEMIBOLD,
                                        gpui::FontStyle::Normal,
                                    ))
                                    .text_size(px(12.0))
                                    .text_color(if is_detached {
                                        theme.git_conflict
                                    } else {
                                        theme.badge_branch_fg
                                    })
                                    .child(local_branch_label),
                            ),
                    )
                    .child(
                        svg()
                            .data(icons::ARROW_RIGHT)
                            .size(px(13.0))
                            .flex_shrink_0()
                            .text_color(theme.text_muted),
                    )
                    .child(remote_el)
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text_muted)
                            .child(":"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.push_target_input.clone()),
                    ),
            );

        // Commits header & scrollable list
        let commits_header_left = if active.loading && active.plan.is_none() {
            "Inspecting commits to push…".to_string()
        } else if commits_count == 1 {
            "1 commit to push".to_string()
        } else if commits_count > 1 {
            format!("{commits_count} commits to push")
        } else if target_exists {
            "Everything is up to date".to_string()
        } else {
            "0 new commits".to_string()
        };

        let upstream_hint = match active.plan.as_ref() {
            Some(plan) => match (&plan.upstream_remote, &plan.upstream_branch) {
                (Some(r), Some(b)) => format!("Upstream: {r}/{b}"),
                _ => "No upstream configured".to_string(),
            },
            None => String::new(),
        };

        let commits_list_content: AnyElement = if let Some(plan) = &active.plan
            && !plan.commits.is_empty()
        {
            let total = plan.commits.len();
            let mut list_div = div()
                .id("push-modal-commits-scroll")
                .w_full()
                .max_h(px(228.0))
                .overflow_y_scroll()
                .track_scroll(&modal.commits_scroll)
                .flex()
                .flex_col();

            for (i, c) in plan.commits.iter().enumerate() {
                list_div = list_div.child(
                    div()
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.5))
                        .when(i + 1 < total, |el| {
                            el.border_b_1().border_color(theme.border.opacity(0.6))
                        })
                        .hover(|s| s.bg(theme.list_hover))
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .overflow_hidden()
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(theme.badge_branch_bg)
                                .font(crate::ui_helpers::code_font(
                                    FontWeight::SEMIBOLD,
                                    gpui::FontStyle::Normal,
                                ))
                                .text_size(px(11.0))
                                .text_color(theme.badge_branch_fg)
                                .child(c.short_hash.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(12.0))
                                .text_color(theme.text_primary)
                                .child(c.subject.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .max_w(px(110.0))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(c.author.clone()),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(c.relative_time.clone()),
                        ),
                );
            }
            list_div.into_any_element()
        } else {
            let empty_msg = if active.loading {
                "Inspecting repository…".to_string()
            } else if active_warning.is_some() {
                "Resolve the warning above to preview commits.".to_string()
            } else if !target_exists {
                let r = active.selected_remote.as_deref().unwrap_or("origin");
                format!(
                    "No unique local commits — pushing will create '{r}/{trimmed_target}' at HEAD."
                )
            } else {
                let r = active.selected_remote.as_deref().unwrap_or("origin");
                format!("Everything is up to date with {r}/{trimmed_target}.")
            };
            div()
                .w_full()
                .py(px(22.0))
                .px(px(14.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(empty_msg)
                .into_any_element()
        };

        let commits_section = div()
            .w_full()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_primary)
                                    .child(commits_header_left),
                            )
                            .when(active.loading && active.plan.is_some(), |el| {
                                el.child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child("Refreshing…"),
                                )
                            }),
                    )
                    .when(!upstream_hint.is_empty(), |el| {
                        el.child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(upstream_hint),
                        )
                    }),
            )
            .child(
                div()
                    .w_full()
                    .rounded(px(7.0))
                    .bg(theme.panel_bg)
                    .border_1()
                    .border_color(theme.border)
                    .overflow_hidden()
                    .child(commits_list_content),
            );

        // Upstream (-u) checkbox row
        let upstream_row: Option<AnyElement> = if !is_detached
            && let Some(remote) = active.selected_remote.as_deref()
        {
            let target_disp = if trimmed_target.is_empty() {
                "<branch>"
            } else {
                trimmed_target
            };
            let check_state = if active.set_upstream {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            };
            let (label, sub_note) = match active.plan.as_ref() {
                Some(plan) if plan.upstream_remote.is_none() => (
                    format!("Set upstream (-u) to {remote}/{target_disp}"),
                    Some("Auto-enabled for new branch".to_string()),
                ),
                Some(plan)
                    if matches_existing_upstream(plan, Some(remote), &active.target_branch) =>
                {
                    (
                        format!("Set upstream (-u) to {remote}/{target_disp}"),
                        Some("Already tracking".to_string()),
                    )
                }
                Some(plan) => {
                    let prev = match (&plan.upstream_remote, &plan.upstream_branch) {
                        (Some(ur), Some(ub)) => Some(format!("Currently {ur}/{ub}")),
                        _ => None,
                    };
                    (
                        format!("Update upstream (-u) to {remote}/{target_disp}"),
                        prev,
                    )
                }
                None => (
                    format!("Set upstream (-u) to {remote}/{target_disp}"),
                    None,
                ),
            };
            Some(
                div()
                    .id("push-modal-set-upstream-toggle")
                    .w_full()
                    .px(px(8.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .hover(|s| s.bg(theme.list_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let Some(m) = &mut this.push_modal
                                && !m.pushing
                                && let Some(item) = m.repos.get_mut(m.active_index)
                            {
                                item.set_upstream = !item.set_upstream;
                                item.set_upstream_user_overridden = true;
                                cx.notify();
                            }
                        }),
                    )
                    .child(checkbox_visual(check_state, &theme))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .overflow_hidden()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_primary)
                                    .child(label),
                            )
                            .when_some(sub_note, |el, note| {
                                el.child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_muted)
                                        .child(note),
                                )
                            }),
                    )
                    .into_any_element(),
            )
        } else {
            None
        };

        let mut card = div()
            .id("push-modal-card")
            .w(px(560.0))
            .max_h(px(640.0))
            .p(px(18.0))
            .rounded(px(10.0))
            .bg(theme.surface_elevated)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                svg()
                                    .data(icons::PUSH)
                                    .size(px(15.0))
                                    .text_color(theme.git_added),
                            )
                            .child(
                                div()
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_bright)
                                    .child("Push Commits"),
                            )
                            .when(!is_multi, |el| {
                                el.child(
                                    div()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.5))
                                        .bg(theme.panel_bg)
                                        .border_1()
                                        .border_color(theme.border)
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child(active.repo_name.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .id("push-modal-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.list_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    if !this.push_modal.as_ref().is_some_and(|m| m.pushing) {
                                        this.push_modal = None;
                                        window.focus(&this.focus_handle, cx);
                                        cx.notify();
                                    }
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::CLOSE)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    ),
            );

        // Multi-repo tabs strip (only when multiple repos exist)
        if is_multi {
            let mut repo_strip = div().w_full().flex().flex_wrap().gap(px(6.0));
            for (idx, repo) in modal.repos.iter().enumerate() {
                let is_active = idx == modal.active_index;
                let check_state = if repo.checked {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                };
                let count_badge = if repo.loading {
                    "…".to_string()
                } else {
                    repo.plan
                        .as_ref()
                        .map(|p| p.commits.len().to_string())
                        .unwrap_or_else(|| "0".to_string())
                };
                repo_strip = repo_strip.child(
                    div()
                        .id(SharedString::from(format!("push-modal-repo-tab-{idx}")))
                        .px(px(8.0))
                        .py(px(4.5))
                        .rounded(px(6.0))
                        .bg(if is_active {
                            theme.list_selected
                        } else {
                            theme.panel_bg
                        })
                        .border_1()
                        .border_color(if is_active {
                            theme.border_focus
                        } else {
                            theme.border
                        })
                        .hover(|s| {
                            if is_active {
                                s.bg(theme.list_selected)
                            } else {
                                s.bg(theme.list_hover)
                            }
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.select_push_repo_tab(idx, cx);
                            }),
                        )
                        .child(
                            div()
                                .id(SharedString::from(format!("push-modal-repo-check-{idx}")))
                                .flex()
                                .items_center()
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if let Some(m) = &mut this.push_modal
                                            && !m.pushing
                                            && let Some(r) = m.repos.get_mut(idx)
                                        {
                                            r.checked = !r.checked;
                                            m.error = None;
                                            cx.notify();
                                        }
                                        cx.stop_propagation();
                                    }),
                                )
                                .child(checkbox_visual(check_state, &theme)),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active {
                                    theme.text_bright
                                } else {
                                    theme.text_primary
                                })
                                .child(repo.repo_name.clone()),
                        )
                        .child(
                            div()
                                .px(px(4.5))
                                .py(px(0.5))
                                .rounded(px(4.0))
                                .bg(theme.button_bg)
                                .text_size(px(10.0))
                                .text_color(theme.text_secondary)
                                .child(count_badge),
                        ),
                );
            }
            card = card.child(repo_strip);
        }

        card = card.child(branch_mapping_card);

        if let Some(warn) = active_warning {
            card = card.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(theme.git_conflict.opacity(0.14))
                    .border_1()
                    .border_color(theme.git_conflict.opacity(0.45))
                    .text_size(px(11.5))
                    .text_color(theme.git_conflict)
                    .child(warn),
            );
        }

        card = card.child(commits_section);

        if let Some(up_row) = upstream_row {
            card = card.child(up_row);
        }

        if let Some(err) = &modal.error {
            card = card.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(6.0))
                    .bg(theme.git_conflict.opacity(0.14))
                    .border_1()
                    .border_color(theme.git_conflict.opacity(0.45))
                    .text_size(px(11.5))
                    .text_color(theme.git_conflict)
                    .child(err.clone()),
            );
        }

        let push_label = if pushing {
            "Pushing…".to_string()
        } else if is_multi && target_repos.len() > 1 {
            format!("Push ({} repos)", target_repos.len())
        } else {
            "Push".to_string()
        };

        let confirm_shortcut = crate::ui_helpers::platform_shortcut("⌘↵", "Ctrl+↵");

        card = card.child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .mt(px(2.0))
                .child(
                    div()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child("Esc to cancel"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .id("push-modal-cancel")
                                .h(px(30.0))
                                .px(px(14.0))
                                .rounded(px(7.0))
                                .bg(theme.button_bg)
                                .border_1()
                                .border_color(theme.border_strong)
                                .when(!pushing, |el| {
                                    el.hover(|s| s.bg(theme.button_hover)).cursor_pointer()
                                })
                                .when(pushing, |el| el.opacity(0.5))
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.text_primary)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        if !this.push_modal.as_ref().is_some_and(|m| m.pushing) {
                                            this.push_modal = None;
                                            window.focus(&this.focus_handle, cx);
                                            cx.notify();
                                        }
                                    }),
                                )
                                .child("Cancel"),
                        )
                        .child(
                            div()
                                .id("push-modal-confirm")
                                .h(px(30.0))
                                .px(px(14.0))
                                .rounded(px(7.0))
                                .bg(if can_push {
                                    theme.button_primary
                                } else {
                                    theme.button_bg
                                })
                                .when(can_push, |el| {
                                    el.hover(|s| s.bg(theme.button_primary_hover))
                                        .cursor_pointer()
                                })
                                .when(!can_push, |el| {
                                    el.border_1()
                                        .border_color(theme.border)
                                        .opacity(0.55)
                                })
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if can_push {
                                    gpui::white()
                                } else {
                                    theme.text_muted
                                })
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        if can_push {
                                            this.execute_push_modal(cx);
                                        }
                                    }),
                                )
                                .child(push_label)
                                .when(can_push, |el| {
                                    el.child(
                                        div()
                                            .px(px(4.5))
                                            .py(px(0.5))
                                            .rounded(px(4.0))
                                            .bg(gpui::rgba(0xffffff24))
                                            .text_size(px(10.0))
                                            .text_color(gpui::rgba(0xffffffdc))
                                            .child(confirm_shortcut),
                                    )
                                }),
                        ),
                ),
        );

        Some(
            div()
                .id("push-modal-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000080))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        if !this.push_modal.as_ref().is_some_and(|m| m.pushing) {
                            this.push_modal = None;
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn render_release_notes_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.release_notes_modal.as_ref()?;
        let theme = self.theme;
        let lang = modal.lang;
        let is_zh = lang == ReleaseNotesLang::Zh;
        let tag = modal.entry.tag.clone();
        let release_url = modal.entry.release_url();
        let has_both = modal.entry.has_both_languages();

        let title = if is_zh {
            format!("Gitty {tag} 更新内容")
        } else {
            format!("Gitty {tag} Release Notes")
        };
        let subtitle = match &modal.upgraded_from {
            Some(prev) => {
                let prev_tag = if prev.starts_with('v') {
                    prev.clone()
                } else {
                    format!("v{prev}")
                };
                if is_zh {
                    format!("已从 {prev_tag} 升级至 {tag}")
                } else {
                    format!("Upgraded from {prev_tag} to {tag}")
                }
            }
            None => {
                if is_zh {
                    format!("已更新至最新版本 {tag}")
                } else {
                    format!("Updated to {tag}")
                }
            }
        };

        let mut header_right = div().flex().items_center().gap(px(8.0)).flex_shrink_0();
        if has_both {
            let lang_pill = div()
                .p(px(2.0))
                .rounded(px(6.0))
                .bg(theme.editor_bg)
                .border_1()
                .border_color(theme.border)
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .id("rn-lang-zh")
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(4.5))
                        .bg(if is_zh {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| {
                            s.bg(if is_zh {
                                theme.list_selected
                            } else {
                                theme.button_hover
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font_weight(if is_zh {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if is_zh {
                            theme.text_bright
                        } else {
                            theme.text_secondary
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.release_notes_modal.as_mut() {
                                    m.lang = ReleaseNotesLang::Zh;
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child("中文"),
                )
                .child(
                    div()
                        .id("rn-lang-en")
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(4.5))
                        .bg(if !is_zh {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| {
                            s.bg(if !is_zh {
                                theme.list_selected
                            } else {
                                theme.button_hover
                            })
                        })
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(11.5))
                        .font_weight(if !is_zh {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if !is_zh {
                            theme.text_bright
                        } else {
                            theme.text_secondary
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if let Some(m) = this.release_notes_modal.as_mut() {
                                    m.lang = ReleaseNotesLang::En;
                                    cx.notify();
                                }
                                cx.stop_propagation();
                            }),
                        )
                        .child("EN"),
                );
            header_right = header_right.child(lang_pill);
        }

        header_right = header_right.child(
            div()
                .id("rn-modal-close-x")
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(6.0))
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss_release_notes_modal(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    svg()
                        .data(icons::CLOSE)
                        .size(px(13.0))
                        .text_color(theme.text_secondary),
                ),
        );

        let mut body = div()
            .id("rn-modal-scroll")
            .w_full()
            .max_h(px(430.0))
            .overflow_y_scroll()
            .track_scroll(&modal.scroll_handle)
            .px(px(20.0))
            .py(px(16.0))
            .flex()
            .flex_col()
            .gap(px(14.0));

        for cat in modal.entry.categories(lang) {
            let mut section = div().w_full().flex().flex_col().gap(px(8.0));

            if let Some(cat_title) = &cat.title {
                let lower = cat_title.to_ascii_lowercase();
                let badge_color = if lower.contains("feature")
                    || lower.contains("added")
                    || cat_title.contains("新增")
                    || cat_title.contains("新功能")
                {
                    theme.git_added
                } else if lower.contains("fix")
                    || lower.contains("bug")
                    || cat_title.contains("修复")
                {
                    theme.git_untracked
                } else {
                    theme.git_modified
                };

                section = section.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .child(
                            div()
                                .w(px(3.0))
                                .h(px(12.0))
                                .rounded(px(1.5))
                                .bg(badge_color)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(badge_color)
                                .child(cat_title.clone()),
                        ),
                );
            }

            let mut items_col = div().w_full().flex().flex_col().gap(px(10.0));
            for item in &cat.items {
                let mut item_block = div().w_full().flex().flex_col().gap(px(5.0));

                item_block = item_block.child(
                    div()
                        .w_full()
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            div()
                                .mt(px(7.0))
                                .w(px(5.0))
                                .h(px(5.0))
                                .rounded_full()
                                .bg(theme.button_primary)
                                .flex_shrink_0(),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(px(13.0))
                                .line_height(px(19.5))
                                .text_color(theme.text_primary)
                                .child(build_rich_release_text(
                                    &item.text,
                                    theme.text_primary,
                                    &theme,
                                )),
                        ),
                );

                if !item.sub_items.is_empty() {
                    let mut subs = div()
                        .w_full()
                        .pl(px(15.0))
                        .flex()
                        .flex_col()
                        .gap(px(4.5));
                    for sub in &item.sub_items {
                        subs = subs.child(
                            div()
                                .w_full()
                                .flex()
                                .items_start()
                                .gap(px(7.0))
                                .child(
                                    div()
                                        .mt(px(7.5))
                                        .w(px(3.5))
                                        .h(px(3.5))
                                        .rounded_full()
                                        .bg(theme.text_muted.opacity(0.65))
                                        .flex_shrink_0(),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(px(12.2))
                                        .line_height(px(18.5))
                                        .text_color(theme.text_secondary)
                                        .child(build_rich_release_text(
                                            sub,
                                            theme.text_secondary,
                                            &theme,
                                        )),
                                ),
                        );
                    }
                    item_block = item_block.child(subs);
                }

                items_col = items_col.child(item_block);
            }

            section = section.child(items_col);
            body = body.child(section);
        }

        let footer_link_label = if is_zh {
            "查看完整更新日志"
        } else {
            "Full Changelog"
        };
        let footer_ok_label = if is_zh { "知道了" } else { "Got it" };

        let panel = div()
            .w(px(560.0))
            .max_w(px(620.0))
            .rounded(px(12.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Header
            .child(
                div()
                    .w_full()
                    .rounded_t(px(11.0))
                    .px(px(20.0))
                    .py(px(16.0))
                    .border_b_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(11.0))
                            .min_w_0()
                            .child(
                                div()
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded(px(8.0))
                                    .bg(theme.button_primary.opacity(0.16))
                                    .border_1()
                                    .border_color(theme.button_primary.opacity(0.35))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .child(
                                        svg()
                                            .data(icons::SPARKLES)
                                            .size(px(16.0))
                                            .text_color(theme.button_primary),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(2.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(14.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme.text_bright)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .text_color(theme.text_muted)
                                            .child(subtitle),
                                    ),
                            ),
                    )
                    .child(header_right),
            )
            // Scrollable Release Notes Body
            .child(body)
            // Footer
            .child(
                div()
                    .w_full()
                    .rounded_b(px(11.0))
                    .px(px(20.0))
                    .py(px(13.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .bg(theme.toolbar_bg.opacity(0.55))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .id("rn-modal-full-changelog")
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(6.0))
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .text_color(theme.text_secondary)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.open_url(&release_url);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(footer_link_label)
                            .child(
                                svg()
                                    .data(icons::EXTERNAL_OPEN)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    )
                    .child(
                        div()
                            .id("rn-modal-ok")
                            .h(px(30.0))
                            .px(px(16.0))
                            .rounded(px(7.0))
                            .bg(theme.button_primary)
                            .hover(|s| s.bg(theme.button_primary_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(gpui::white())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.dismiss_release_notes_modal(window, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(footer_ok_label),
                    ),
            );

        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .bg(gpui::rgba(0x00000088))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.dismiss_release_notes_modal(window, cx);
                    }),
                )
                .child(panel)
                .into_any_element(),
        )
    }

    fn render_confirm_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let action = self.confirm_modal.as_ref()?.clone();
        let theme = self.theme;

        let (title, body, confirm_label) = match &action {
            ConfirmAction::RollbackFile { file: f, .. } => (
                "Rollback File Changes",
                format!(
                    "Discard all local changes in \"{}\" and restore HEAD?",
                    f.path
                ),
                "Rollback",
            ),
            ConfirmAction::RollbackFiles { items } => {
                let n = items.len();
                let preview = items
                    .iter()
                    .take(4)
                    .map(|(_, _, f)| format!("• {}", f.path))
                    .collect::<Vec<_>>()
                    .join("\n");
                let more = if n > 4 {
                    format!("\n… and {} more", n - 4)
                } else {
                    String::new()
                };
                (
                    "Rollback Selected Files",
                    format!(
                        "Discard all local changes in {n} selected files and restore HEAD?\n\n{preview}{more}"
                    ),
                    "Rollback All",
                )
            }
            ConfirmAction::DeleteFile { file: f, .. } => (
                "Delete File",
                format!(
                    "Permanently delete \"{}\" from disk{}?",
                    f.path,
                    if f.status.is_unversioned() {
                        ""
                    } else {
                        " and stage removal"
                    }
                ),
                "Delete",
            ),
            ConfirmAction::DeleteFiles { items } => {
                let n = items.len();
                let preview = items
                    .iter()
                    .take(4)
                    .map(|(_, _, f)| format!("• {}", f.path))
                    .collect::<Vec<_>>()
                    .join("\n");
                let more = if n > 4 {
                    format!("\n… and {} more", n - 4)
                } else {
                    String::new()
                };
                (
                    "Delete Selected Files",
                    format!(
                        "Permanently delete {n} selected files from disk?\n\n{preview}{more}"
                    ),
                    "Delete All",
                )
            }
            ConfirmAction::DropStash {
                stash_ref, message, ..
            } => (
                "Drop Stash",
                format!("Permanently delete {stash_ref} (\"{message}\")? This cannot be undone."),
                "Drop Stash",
            ),
            ConfirmAction::DeleteLocalBranch { branch, force, .. } => (
                if *force {
                    "Force Delete Branch"
                } else {
                    "Delete Branch"
                },
                if *force {
                    format!(
                        "Branch '{branch}' is not fully merged. Force delete it permanently? Unmerged commits on this branch may become unreachable."
                    )
                } else {
                    format!("Delete local branch '{branch}'?")
                },
                if *force { "Force Delete" } else { "Delete" },
            ),
            ConfirmAction::DeleteRemoteBranch { remote_branch, .. } => (
                "Delete Remote Branch",
                format!(
                    "Permanently delete remote branch '{remote_branch}' on the remote server? This affects all collaborators."
                ),
                "Delete Remote",
            ),
            ConfirmAction::DeleteLocalTag { tag, .. } => (
                "Delete Local Tag",
                format!("Delete local tag '{tag}'?"),
                "Delete Tag",
            ),
            ConfirmAction::DeleteRemoteTag { tag, .. } => (
                "Delete Remote Tag",
                format!(
                    "Permanently delete tag '{tag}' from the remote server?"
                ),
                "Delete Remote Tag",
            ),
            ConfirmAction::RestoreFileFromCommit {
                short_hash, path, ..
            } => (
                "Restore File from Commit",
                format!(
                    "Overwrite \"{path}\" in your working tree with its version from commit {short_hash}?"
                ),
                "Restore File",
            ),
            ConfirmAction::RevertHunk { file, hunk_id, .. } => (
                "Revert Diff Hunk",
                format!(
                    "Restore hunk #{} in \"{}\" back to HEAD? Other changes in this file remain untouched.",
                    hunk_id + 1,
                    file.path
                ),
                "Revert Hunk",
            ),
            ConfirmAction::RemoveWorktree {
                wt, delete_branch, ..
            } => {
                let mut desc = format!(
                    "Remove linked worktree \"{}\" at {}?",
                    wt.short_label(),
                    shorten_home_path(&wt.path)
                );
                if wt.dirty_count > 0 {
                    desc.push_str(&format!(
                        "\n\nWarning: {} uncommitted change(s) in this worktree will be permanently discarded.",
                        wt.dirty_count
                    ));
                }
                if *delete_branch
                    && let Some(b) = &wt.branch
                {
                    desc.push_str(&format!("\nLocal branch \"{b}\" will also be deleted."));
                }
                ("Remove Worktree", desc, "Remove")
            }
        };

        Some(
            div()
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000088))
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.confirm_modal = None;
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .w(px(410.0))
                        .p(px(20.0))
                        .rounded(px(12.0))
                        .bg(theme.panel_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow_lg()
                        .flex()
                        .flex_col()
                        .gap(px(14.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(px(14.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text_bright)
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .text_color(theme.text_secondary)
                                .line_height(px(18.5))
                                .child(body),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_end()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .id("confirm-modal-cancel")
                                        .h(px(30.0))
                                        .px(px(14.0))
                                        .rounded(px(7.0))
                                        .bg(theme.button_bg)
                                        .border_1()
                                        .border_color(theme.border_strong)
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.5))
                                        .text_color(theme.text_primary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.confirm_modal = None;
                                                cx.notify();
                                            }),
                                        )
                                        .child("Cancel"),
                                )
                                .child(
                                    div()
                                        .id("confirm-modal-ok")
                                        .h(px(30.0))
                                        .px(px(14.0))
                                        .rounded(px(7.0))
                                        .bg(gpui::rgb(0xd9434f))
                                        .hover(|s| s.bg(gpui::rgb(0xe5535f)))
                                        .cursor_pointer()
                                        .flex()
                                        .items_center()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(gpui::white())
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.confirm_modal = None;
                                                this.execute_confirmed_action(action.clone(), cx);
                                                cx.notify();
                                            }),
                                        )
                                        .child(confirm_label),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

impl EntityInputHandler for JetDiffApp {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &self.merge_loaded
        {
            let line = m.current_line_text()?;
            let s = utf16_to_utf8(&line, range_utf16.start);
            let e = utf16_to_utf8(&line, range_utf16.end);
            let (a, b) = (s.min(e), s.max(e));
            *actual_range = Some(utf8_to_utf16(&line, a)..utf8_to_utf16(&line, b));
            return Some(line[a..b].to_string());
        }
        let ed = self.code_editor.as_ref()?;
        let line = ed.lines.get(ed.cursor.line)?;
        let s = utf16_to_utf8(line, range_utf16.start);
        let e = utf16_to_utf8(line, range_utf16.end);
        let (a, b) = (s.min(e), s.max(e));
        *actual_range = Some(utf8_to_utf16(line, a)..utf8_to_utf16(line, b));
        Some(line[a..b].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &self.merge_loaded
        {
            let range = m.selected_utf16_range_on_current_line()?;
            return Some(UTF16Selection {
                range,
                reversed: false,
            });
        }
        let ed = self.code_editor.as_ref()?;
        let line = ed.lines.get(ed.cursor.line)?;
        let (s, e) = if ed.has_selection() && ed.anchor.line == ed.cursor.line {
            let (st, en) = ed.ordered_selection();
            (st.col, en.col)
        } else {
            (ed.cursor.col, ed.cursor.col)
        };
        Some(UTF16Selection {
            range: utf8_to_utf16(line, s)..utf8_to_utf16(line, e),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &self.merge_loaded
        {
            return m.marked_utf16_range_on_current_line();
        }
        let ed = self.code_editor.as_ref()?;
        let (ml, mr) = ed.marked_range.as_ref()?;
        let line = ed.lines.get(*ml)?;
        Some(utf8_to_utf16(line, mr.start)..utf8_to_utf16(line, mr.end))
    }

    fn unmark_text(&mut self, window: &mut Window, _cx: &mut Context<Self>) {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &mut self.merge_loaded
        {
            m.marked_range = None;
            return;
        }
        if let Some(ed) = &mut self.code_editor {
            ed.marked_range = None;
        }
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &mut self.merge_loaded
        {
            if m.ime_replace_current_line(range_utf16, new_text, false, None) {
                cx.notify();
            }
            return;
        }
        if let Some(ed) = &mut self.code_editor {
            ed.ime_replace_current_line(range_utf16, new_text, false, None);
            self.apply_code_editor_live_update(cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &mut self.merge_loaded
        {
            if m.ime_replace_current_line(range_utf16, new_text, true, new_selected_range_utf16) {
                cx.notify();
            }
            return;
        }
        if let Some(ed) = &mut self.code_editor {
            ed.ime_replace_current_line(range_utf16, new_text, true, new_selected_range_utf16);
            self.apply_code_editor_live_update(cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        Some(bounds)
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        if self.active_view == ActiveView::Commit
            && !self.merge_raw_diff_override
            && self.merge_editor_focus.is_focused(window)
            && let Some(m) = &self.merge_loaded
        {
            let cur = m.caret?;
            let line = m.current_line_text()?;
            return Some(utf8_to_utf16(&line, snap_char_boundary(&line, cur.col)));
        }
        let ed = self.code_editor.as_ref()?;
        let line = ed.lines.get(ed.cursor.line)?;
        Some(utf8_to_utf16(line, snap_char_boundary(line, ed.cursor.col)))
    }
}

impl Render for JetDiffApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let next_title = match self
            .repo_root
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|s| s.to_str())
        {
            Some(name) if !name.is_empty() => format!("Gitty — {name}"),
            _ => "Gitty".to_string(),
        };
        if self.last_window_title != next_title {
            window.set_window_title(&next_title);
            self.last_window_title = next_title;
        }

        let theme = self.theme;
        let top_bar = self.render_top_bar(cx);
        let body = if self.repo_root.is_none() {
            self.render_welcome_view(cx)
        } else {
            match self.active_view {
                ActiveView::Commit => self.render_commit_view(window, cx),
                ActiveView::Log => self.render_log_view_wrapper(cx),
            }
        };

        let mut root = div()
            .id("jetdiff-root")
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(theme.editor_bg)
            .text_color(theme.text_primary)
            .font_family(UI_FONT_FAMILY)
            .flex()
            .flex_col()
            .relative()
            // Cmd+C copy for read-only left pane & Log diff selections
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                let mods = ev.keystroke.modifiers;
                if (mods.platform || mods.control) && ev.keystroke.key.as_str() == "c"
                    && this.copy_readonly_selection(cx)
                {
                    cx.stop_propagation();
                }
            }))
            // Sidebar resize & window-wide code drag-selection handling
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, window, cx| {
                this.handle_root_mouse_move(ev, window, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| {
                    let mut changed = false;
                    if this.dragging_sidebar {
                        this.dragging_sidebar = false;
                        changed = true;
                    }
                    if this.dragging_diff_split.is_some() {
                        this.dragging_diff_split = None;
                        changed = true;
                    }
                    if let Some(ed) = &mut this.code_editor
                        && ed.dragging
                    {
                        ed.dragging = false;
                        changed = true;
                    }
                    if let Some(sel) = &mut this.readonly_selection
                        && sel.dragging
                    {
                        sel.dragging = false;
                        changed = true;
                    }
                    if let Some(sel) = &mut this.log_readonly_selection
                        && sel.dragging
                    {
                        sel.dragging = false;
                        changed = true;
                    }
                    if this.finish_text_input_drags(cx) {
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }),
            )
            // JetBrains Keyboard Shortcuts
            .on_action(cx.listener(|this, _: &NextDiff, _, cx| {
                if this.active_view == ActiveView::Commit
                    && this.merge_loaded.is_some()
                    && !this.merge_raw_diff_override
                {
                    this.step_merge_conflict(1, cx);
                } else {
                    this.navigate_diff_hunk(true, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &PrevDiff, _, cx| {
                if this.active_view == ActiveView::Commit
                    && this.merge_loaded.is_some()
                    && !this.merge_raw_diff_override
                {
                    this.step_merge_conflict(-1, cx);
                } else {
                    this.navigate_diff_hunk(false, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleMaximizeDiff, _, cx| {
                match this.active_view {
                    ActiveView::Commit => this.diff_maximized = !this.diff_maximized,
                    ActiveView::Log => this.log_diff_maximized = !this.log_diff_maximized,
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &RollbackSelected, _, cx| {
                if this.active_view == ActiveView::Commit
                    && !this.is_branch_review_mode()
                    && !this.is_snapshot_review_mode()
                {
                    this.request_rollback_selected(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &FocusCommitMessage, window, cx| {
                this.active_view = ActiveView::Commit;
                this.diff_maximized = false;
                let fh = this.commit_input.focus_handle(cx);
                window.focus(&fh, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &OpenPushModal, _, cx| {
                this.open_push_modal(None, cx);
            }))
            .on_action(cx.listener(|this, _: &ExecuteCommit, window, cx| {
                if this.push_modal.is_some() {
                    this.execute_push_modal(cx);
                } else if this.log_commit_modal.is_some() {
                    this.execute_log_commit_modal(window, cx);
                } else if this.wt_merge_modal.is_some() {
                    this.execute_worktree_merge(window, cx);
                } else if this.ai_settings_open {
                    this.save_ai_settings(window, cx);
                } else if this.review_draft.is_some()
                    && this.review_input.focus_handle(cx).is_focused(window)
                {
                    this.save_review_draft(window, cx);
                } else if this.active_view == ActiveView::Commit
                    && !this.is_branch_review_mode()
                    && !this.is_snapshot_review_mode()
                {
                    this.trigger_commit(false, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &AddReviewComment, window, cx| {
                if this.active_view == ActiveView::Commit && this.selected_file_path.is_some() {
                    this.open_review_draft_from_selection_or_file(window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ToggleFind, window, cx| {
                match this.active_view {
                    ActiveView::Commit => {
                        this.diff_search_open = true;
                        let fh = this.diff_search_input.focus_handle(cx);
                        window.focus(&fh, cx);
                    }
                    ActiveView::Log if this.log_selected_file.is_some() => {
                        this.log_search_open = true;
                        let fh = this.log_search_input.focus_handle(cx);
                        window.focus(&fh, cx);
                    }
                    _ => {}
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EscapeAction, window, cx| {
                if this.confirm_modal.is_some() {
                    this.confirm_modal = None;
                } else if this.push_modal.is_some() {
                    if !this.push_modal.as_ref().is_some_and(|m| m.pushing) {
                        this.push_modal = None;
                        window.focus(&this.focus_handle, cx);
                    }
                } else if this.log_commit_modal.is_some() {
                    if !this.log_commit_modal.as_ref().is_some_and(|m| m.running) {
                        this.log_commit_modal = None;
                        window.focus(&this.focus_handle, cx);
                    }
                } else if this.release_notes_modal.is_some() {
                    this.dismiss_release_notes_modal(window, cx);
                } else if this.wt_merge_modal.is_some() {
                    this.wt_merge_modal = None;
                    window.focus(&this.focus_handle, cx);
                } else if this.ai_settings_open {
                    this.ai_settings_open = false;
                    this.ai_generate_after_save = false;
                    window.focus(&this.focus_handle, cx);
                } else if this.stash_dialog_open {
                    this.stash_dialog_open = false;
                    window.focus(&this.focus_handle, cx);
                } else if this.merge_editor_focus.is_focused(window) {
                    if let Some(m) = &mut this.merge_loaded
                        && m.has_selection()
                    {
                        m.clear_selection();
                    } else {
                        window.focus(&this.focus_handle, cx);
                    }
                } else if let Some(m) = &mut this.merge_loaded
                    && m.side_selection.is_some()
                {
                    m.side_selection = None;
                } else if this.right_editor_focus.is_focused(window) {
                    if let Some(ed) = &mut this.code_editor
                        && ed.has_selection()
                    {
                        ed.set_cursor(ed.cursor, false);
                    } else {
                        window.focus(&this.focus_handle, cx);
                    }
                } else if this.readonly_selection.is_some() || this.log_readonly_selection.is_some()
                {
                    this.readonly_selection = None;
                    this.log_readonly_selection = None;
                } else if this.context_menu.is_some() {
                    this.context_menu = None;
                } else if this.log_commit_menu.is_some() {
                    this.log_commit_menu = None;
                } else if this.log_ref_menu.is_some() {
                    this.log_ref_menu = None;
                } else if this.log_file_menu.is_some() {
                    this.log_file_menu = None;
                } else if this.diff_line_menu.is_some() {
                    this.diff_line_menu = None;
                } else if this.editor_picker_open {
                    this.editor_picker_open = false;
                } else if this.log_open_filter_menu.is_some() {
                    this.log_open_filter_menu = None;
                } else if this.review_draft.is_some() {
                    this.cancel_review_draft(window, cx);
                    return;
                } else if this.review_popover_open {
                    this.review_popover_open = false;
                } else if this.worktree_menu_open {
                    this.worktree_menu_open = false;
                } else if this.branch_menu_open {
                    this.branch_menu_open = false;
                    this.branch_new_mode = false;
                } else if this.diff_search_open {
                    this.diff_search_open = false;
                    window.focus(&this.focus_handle, cx);
                } else if this.log_search_open {
                    this.log_search_open = false;
                    window.focus(&this.focus_handle, cx);
                } else if this.log_diff_maximized {
                    this.log_diff_maximized = false;
                } else if this.diff_maximized {
                    this.diff_maximized = false;
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SwitchToCommit, _, cx| {
                this.active_view = ActiveView::Commit;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SwitchToLog, _, cx| {
                this.active_view = ActiveView::Log;
                if this.log_commits.is_empty() {
                    this.load_log_async(cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| {
                this.code_font_size =
                    (this.code_font_size + 1.0).min(metrics::MAX_CODE_FONT_SIZE);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| {
                this.code_font_size =
                    (this.code_font_size - 1.0).max(metrics::MIN_CODE_FONT_SIZE);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &ZoomReset, _, cx| {
                this.code_font_size = metrics::DEFAULT_CODE_FONT_SIZE;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &SaveInlineEdits, _, cx| {
                this.save_inline_edits(cx);
            }))
            .on_action(cx.listener(|this, _: &UndoAction, window, cx| {
                this.handle_undo_action(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RedoAction, window, cx| {
                this.handle_redo_action(window, cx);
            }))
            .on_action(cx.listener(|this, _: &JumpToSource, _, cx| {
                this.open_current_file_in_ide_async(None, None, cx);
            }))
            .on_action(cx.listener(|_, _: &NewWindow, _, cx| {
                crate::open_gitty_window(LaunchOptions::blank(), cx);
            }))
            .on_action(cx.listener(|this, _: &OpenRepository, window, cx| {
                this.prompt_open_repository(window, cx);
            }))
            .on_action(cx.listener(|this, _: &RefreshRepo, _, cx| {
                this.refresh_repo_async(true, cx);
                if this.active_view == ActiveView::Log {
                    this.load_log_async(cx);
                }
            }))
            .on_action(cx.listener(|_, _: &QuitApp, _, cx| {
                cx.quit();
            }))
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| {
                window.remove_window();
            }))
            .on_action(cx.listener(|_, _: &MinimizeWindow, window, _| {
                window.minimize_window();
            }))
            .on_action(cx.listener(|_, _: &HideApp, _, cx| {
                cx.hide();
            }))
            .child(top_bar)
            .child(body);

        if let Some(dropdown) = self.render_worktree_dropdown(cx) {
            root = root.child(dropdown);
        }
        if let Some(branch_dropdown) = self.render_branch_dropdown(cx) {
            root = root.child(branch_dropdown);
        }
        if let Some(review_popover) = self.render_review_popover(cx) {
            root = root.child(review_popover);
        }
        if let Some(ctx_menu) = self.render_context_menu(window, cx) {
            root = root.child(ctx_menu);
        }
        if let Some(log_menu) = self.render_log_commit_menu(window, cx) {
            root = root.child(log_menu);
        }
        if let Some(ref_menu) = self.render_log_ref_menu(window, cx) {
            root = root.child(ref_menu);
        }
        if let Some(file_menu) = self.render_log_file_menu(window, cx) {
            root = root.child(file_menu);
        }
        if let Some(diff_line_menu) = self.render_diff_line_menu(window, cx) {
            root = root.child(diff_line_menu);
        }
        if let Some(editor_picker) = self.render_editor_picker_popover(cx) {
            root = root.child(editor_picker);
        }
        if let Some(modal) = self.render_confirm_modal(cx) {
            root = root.child(modal);
        }
        if let Some(log_modal) = self.render_log_commit_modal(cx) {
            root = root.child(log_modal);
        }
        if let Some(push_modal) = self.render_push_modal(cx) {
            root = root.child(push_modal);
        }
        if let Some(stash_modal) = self.render_stash_modal(cx) {
            root = root.child(stash_modal);
        }
        if let Some(ai_modal) = self.render_ai_settings_modal(cx) {
            root = root.child(ai_modal);
        }
        if let Some(wt_modal) = self.render_worktree_merge_modal(cx) {
            root = root.child(wt_modal);
        }
        if let Some(rn_modal) = self.render_release_notes_modal(cx) {
            root = root.child(rn_modal);
        }
        if let Some(toast) = self.render_floating_toast(cx) {
            root = root.child(toast);
        }

        root
    }
}

impl JetDiffApp {
    // ─── AI Commit Message Generator & Settings ──────────────────────────────

    fn refresh_ai_detection_async(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let detected = cx
                .background_executor()
                .spawn(async move { detect_ai_backends() })
                .await;
            let _ = this.update(cx, |app, cx| {
                app.ai_detected = detected;
                cx.notify();
            });
        })
        .detach();
    }

    fn open_ai_settings(&mut self, generate_after_save: bool, cx: &mut Context<Self>) {
        self.ai_draft_provider = self.ai_config.provider;
        self.ai_draft_language = self.ai_config.language;
        let cli_model = self.ai_config.cli_model.clone();
        let api_url = self.ai_config.api_base_url.clone();
        let api_key = self.ai_config.api_key.clone();
        let api_model = self.ai_config.api_model.clone();
        self.ai_cli_model_input
            .update(cx, |i, cx| i.set_text(cli_model, cx));
        self.ai_api_url_input
            .update(cx, |i, cx| i.set_text(api_url, cx));
        self.ai_api_key_input
            .update(cx, |i, cx| i.set_text(api_key, cx));
        self.ai_api_model_input
            .update(cx, |i, cx| i.set_text(api_model, cx));
        self.ai_generate_after_save = generate_after_save;
        self.ai_settings_open = true;
        self.refresh_ai_detection_async(cx);
        cx.notify();
    }

    fn save_ai_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let next_cfg = AiCommitConfig {
            provider: self.ai_draft_provider,
            language: self.ai_draft_language,
            cli_model: self.ai_cli_model_input.read(cx).text().trim().to_string(),
            api_base_url: self.ai_api_url_input.read(cx).text().trim().to_string(),
            api_key: self.ai_api_key_input.read(cx).text().trim().to_string(),
            api_model: self.ai_api_model_input.read(cx).text().trim().to_string(),
        };
        if let Err(err) = save_ai_config(&next_cfg) {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: format!("Failed to save AI settings: {err}"),
            });
            cx.notify();
            return;
        }
        self.ai_config = next_cfg;
        self.ai_settings_open = false;
        let should_generate = self.ai_generate_after_save;
        self.ai_generate_after_save = false;
        window.focus(&self.focus_handle, cx);
        if should_generate && resolve_backend(&self.ai_config, &self.ai_detected).is_some() {
            self.trigger_ai_commit_message(window, cx);
        } else {
            let active_label = resolve_backend(&self.ai_config, &self.ai_detected)
                .map(|b| b.display_name())
                .unwrap_or_else(|| self.ai_config.provider.short_label().to_string());
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: format!("AI Commit provider saved: {active_label}"),
            });
            cx.notify();
        }
    }

    fn collect_checked_commit_diff_targets(&self) -> Vec<CommitDiffTarget> {
        let mut targets = Vec::new();
        if self.sub_repos.len() <= 1 {
            let Some(root) = self.repo_root.clone() else {
                return targets;
            };
            for key in self.ordered_commit_file_keys() {
                if !self.checked_files.contains(&key) {
                    continue;
                }
                if let Some(file) = self.changed_files.iter().find(|f| f.path == key) {
                    targets.push(CommitDiffTarget {
                        repo_root: root.clone(),
                        repo_label: None,
                        file: file.clone(),
                        selected_hunks: self.partial_hunk_selections.get(&key).cloned(),
                        base_rev: None,
                    });
                }
            }
        } else {
            for key in self.ordered_commit_file_keys() {
                if !self.checked_files.contains(&key) {
                    continue;
                }
                let (repo_rel, rel_path) = split_file_key(&key);
                let Some(repo_root) = self.repo_root_for_rel(repo_rel) else {
                    continue;
                };
                let repo_label = self
                    .sub_repos
                    .iter()
                    .find(|sr| sr.rel_path == repo_rel)
                    .filter(|sr| !sr.is_root)
                    .map(|sr| sr.name.clone());
                let file_opt = self
                    .sub_repo_files
                    .get(repo_rel)
                    .and_then(|list| list.iter().find(|f| f.path == rel_path));
                if let Some(file) = file_opt {
                    targets.push(CommitDiffTarget {
                        repo_root,
                        repo_label,
                        file: file.clone(),
                        selected_hunks: self.partial_hunk_selections.get(&key).cloned(),
                        base_rev: None,
                    });
                }
            }
        }
        targets
    }

    fn trigger_ai_commit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.ai_generating {
            // Clicking again cancels the in-flight generation cleanly
            self.ai_commit_gen = self.ai_commit_gen.wrapping_add(1);
            self.ai_generating = false;
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: "Cancelled AI commit generation".to_string(),
            });
            cx.notify();
            return;
        }

        let Some(primary_root) = self.repo_root.clone() else {
            return;
        };
        let targets = self.collect_checked_commit_diff_targets();
        if targets.is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: "Check at least one file to generate a commit message".to_string(),
            });
            cx.notify();
            return;
        }

        if resolve_backend(&self.ai_config, &self.ai_detected).is_none() {
            self.open_ai_settings(true, cx);
            return;
        }

        self.save_inline_edits(cx);
        self.ai_commit_gen = self.ai_commit_gen.wrapping_add(1);
        let epoch = self.ai_commit_gen;
        self.ai_generating = true;
        let config = self.ai_config.clone();
        let detected = self.ai_detected.clone();
        let style_root = targets
            .first()
            .map(|t| t.repo_root.clone())
            .unwrap_or(primary_root);
        let _ = window;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    generate_commit_message(&style_root, &targets, &config, &detected)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.ai_commit_gen != epoch {
                    return;
                }
                app.ai_generating = false;
                match res {
                    Ok((msg, backend_name)) => {
                        app.commit_input.update(cx, |i, cx| i.set_text(msg, cx));
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: format!("Generated commit message via {backend_name}"),
                        });
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_ai_commit_trigger(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let resolved = resolve_backend(&self.ai_config, &self.ai_detected);
        let generating = self.ai_generating;
        let tip_detail = if generating {
            "Click to cancel".to_string()
        } else if let Some(ref b) = resolved {
            format!("Using {} · right-click for settings", b.display_name())
        } else {
            "No AI configured · click to set up".to_string()
        };

        if generating {
            return div()
                .id("btn-ai-commit-cancel")
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(6.0))
                .bg(theme.list_selected)
                .border_1()
                .border_color(theme.border_focus.opacity(0.65))
                .hover(|s| s.bg(theme.button_hover))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(4.0))
                .tooltip(move |_, cx| {
                    let d = tip_detail.clone();
                    cx.new(move |_| {
                        crate::ui_helpers::GittyTooltip::with_detail(
                            "Generating Commit Message…".to_string(),
                            d,
                        )
                    })
                    .into()
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.trigger_ai_commit_message(window, cx);
                        cx.stop_propagation();
                    }),
                )
                .child(
                    svg()
                        .data(icons::SPARKLES)
                        .size(px(12.0))
                        .text_color(theme.border_focus),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_bright)
                        .child("AI…"),
                )
                .into_any_element();
        }

        let icon_color = if resolved.is_some() {
            theme.border_focus
        } else {
            theme.text_muted
        };

        div()
            .h(px(22.0))
            .p(px(2.0))
            .rounded(px(6.0))
            .bg(theme.button_bg)
            .border_1()
            .border_color(theme.border_strong)
            .flex()
            .items_center()
            .gap(px(1.0))
            .child(
                div()
                    .id("btn-ai-commit-gen")
                    .h_full()
                    .px(px(5.0))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.button_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(3.0))
                    .tooltip(move |_, cx| {
                        let d = tip_detail.clone();
                        cx.new(move |_| {
                            crate::ui_helpers::GittyTooltip::with_detail(
                                "Generate Commit Message (AI)".to_string(),
                                d,
                            )
                        })
                        .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.trigger_ai_commit_message(window, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _, _, cx| {
                            this.open_ai_settings(false, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(svg().data(icons::SPARKLES).size(px(12.0)).text_color(icon_color))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_secondary)
                            .child("AI"),
                    ),
            )
            .child(div().w(px(1.0)).h(px(10.0)).bg(theme.border))
            .child(
                div()
                    .id("btn-ai-commit-settings")
                    .h_full()
                    .px(px(3.5))
                    .rounded(px(4.0))
                    .hover(|s| s.bg(theme.button_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|_, cx| {
                        cx.new(|_| {
                            crate::ui_helpers::GittyTooltip::new("AI Commit Settings", None)
                        })
                        .into()
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.open_ai_settings(false, cx);
                            cx.stop_propagation();
                        }),
                    )
                    .child(
                        svg()
                            .data(icons::CHEVRON_DOWN)
                            .size(px(10.5))
                            .text_color(theme.text_muted),
                    ),
            )
            .into_any_element()
    }

    fn render_ai_settings_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.ai_settings_open {
            return None;
        }
        let theme = self.theme;
        let preview_cfg = AiCommitConfig {
            provider: self.ai_draft_provider,
            language: self.ai_draft_language,
            cli_model: self.ai_cli_model_input.read(cx).text().trim().to_string(),
            api_base_url: self.ai_api_url_input.read(cx).text().trim().to_string(),
            api_key: self.ai_api_key_input.read(cx).text().trim().to_string(),
            api_model: self.ai_api_model_input.read(cx).text().trim().to_string(),
        };
        let resolved_preview = resolve_backend(&preview_cfg, &self.ai_detected);

        let provider_pills_meta: [(AiProviderKind, &'static str, Option<bool>); 5] = [
            (AiProviderKind::Auto, "Auto", None),
            (
                AiProviderKind::ClaudeCli,
                "Claude",
                Some(self.ai_detected.claude_cli.is_some()),
            ),
            (
                AiProviderKind::CodexCli,
                "Codex",
                Some(self.ai_detected.codex_cli.is_some()),
            ),
            (
                AiProviderKind::GeminiCli,
                "Gemini",
                Some(self.ai_detected.gemini_cli.is_some()),
            ),
            (
                AiProviderKind::CustomApi,
                "API",
                Some(preview_cfg.has_custom_api_configured()),
            ),
        ];

        let mut provider_row = div()
            .w_full()
            .p(px(2.5))
            .rounded(px(7.0))
            .bg(theme.editor_bg)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(2.0));
        for (kind, label, status_dot) in provider_pills_meta {
            let selected = self.ai_draft_provider == kind;
            let mut pill = div()
                .id(SharedString::from(format!("ai-prov-{label}")))
                .flex_1()
                .h(px(25.0))
                .px(px(6.0))
                .rounded(px(5.0))
                .bg(if selected {
                    theme.list_selected
                } else {
                    gpui::transparent_black()
                })
                .border_1()
                .border_color(if selected {
                    theme.border_focus.opacity(0.75)
                } else {
                    gpui::transparent_black()
                })
                .hover(|s| {
                    s.bg(if selected {
                        theme.list_selected
                    } else {
                        theme.button_hover
                    })
                })
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .gap(px(4.5))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.ai_draft_provider = kind;
                        cx.notify();
                        cx.stop_propagation();
                    }),
                );

            if let Some(ok) = status_dot {
                pill = pill.child(
                    div()
                        .w(px(5.5))
                        .h(px(5.5))
                        .rounded_full()
                        .flex_shrink_0()
                        .bg(if ok {
                            theme.git_added
                        } else {
                            theme.text_muted.opacity(0.45)
                        }),
                );
            }
            pill = pill.child(
                div()
                    .text_size(px(11.5))
                    .font_weight(if selected {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if selected {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .child(label),
            );
            provider_row = provider_row.child(pill);
        }

        let mut config_section = div().flex().flex_col().gap(px(8.0));
        if self.ai_draft_provider == AiProviderKind::CustomApi {
            let preset_btn = |id: &'static str,
                              label: &'static str,
                              url: &'static str,
                              model: &'static str,
                              cx: &mut Context<Self>| {
                div()
                    .id(id)
                    .h(px(19.0))
                    .px(px(6.0))
                    .rounded(px(4.0))
                    .bg(theme.button_bg)
                    .border_1()
                    .border_color(theme.border_strong)
                    .hover(|s| s.bg(theme.button_hover))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .text_size(px(10.0))
                    .text_color(theme.text_secondary)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.ai_api_url_input
                                .update(cx, |i, cx| i.set_text(url.to_string(), cx));
                            this.ai_api_model_input
                                .update(cx, |i, cx| i.set_text(model.to_string(), cx));
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(label)
            };

            config_section = config_section
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child("Base URL"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(preset_btn(
                                            "ai-preset-openai",
                                            "OpenAI",
                                            "https://api.openai.com/v1",
                                            "gpt-4o-mini",
                                            cx,
                                        ))
                                        .child(preset_btn(
                                            "ai-preset-deepseek",
                                            "DeepSeek",
                                            "https://api.deepseek.com/v1",
                                            "deepseek-chat",
                                            cx,
                                        ))
                                        .child(preset_btn(
                                            "ai-preset-ollama",
                                            "Ollama",
                                            "http://127.0.0.1:11434/v1",
                                            "qwen2.5-coder:7b",
                                            cx,
                                        )),
                                ),
                        )
                        .child(self.ai_api_url_input.clone()),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.0))
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child("Model"),
                                )
                                .child(self.ai_api_model_input.clone()),
                        )
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .child("API Key"),
                                )
                                .child(self.ai_api_key_input.clone()),
                        ),
                );
        } else {
            config_section = config_section.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .child(
                        div()
                            .w(px(58.0))
                            .flex_shrink_0()
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .child("Model"),
                    )
                    .child(div().flex_1().child(self.ai_cli_model_input.clone())),
            );
        }

        let mut lang_pills = div()
            .p(px(2.0))
            .rounded(px(6.0))
            .bg(theme.editor_bg)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(2.0));
        for lang in CommitLanguage::ALL {
            let active = self.ai_draft_language == lang;
            let short_lbl = match lang {
                CommitLanguage::Auto => "Auto",
                CommitLanguage::Chinese => "中文",
                CommitLanguage::English => "EN",
            };
            lang_pills = lang_pills.child(
                div()
                    .id(SharedString::from(format!("ai-lang-{short_lbl}")))
                    .h(px(21.0))
                    .px(px(9.0))
                    .rounded(px(4.5))
                    .bg(if active {
                        theme.list_selected
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| {
                        s.bg(if active {
                            theme.list_selected
                        } else {
                            theme.button_hover
                        })
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.0))
                    .font_weight(if active {
                        FontWeight::MEDIUM
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.ai_draft_language = lang;
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(short_lbl),
            );
        }

        let (footer_status, footer_ok) = match &resolved_preview {
            Some(b) => (b.display_name(), true),
            None => ("Not configured".to_string(), false),
        };

        Some(
            div()
                .id("ai-settings-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000072))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.ai_settings_open = false;
                        this.ai_generate_after_save = false;
                        window.focus(&this.focus_handle, cx);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .id("ai-settings-card")
                        .w(px(396.0))
                        .p(px(15.0))
                        .rounded(px(10.0))
                        .bg(theme.panel_bg)
                        .border_1()
                        .border_color(theme.border_strong)
                        .shadow_lg()
                        .occlude()
                        .flex()
                        .flex_col()
                        .gap(px(11.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            div()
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
                                                .size(px(14.0))
                                                .text_color(theme.border_focus),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(13.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_bright)
                                                .child("AI Commit"),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.0))
                                        .child(
                                            div()
                                                .id("ai-rescan-btn")
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .rounded(px(5.0))
                                                .hover(|s| s.bg(theme.button_hover))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .tooltip(|_, cx| {
                                                    cx.new(|_| {
                                                        crate::ui_helpers::GittyTooltip::new(
                                                            "Re-scan local CLIs",
                                                            None,
                                                        )
                                                    })
                                                    .into()
                                                })
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.refresh_ai_detection_async(cx);
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(
                                                    svg()
                                                        .data(icons::REFRESH)
                                                        .size(px(12.5))
                                                        .text_color(theme.text_muted),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .id("ai-settings-close")
                                                .w(px(22.0))
                                                .h(px(22.0))
                                                .rounded(px(5.0))
                                                .hover(|s| s.bg(theme.button_hover))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.ai_settings_open = false;
                                                        this.ai_generate_after_save = false;
                                                        window.focus(&this.focus_handle, cx);
                                                        cx.notify();
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(
                                                    svg()
                                                        .data(icons::CLOSE)
                                                        .size(px(12.5))
                                                        .text_color(theme.text_muted),
                                                ),
                                        ),
                                ),
                        )
                        .child(provider_row)
                        .child(config_section)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(11.5))
                                        .text_color(theme.text_secondary)
                                        .child("Language"),
                                )
                                .child(lang_pills),
                        )
                        .child(div().h(px(1.0)).w_full().bg(theme.border))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .w(px(6.0))
                                                .h(px(6.0))
                                                .rounded_full()
                                                .bg(if footer_ok {
                                                    theme.git_added
                                                } else {
                                                    theme.text_muted
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.0))
                                                .text_color(if footer_ok {
                                                    theme.text_secondary
                                                } else {
                                                    theme.text_muted
                                                })
                                                .child(footer_status),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .id("ai-cancel-btn")
                                                .h(px(26.0))
                                                .px(px(10.0))
                                                .rounded(px(6.0))
                                                .bg(theme.button_bg)
                                                .border_1()
                                                .border_color(theme.border_strong)
                                                .hover(|s| s.bg(theme.button_hover))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .text_size(px(11.5))
                                                .text_color(theme.text_primary)
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.ai_settings_open = false;
                                                        this.ai_generate_after_save = false;
                                                        window.focus(&this.focus_handle, cx);
                                                        cx.notify();
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child("Cancel"),
                                        )
                                        .child(
                                            div()
                                                .id("ai-save-btn")
                                                .h(px(26.0))
                                                .px(px(12.0))
                                                .rounded(px(6.0))
                                                .bg(theme.button_primary)
                                                .hover(|s| s.bg(theme.button_primary_hover))
                                                .cursor_pointer()
                                                .flex()
                                                .items_center()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(gpui::white())
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, window, cx| {
                                                        this.save_ai_settings(window, cx);
                                                        cx.stop_propagation();
                                                    }),
                                                )
                                                .child(if self.ai_generate_after_save {
                                                    "Save & Generate"
                                                } else {
                                                    "Save"
                                                }),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }

    // ─── Worktree Review vs Base & Merge Workflow ────────────────────────────

    fn switch_changes_scope(&mut self, scope: ChangesScope, cx: &mut Context<Self>) {
        if self.changes_scope == scope {
            return;
        }
        self.save_inline_edits(cx);
        self.changes_scope = scope;
        self.changes_scope_user_pinned = true;
        self.expanded_folds.clear();
        let ordered = self.ordered_commit_file_keys();
        let still_exists = self
            .selected_file_path
            .as_deref()
            .is_some_and(|k| ordered.iter().any(|x| x == k));
        if !still_exists {
            self.selected_file_path = ordered.into_iter().next();
        }
        self.selected_file_keys.clear();
        if let Some(sel) = &self.selected_file_path {
            self.selected_file_keys.insert(sel.clone());
            self.load_selected_commit_diff_async(cx);
        } else {
            self.diff_loaded = None;
            self.active_hunk = None;
            self.code_editor = None;
        }
        cx.notify();
    }

    fn render_branch_review_sidebar_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let entity = cx.entity().clone();
        let base_br = self
            .branch_review_base_branch
            .as_deref()
            .unwrap_or("main")
            .to_string();
        let cur_wt = self.current_worktree().cloned();

        // Compact tree/flat + expand/collapse + refresh toolbar
        let view_switch = div()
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
                    "wt-rev-mode-tree",
                    icons::TREE,
                    self.tree_view_mode,
                    "Tree View",
                    None,
                    &theme,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = true;
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    "wt-rev-mode-list",
                    icons::LIST,
                    !self.tree_view_mode,
                    "Flat List",
                    None,
                    &theme,
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = false;
                        cx.notify();
                    }),
                ),
            );

        let toolbar = div()
            .h(px(metrics::SUB_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.border)
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(view_switch)
                    .child(
                        icon_button(
                            "wt-rev-expand",
                            icons::EXPAND_ALL,
                            false,
                            "Expand All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.collapsed_dirs.clear();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "wt-rev-collapse",
                            icons::COLLAPSE_ALL,
                            false,
                            "Collapse All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                let mut keys = Vec::new();
                                collect_dir_keys(&this.branch_review_tree, &mut keys);
                                for k in keys {
                                    this.collapsed_dirs.insert(k);
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        icon_button(
                            "wt-rev-pin-snapshot",
                            icons::PIN,
                            self.review_snapshot.is_some(),
                            if self.review_snapshot.is_some() {
                                "Update Review Snapshot to Current State"
                            } else {
                                "Pin Baseline Snapshot (review only subsequent edits)"
                            },
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.capture_review_snapshot_async(
                                    SnapshotOrigin::ManualPin,
                                    false,
                                    None,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "wt-rev-refresh",
                            icons::REFRESH,
                            false,
                            "Refresh Worktree Diff",
                            Some(crate::ui_helpers::platform_shortcut("⌘R", "Ctrl+R")),
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.refresh_repo_async(true, cx)),
                        ),
                    ),
            );

        // Flatten review tree rows
        enum ReviewRow {
            Dir {
                name: String,
                full_path: String,
                file_count: usize,
                depth: usize,
                collapsed: bool,
            },
            File {
                display_name: String,
                file: ChangedFile,
                depth: usize,
            },
        }
        fn flatten_review_nodes(
            nodes: &[FileTreeNode],
            depth: usize,
            collapsed: &HashSet<String>,
            out: &mut Vec<ReviewRow>,
        ) {
            for node in nodes {
                match node {
                    FileTreeNode::Directory {
                        name,
                        full_path,
                        children,
                        file_count,
                    } => {
                        let is_col = collapsed.contains(full_path);
                        out.push(ReviewRow::Dir {
                            name: name.clone(),
                            full_path: full_path.clone(),
                            file_count: *file_count,
                            depth,
                            collapsed: is_col,
                        });
                        if !is_col {
                            flatten_review_nodes(children, depth + 1, collapsed, out);
                        }
                    }
                    FileTreeNode::File { name, file } => {
                        out.push(ReviewRow::File {
                            display_name: name.clone(),
                            file: file.clone(),
                            depth,
                        });
                    }
                }
            }
        }

        let mut rows: Vec<ReviewRow> = Vec::new();
        if self.tree_view_mode {
            flatten_review_nodes(&self.branch_review_tree, 0, &self.collapsed_dirs, &mut rows);
        } else {
            for f in &self.branch_review_files {
                rows.push(ReviewRow::File {
                    display_name: f.path.clone(),
                    file: f.clone(),
                    depth: 0,
                });
            }
        }

        let mut file_review_counts: HashMap<String, (usize, usize)> = HashMap::new();
        for c in &self.review_comments {
            if c.status != ReviewStatus::Updated {
                let entry = file_review_counts.entry(c.file_path.clone()).or_insert((0, 0));
                entry.1 += 1;
                if c.status == ReviewStatus::Pending {
                    entry.0 += 1;
                }
            }
        }
        let file_review_counts = Arc::new(file_review_counts);
        let selected_path = self.selected_file_path.clone();

        let tree_area: AnyElement = if rows.is_empty() {
            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .p(px(16.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(format!("No differences relative to {base_br}."))
                .into_any_element()
        } else {
            let rows_arc = Arc::new(rows);
            let row_count = rows_arc.len();
            let list = uniform_list("wt-review-tree-list", row_count, move |range, _, _| {
                range
                    .map(|idx| match &rows_arc[idx] {
                        ReviewRow::Dir {
                            name,
                            full_path,
                            file_count,
                            depth,
                            collapsed,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0;
                            let dir_key = full_path.clone();
                            let e_dir = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let dk = dir_key.clone();
                                            e_dir.update(cx, |this, cx| {
                                                if !this.collapsed_dirs.remove(&dk) {
                                                    this.collapsed_dirs.insert(dk);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(folder_icon(*collapsed, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.5))
                                                .text_color(theme.text_secondary)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(file_count.to_string()),
                                        ),
                                )
                                .into_any_element()
                        }
                        ReviewRow::File {
                            display_name,
                            file,
                            depth,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0 + 10.0;
                            let is_sel = selected_path.as_deref() == Some(file.path.as_str());
                            let status_color = file_status_color(file.status, &theme);
                            let path_sel = file.path.clone();
                            let e_sel = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(if is_sel {
                                            theme.list_selected
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|s| {
                                            s.bg(if is_sel {
                                                theme.list_selected
                                            } else {
                                                theme.list_hover
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let ps = path_sel.clone();
                                            e_sel.update(cx, |this, cx| {
                                                this.select_commit_file_key(ps, cx);
                                            });
                                        })
                                        .child(file_type_icon(&file.path, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(13.0))
                                                .text_color(if is_sel {
                                                    theme.text_bright
                                                } else {
                                                    status_color
                                                })
                                                .child(display_name.clone()),
                                        )
                                        .when_some(
                                            file_review_counts.get(file.path.as_str()).copied(),
                                            |el, (pending_n, active_n)| {
                                                let has_pending = pending_n > 0;
                                                el.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px(px(4.5))
                                                        .py(px(0.5))
                                                        .rounded(px(4.0))
                                                        .bg(if has_pending {
                                                            theme.border_focus.opacity(0.18)
                                                        } else {
                                                            theme.surface_elevated
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(2.5))
                                                        .child(
                                                            svg()
                                                                .data(icons::SPARKLES)
                                                                .size(px(10.5))
                                                                .text_color(if has_pending {
                                                                    theme.border_focus
                                                                } else {
                                                                    theme.text_muted
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(if has_pending {
                                                                    theme.border_focus
                                                                } else {
                                                                    theme.text_muted
                                                                })
                                                                .child(active_n.to_string()),
                                                        ),
                                                )
                                            },
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(status_color)
                                                .child(file.status.short_label()),
                                        ),
                                )
                                .into_any_element()
                        }
                    })
                    .collect()
            })
            .track_scroll(&self.file_tree_scroll)
            .size_full();

            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .py(px(4.0))
                .child(list)
                .into_any_element()
        };

        // Bottom Worktree Review & Merge Summary Card
        let wt_label = cur_wt
            .as_ref()
            .map(WorktreeInfo::short_label)
            .unwrap_or_else(|| "worktree".to_string());
        let ahead = cur_wt.as_ref().map(|w| w.ahead_of_main).unwrap_or(0);
        let dirty = self.total_changed_file_count();
        let total_files = self.branch_review_files.len();
        let can_merge = cur_wt.as_ref().is_some_and(|w| {
            !w.is_main && !w.is_missing && (w.ahead_of_main > 0 || dirty > 0)
        });

        let mut summary_parts = Vec::new();
        if ahead > 0 {
            summary_parts.push(format!(
                "+{ahead} commit{}",
                if ahead == 1 { "" } else { "s" }
            ));
        }
        if dirty > 0 {
            summary_parts.push(format!("{dirty} uncommitted"));
        }
        summary_parts.push(format!(
            "{total_files} file{}",
            if total_files == 1 { "" } else { "s" }
        ));
        let summary_text = summary_parts.join(" · ");

        let footer = div()
            .w_full()
            .flex_shrink_0()
            .bg(theme.panel_bg)
            .border_t_1()
            .border_color(theme.border)
            .p(px(10.0))
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.5))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(
                                svg()
                                    .data(icons::GIT_GRAPH)
                                    .size(px(12.5))
                                    .flex_shrink_0()
                                    .text_color(theme.border_focus),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_bright)
                                    .child(format!("{wt_label} → {base_br}")),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(summary_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .child(
                        div()
                            .id("wt-footer-merge-btn")
                            .flex_1()
                            .h(px(31.0))
                            .px(px(10.0))
                            .rounded(px(8.0))
                            .bg(if can_merge {
                                theme.button_primary
                            } else {
                                theme.button_bg
                            })
                            .hover(|s| {
                                if can_merge {
                                    s.bg(theme.button_primary_hover)
                                } else {
                                    s.bg(theme.button_bg)
                                }
                            })
                            .when(can_merge, |el| el.cursor_pointer())
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if can_merge {
                                gpui::white()
                            } else {
                                theme.text_muted
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    if can_merge
                                        && let Some(wt) = cur_wt.clone()
                                    {
                                        this.open_worktree_merge_modal(wt, window, cx);
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(format!("Merge into {base_br}…")),
                    )
                    .when(dirty > 0, |el| {
                        el.child(
                            div()
                                .id("wt-footer-working-btn")
                                .h(px(31.0))
                                .px(px(10.0))
                                .rounded(px(8.0))
                                .bg(theme.button_bg)
                                .border_1()
                                .border_color(theme.border_strong)
                                .hover(|s| s.bg(theme.button_hover))
                                .cursor_pointer()
                                .flex()
                                .items_center()
                                .text_size(px(12.0))
                                .text_color(theme.text_primary)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.switch_changes_scope(ChangesScope::Working, cx);
                                        cx.stop_propagation();
                                    }),
                                )
                                .child("Commit"),
                        )
                    }),
            );

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(tree_area)
            .child(footer)
            .into_any_element()
    }

    fn render_snapshot_review_sidebar_body(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let entity = cx.entity().clone();
        let Some(snap) = self.review_snapshot.as_ref() else {
            return div().flex_1().into_any_element();
        };

        let time_label = snap.time_label.clone();

        let view_switch = div()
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
                    "snap-rev-mode-tree",
                    icons::TREE,
                    self.tree_view_mode,
                    "Tree View",
                    None,
                    &theme,
                )
                .h(px(20.0))
                .w(px(24.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = true;
                        cx.notify();
                    }),
                ),
            )
            .child(
                icon_button(
                    "snap-rev-mode-list",
                    icons::LIST,
                    !self.tree_view_mode,
                    "Flat List",
                    None,
                    &theme,
                )
                .h(px(20.0))
                .w(px(24.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.tree_view_mode = false;
                        cx.notify();
                    }),
                ),
            );

        let toolbar = div()
            .h(px(metrics::SUB_TOOLBAR_HEIGHT))
            .w_full()
            .flex_shrink_0()
            .bg(theme.toolbar_bg)
            .border_b_1()
            .border_color(theme.border)
            .px(px(8.0))
            .flex()
            .items_center()
            .justify_between()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .child(view_switch)
                    .child(
                        icon_button(
                            "snap-rev-expand",
                            icons::EXPAND_ALL,
                            false,
                            "Expand All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.collapsed_dirs.clear();
                                this.collapsed_repos.clear();
                                cx.notify();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "snap-rev-collapse",
                            icons::COLLAPSE_ALL,
                            false,
                            "Collapse All Folders",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                if let Some(s) = &this.review_snapshot {
                                    for (rel, tree) in &s.repo_trees_ui {
                                        let mut keys = Vec::new();
                                        collect_dir_keys(tree, &mut keys);
                                        for k in keys {
                                            this.collapsed_dirs.insert(make_file_key(rel, &k));
                                        }
                                    }
                                }
                                cx.notify();
                            }),
                        ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.0))
                    .child(
                        icon_button(
                            "snap-rev-repin",
                            icons::PIN,
                            true,
                            "Pin Current Working Tree as New Baseline",
                            None,
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.capture_review_snapshot_async(
                                    SnapshotOrigin::ManualPin,
                                    false,
                                    None,
                                    cx,
                                );
                                cx.stop_propagation();
                            }),
                        ),
                    )
                    .child(
                        icon_button(
                            "snap-rev-refresh",
                            icons::REFRESH,
                            false,
                            "Refresh Snapshot Diff",
                            Some(crate::ui_helpers::platform_shortcut("⌘R", "Ctrl+R")),
                            &theme,
                        )
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| this.refresh_repo_async(true, cx)),
                        ),
                    ),
            );

        enum SnapRow {
            Repo {
                rel_path: String,
                name: String,
                count: usize,
                collapsed: bool,
            },
            Dir {
                name: String,
                full_path: String,
                file_count: usize,
                depth: usize,
                collapsed: bool,
            },
            File {
                file_key: String,
                display_name: String,
                file: ChangedFile,
                depth: usize,
            },
        }

        fn flatten_snap_nodes(
            repo_rel: &str,
            nodes: &[FileTreeNode],
            depth: usize,
            collapsed: &HashSet<String>,
            out: &mut Vec<SnapRow>,
        ) {
            for node in nodes {
                match node {
                    FileTreeNode::Directory {
                        name,
                        full_path,
                        children,
                        file_count,
                    } => {
                        let dir_key = make_file_key(repo_rel, full_path);
                        let is_col = collapsed.contains(&dir_key);
                        out.push(SnapRow::Dir {
                            name: name.clone(),
                            full_path: dir_key,
                            file_count: *file_count,
                            depth,
                            collapsed: is_col,
                        });
                        if !is_col {
                            flatten_snap_nodes(repo_rel, children, depth + 1, collapsed, out);
                        }
                    }
                    FileTreeNode::File { name, file } => {
                        out.push(SnapRow::File {
                            file_key: make_file_key(repo_rel, &file.path),
                            display_name: name.clone(),
                            file: file.clone(),
                            depth,
                        });
                    }
                }
            }
        }

        let mut rows: Vec<SnapRow> = Vec::new();
        let multi_repo_mode = self.sub_repos.len() > 1;
        if !multi_repo_mode {
            if self.tree_view_mode {
                if let Some(tree) = snap.repo_trees_ui.get("") {
                    flatten_snap_nodes("", tree, 0, &self.collapsed_dirs, &mut rows);
                }
            } else if let Some(files) = snap.repo_files.get("") {
                for f in files {
                    rows.push(SnapRow::File {
                        file_key: f.path.clone(),
                        display_name: f.path.clone(),
                        file: f.clone(),
                        depth: 0,
                    });
                }
            }
        } else {
            for sr in &self.sub_repos {
                let files = snap
                    .repo_files
                    .get(&sr.rel_path)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if files.is_empty() {
                    continue;
                }
                let is_col = self.collapsed_repos.contains(&sr.rel_path);
                rows.push(SnapRow::Repo {
                    rel_path: sr.rel_path.clone(),
                    name: sr.name.clone(),
                    count: files.len(),
                    collapsed: is_col,
                });
                if !is_col {
                    if self.tree_view_mode {
                        if let Some(tree) = snap.repo_trees_ui.get(&sr.rel_path) {
                            flatten_snap_nodes(
                                &sr.rel_path,
                                tree,
                                1,
                                &self.collapsed_dirs,
                                &mut rows,
                            );
                        }
                    } else {
                        for f in files {
                            rows.push(SnapRow::File {
                                file_key: make_file_key(&sr.rel_path, &f.path),
                                display_name: f.path.clone(),
                                file: f.clone(),
                                depth: 1,
                            });
                        }
                    }
                }
            }
        }

        let mut file_review_counts: HashMap<String, (usize, usize)> = HashMap::new();
        for c in &self.review_comments {
            if c.status != ReviewStatus::Updated {
                let entry = file_review_counts.entry(c.file_path.clone()).or_insert((0, 0));
                entry.1 += 1;
                if c.status == ReviewStatus::Pending {
                    entry.0 += 1;
                }
            }
        }
        let file_review_counts = Arc::new(file_review_counts);
        let selected_path = self.selected_file_path.clone();

        let tree_area: AnyElement = if rows.is_empty() {
            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .p(px(18.0))
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.0))
                .child(
                    svg()
                        .data(icons::PIN)
                        .size(px(18.0))
                        .text_color(theme.text_muted),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme.text_secondary)
                        .child(format!("No changes since {time_label}")),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child("New edits from you or your AI agent will appear here automatically."),
                )
                .into_any_element()
        } else {
            let rows_arc = Arc::new(rows);
            let row_count = rows_arc.len();
            let list = uniform_list("snapshot-review-tree-list", row_count, move |range, _, _| {
                range
                    .map(|idx| match &rows_arc[idx] {
                        SnapRow::Repo {
                            rel_path,
                            name,
                            count,
                            collapsed,
                        } => {
                            let rp = rel_path.clone();
                            let e_repo = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .px(px(6.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let r = rp.clone();
                                            e_repo.update(cx, |this, cx| {
                                                if !this.collapsed_repos.remove(&r) {
                                                    this.collapsed_repos.insert(r);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(theme.text_primary)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(count.to_string()),
                                        ),
                                )
                                .into_any_element()
                        }
                        SnapRow::Dir {
                            name,
                            full_path,
                            file_count,
                            depth,
                            collapsed,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0;
                            let dir_key = full_path.clone();
                            let e_dir = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .hover(|s| s.bg(theme.list_hover))
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let dk = dir_key.clone();
                                            e_dir.update(cx, |this, cx| {
                                                if !this.collapsed_dirs.remove(&dk) {
                                                    this.collapsed_dirs.insert(dk);
                                                }
                                                cx.notify();
                                            });
                                        })
                                        .child(tree_chevron(*collapsed, &theme))
                                        .child(folder_icon(*collapsed, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(12.5))
                                                .text_color(theme.text_secondary)
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .text_color(theme.text_muted)
                                                .child(file_count.to_string()),
                                        ),
                                )
                                .into_any_element()
                        }
                        SnapRow::File {
                            file_key,
                            display_name,
                            file,
                            depth,
                        } => {
                            let indent = 6.0 + *depth as f32 * 13.0 + 10.0;
                            let is_sel = selected_path.as_deref() == Some(file_key.as_str());
                            let status_color = file_status_color(file.status, &theme);
                            let key_sel = file_key.clone();
                            let e_sel = entity.clone();
                            div()
                                .h(px(metrics::TREE_ROW_HEIGHT))
                                .w_full()
                                .px(px(6.0))
                                .flex_shrink_0()
                                .child(
                                    div()
                                        .size_full()
                                        .pl(px(indent))
                                        .pr(px(8.0))
                                        .rounded(px(6.0))
                                        .bg(if is_sel {
                                            theme.list_selected
                                        } else {
                                            gpui::transparent_black()
                                        })
                                        .hover(|s| {
                                            s.bg(if is_sel {
                                                theme.list_selected
                                            } else {
                                                theme.list_hover
                                            })
                                        })
                                        .flex()
                                        .items_center()
                                        .gap(px(6.0))
                                        .overflow_hidden()
                                        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
                                            let ks = key_sel.clone();
                                            e_sel.update(cx, |this, cx| {
                                                this.select_commit_file_key(ks, cx);
                                            });
                                        })
                                        .child(file_type_icon(&file.path, &theme))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_size(px(13.0))
                                                .text_color(if is_sel {
                                                    theme.text_bright
                                                } else {
                                                    status_color
                                                })
                                                .child(display_name.clone()),
                                        )
                                        .when_some(
                                            file_review_counts.get(file_key.as_str()).copied(),
                                            |el, (pending_n, active_n)| {
                                                let has_pending = pending_n > 0;
                                                el.child(
                                                    div()
                                                        .flex_shrink_0()
                                                        .px(px(4.5))
                                                        .py(px(0.5))
                                                        .rounded(px(4.0))
                                                        .bg(if has_pending {
                                                            theme.border_focus.opacity(0.18)
                                                        } else {
                                                            theme.surface_elevated
                                                        })
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(2.5))
                                                        .child(
                                                            svg()
                                                                .data(icons::SPARKLES)
                                                                .size(px(10.5))
                                                                .text_color(if has_pending {
                                                                    theme.border_focus
                                                                } else {
                                                                    theme.text_muted
                                                                }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(10.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(if has_pending {
                                                                    theme.border_focus
                                                                } else {
                                                                    theme.text_muted
                                                                })
                                                                .child(active_n.to_string()),
                                                        ),
                                                )
                                            },
                                        )
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(status_color)
                                                .child(file.status.short_label()),
                                        ),
                                )
                                .into_any_element()
                        }
                    })
                    .collect()
            })
            .track_scroll(&self.file_tree_scroll)
            .size_full();

            div()
                .flex_1()
                .min_h(px(60.0))
                .w_full()
                .py(px(4.0))
                .child(list)
                .into_any_element()
        };

        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .flex_col()
            .child(toolbar)
            .child(tree_area)
            .into_any_element()
    }

    fn open_worktree_merge_modal(
        &mut self,
        source_wt: WorktreeInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(target_wt) = self.main_worktree().cloned() else {
            self.status_banner = Some(StatusBanner {
                is_error: true,
                message: "Cannot locate the main worktree for this repository.".to_string(),
            });
            cx.notify();
            return;
        };
        let target_branch = target_wt
            .branch
            .clone()
            .unwrap_or_else(|| "main".to_string());
        let strategy = self.wt_last_merge_strategy;
        let auto_commit_dirty = source_wt.dirty_count > 0;

        let src_path = source_wt.path.clone();
        let src_label = source_wt.short_label();
        let tgt_br_clone = target_branch.clone();

        self.wt_merge_modal = Some(WorktreeMergeModal {
            source_wt,
            target_wt,
            target_branch,
            strategy,
            cleanup_after_merge: true,
            auto_commit_dirty,
            merging: false,
            ai_generating: false,
            error: None,
        });
        self.wt_merge_message_input
            .update(cx, |i, cx| i.set_text(String::new(), cx));

        let fh = self.wt_merge_message_input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();

        // Populate default commit message asynchronously from branch log
        cx.spawn(async move |this, cx| {
            let default_msg = cx
                .background_executor()
                .spawn(async move {
                    default_worktree_merge_message(&src_path, &tgt_br_clone, &src_label)
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                if app.wt_merge_modal.is_some()
                    && app.wt_merge_message_input.read(cx).text().trim().is_empty()
                {
                    app.wt_merge_message_input
                        .update(cx, |i, cx| i.set_text(default_msg, cx));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn trigger_wt_merge_ai_message(&mut self, cx: &mut Context<Self>) {
        let Some(modal) = self.wt_merge_modal.as_mut() else {
            return;
        };
        if modal.ai_generating {
            self.wt_merge_ai_gen = self.wt_merge_ai_gen.wrapping_add(1);
            modal.ai_generating = false;
            cx.notify();
            return;
        }
        if resolve_backend(&self.ai_config, &self.ai_detected).is_none() {
            modal.error = Some("No AI backend configured. Open AI Commit settings first.".into());
            cx.notify();
            return;
        }
        let src_path = modal.source_wt.path.clone();
        let target_branch = modal.target_branch.clone();
        let cfg = self.ai_config.clone();
        let detected = self.ai_detected.clone();
        self.wt_merge_ai_gen = self.wt_merge_ai_gen.wrapping_add(1);
        let epoch = self.wt_merge_ai_gen;
        modal.ai_generating = true;
        modal.error = None;
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let (mb, files) = status_vs_base(&src_path, &target_branch)?;
                    if files.is_empty() {
                        anyhow::bail!("No changes found relative to {target_branch}.");
                    }
                    let targets: Vec<CommitDiffTarget> = files
                        .into_iter()
                        .map(|file| CommitDiffTarget {
                            repo_root: src_path.clone(),
                            repo_label: None,
                            file,
                            selected_hunks: None,
                            base_rev: Some(mb.clone()),
                        })
                        .collect();
                    generate_commit_message(&src_path, &targets, &cfg, &detected)
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                if app.wt_merge_ai_gen != epoch {
                    return;
                }
                if let Some(m) = &mut app.wt_merge_modal {
                    m.ai_generating = false;
                    match res {
                        Ok((msg, _backend)) => {
                            app.wt_merge_message_input
                                .update(cx, |i, cx| i.set_text(msg, cx));
                        }
                        Err(e) => {
                            m.error = Some(e.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn execute_worktree_merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(modal) = self.wt_merge_modal.as_mut() else {
            return;
        };
        if modal.merging {
            return;
        }
        if modal.target_wt.dirty_count > 0 {
            modal.error = Some(format!(
                "Main worktree ({}) has uncommitted changes. Commit or stash them first.",
                modal.target_branch
            ));
            cx.notify();
            return;
        }
        if modal.source_wt.dirty_count > 0 && !modal.auto_commit_dirty {
            modal.error = Some(
                "Source worktree has uncommitted changes. Enable auto-commit or commit them first."
                    .to_string(),
            );
            cx.notify();
            return;
        }
        let message = self.wt_merge_message_input.read(cx).text().trim().to_string();
        if modal.strategy != WorktreeMergeStrategy::RebaseFastForward && message.is_empty() {
            modal.error = Some("Please enter a commit message.".to_string());
            let fh = self.wt_merge_message_input.focus_handle(cx);
            window.focus(&fh, cx);
            cx.notify();
            return;
        }

        let main_path = modal.target_wt.path.clone();
        let source_path = modal.source_wt.path.clone();
        let source_branch = modal.source_wt.branch.clone();
        let source_label = modal.source_wt.short_label();
        let target_branch = modal.target_branch.clone();
        let strategy = modal.strategy;
        let auto_commit_dirty = modal.auto_commit_dirty;
        let cleanup_after_merge = modal.cleanup_after_merge;

        self.wt_last_merge_strategy = strategy;
        modal.merging = true;
        modal.error = None;
        let paused_watcher = cleanup_after_merge && self.repo_root.as_ref() == Some(&source_path);
        if paused_watcher {
            // Release Windows directory watch handle before `git worktree remove` runs post-merge.
            self._watcher = None;
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let main_for_bg = main_path.clone();
            let target_br_bg = target_branch.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    merge_worktree_into_base(
                        &main_for_bg,
                        &source_path,
                        source_branch.as_deref(),
                        &target_br_bg,
                        strategy,
                        &message,
                        auto_commit_dirty,
                        cleanup_after_merge,
                    )
                })
                .await;

            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(WorktreeMergeOutcome::Merged {
                        commit_hash,
                        cleaned_up,
                        cleanup_warning,
                    }) => {
                        app.wt_merge_modal = None;
                        let mut banner = format!(
                            "Merged “{source_label}” into {target_branch} ({commit_hash})"
                        );
                        if cleaned_up {
                            banner.push_str(" · worktree removed");
                        } else if let Some(warn) = cleanup_warning {
                            banner.push_str(&format!(" · cleanup skipped: {warn}"));
                        }
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: banner,
                        });
                        // Switch to main worktree so user sees the updated main branch cleanly
                        app.open_repository_path(main_path, cx);
                    }
                    Ok(WorktreeMergeOutcome::Conflict {
                        conflicted_files,
                        rebased_aborted,
                    }) => {
                        app.wt_merge_modal = None;
                        let files_str = conflicted_files
                            .iter()
                            .take(3)
                            .cloned()
                            .collect::<Vec<_>>()
                            .join(", ");
                        if rebased_aborted {
                            if paused_watcher {
                                app.resume_watcher_if_missing();
                            }
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!(
                                    "Rebase conflict in {files_str} (rebased aborted — try Squash & Merge or resolve manually)"
                                ),
                            });
                            app.refresh_repo_async(true, cx);
                        } else {
                            app.status_banner = Some(StatusBanner {
                                is_error: true,
                                message: format!(
                                    "Merge conflict in {files_str} — source worktree kept safe. Resolve or click Abort Merge."
                                ),
                            });
                            // Switch to main worktree so conflicted files & Abort Merge banner are immediately visible
                            app.open_repository_path(main_path, cx);
                        }
                    }
                    Err(err) => {
                        if paused_watcher {
                            app.resume_watcher_if_missing();
                        }
                        if let Some(m) = &mut app.wt_merge_modal {
                            m.merging = false;
                            m.error = Some(err.to_string());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn abort_current_merge_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { abort_merge(&root) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.merge_in_progress = false;
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: "Aborted merge and restored working tree".to_string(),
                        });
                        app.refresh_repo_async(true, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn prune_worktrees_async(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self
            .main_worktree()
            .map(|w| w.path.clone())
            .or_else(|| self.repo_root.clone())
        else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move { prune_worktrees(&root) })
                .await;
            let _ = this.update(cx, |app, cx| {
                match res {
                    Ok(()) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: false,
                            message: "Pruned missing worktree entries".to_string(),
                        });
                        app.refresh_repo_async(false, cx);
                    }
                    Err(err) => {
                        app.status_banner = Some(StatusBanner {
                            is_error: true,
                            message: err.to_string(),
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_worktree_merge_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.wt_merge_modal.as_ref()?;
        let theme = self.theme;
        let source_label = modal.source_wt.short_label();
        let target_branch = modal.target_branch.clone();
        let main_dirty = modal.target_wt.dirty_count;
        let source_dirty = modal.source_wt.dirty_count;
        let ahead = modal.source_wt.ahead_of_main;
        let main_path_for_switch = modal.target_wt.path.clone();
        let needs_msg = modal.strategy != WorktreeMergeStrategy::RebaseFastForward;
        let can_submit = !modal.merging
            && main_dirty == 0
            && (source_dirty == 0 || modal.auto_commit_dirty);

        // Strategy segmented pills
        let mut strategy_row = div()
            .p(px(2.5))
            .rounded(px(7.0))
            .bg(theme.input_bg)
            .border_1()
            .border_color(theme.border)
            .flex()
            .items_center()
            .gap(px(3.0));

        for strat in [
            WorktreeMergeStrategy::Squash,
            WorktreeMergeStrategy::MergeCommit,
            WorktreeMergeStrategy::RebaseFastForward,
        ] {
            let selected = modal.strategy == strat;
            let id = match strat {
                WorktreeMergeStrategy::Squash => "wt-strat-squash",
                WorktreeMergeStrategy::MergeCommit => "wt-strat-merge",
                WorktreeMergeStrategy::RebaseFastForward => "wt-strat-rebase",
            };
            strategy_row = strategy_row.child(
                div()
                    .id(id)
                    .flex_1()
                    .h(px(26.0))
                    .px(px(6.0))
                    .rounded(px(5.0))
                    .bg(if selected {
                        theme.list_selected
                    } else {
                        gpui::transparent_black()
                    })
                    .border_1()
                    .border_color(if selected {
                        theme.border_focus.opacity(0.6)
                    } else {
                        gpui::transparent_black()
                    })
                    .hover(|s| {
                        if selected {
                            s.bg(theme.list_selected)
                        } else {
                            s.bg(theme.button_hover)
                        }
                    })
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(11.5))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if selected {
                        theme.text_bright
                    } else {
                        theme.text_secondary
                    })
                    .whitespace_nowrap()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if let Some(m) = &mut this.wt_merge_modal {
                                m.strategy = strat;
                                m.error = None;
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(strat.label()),
            );
        }

        let mut card = div()
            .id("wt-merge-card")
            .w(px(452.0))
            .p(px(16.0))
            .rounded(px(11.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .occlude()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Header
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .child(
                                svg()
                                    .data(icons::GIT_GRAPH)
                                    .size(px(14.0))
                                    .text_color(theme.border_focus),
                            )
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_bright)
                                    .child(format!("Merge into {target_branch}")),
                            ),
                    )
                    .child(
                        div()
                            .id("wt-merge-close")
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(5.0))
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.wt_merge_modal = None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::CLOSE)
                                    .size(px(12.0))
                                    .text_color(theme.text_muted),
                            ),
                    ),
            )
            // Source -> Target summary pill
            .child(
                div()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(7.0))
                    .bg(theme.surface_elevated)
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_bright)
                            .child(format!("{source_label}  →  {target_branch}")),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child({
                                let mut parts = Vec::new();
                                if ahead > 0 {
                                    parts.push(format!(
                                        "{ahead} commit{}",
                                        if ahead == 1 { "" } else { "s" }
                                    ));
                                }
                                if source_dirty > 0 {
                                    parts.push(format!("{source_dirty} uncommitted"));
                                }
                                parts.join(" · ")
                            }),
                    ),
            );

        // Main worktree dirty blocker
        if main_dirty > 0 {
            card = card.child(
                div()
                    .px(px(10.0))
                    .py(px(8.0))
                    .rounded(px(7.0))
                    .bg(gpui::rgba(0xd9434f20))
                    .border_1()
                    .border_color(gpui::rgba(0xd9434f55))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(theme.git_deleted)
                            .child(format!(
                                "Main worktree ({target_branch}) has {main_dirty} uncommitted change(s). Commit or stash them first."
                            )),
                    )
                    .child(
                        div()
                            .id("wt-merge-goto-main")
                            .h(px(24.0))
                            .px(px(8.0))
                            .rounded(px(5.0))
                            .bg(theme.button_bg)
                            .border_1()
                            .border_color(theme.border_strong)
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex_shrink_0()
                            .flex()
                            .items_center()
                            .text_size(px(11.0))
                            .text_color(theme.text_bright)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.wt_merge_modal = None;
                                    this.open_repository_path(main_path_for_switch.clone(), cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child("Switch to Main"),
                    ),
            );
        }

        // Source worktree dirty toggle
        if source_dirty > 0 {
            let chk_state = if modal.auto_commit_dirty {
                CheckState::Checked
            } else {
                CheckState::Unchecked
            };
            card = card.child(
                div()
                    .id("wt-merge-auto-commit")
                    .px(px(10.0))
                    .py(px(7.5))
                    .rounded(px(7.0))
                    .bg(theme.git_modified.opacity(0.12))
                    .border_1()
                    .border_color(theme.git_modified.opacity(0.35))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .gap(px(7.0))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            if let Some(m) = &mut this.wt_merge_modal {
                                m.auto_commit_dirty = !m.auto_commit_dirty;
                                m.error = None;
                            }
                            cx.notify();
                            cx.stop_propagation();
                        }),
                    )
                    .child(checkbox_visual(chk_state, &theme))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(11.5))
                            .text_color(theme.text_primary)
                            .child(format!(
                                "Auto-commit {source_dirty} uncommitted change(s) in {source_label} before merging"
                            )),
                    ),
            );
        }

        // Strategy selector + plain description
        card = card.child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .child(strategy_row)
                .child(
                    div()
                        .px(px(2.0))
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .child(modal.strategy.description()),
                ),
        );

        // Commit message box (Squash & MergeCommit)
        if needs_msg {
            let ai_busy = modal.ai_generating;
            card = card.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child("Commit message"),
                            )
                            .child(
                                div()
                                    .id("wt-merge-ai-btn")
                                    .h(px(21.0))
                                    .px(px(7.0))
                                    .rounded(px(5.0))
                                    .bg(if ai_busy {
                                        theme.border_focus.opacity(0.20)
                                    } else {
                                        theme.button_bg
                                    })
                                    .border_1()
                                    .border_color(if ai_busy {
                                        theme.border_focus
                                    } else {
                                        theme.border_strong
                                    })
                                    .hover(|s| s.bg(theme.button_hover))
                                    .cursor_pointer()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.0))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.trigger_wt_merge_ai_message(cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child(
                                        svg()
                                            .data(icons::SPARKLES)
                                            .size(px(11.0))
                                            .text_color(theme.border_focus),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.text_bright)
                                            .child(if ai_busy { "Generating…" } else { "AI" }),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .rounded(px(7.0))
                            .bg(theme.input_bg)
                            .border_1()
                            .border_color(theme.border_strong)
                            .overflow_hidden()
                            .child(self.wt_merge_message_input.clone()),
                    ),
            );
        }

        // Cleanup checkbox
        let cleanup_state = if modal.cleanup_after_merge {
            CheckState::Checked
        } else {
            CheckState::Unchecked
        };
        card = card.child(
            div()
                .id("wt-merge-cleanup-toggle")
                .px(px(2.0))
                .py(px(2.0))
                .cursor_pointer()
                .flex()
                .items_center()
                .gap(px(7.0))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        if let Some(m) = &mut this.wt_merge_modal {
                            m.cleanup_after_merge = !m.cleanup_after_merge;
                        }
                        cx.notify();
                        cx.stop_propagation();
                    }),
                )
                .child(checkbox_visual(cleanup_state, &theme))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_secondary)
                        .child("Remove worktree & delete branch after merge"),
                ),
        );

        // Inline error message
        if let Some(err) = &modal.error {
            card = card.child(
                div()
                    .px(px(9.0))
                    .py(px(6.0))
                    .rounded(px(6.0))
                    .bg(gpui::rgba(0xd9434f20))
                    .text_size(px(11.5))
                    .text_color(theme.git_deleted)
                    .child(err.clone()),
            );
        }

        // Footer buttons
        let submit_label = if modal.merging {
            "Merging…"
        } else {
            modal.strategy.label()
        };
        card = card
            .child(div().h(px(1.0)).w_full().bg(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("wt-merge-cancel")
                            .h(px(28.0))
                            .px(px(12.0))
                            .rounded(px(6.0))
                            .bg(theme.button_bg)
                            .border_1()
                            .border_color(theme.border_strong)
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .text_size(px(12.0))
                            .text_color(theme.text_primary)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, window, cx| {
                                    this.wt_merge_modal = None;
                                    window.focus(&this.focus_handle, cx);
                                    cx.notify();
                                    cx.stop_propagation();
                                }),
                            )
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("wt-merge-submit")
                            .h(px(28.0))
                            .px(px(14.0))
                            .rounded(px(6.0))
                            .bg(if can_submit {
                                theme.button_primary
                            } else {
                                theme.button_bg
                            })
                            .hover(|s| {
                                if can_submit {
                                    s.bg(theme.button_primary_hover)
                                } else {
                                    s.bg(theme.button_bg)
                                }
                            })
                            .when(can_submit, |el| el.cursor_pointer())
                            .flex()
                            .items_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if can_submit {
                                gpui::white()
                            } else {
                                theme.text_muted
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    if can_submit {
                                        this.execute_worktree_merge(window, cx);
                                    }
                                    cx.stop_propagation();
                                }),
                            )
                            .child(submit_label),
                    ),
            );

        Some(
            div()
                .id("wt-merge-backdrop")
                .absolute()
                .inset_0()
                .bg(gpui::rgba(0x00000072))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        if !this.wt_merge_modal.as_ref().is_some_and(|m| m.merging) {
                            this.wt_merge_modal = None;
                            window.focus(&this.focus_handle, cx);
                            cx.notify();
                        }
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    // ─── Inline Code Review Comments (Phase 1) ───────────────────────────────

    fn current_review_branch(&self) -> String {
        self.repo_info
            .as_ref()
            .map(|i| i.branch.clone())
            .filter(|b| !b.is_empty())
            .unwrap_or_else(|| "HEAD".to_string())
    }

    fn sync_reviews_for_current_branch(&mut self) {
        let Some(root) = self.repo_root.clone() else {
            return;
        };
        let branch = self.current_review_branch();
        let key = (root.clone(), branch.clone());
        if self.review_loaded_branch.as_ref() == Some(&key) {
            return;
        }
        // Clear any pinned incremental snapshot when switching branches in the same repo.
        if self.review_loaded_branch.is_some() && self.review_snapshot.is_some() {
            self.snapshot_gen = self.snapshot_gen.wrapping_add(1);
            self.review_snapshot = None;
            if self.changes_scope == ChangesScope::Snapshot {
                self.changes_scope = ChangesScope::Working;
            }
        }
        self.review_comments = load_reviews(&root, &branch);
        self.review_loaded_branch = Some(key);
        self.review_draft = None;
    }

    fn persist_reviews(&self) {
        if let Some(root) = &self.repo_root {
            let branch = self.current_review_branch();
            save_reviews(root, &branch, &self.review_comments);
        }
    }

    fn current_working_tree_lines(&self) -> Vec<String> {
        if let Some(ed) = &self.code_editor {
            return ed.lines.clone();
        }
        if let Some(loaded) = &self.diff_loaded {
            return loaded.pair.new_text.lines().map(str::to_string).collect();
        }
        Vec::new()
    }

    fn open_review_draft_for_line(
        &mut self,
        line_no: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file_key) = self.selected_file_path.clone() else {
            return;
        };
        // If user has an active multi-line selection in the right editor that includes this line,
        // automatically anchor the review comment to the full selected line range!
        let anchor = if let Some(ed) = &self.code_editor
            && ed.has_selection()
        {
            let (s, e) = ed.ordered_selection();
            let sel_start = s.line + 1;
            let sel_end = if e.col == 0 && e.line > s.line {
                e.line
            } else {
                e.line + 1
            };
            if line_no >= sel_start && line_no <= sel_end {
                ReviewAnchor::normalized_line_range(sel_start, sel_end)
            } else {
                ReviewAnchor::normalized_line_range(line_no, line_no)
            }
        } else {
            ReviewAnchor::normalized_line_range(line_no, line_no)
        };
        let lines = self.current_working_tree_lines();
        let snippet = extract_code_snippet(&lines, &anchor, 12);
        self.review_draft = Some(ReviewDraft {
            file_path: file_key,
            anchor,
            code_snippet: snippet,
            editing_id: None,
        });
        self.review_popover_open = false;
        self.review_input.update(cx, |i, cx| i.set_text("", cx));
        let fh = self.review_input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn open_review_draft_from_selection_or_file(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(file_key) = self.selected_file_path.clone() else {
            return;
        };
        let anchor = if let Some(ed) = &self.code_editor
            && ed.has_selection()
        {
            let (s, e) = ed.ordered_selection();
            let sel_start = s.line + 1;
            let sel_end = if e.col == 0 && e.line > s.line {
                e.line
            } else {
                e.line + 1
            };
            ReviewAnchor::normalized_line_range(sel_start, sel_end)
        } else if self.right_editor_focus.is_focused(window)
            && let Some(ed) = &self.code_editor
        {
            let ln = ed.cursor.line + 1;
            ReviewAnchor::normalized_line_range(ln, ln)
        } else {
            ReviewAnchor::File
        };
        let lines = self.current_working_tree_lines();
        let snippet = extract_code_snippet(&lines, &anchor, 12);
        self.review_draft = Some(ReviewDraft {
            file_path: file_key,
            anchor,
            code_snippet: snippet,
            editing_id: None,
        });
        self.review_popover_open = false;
        self.review_input.update(cx, |i, cx| i.set_text("", cx));
        let fh = self.review_input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn edit_review_comment(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(existing) = self.review_comments.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        self.review_draft = Some(ReviewDraft {
            file_path: existing.file_path,
            anchor: existing.anchor,
            code_snippet: existing.code_snippet,
            editing_id: Some(existing.id),
        });
        self.review_input
            .update(cx, |i, cx| i.set_text(existing.body, cx));
        let fh = self.review_input.focus_handle(cx);
        window.focus(&fh, cx);
        cx.notify();
    }

    fn save_review_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.review_draft.take() else {
            return;
        };
        let body = self.review_input.read(cx).text().trim().to_string();
        if body.is_empty() {
            window.focus(&self.focus_handle, cx);
            cx.notify();
            return;
        }
        if let Some(edit_id) = draft.editing_id {
            if let Some(c) = self.review_comments.iter_mut().find(|c| c.id == edit_id) {
                c.body = body;
                c.status = ReviewStatus::Pending;
            }
        } else {
            self.review_comments.push(ReviewComment::new(
                draft.file_path,
                draft.anchor,
                draft.code_snippet,
                body,
            ));
        }
        self.review_input.update(cx, |i, cx| i.clear(cx));
        self.persist_reviews();
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn cancel_review_draft(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.review_draft = None;
        self.review_input.update(cx, |i, cx| i.clear(cx));
        window.focus(&self.focus_handle, cx);
        cx.notify();
    }

    fn toggle_review_expanded(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(c) = self.review_comments.iter_mut().find(|c| c.id == id) {
            c.expanded = !c.expanded;
            cx.notify();
        }
    }

    fn toggle_review_resolved(&mut self, id: &str, cx: &mut Context<Self>) {
        // Clicking ✓ on an auto-detected Updated note confirms the AI fix and dismisses it cleanly.
        if self
            .review_comments
            .iter()
            .any(|c| c.id == id && c.status == ReviewStatus::Updated)
        {
            self.delete_review_comment(id, cx);
            return;
        }
        if let Some(c) = self.review_comments.iter_mut().find(|c| c.id == id) {
            c.status = if c.status == ReviewStatus::Resolved {
                ReviewStatus::Pending
            } else {
                ReviewStatus::Resolved
            };
            self.persist_reviews();
            cx.notify();
        }
    }

    fn delete_review_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        self.review_comments.retain(|c| c.id != id);
        if self
            .review_draft
            .as_ref()
            .and_then(|d| d.editing_id.as_deref())
            == Some(id)
        {
            self.review_draft = None;
        }
        if self.review_comments.is_empty() {
            self.review_popover_open = false;
        }
        self.persist_reviews();
        cx.notify();
    }

    fn clear_reviews(&mut self, only_non_pending: bool, cx: &mut Context<Self>) {
        if only_non_pending {
            self.review_comments
                .retain(|c| c.status == ReviewStatus::Pending);
        } else {
            self.review_comments.clear();
            self.review_draft = None;
        }
        if self.review_comments.is_empty() {
            self.review_popover_open = false;
        }
        self.persist_reviews();
        cx.notify();
    }

    fn copy_reviews_for_ai(&mut self, include_copied: bool, cx: &mut Context<Self>) {
        let has_pending = self
            .review_comments
            .iter()
            .any(|c| c.status == ReviewStatus::Pending);

        let targets: Vec<&ReviewComment> = if !include_copied && has_pending {
            self.review_comments
                .iter()
                .filter(|c| c.status == ReviewStatus::Pending)
                .collect()
        } else {
            self.review_comments
                .iter()
                .filter(|c| c.status != ReviewStatus::Resolved)
                .collect()
        };

        if targets.is_empty() {
            self.status_banner = Some(StatusBanner {
                is_error: false,
                message: "No active AI review notes to copy.".to_string(),
            });
            cx.notify();
            return;
        }

        let count = targets.len();
        let prompt = format_review_prompt(&targets);
        cx.write_to_clipboard(ClipboardItem::new_string(prompt));

        for c in &mut self.review_comments {
            if c.status == ReviewStatus::Pending {
                c.status = ReviewStatus::Copied;
            }
        }
        self.review_popover_open = false;
        self.persist_reviews();

        let noun = if count == 1 { "note" } else { "notes" };
        let banner_prefix = format!("Copied {count} AI review {noun}");
        self.status_banner = Some(StatusBanner {
            is_error: false,
            message: format!("{banner_prefix} to clipboard"),
        });
        // Automatically pin a baseline snapshot so subsequent AI agent edits can be reviewed
        // incrementally via the `Since <HH:MM>` scope pill.
        self.capture_review_snapshot_async(
            SnapshotOrigin::CopiedNotes,
            false,
            Some(banner_prefix),
            cx,
        );
    }

    fn jump_to_review_comment(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(comment) = self.review_comments.iter().find(|c| c.id == id).cloned() else {
            return;
        };
        self.active_view = ActiveView::Commit;
        self.sidebar_tab = CommitSidebarTab::Changes;
        self.review_popover_open = false;

        // If the target file isn't present in the currently active scope (e.g. Snapshot mode only
        // shows post-snapshot deltas), switch to the scope containing the file so its diff loads.
        let active_keys = self.ordered_commit_file_keys();
        if !active_keys.iter().any(|k| k == &comment.file_path) {
            if self
                .all_changed_file_keys()
                .iter()
                .any(|k| k == &comment.file_path)
            {
                self.changes_scope = ChangesScope::Working;
                self.changes_scope_user_pinned = true;
            } else if self
                .branch_review_files
                .iter()
                .any(|f| f.path == comment.file_path)
            {
                self.changes_scope = ChangesScope::BranchReview;
                self.changes_scope_user_pinned = true;
            }
        }

        let target_line = comment.anchor.start_line();
        if self.selected_file_path.as_deref() != Some(comment.file_path.as_str()) {
            self.save_inline_edits(cx);
            self.selected_file_path = Some(comment.file_path.clone());
            self.expanded_folds.clear();
            self.load_selected_commit_diff_async(cx);
        } else if let Some(ln) = target_line
            && let Some(loaded) = &self.diff_loaded
        {
            let file_comments: Vec<ReviewComment> = self
                .review_comments
                .iter()
                .filter(|c| c.file_path == comment.file_path)
                .cloned()
                .collect();
            let lh = metrics::code_line_height(self.code_font_size);
            if let Some(disp_row) = side_by_side_display_row_for_line(
                &loaded.diff,
                &file_comments,
                self.review_draft.as_ref(),
                lh,
                ln,
            ) {
                self.diff_right_scroll
                    .scroll_to_item(disp_row, ScrollStrategy::Center);
            }
        }
        cx.notify();
    }

    fn render_review_popover(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.review_popover_open {
            return None;
        }
        let theme = self.theme;
        let pending_count = self
            .review_comments
            .iter()
            .filter(|c| c.status == ReviewStatus::Pending)
            .count();
        let active_count = self
            .review_comments
            .iter()
            .filter(|c| c.status != ReviewStatus::Resolved)
            .count();
        let sent_or_resolved = self
            .review_comments
            .iter()
            .filter(|c| c.status != ReviewStatus::Pending)
            .count();
        let total = self.review_comments.len();

        // Group comments by file_path preserving sorted deterministic order
        let mut by_file: std::collections::BTreeMap<&str, Vec<&ReviewComment>> =
            std::collections::BTreeMap::new();
        for c in &self.review_comments {
            by_file.entry(c.file_path.as_str()).or_default().push(c);
        }

        let mut list = div()
            .id("review-popover-list")
            .w_full()
            .max_h(px(360.0))
            .overflow_y_scroll()
            .track_scroll(&self.review_popover_scroll)
            .p(px(8.0))
            .flex()
            .flex_col()
            .gap(px(8.0));

        if by_file.is_empty() {
            list = list.child(
                div()
                    .py(px(20.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("No AI review notes yet."),
            );
        } else {
            for (file_idx, (file_path, mut items)) in by_file.into_iter().enumerate() {
                items.sort_by_key(|c| match c.anchor {
                    ReviewAnchor::File => (0usize, 0usize),
                    ReviewAnchor::LineRange {
                        start_line,
                        end_line,
                    } => (start_line, end_line),
                });

                let mut group_col = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .px(px(4.0))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .child(file_type_icon(file_path, &theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme.text_secondary)
                                    .child(file_path.to_string()),
                            ),
                    );

                for (item_idx, c) in items.into_iter().enumerate() {
                    let is_resolved = c.status == ReviewStatus::Resolved;
                    let is_updated = c.status == ReviewStatus::Updated;
                    let (badge_bg, badge_fg) = match c.status {
                        ReviewStatus::Pending => {
                            (theme.border_focus.opacity(0.16), theme.border_focus)
                        }
                        ReviewStatus::Copied => (theme.surface_elevated, theme.text_secondary),
                        ReviewStatus::Updated | ReviewStatus::Resolved => {
                            (theme.git_added.opacity(0.16), theme.git_added)
                        }
                    };
                    let id_jump = c.id.clone();
                    let id_res = c.id.clone();
                    let id_del = c.id.clone();
                    let snippet_preview = c.body.lines().next().unwrap_or("").to_string();

                    group_col = group_col.child(
                        div()
                            .id(SharedString::from(format!("rev-pop-{file_idx}-{item_idx}")))
                            .w_full()
                            .px(px(8.0))
                            .py(px(6.0))
                            .rounded(px(6.0))
                            .bg(theme.editor_bg)
                            .border_1()
                            .border_color(if is_updated {
                                theme.git_added.opacity(0.35)
                            } else {
                                theme.border
                            })
                            .hover(|s| s.bg(theme.list_hover))
                            .cursor_pointer()
                            .flex()
                            .flex_col()
                            .gap(px(3.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.jump_to_review_comment(&id_jump, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(6.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(
                                                div()
                                                    .font(crate::ui_helpers::code_font(
                                                        FontWeight::MEDIUM,
                                                        gpui::FontStyle::Normal,
                                                    ))
                                                    .text_size(px(10.5))
                                                    .text_color(theme.text_secondary)
                                                    .child(c.anchor.short_label()),
                                            )
                                            .child(
                                                div()
                                                    .px(px(5.0))
                                                    .py(px(0.5))
                                                    .rounded(px(4.0))
                                                    .bg(badge_bg)
                                                    .text_size(px(9.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(badge_fg)
                                                    .child(c.status.label()),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(2.0))
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "rev-pop-res-{file_idx}-{item_idx}"
                                                    )))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded(px(4.0))
                                                    .hover(|s| s.bg(theme.button_hover))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.toggle_review_resolved(&id_res, cx);
                                                            cx.stop_propagation();
                                                        }),
                                                    )
                                                    .child(
                                                        svg()
                                                            .data(icons::CHECK)
                                                            .size(px(11.5))
                                                            .text_color(if is_resolved || is_updated {
                                                                theme.git_added
                                                            } else {
                                                                theme.text_muted
                                                            }),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .id(SharedString::from(format!(
                                                        "rev-pop-del-{file_idx}-{item_idx}"
                                                    )))
                                                    .w(px(20.0))
                                                    .h(px(20.0))
                                                    .rounded(px(4.0))
                                                    .hover(|s| s.bg(theme.button_hover))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, _, cx| {
                                                            this.delete_review_comment(&id_del, cx);
                                                            cx.stop_propagation();
                                                        }),
                                                    )
                                                    .child(
                                                        svg()
                                                            .data(icons::TRASH)
                                                            .size(px(11.5))
                                                            .text_color(theme.text_muted),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(12.0))
                                    .text_color(if is_resolved {
                                        theme.text_muted
                                    } else {
                                        theme.text_primary
                                    })
                                    .child(snippet_preview),
                            ),
                    );
                }
                list = list.child(group_col);
            }
        }

        let card = div()
            .id("review-popover-card")
            .absolute()
            .top(px(metrics::TOP_BAR_HEIGHT + 4.0))
            .right(px(64.0))
            .w(px(380.0))
            .rounded(px(10.0))
            .bg(theme.panel_bg)
            .border_1()
            .border_color(theme.border_strong)
            .shadow_lg()
            .overflow_hidden()
            .flex()
            .flex_col()
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                cx.stop_propagation();
            })
            // Header
            .child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(9.0))
                    .border_b_1()
                    .border_color(theme.border)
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
                                    .size(px(13.5))
                                    .text_color(theme.border_focus),
                            )
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.text_bright)
                                    .child(format!("AI Review Notes ({total})")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .when(sent_or_resolved > 0, |el| {
                                el.child(
                                    div()
                                        .id("rev-clear-sent")
                                        .px(px(6.0))
                                        .py(px(2.0))
                                        .rounded(px(4.0))
                                        .hover(|s| s.bg(theme.button_hover))
                                        .cursor_pointer()
                                        .text_size(px(11.0))
                                        .text_color(theme.text_secondary)
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _, _, cx| {
                                                this.clear_reviews(true, cx);
                                                cx.stop_propagation();
                                            }),
                                        )
                                        .child("Clear Copied"),
                                )
                            })
                            .child(
                                div()
                                    .id("rev-clear-all")
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .hover(|s| s.bg(theme.button_hover))
                                    .cursor_pointer()
                                    .text_size(px(11.0))
                                    .text_color(theme.error_fg)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.clear_reviews(false, cx);
                                            cx.stop_propagation();
                                        }),
                                    )
                                    .child("Clear All"),
                            ),
                    ),
            )
            .child(list)
            // Footer Actions
            .child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(8.0))
                    .border_t_1()
                    .border_color(theme.border)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        div()
                            .id("rev-copy-all")
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(theme.button_bg)
                            .border_1()
                            .border_color(theme.border_strong)
                            .hover(|s| s.bg(theme.button_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .text_size(px(11.5))
                            .text_color(theme.text_secondary)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.copy_reviews_for_ai(true, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(format!("Copy All ({active_count})")),
                    )
                    .child(
                        div()
                            .id("rev-copy-pending")
                            .flex_1()
                            .h(px(28.0))
                            .px(px(10.0))
                            .rounded(px(7.0))
                            .bg(if pending_count > 0 {
                                theme.button_primary
                            } else {
                                theme.button_bg
                            })
                            .hover(|s| {
                                s.bg(if pending_count > 0 {
                                    theme.button_primary_hover
                                } else {
                                    theme.button_hover
                                })
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(5.0))
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(if pending_count > 0 {
                                gpui::white()
                            } else {
                                theme.text_secondary
                            })
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.copy_reviews_for_ai(false, cx);
                                    cx.stop_propagation();
                                }),
                            )
                            .child(
                                svg()
                                    .data(icons::COPY)
                                    .size(px(12.0))
                                    .text_color(if pending_count > 0 {
                                        gpui::white()
                                    } else {
                                        theme.text_secondary
                                    }),
                            )
                            .child(if pending_count > 0 {
                                format!("Copy Pending ({pending_count})")
                            } else {
                                "All Copied".to_string()
                            }),
                    ),
            );

        Some(
            div()
                .id("review-popover-backdrop")
                .absolute()
                .inset_0()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.review_popover_open = false;
                        cx.notify();
                    }),
                )
                .child(card)
                .into_any_element(),
        )
    }

    fn render_floating_toast(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let banner = self.status_banner.clone()?;

        // Auto-schedule dismiss timer whenever a new toast message appears
        if self.toast_last_seen.as_deref() != Some(banner.message.as_str()) {
            self.toast_last_seen = Some(banner.message.clone());
            self.toast_gen = self.toast_gen.wrapping_add(1);
            let epoch = self.toast_gen;
            let delay_ms = if banner.is_error { 4500 } else { 2600 };
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(delay_ms))
                    .await;
                let _ = this.update(cx, |app, cx| {
                    if app.toast_gen == epoch {
                        app.status_banner = None;
                        app.toast_last_seen = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }

        let theme = self.theme;
        let dot_color = if banner.is_error {
            theme.error_fg
        } else {
            theme.git_added
        };
        let border_color = if banner.is_error {
            theme.error_fg
        } else {
            theme.border_strong
        };

        Some(
            div()
                .absolute()
                .bottom(px(16.0))
                .right(px(18.0))
                .max_w(px(420.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(border_color)
                .shadow_lg()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    div()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_shrink_0()
                        .rounded_full()
                        .bg(dot_color),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_size(px(12.0))
                        .text_color(theme.text_bright)
                        .child(banner.message),
                )
                .child(
                    div()
                        .id("toast-dismiss")
                        .cursor_pointer()
                        .text_size(px(11.0))
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_bright))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.status_banner = None;
                                this.toast_last_seen = None;
                                cx.notify();
                                cx.stop_propagation();
                            }),
                        )
                        .child("✕"),
                )
                .into_any_element(),
        )
    }
}

#[cfg(target_os = "windows")]
fn configure_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_cmd: &mut Command) {}

fn extract_blob_to_preview_file(
    repo_root: &std::path::Path,
    rev: &str,
    rel_path: &str,
) -> anyhow::Result<PathBuf> {
    let spec = format!("{rev}:{rel_path}");
    let mut cmd = Command::new("git");
    configure_no_window(&mut cmd);
    let out = cmd
        .current_dir(repo_root)
        .args(["cat-file", "blob", &spec])
        .output()?;
    if !out.status.success() {
        anyhow::bail!(
            "git cat-file failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let dir = std::env::temp_dir().join("gitty-preview");
    std::fs::create_dir_all(&dir)?;
    let fname = std::path::Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("preview.bin");
    let short_rev: String = rev.chars().take(8).collect();
    let dest = dir.join(format!("{short_rev}-{fname}"));
    std::fs::write(&dest, &out.stdout)?;
    Ok(dest)
}

fn launch_macos_preview(path: &std::path::Path, mode: &str) -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    {
        match mode {
            "quicklook" => {
                Command::new("qlmanage")
                    .arg("-p")
                    .arg(path)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn()?;
            }
            "reveal" => {
                Command::new("open").args(["-R"]).arg(path).spawn()?;
            }
            _ => {
                Command::new("open").arg(path).spawn()?;
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        // Strip `\\?\` verbatim prefix and convert any `/` from Git relative paths into `\`
        // because `explorer.exe` and `cmd /C start` do not normalize verbatim paths.
        let clean_path = strip_windows_verbatim_prefix(path.to_path_buf());
        let win_str = clean_path.to_string_lossy().replace('/', "\\");
        match mode {
            "reveal" => {
                let mut cmd = Command::new("explorer");
                let safe = win_str.replace('"', "");
                cmd.raw_arg(format!("/select,\"{safe}\""));
                cmd.spawn()?;
            }
            _ => {
                let mut cmd = Command::new("cmd");
                configure_no_window(&mut cmd);
                cmd.args(["/C", "start", ""]).arg(&win_str).spawn()?;
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let target = if mode == "reveal" {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        Command::new("xdg-open").arg(target).spawn()?;
    }
    Ok(())
}

/// Encode `(repo_rel, file_path)` into a unique selection/check key.
/// Root repository (`repo_rel == ""`) keeps plain `file_path` for 100% compatibility.
pub(crate) fn make_file_key(repo_rel: &str, path: &str) -> String {
    if repo_rel.is_empty() {
        path.to_string()
    } else {
        format!("{repo_rel}::{path}")
    }
}

/// Split an encoded key back into `(repo_rel, file_path)`.
pub(crate) fn split_file_key(key: &str) -> (&str, &str) {
    match key.split_once("::") {
        Some((r, p)) => (r, p),
        None => ("", key),
    }
}

enum FlatCommitRow {
    Repo {
        rel_path: String,
        name: String,
        branch: String,
        count: usize,
        collapsed: bool,
        check_state: CheckState,
        all_keys: Vec<String>,
    },
    Group {
        is_unversioned: bool,
        title: &'static str,
        count: usize,
        collapsed: bool,
        check_state: CheckState,
        paths: Vec<String>,
    },
    Dir {
        name: String,
        full_path: String,
        file_count: usize,
        depth: usize,
        collapsed: bool,
        check_state: CheckState,
        nested_paths: Vec<String>,
    },
    File {
        repo_rel: String,
        file_key: String,
        display_name: String,
        file: ChangedFile,
        depth: usize,
        check_state: CheckState,
    },
}

fn flatten_commit_tree_rows(
    repo_rel: &str,
    nodes: &[FileTreeNode],
    depth: usize,
    collapsed_dirs: &HashSet<String>,
    checked_files: &HashSet<String>,
    partial_keys: &HashSet<String>,
    out: &mut Vec<FlatCommitRow>,
) {
    for node in nodes {
        match node {
            FileTreeNode::Directory {
                name,
                full_path,
                children,
                file_count,
            } => {
                let dir_key = make_file_key(repo_rel, full_path);
                let collapsed = collapsed_dirs.contains(&dir_key);
                let mut raw_nested = Vec::new();
                collect_node_paths(node, &mut raw_nested);
                let nested: Vec<String> = raw_nested
                    .into_iter()
                    .map(|p| make_file_key(repo_rel, &p))
                    .collect();
                let state = compute_group_check_state(&nested, checked_files, partial_keys);
                out.push(FlatCommitRow::Dir {
                    name: name.clone(),
                    full_path: dir_key,
                    file_count: *file_count,
                    depth,
                    collapsed,
                    check_state: state,
                    nested_paths: nested,
                });
                if !collapsed {
                    flatten_commit_tree_rows(
                        repo_rel,
                        children,
                        depth + 1,
                        collapsed_dirs,
                        checked_files,
                        partial_keys,
                        out,
                    );
                }
            }
            FileTreeNode::File { name, file } => {
                let file_key = make_file_key(repo_rel, &file.path);
                let state = if partial_keys.contains(&file_key) {
                    CheckState::Indeterminate
                } else if checked_files.contains(&file_key) {
                    CheckState::Checked
                } else {
                    CheckState::Unchecked
                };
                out.push(FlatCommitRow::File {
                    repo_rel: repo_rel.to_string(),
                    file_key,
                    display_name: name.clone(),
                    file: file.clone(),
                    depth,
                    check_state: state,
                });
            }
        }
    }
}

fn user_home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn cli_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "gitty.exe"
    } else {
        "gitty"
    }
}

struct CliInstallOutcome {
    dest: PathBuf,
    updated_shell_profile: bool,
}

fn cli_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/opt/homebrew/bin"));
        dirs.push(PathBuf::from("/usr/local/bin"));
    }
    #[cfg(not(target_os = "windows"))]
    if let Some(home) = user_home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if !dir.as_os_str().is_empty() && !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
    }
    dirs
}

fn is_cli_present_in_dirs(dirs: &[PathBuf]) -> bool {
    let name = cli_binary_name();
    let current_exe = std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    dirs.iter().any(|dir| {
        let candidate = dir.join(name);
        // `is_file()` follows symlinks, so dangling symlinks return false and trigger reinstall.
        if !candidate.is_file() {
            return false;
        }
        // On case-insensitive filesystems (Windows NTFS), `{app}\Gitty.exe` must not match `gitty.exe`.
        if let Some(ref me) = current_exe {
            let resolved = std::fs::canonicalize(&candidate).unwrap_or(candidate);
            if &resolved == me {
                return false;
            }
        }
        true
    })
}

fn is_gitty_cli_installed() -> bool {
    is_cli_present_in_dirs(&cli_search_dirs())
}

#[cfg(any(not(target_os = "windows"), test))]
fn link_cli_into_dir(
    gitty_src: &std::path::Path,
    bin_dir: &std::path::Path,
) -> std::io::Result<PathBuf> {
    let dest = bin_dir.join(cli_binary_name());
    if dest.exists() || dest.symlink_metadata().is_ok() {
        std::fs::remove_file(&dest)?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(gitty_src, &dest)?;
    }
    #[cfg(not(unix))]
    {
        std::fs::copy(gitty_src, &dest)?;
    }
    Ok(dest)
}

#[cfg(any(not(target_os = "windows"), test))]
fn ensure_zshrc_has_local_bin(home: &std::path::Path) -> bool {
    let zshrc = home.join(".zshrc");
    let zprofile = home.join(".zprofile");
    for profile in [&zshrc, &zprofile] {
        if let Ok(content) = std::fs::read_to_string(profile)
            && content.contains(".local/bin")
        {
            return false;
        }
    }
    use std::io::Write;
    let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&zshrc)
    else {
        return false;
    };
    let snippet = "\n# Added by Gitty\nexport PATH=\"$HOME/.local/bin:$PATH\"\n";
    file.write_all(snippet.as_bytes()).is_ok()
}

#[cfg(target_os = "windows")]
fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        return PathBuf::from(format!(r"\\{unc}"));
    }
    if let Some(stripped) = s.strip_prefix(r"\\?\") {
        return PathBuf::from(stripped);
    }
    path
}

#[cfg(target_os = "windows")]
fn add_dir_to_windows_user_path(
    dir: &std::path::Path,
    legacy_dir_to_remove: Option<&std::path::Path>,
) -> anyhow::Result<bool> {
    let dir_str = dir.to_string_lossy().replace('\'', "''");
    let legacy_str = legacy_dir_to_remove
        .map(|p| p.to_string_lossy().replace('\'', "''"))
        .unwrap_or_default();
    let script = format!(
        "$dir = '{dir_str}'; \
         $legacy = '{legacy_str}'; \
         $cur = [Environment]::GetEnvironmentVariable('Path', 'User'); \
         $parts = @(if ($cur) {{ $cur -split ';' | Where-Object {{ $_ -ne '' }} }}); \
         $filtered = @(if ($legacy -ne '' -and ($legacy -ine $dir)) {{ $parts | Where-Object {{ $_ -ine $legacy }} }} else {{ $parts }}); \
         $changed = ($filtered.Count -ne $parts.Count); \
         if ($filtered -notcontains $dir) {{ \
           $filtered = @($filtered + $dir); \
           $changed = $true \
         }}; \
         if ($changed) {{ \
           $next = $filtered -join ';'; \
           [Environment]::SetEnvironmentVariable('Path', $next, 'User'); \
           Write-Output 'UPDATED' \
         }} else {{ Write-Output 'EXISTS' }}"
    );
    let mut cmd = Command::new("powershell");
    configure_no_window(&mut cmd);
    let out = cmd
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()?;
    if !out.status.success() {
        anyhow::bail!(
            "failed to update user PATH: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).contains("UPDATED"))
}

fn install_gitty_cli() -> anyhow::Result<CliInstallOutcome> {
    let exe = std::env::current_exe()?;
    let exe_canon = std::fs::canonicalize(&exe).unwrap_or_else(|_| exe.clone());
    let exe_dir = exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("cannot determine executable directory"))?;

    let cli_name = cli_binary_name();
    // Check macOS bundle (`Contents/Resources/bin/gitty`), Windows (`bin/gitty.exe`), then sibling `gitty`
    let candidates = [
        exe_dir.join("../Resources/bin").join(cli_name),
        exe_dir.join("bin").join(cli_name),
        exe_dir.join(cli_name),
    ];
    let gitty_src = candidates
        .into_iter()
        .find(|p| {
            if !p.is_file() {
                return false;
            }
            let resolved = std::fs::canonicalize(p).unwrap_or_else(|_| p.clone());
            resolved != exe_canon
        })
        .ok_or_else(|| {
            anyhow::anyhow!(
                "{cli_name} CLI binary not found near {}. Reinstall Gitty or build the workspace.",
                exe_dir.display()
            )
        })?;
    let gitty_src = std::fs::canonicalize(&gitty_src).unwrap_or(gitty_src);

    #[cfg(target_os = "windows")]
    {
        let clean_src = strip_windows_verbatim(gitty_src);
        let bin_dir = clean_src
            .parent()
            .map(PathBuf::from)
            .unwrap_or_else(|| strip_windows_verbatim(exe_dir.to_path_buf()));
        let clean_exe_dir = strip_windows_verbatim(exe_dir.to_path_buf());
        let legacy_dir = (clean_exe_dir != bin_dir).then_some(clean_exe_dir.as_path());
        let updated = add_dir_to_windows_user_path(&bin_dir, legacy_dir)?;
        Ok(CliInstallOutcome {
            dest: clean_src,
            updated_shell_profile: updated,
        })
    }

    #[cfg(not(target_os = "windows"))]
    {
        // 1. Prefer standard macOS PATH directories if already user-writable (zero shell-config edits).
        #[cfg(target_os = "macos")]
        for system_dir in [
            std::path::Path::new("/opt/homebrew/bin"),
            std::path::Path::new("/usr/local/bin"),
        ] {
            if system_dir.is_dir()
                && let Ok(dest) = link_cli_into_dir(&gitty_src, system_dir)
            {
                return Ok(CliInstallOutcome {
                    dest,
                    updated_shell_profile: false,
                });
            }
        }

        // 2. Fallback to ~/.local/bin (always user-writable) and ensure ~/.zshrc adds it to PATH.
        let home = user_home_dir()
            .ok_or_else(|| anyhow::anyhow!("HOME environment variable not set"))?;
        let bin_dir = home.join(".local/bin");
        std::fs::create_dir_all(&bin_dir)?;
        let dest = link_cli_into_dir(&gitty_src, &bin_dir)?;
        let already_in_path = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).any(|d| d == bin_dir))
            .unwrap_or(false);
        let updated_shell_profile = if already_in_path {
            false
        } else {
            ensure_zshrc_has_local_bin(&home)
        };

        Ok(CliInstallOutcome {
            dest,
            updated_shell_profile,
        })
    }
}

fn gitty_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        return Some(appdata.join("gitty").join("config"));
    }
    user_home_dir().map(|h| h.join(".config/gitty/config"))
}

/// Dedicated marker file for `last_seen_version` so an older Gitty process rewriting `config`
/// can never wipe out upgrade-notes acknowledgement.
fn gitty_last_seen_version_path() -> Option<PathBuf> {
    gitty_config_path().and_then(|p| p.parent().map(|dir| dir.join("last_seen_version")))
}

fn read_last_seen_version_marker() -> Option<String> {
    let path = gitty_last_seen_version_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    let v = raw.trim();
    if v.is_empty() {
        None
    } else {
        Some(v.to_string())
    }
}

fn persist_last_seen_version_monotonic(candidate: &str) -> Option<String> {
    let existing = read_last_seen_version_marker();
    let merged = pick_higher_version(existing.as_deref(), Some(candidate))?;
    if existing.as_deref() != Some(merged.as_str())
        && let Some(path) = gitty_last_seen_version_path()
    {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&path, format!("{merged}\n"));
    }
    Some(merged)
}

fn load_gitty_config() -> GittyConfig {
    let marker_ver = read_last_seen_version_marker();
    let mut cfg = GittyConfig {
        exists: false,
        theme_pref: ThemePreference::System,
        recent_repos: Vec::new(),
        window_geometry: SavedWindowGeometry::default(),
        last_seen_version: marker_ver.clone(),
        preferred_editor: ExternalEditorId::Auto,
    };
    let Some(path) = gitty_config_path() else {
        return cfg;
    };
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return cfg;
    };
    cfg.exists = true;
    for line in raw.lines() {
        if let Some(val) = line.strip_prefix("theme=") {
            cfg.theme_pref = ThemePreference::parse(val);
        } else if let Some(val) = line.strip_prefix("window_size=") {
            if let Some((w_s, h_s)) = val.trim().split_once(',')
                && let (Ok(w), Ok(h)) = (w_s.trim().parse::<f32>(), h_s.trim().parse::<f32>())
            {
                cfg.window_geometry = SavedWindowGeometry::clamped(w, h, cfg.window_geometry.maximized);
            }
        } else if let Some(val) = line.strip_prefix("window_maximized=") {
            cfg.window_geometry.maximized = matches!(val.trim(), "1" | "true" | "yes");
        } else if let Some(val) = line.strip_prefix("last_seen_version=") {
            let v = val.trim();
            if !v.is_empty() {
                cfg.last_seen_version =
                    pick_higher_version(cfg.last_seen_version.as_deref(), Some(v));
            }
        } else if let Some(val) = line.strip_prefix("editor=") {
            cfg.preferred_editor = ExternalEditorId::from_config_key(val);
        } else if let Some(val) = line.strip_prefix("recent=") {
            let pb = PathBuf::from(val.trim());
            if pb.is_dir() && !cfg.recent_repos.contains(&pb) {
                cfg.recent_repos.push(pb);
            }
        }
    }
    cfg.recent_repos.truncate(10);
    cfg
}

fn save_gitty_config(
    pref: ThemePreference,
    recents: &[PathBuf],
    geom: SavedWindowGeometry,
    last_seen_version: Option<&str>,
    preferred_editor: ExternalEditorId,
) {
    let Some(path) = gitty_config_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let marker_ver = read_last_seen_version_marker();
    let merged_ver = pick_higher_version(marker_ver.as_deref(), last_seen_version);
    if let Some(ref ver) = merged_ver {
        persist_last_seen_version_monotonic(ver);
    }
    let mut buf = format!(
        "theme={}\nwindow_size={},{}\nwindow_maximized={}\neditor={}\n",
        pref.as_str(),
        geom.width.round() as u32,
        geom.height.round() as u32,
        geom.maximized,
        preferred_editor.config_key(),
    );
    if let Some(ref ver) = merged_ver {
        buf.push_str("last_seen_version=");
        buf.push_str(ver);
        buf.push('\n');
    }
    for p in recents.iter().take(10) {
        buf.push_str("recent=");
        buf.push_str(&p.to_string_lossy());
        buf.push('\n');
    }
    let _ = std::fs::write(&path, buf);
}

fn shorten_home_path(p: &std::path::Path) -> String {
    let clean = strip_windows_verbatim_prefix(p.to_path_buf());
    let s = clean.to_string_lossy();
    if let Some(home) = user_home_dir() {
        let h = home.to_string_lossy();
        if let Some(rest) = s.strip_prefix(h.as_ref()) {
            return format!("~{rest}");
        }
    }
    s.into_owned()
}

fn wt_is_missing_path(p: &std::path::Path) -> bool {
    !p.exists()
}

pub fn normalize_optional_initial_path(raw: Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = raw {
        return Some(canonicalize_clean(&p));
    }
    // When launched directly from Finder/Spotlight (no CLI path arg), cwd is `/` or `$HOME`.
    // Only auto-open cwd if it is actually inside a Git repository; otherwise show Welcome picker!
    let cwd = std::env::current_dir().ok()?;
    let root = discover_repo_root(&cwd).ok()?;
    Some(canonicalize_clean(&root))
}

fn collect_tree_file_keys(repo_rel: &str, nodes: &[FileTreeNode], out: &mut Vec<String>) {
    for node in nodes {
        match node {
            FileTreeNode::Directory { children, .. } => {
                collect_tree_file_keys(repo_rel, children, out);
            }
            FileTreeNode::File { file, .. } => {
                out.push(make_file_key(repo_rel, &file.path));
            }
        }
    }
}

fn collect_tree_changed_files(nodes: &[FileTreeNode], out: &mut Vec<ChangedFile>) {
    for node in nodes {
        match node {
            FileTreeNode::Directory { children, .. } => {
                collect_tree_changed_files(children, out);
            }
            FileTreeNode::File { file, .. } => {
                out.push(file.clone());
            }
        }
    }
}

fn pick_history_target_file(files: &[ChangedFile], path_filter: &str) -> Option<ChangedFile> {
    let trimmed = path_filter.trim();
    if trimmed.is_empty() {
        return files.first().cloned();
    }
    if let Some(exact) = files.iter().find(|f| f.path == trimmed) {
        return Some(exact.clone());
    }
    if let Some(renamed) = files
        .iter()
        .find(|f| f.old_path.as_deref() == Some(trimmed))
    {
        return Some(renamed.clone());
    }
    let target_base = trimmed.rsplit('/').next().unwrap_or(trimmed);
    if let Some(by_base) = files
        .iter()
        .find(|f| f.path.rsplit('/').next().unwrap_or(&f.path) == target_base)
    {
        return Some(by_base.clone());
    }
    files.first().cloned()
}

#[cfg(test)]
mod cli_install_tests {
    use super::*;

    #[test]
    fn tree_visual_order_places_dirs_before_root_files() {
        let mk = |path: &str| ChangedFile {
            path: path.to_string(),
            old_path: None,
            status: FileStatus::Modified,
        };
        // Raw alphabetical order would be: app/build.gradle, app/src/A.kt, app/src/B.kt, README.md
        // Visual tree order places subdir `app/src` BEFORE sibling file `app/build.gradle`, and `app` BEFORE `README.md`.
        let files = vec![
            mk("README.md"),
            mk("app/build.gradle"),
            mk("app/src/A.kt"),
            mk("app/src/B.kt"),
        ];
        let tree = build_file_tree(&files, true);
        let mut keys = Vec::new();
        collect_tree_file_keys("", &tree, &mut keys);
        assert_eq!(
            keys,
            vec![
                "app/src/A.kt",
                "app/src/B.kt",
                "app/build.gradle",
                "README.md",
            ]
        );
    }

    #[test]
    fn pick_history_target_matches_exact_rename_and_basename() {
        let mk = |path: &str, old: Option<&str>| ChangedFile {
            path: path.to_string(),
            old_path: old.map(str::to_string),
            status: FileStatus::Modified,
        };
        let files = vec![
            mk("README.md", None),
            mk("crates/app/src/app_view.rs", None),
            mk("crates/app/src/new_diff.rs", Some("crates/app/src/diff.rs")),
        ];
        assert_eq!(
            pick_history_target_file(&files, "crates/app/src/app_view.rs")
                .unwrap()
                .path,
            "crates/app/src/app_view.rs"
        );
        assert_eq!(
            pick_history_target_file(&files, "crates/app/src/diff.rs")
                .unwrap()
                .path,
            "crates/app/src/new_diff.rs"
        );
        assert_eq!(
            pick_history_target_file(&files, "old_dir/app_view.rs")
                .unwrap()
                .path,
            "crates/app/src/app_view.rs"
        );
    }

    #[test]
    fn detects_missing_dangling_and_valid_cli_symlinks() {
        let root = std::env::temp_dir().join(format!(
            "gitty-cli-detect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let bin_dir = root.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();

        // 1. Empty directory -> not installed
        assert!(!is_cli_present_in_dirs(std::slice::from_ref(&bin_dir)));

        // 2. Dangling symlink -> treated as not installed
        #[cfg(unix)]
        {
            let missing_target = root.join("nonexistent-gitty");
            std::os::unix::fs::symlink(&missing_target, bin_dir.join("gitty")).unwrap();
            assert!(!is_cli_present_in_dirs(std::slice::from_ref(&bin_dir)));
        }

        // 3. Valid binary target -> link_cli_into_dir replaces dangling link & detection succeeds
        let fake_cli = root.join("bundled-gitty");
        std::fs::write(&fake_cli, b"#!/bin/sh\n").unwrap();
        let dest = link_cli_into_dir(&fake_cli, &bin_dir).unwrap();
        assert_eq!(dest, bin_dir.join(cli_binary_name()));
        assert!(is_cli_present_in_dirs(std::slice::from_ref(&bin_dir)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn ensure_zshrc_appends_local_bin_idempotently() {
        let home = std::env::temp_dir().join(format!(
            "gitty-zshrc-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&home).unwrap();

        assert!(ensure_zshrc_has_local_bin(&home));
        let content = std::fs::read_to_string(home.join(".zshrc")).unwrap();
        assert!(content.contains(".local/bin"));

        // Second call should be a no-op
        assert!(!ensure_zshrc_has_local_bin(&home));
        assert_eq!(std::fs::read_to_string(home.join(".zshrc")).unwrap(), content);

        let _ = std::fs::remove_dir_all(&home);
    }
}
