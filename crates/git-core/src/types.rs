use std::collections::HashSet;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum FileStatus {
    Modified,
    Added,
    Deleted,
    Renamed,
    Untracked,
    Conflicted,
}

impl FileStatus {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Modified => "M",
            Self::Added => "A",
            Self::Deleted => "D",
            Self::Renamed => "R",
            Self::Untracked => "?",
            Self::Conflicted => "!",
        }
    }

    pub fn is_unversioned(self) -> bool {
        matches!(self, Self::Untracked)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangedFile {
    /// Current path relative to repository root (UTF-8 forward-slash normalized).
    pub path: String,
    /// Previous path if renamed.
    pub old_path: Option<String>,
    pub status: FileStatus,
}

impl ChangedFile {
    pub fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    pub fn parent_dir(&self) -> &str {
        match self.path.rsplit_once('/') {
            Some((dir, _)) => dir,
            None => "",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorktreeInfo {
    pub path: PathBuf,
    pub head: String,
    pub branch: Option<String>,
    pub is_detached: bool,
    pub is_bare: bool,
    pub is_main: bool,
    /// Number of uncommitted/untracked files in this worktree's working tree.
    #[serde(default)]
    pub dirty_count: usize,
    /// Commits ahead of the main worktree's current branch (`0` for main worktree).
    #[serde(default)]
    pub ahead_of_main: usize,
    /// Commits behind the main worktree's current branch (`0` for main worktree).
    #[serde(default)]
    pub behind_main: usize,
    /// True when the worktree folder no longer exists on disk (prunable).
    #[serde(default)]
    pub is_missing: bool,
    /// True when this linked worktree has no unmerged commits and no dirty files relative to main.
    #[serde(default)]
    pub is_merged: bool,
}

impl WorktreeInfo {
    pub fn display_name(&self) -> String {
        let folder = self
            .path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repo");
        match &self.branch {
            Some(b) => format!("{folder} ({b})"),
            None if self.is_detached => format!("{folder} (detached)"),
            None => folder.to_string(),
        }
    }

    pub fn short_label(&self) -> String {
        if let Some(b) = &self.branch {
            b.clone()
        } else if self.is_detached {
            let short = &self.head[..self.head.len().min(7)];
            if short.is_empty() {
                "detached".to_string()
            } else {
                format!("detached@{short}")
            }
        } else {
            self.path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("worktree")
                .to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WorktreeMergeStrategy {
    #[default]
    Squash,
    MergeCommit,
    RebaseFastForward,
}

impl WorktreeMergeStrategy {
    pub fn label(self) -> &'static str {
        match self {
            Self::Squash => "Squash & Merge",
            Self::MergeCommit => "Merge Commit",
            Self::RebaseFastForward => "Rebase & FF",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Self::Squash => "Combines all changes into one clean commit on the target branch.",
            Self::MergeCommit => "Preserves branch commits and creates a merge commit.",
            Self::RebaseFastForward => "Replays commits linearly onto the target branch.",
        }
    }
}

#[derive(Debug, Clone)]
pub struct MergeStages {
    pub path: String,
    /// Common ancestor blob (`:1:<path>`), empty for add/add conflicts.
    pub base_text: String,
    /// Local / current branch blob (`:2:<path>`).
    pub ours_text: String,
    /// Incoming branch blob (`:3:<path>`).
    pub theirs_text: String,
    /// Current working-tree file content on disk.
    pub working_text: String,
    pub ours_label: String,
    pub theirs_label: String,
    pub ours_exists: bool,
    pub theirs_exists: bool,
    pub is_binary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeMergeOutcome {
    Merged {
        commit_hash: String,
        cleaned_up: bool,
        cleanup_warning: Option<String>,
    },
    Conflict {
        conflicted_files: Vec<String>,
        /// True if conflict occurred during rebase inside source worktree (already aborted).
        rebased_aborted: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepoInfo {
    pub root: PathBuf,
    pub branch: String,
    pub head_short: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub has_commits: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckState {
    Unchecked,
    Indeterminate,
    Checked,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileTreeNode {
    Directory {
        /// Display label (may be compacted e.g. `app/src/main/java/com/demo`).
        name: String,
        /// Full relative directory path used as stable expansion key.
        full_path: String,
        children: Vec<FileTreeNode>,
        file_count: usize,
    },
    File {
        name: String,
        file: ChangedFile,
    },
}

#[derive(Debug, Clone)]
pub struct FileContentPair {
    pub path: String,
    pub old_path: Option<String>,
    pub old_text: String,
    pub new_text: String,
    pub is_binary: bool,
    pub old_size: usize,
    pub new_size: usize,
    /// Raw image bytes populated only for previewable raster image files (PNG/JPEG/WebP/GIF/BMP/ICO/TIFF).
    pub old_image_bytes: Option<Vec<u8>>,
    pub new_image_bytes: Option<Vec<u8>>,
}

#[derive(Debug, Clone)]
pub struct PartialFileCommit {
    pub file: ChangedFile,
    /// If `Some(set)`, only those hunk IDs from `diff_engine::compute_diff` are committed.
    /// If `None`, the entire file change is committed.
    pub selected_hunks: Option<HashSet<usize>>,
    /// Must match the `ignore_whitespace` option under which `selected_hunks` were computed.
    pub ignore_whitespace: bool,
}

#[derive(Debug, Clone)]
pub struct CommitOutcome {
    pub hash: String,
    pub push_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum RefKind {
    Head,
    LocalBranch,
    RemoteBranch,
    Tag,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefBadge {
    pub name: String,
    pub kind: RefKind,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BranchList {
    pub current: Option<String>,
    pub local: Vec<String>,
    pub remote: Vec<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphRow {
    pub lane: usize,
    pub lane_color: usize,
    /// Lanes that pass straight through from above to below.
    pub pass_through_lanes: Vec<(usize, usize)>,
    /// Connections from this commit's lane to each parent's lane in the next row: `(to_lane, color_idx)`.
    pub outgoing_edges: Vec<(usize, usize)>,
    /// Connections coming from above directly into this commit's lane: `(from_lane, color_idx)`.
    pub incoming_edges: Vec<(usize, usize)>,
    pub max_lanes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitEntry {
    pub hash: String,
    pub short_hash: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub timestamp: i64,
    pub relative_time: String,
    pub subject: String,
    pub refs: Vec<RefBadge>,
    pub graph: GraphRow,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubRepoInfo {
    /// Relative path from root repository (`""` for the root repo itself).
    pub rel_path: String,
    /// Human-friendly display name (repo folder name or relative submodule path).
    pub name: String,
    /// Canonical filesystem path to this repository root.
    pub root: PathBuf,
    /// Current branch name (or short HEAD).
    pub branch: String,
    pub ahead: usize,
    pub behind: usize,
    pub is_root: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorInfo {
    pub name: String,
    pub commit_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultiCommitFile {
    pub file: ChangedFile,
    /// Parent of the oldest selected commit that touched this file (`None` if root commit).
    pub base_rev: Option<String>,
    /// Newest selected commit that touched this file.
    pub target_rev: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LogFilter {
    pub branch: Option<String>,
    pub author: String,
    /// Multiple checked authors from the JetBrains-style User filter popover.
    pub authors: Vec<String>,
    /// Optional git `--since` date filter (e.g. `"24 hours ago"`, `"7 days ago"`).
    pub since: Option<String>,
    pub query: String,
    pub path: String,
    pub limit: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StashEntry {
    pub index: usize,
    pub reference: String,
    pub branch: String,
    pub message: String,
    pub timestamp: i64,
    pub relative_time: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    pub hash: String,
    pub short_hash: String,
    pub author: String,
    pub timestamp: i64,
    pub short_date: String,
    pub relative_time: String,
    pub summary: String,
    pub is_uncommitted: bool,
}
