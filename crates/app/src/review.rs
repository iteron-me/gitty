//! Local AI code-review notes store, automatic lifecycle tracker, and LLM prompt formatter.
//!
//! Notes are persisted outside the Git working tree (under `~/.config/gitty/reviews/`
//! on macOS/Linux or `%APPDATA%\gitty\reviews\` on Windows), keyed by repository root +
//! branch name so they never dirty `git status`, survive restarts, and can be read/updated
//! directly by a future `gitty mcp` server in Phase 2.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

static NEXT_COMMENT_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    /// Newly written note waiting to be copied for AI.
    Pending,
    /// Already copied to clipboard for AI; awaiting code edit.
    #[serde(alias = "sent")]
    Copied,
    /// Anchored lines changed on disk after copying; auto-collapsed into a 1-line confirmation bar.
    Updated,
    /// Manually marked resolved by the user.
    Resolved,
}

impl ReviewStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::Copied => "Copied",
            Self::Updated => "Updated",
            Self::Resolved => "Resolved",
        }
    }
}

/// Where an AI review note attaches inside a file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ReviewAnchor {
    /// 1-based inclusive line range in the Working Tree file.
    LineRange { start_line: usize, end_line: usize },
    /// General comment applying to the whole file.
    File,
}

impl ReviewAnchor {
    pub fn normalized_line_range(a: usize, b: usize) -> Self {
        let lo = a.min(b).max(1);
        let hi = a.max(b).max(1);
        Self::LineRange {
            start_line: lo,
            end_line: hi,
        }
    }

    /// 1-based line below which the inline card renders (`None` for file-level comments).
    pub fn display_after_line(&self) -> Option<usize> {
        match self {
            Self::LineRange { end_line, .. } => Some(*end_line),
            Self::File => None,
        }
    }

    pub fn start_line(&self) -> Option<usize> {
        match self {
            Self::LineRange { start_line, .. } => Some(*start_line),
            Self::File => None,
        }
    }

    pub fn short_label(&self) -> String {
        match self {
            Self::LineRange {
                start_line,
                end_line,
            } if start_line == end_line => format!("L{start_line}"),
            Self::LineRange {
                start_line,
                end_line,
            } => format!("L{start_line}-L{end_line}"),
            Self::File => "File".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewComment {
    pub id: String,
    /// File key matching Gitty's commit tree key (relative path, or `subrepo/path`).
    pub file_path: String,
    pub anchor: ReviewAnchor,
    /// Exact code lines captured when the comment was created (used both for AI prompt precision
    /// and to detect when AI has updated those lines on disk).
    pub code_snippet: String,
    pub body: String,
    pub status: ReviewStatus,
    pub created_at: i64,
    /// Transient UI state: whether an `Updated` 1-line bar is temporarily expanded to inspect the note.
    #[serde(skip)]
    pub expanded: bool,
}

impl ReviewComment {
    pub fn new(
        file_path: impl Into<String>,
        anchor: ReviewAnchor,
        code_snippet: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let seq = NEXT_COMMENT_SEQ.fetch_add(1, Ordering::Relaxed);
        Self {
            id: format!("rev-{now_ms}-{seq}"),
            file_path: file_path.into(),
            anchor,
            code_snippet: code_snippet.into(),
            body: body.into(),
            status: ReviewStatus::Pending,
            created_at: now_secs,
            expanded: false,
        }
    }

    /// True when the note should render as a compact 1-line auto-collapsed bar.
    pub fn is_collapsed_bar(&self) -> bool {
        self.status == ReviewStatus::Updated && !self.expanded
    }
}

/// Active inline comment editor state (creating a new note or editing an existing one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewDraft {
    pub file_path: String,
    pub anchor: ReviewAnchor,
    pub code_snippet: String,
    /// `Some(id)` when editing an existing comment; `None` when creating a new one.
    pub editing_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ReviewStoreFile {
    version: u32,
    repo_root: String,
    branch: String,
    comments: Vec<ReviewComment>,
}

/// Extract a clean numbered code snippet for a 1-based inclusive line range.
/// Caps output at `max_lines` so prompts stay concise and token-efficient.
pub fn extract_code_snippet(
    lines: &[String],
    anchor: &ReviewAnchor,
    max_lines: usize,
) -> String {
    let ReviewAnchor::LineRange {
        start_line,
        end_line,
    } = anchor
    else {
        return String::new();
    };
    if lines.is_empty() || *start_line == 0 {
        return String::new();
    }
    let start_idx = start_line.saturating_sub(1).min(lines.len().saturating_sub(1));
    let end_idx = end_line.saturating_sub(1).min(lines.len().saturating_sub(1));
    if start_idx > end_idx {
        return String::new();
    }
    let total = end_idx - start_idx + 1;
    let max_lines = max_lines.max(2);
    let mut out = String::new();
    if total <= max_lines {
        for (offset, line) in lines[start_idx..=end_idx].iter().enumerate() {
            let ln = start_idx + offset + 1;
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("{ln} | {line}"));
        }
    } else {
        let head = max_lines / 2;
        let tail = max_lines - head;
        for (offset, line) in lines[start_idx..start_idx + head].iter().enumerate() {
            let ln = start_idx + offset + 1;
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(&format!("{ln} | {line}"));
        }
        let omitted = total - head - tail;
        out.push_str(&format!("\n... ({omitted} lines omitted) ..."));
        let tail_start = end_idx + 1 - tail;
        for (offset, line) in lines[tail_start..=end_idx].iter().enumerate() {
            let ln = tail_start + offset + 1;
            out.push('\n');
            out.push_str(&format!("{ln} | {line}"));
        }
    }
    out
}

/// Compare each `Copied` line-anchored note for `file_path` against the current Working Tree lines.
/// When the anchored code has changed on disk (e.g. AI applied a fix), transition the note to
/// `ReviewStatus::Updated` so it automatically collapses into a compact 1-line confirmation bar.
pub fn detect_updated_comments_for_file(
    comments: &mut [ReviewComment],
    file_path: &str,
    working_tree_lines: &[String],
) -> bool {
    let mut changed = false;
    for c in comments.iter_mut() {
        if c.file_path != file_path || c.status != ReviewStatus::Copied {
            continue;
        }
        if c.code_snippet.trim().is_empty() {
            continue;
        }
        let current = extract_code_snippet(working_tree_lines, &c.anchor, 12);
        if current != c.code_snippet {
            c.status = ReviewStatus::Updated;
            c.expanded = false;
            changed = true;
        }
    }
    changed
}

/// Automatically prune comments belonging to files that are no longer dirty in the working tree
/// (e.g. after the user commits or rolls back those files).
pub fn prune_clean_file_comments(
    comments: &mut Vec<ReviewComment>,
    dirty_file_keys: &HashSet<String>,
) -> bool {
    let before = comments.len();
    comments.retain(|c| dirty_file_keys.contains(&c.file_path));
    comments.len() != before
}

/// Map a file path extension to a Markdown fenced code-block language tag.
pub fn fence_language_for_path(path: &str) -> &'static str {
    let p = Path::new(path);
    let name = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if name == "dockerfile" {
        return "dockerfile";
    }
    if name == "makefile" {
        return "makefile";
    }
    match p
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("rs") => "rust",
        Some("kt" | "kts") => "kotlin",
        Some("java") => "java",
        Some("xml" | "plist" | "iml" | "xsd") => "xml",
        Some("html" | "htm") => "html",
        Some("css") => "css",
        Some("scss") => "scss",
        Some("ts") => "ts",
        Some("tsx") => "tsx",
        Some("js" | "mjs" | "cjs") => "js",
        Some("jsx") => "jsx",
        Some("json" | "jsonc") => "json",
        Some("yaml" | "yml") => "yaml",
        Some("toml") => "toml",
        Some("py" | "pyi") => "python",
        Some("go") => "go",
        Some("swift") => "swift",
        Some("c" | "h") => "c",
        Some("cpp" | "cc" | "hpp") => "cpp",
        Some("sh" | "bash" | "zsh") => "bash",
        Some("md" | "markdown") => "markdown",
        Some("sql") => "sql",
        Some("gradle" | "groovy") => "groovy",
        Some("dart") => "dart",
        _ => "",
    }
}

/// Format selected review notes into a crisp, high-signal Markdown prompt
/// optimized for AI coding agents (T3 Code, Claude Code, Codex, Cursor, etc.).
pub fn format_review_prompt(comments: &[&ReviewComment]) -> String {
    if comments.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "Please update the current working tree to address the following code review comments:\n",
    );

    let mut grouped: BTreeMap<&str, Vec<&ReviewComment>> = BTreeMap::new();
    for c in comments {
        grouped.entry(c.file_path.as_str()).or_default().push(*c);
    }

    let mut idx = 0usize;
    for (file_path, mut items) in grouped {
        items.sort_by_key(|c| match c.anchor {
            ReviewAnchor::File => (0usize, 0usize),
            ReviewAnchor::LineRange {
                start_line,
                end_line,
            } => (start_line, end_line),
        });
        let lang = fence_language_for_path(file_path);

        for c in items {
            idx += 1;
            out.push('\n');
            match c.anchor {
                ReviewAnchor::File => {
                    out.push_str(&format!("{idx}. `{file_path}` (file-level)\n"));
                }
                ReviewAnchor::LineRange {
                    start_line,
                    end_line,
                } if start_line == end_line => {
                    out.push_str(&format!("{idx}. `{file_path}:{start_line}`\n"));
                }
                ReviewAnchor::LineRange {
                    start_line,
                    end_line,
                } => {
                    out.push_str(&format!("{idx}. `{file_path}:{start_line}-{end_line}`\n"));
                }
            }

            let snippet = c.code_snippet.trim_end();
            if !snippet.is_empty() {
                let fence = if snippet.contains("```") { "~~~~" } else { "```" };
                out.push_str(&format!("{fence}{lang}\n{snippet}\n{fence}\n"));
            }

            for line in c.body.trim().lines() {
                out.push_str("> ");
                out.push_str(line);
                out.push('\n');
            }
        }
    }

    out
}

fn reviews_storage_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        return Some(appdata.join("gitty").join("reviews"));
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)?;
    Some(home.join(".config").join("gitty").join("reviews"))
}

fn fnv1a_hex(input: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in input.as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn review_store_path_in(base_dir: &Path, repo_root: &Path, branch: &str) -> PathBuf {
    let canonical = jetdiff_git_core::canonicalize_clean(repo_root);
    let key = format!("{}::{}", canonical.to_string_lossy(), branch);
    let digest = fnv1a_hex(&key);
    base_dir.join(format!("{digest}.json"))
}

pub fn load_reviews(repo_root: &Path, branch: &str) -> Vec<ReviewComment> {
    let Some(dir) = reviews_storage_dir() else {
        return Vec::new();
    };
    load_reviews_from_dir(&dir, repo_root, branch)
}

pub fn save_reviews(repo_root: &Path, branch: &str, comments: &[ReviewComment]) {
    let Some(dir) = reviews_storage_dir() else {
        return;
    };
    save_reviews_to_dir(&dir, repo_root, branch, comments);
}

fn load_reviews_from_dir(dir: &Path, repo_root: &Path, branch: &str) -> Vec<ReviewComment> {
    let path = review_store_path_in(dir, repo_root, branch);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    serde_json::from_str::<ReviewStoreFile>(&raw)
        .map(|f| f.comments)
        .unwrap_or_default()
}

fn save_reviews_to_dir(dir: &Path, repo_root: &Path, branch: &str, comments: &[ReviewComment]) {
    let path = review_store_path_in(dir, repo_root, branch);
    if comments.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let payload = ReviewStoreFile {
        version: 1,
        repo_root: repo_root.to_string_lossy().into_owned(),
        branch: branch.to_string(),
        comments: comments.to_vec(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&payload) {
        let _ = std::fs::write(&path, json);
    }
}

/// Persisted file-level "Reviewed" mark with a 128-bit working-tree content fingerprint so any
/// subsequent edit automatically invalidates the mark and returns the file to Unreviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileReviewMark {
    pub fingerprint: (u64, u64),
}

/// Sidebar filter mode for file-level review progress.
///
/// Files fall into 3 natural buckets without redundant states:
/// - **Unreviewed**: not marked Reviewed and has no open AI review notes
/// - **With AI Notes**: has open (`Pending` / `Copied`) AI review notes (reviewed with issues)
/// - **Reviewed**: explicitly marked Reviewed (`✓`)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewFilterMode {
    #[default]
    All,
    Unreviewed,
    WithNotes,
    Reviewed,
}

impl ReviewFilterMode {
    pub fn matches(self, is_reviewed: bool, has_open_notes: bool) -> bool {
        match self {
            Self::All => true,
            Self::Unreviewed => !is_reviewed && !has_open_notes,
            Self::WithNotes => has_open_notes,
            Self::Reviewed => is_reviewed,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Files",
            Self::Unreviewed => "Unreviewed",
            Self::WithNotes => "With AI Notes",
            Self::Reviewed => "Reviewed",
        }
    }
}

const FILE_REVIEW_MARKS_STORE_VERSION: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
struct FileReviewMarksStoreFile {
    version: u32,
    repo_root: String,
    branch: String,
    marks: HashMap<String, FileReviewMark>,
}

/// Compute a fast deterministic 128-bit fingerprint of a working-tree file on disk.
/// Missing/deleted files produce a sentinel fingerprint `(0, 0)` so deletion vs restoration
/// is also cleanly distinguished.
pub fn file_disk_fingerprint(abs_path: &Path) -> (u64, u64) {
    let Ok(bytes) = std::fs::read(abs_path) else {
        return (0, 0);
    };
    let mut h1: u64 = 0xcbf29ce484222325;
    let mut h2: u64 = 0x84222325cbf29ce4 ^ (bytes.len() as u64);
    for (idx, &b) in bytes.iter().enumerate() {
        h1 ^= b as u64;
        h1 = h1.wrapping_mul(0x100000001b3);
        h2 ^= (b as u64).wrapping_add((idx as u64) & 0xff);
        h2 = h2.wrapping_mul(0x9e3779b185ebca87);
    }
    (h1, h2)
}

/// Remove marks for files that are no longer dirty/active in any current scope.
pub fn prune_clean_file_marks(
    marks: &mut HashMap<String, FileReviewMark>,
    active_keys: &HashSet<String>,
) -> bool {
    let before = marks.len();
    marks.retain(|k, _| active_keys.contains(k));
    marks.len() != before
}

/// Drop marks whose file content on disk has changed since they were marked reviewed.
pub fn invalidate_changed_file_marks(
    marks: &mut HashMap<String, FileReviewMark>,
    latest_fingerprints: &HashMap<String, (u64, u64)>,
) -> bool {
    let before = marks.len();
    marks.retain(|key, mark| {
        latest_fingerprints
            .get(key)
            .is_none_or(|&fp| fp == mark.fingerprint)
    });
    marks.len() != before
}

fn marks_store_path_in(base_dir: &Path, repo_root: &Path, branch: &str) -> PathBuf {
    let canonical = jetdiff_git_core::canonicalize_clean(repo_root);
    let key = format!("{}::{}", canonical.to_string_lossy(), branch);
    let digest = fnv1a_hex(&key);
    base_dir.join(format!("{digest}.marks.json"))
}

pub fn load_file_review_marks(repo_root: &Path, branch: &str) -> HashMap<String, FileReviewMark> {
    let Some(dir) = reviews_storage_dir() else {
        return HashMap::new();
    };
    load_file_review_marks_from_dir(&dir, repo_root, branch)
}

pub fn save_file_review_marks(
    repo_root: &Path,
    branch: &str,
    marks: &HashMap<String, FileReviewMark>,
) {
    let Some(dir) = reviews_storage_dir() else {
        return;
    };
    save_file_review_marks_to_dir(&dir, repo_root, branch, marks);
}

fn load_file_review_marks_from_dir(
    dir: &Path,
    repo_root: &Path,
    branch: &str,
) -> HashMap<String, FileReviewMark> {
    let path = marks_store_path_in(dir, repo_root, branch);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return HashMap::new();
    };
    serde_json::from_str::<FileReviewMarksStoreFile>(&raw)
        .ok()
        .filter(|f| f.version == FILE_REVIEW_MARKS_STORE_VERSION)
        .map(|f| f.marks)
        .unwrap_or_default()
}

fn save_file_review_marks_to_dir(
    dir: &Path,
    repo_root: &Path,
    branch: &str,
    marks: &HashMap<String, FileReviewMark>,
) {
    let path = marks_store_path_in(dir, repo_root, branch);
    if marks.is_empty() {
        let _ = std::fs::remove_file(&path);
        return;
    }
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    let payload = FileReviewMarksStoreFile {
        version: FILE_REVIEW_MARKS_STORE_VERSION,
        repo_root: repo_root.to_string_lossy().into_owned(),
        branch: branch.to_string(),
        marks: marks.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&payload) {
        let _ = std::fs::write(&path, json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_code_snippet_handles_single_range_and_truncation() {
        let lines: Vec<String> = (1..=20).map(|i| format!("line_{i}();")).collect();
        let single = extract_code_snippet(&lines, &ReviewAnchor::normalized_line_range(3, 3), 12);
        assert_eq!(single, "3 | line_3();");

        let range = extract_code_snippet(&lines, &ReviewAnchor::normalized_line_range(5, 2), 12);
        assert!(range.starts_with("2 | line_2();"));
        assert!(range.ends_with("5 | line_5();"));

        let truncated = extract_code_snippet(&lines, &ReviewAnchor::normalized_line_range(1, 20), 6);
        assert!(truncated.contains("... (14 lines omitted) ..."));
        assert!(truncated.contains("1 | line_1();"));
        assert!(truncated.contains("20 | line_20();"));
    }

    #[test]
    fn format_review_prompt_groups_and_orders_cleanly() {
        let c1 = ReviewComment::new(
            "crates/app/src/app_view.rs",
            ReviewAnchor::normalized_line_range(42, 48),
            "42 | let x = 1;\n43 | let y = 2;",
            "Avoid full refresh here.",
        );
        let c2 = ReviewComment::new(
            "crates/app/src/app_view.rs",
            ReviewAnchor::File,
            "",
            "Consider splitting this file.",
        );
        let c3 = ReviewComment::new(
            "src/Main.kt",
            ReviewAnchor::normalized_line_range(10, 10),
            "10 | val a = null",
            "Handle null case safely.\nAdd unit test.",
        );

        let refs = vec![&c1, &c2, &c3];
        let prompt = format_review_prompt(&refs);
        assert!(prompt.contains("1. `crates/app/src/app_view.rs` (file-level)"));
        assert!(prompt.contains("2. `crates/app/src/app_view.rs:42-48`"));
        assert!(prompt.contains("```rust\n42 | let x = 1;"));
        assert!(prompt.contains("3. `src/Main.kt:10`"));
        assert!(prompt.contains("```kotlin\n10 | val a = null"));
        assert!(prompt.contains("> Handle null case safely.\n> Add unit test."));
    }

    #[test]
    fn persistence_roundtrip_and_cleanup_when_empty() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_root = std::env::temp_dir().join(format!("gitty-review-test-{unique}"));
        let repo = tmp_root.join("demo-repo");
        std::fs::create_dir_all(&repo).unwrap();
        let store_dir = tmp_root.join("store");

        let c = ReviewComment::new(
            "src/lib.rs",
            ReviewAnchor::normalized_line_range(12, 14),
            "12 | fn foo() {}",
            "Rename foo to bar",
        );
        save_reviews_to_dir(&store_dir, &repo, "main", std::slice::from_ref(&c));

        let loaded = load_reviews_from_dir(&store_dir, &repo, "main");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].body, "Rename foo to bar");
        assert_eq!(loaded[0].status, ReviewStatus::Pending);

        assert!(load_reviews_from_dir(&store_dir, &repo, "feat/other").is_empty());

        save_reviews_to_dir(&store_dir, &repo, "main", &[]);
        assert!(load_reviews_from_dir(&store_dir, &repo, "main").is_empty());

        let _ = std::fs::remove_dir_all(&tmp_root);
    }

    #[test]
    fn detect_updated_and_prune_clean_files_lifecycle() {
        let orig_lines = vec![
            "fn a() {}".to_string(),
            "let timeout = 900;".to_string(),
            "fn b() {}".to_string(),
        ];
        let anchor = ReviewAnchor::normalized_line_range(2, 2);
        let snippet = extract_code_snippet(&orig_lines, &anchor, 12);

        let mut c_copied = ReviewComment::new("src/a.rs", anchor.clone(), snippet.clone(), "Raise timeout");
        c_copied.status = ReviewStatus::Copied;
        let c_pending = ReviewComment::new("src/a.rs", anchor, snippet, "Still pending");
        let c_other = ReviewComment::new("src/clean.rs", ReviewAnchor::File, "", "Committed file");

        let mut all = vec![c_copied, c_pending, c_other];

        // Unchanged code -> no transition
        assert!(!detect_updated_comments_for_file(&mut all, "src/a.rs", &orig_lines));
        assert_eq!(all[0].status, ReviewStatus::Copied);

        // AI edits line 2 -> Copied comment transitions to Updated (auto-collapsed); Pending stays Pending
        let updated_lines = vec![
            "fn a() {}".to_string(),
            "let timeout = 1_200;".to_string(),
            "fn b() {}".to_string(),
        ];
        assert!(detect_updated_comments_for_file(&mut all, "src/a.rs", &updated_lines));
        assert_eq!(all[0].status, ReviewStatus::Updated);
        assert!(all[0].is_collapsed_bar());
        assert_eq!(all[1].status, ReviewStatus::Pending);

        // Clean file (src/clean.rs) is pruned when working tree only has src/a.rs dirty
        let dirty: HashSet<String> = ["src/a.rs".to_string()].into_iter().collect();
        assert!(prune_clean_file_comments(&mut all, &dirty));
        assert_eq!(all.len(), 2);
        assert!(all.iter().all(|c| c.file_path == "src/a.rs"));
    }

    #[test]
    fn file_review_marks_persist_filter_and_invalidate_on_disk_edit() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let tmp_root = std::env::temp_dir().join(format!("gitty-marks-test-{unique}"));
        let repo = tmp_root.join("repo");
        let store = tmp_root.join("store");
        std::fs::create_dir_all(&repo).unwrap();

        let file_a = repo.join("a.rs");
        let file_b = repo.join("b.rs");
        std::fs::write(&file_a, "fn a() { 1 }\n").unwrap();
        std::fs::write(&file_b, "fn b() { 2 }\n").unwrap();

        let fp_a = file_disk_fingerprint(&file_a);
        let fp_b = file_disk_fingerprint(&file_b);
        assert_ne!(fp_a, (0, 0));
        assert_ne!(fp_a, fp_b);

        let mut marks = HashMap::new();
        marks.insert("a.rs".to_string(), FileReviewMark { fingerprint: fp_a });
        marks.insert("b.rs".to_string(), FileReviewMark { fingerprint: fp_b });

        // Filter matching rules across (is_reviewed, has_open_notes)
        assert!(ReviewFilterMode::All.matches(false, false));
        assert!(ReviewFilterMode::All.matches(true, false));
        assert!(ReviewFilterMode::All.matches(false, true));
        assert!(ReviewFilterMode::Unreviewed.matches(false, false));
        assert!(!ReviewFilterMode::Unreviewed.matches(true, false));
        assert!(!ReviewFilterMode::Unreviewed.matches(false, true));
        assert!(ReviewFilterMode::WithNotes.matches(false, true));
        assert!(!ReviewFilterMode::WithNotes.matches(true, false));
        assert!(!ReviewFilterMode::WithNotes.matches(false, false));
        assert!(ReviewFilterMode::Reviewed.matches(true, false));
        assert!(!ReviewFilterMode::Reviewed.matches(false, false));
        assert!(!ReviewFilterMode::Reviewed.matches(false, true));

        // Persistence roundtrip per repo + branch
        save_file_review_marks_to_dir(&store, &repo, "main", &marks);
        let mut loaded = load_file_review_marks_from_dir(&store, &repo, "main");
        assert_eq!(loaded, marks);
        assert!(load_file_review_marks_from_dir(&store, &repo, "other").is_empty());

        // Editing a.rs on disk invalidates only a.rs, keeping b.rs intact
        std::fs::write(&file_a, "fn a() { 100 }\n").unwrap();
        let latest = HashMap::from([
            ("a.rs".to_string(), file_disk_fingerprint(&file_a)),
            ("b.rs".to_string(), file_disk_fingerprint(&file_b)),
        ]);
        assert!(invalidate_changed_file_marks(&mut loaded, &latest));
        assert!(!loaded.contains_key("a.rs"));
        assert_eq!(loaded.get("b.rs").map(|m| m.fingerprint), Some(fp_b));

        // Clean file pruning removes files no longer dirty
        let active: HashSet<String> = HashSet::new();
        assert!(prune_clean_file_marks(&mut loaded, &active));
        assert!(loaded.is_empty());

        // Saving empty map cleans up the file on disk
        save_file_review_marks_to_dir(&store, &repo, "main", &loaded);
        assert!(load_file_review_marks_from_dir(&store, &repo, "main").is_empty());

        let _ = std::fs::remove_dir_all(&tmp_root);
    }
}
