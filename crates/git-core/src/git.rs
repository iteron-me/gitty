use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Context, Result, anyhow, bail};
use chrono::{DateTime, Utc};
use jetdiff_diff_engine::{DiffHunk, DiffOptions, build_partial_content, compute_diff, revert_hunk_in_text};
use tempfile::NamedTempFile;

use crate::graph::compute_commit_graph;
use crate::types::{
    AuthorInfo, BlameLine, BranchList, ChangedFile, CommitEntry, CommitOutcome, FileContentPair,
    FileStatus, LogFilter, MergeStages, MultiCommitFile, PartialFileCommit, RefBadge, RefKind,
    RepoInfo, StashEntry, SubRepoInfo, WorktreeInfo, WorktreeMergeOutcome, WorktreeMergeStrategy,
};

const MAX_TEXT_PREVIEW_BYTES: usize = 8 * 1024 * 1024; // 8 MiB safety guard

#[cfg(target_os = "windows")]
fn configure_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_cmd: &mut Command) {}

fn git_cmd(repo_root: &Path, read_only: bool) -> Command {
    let mut cmd = Command::new("git");
    configure_no_window(&mut cmd);
    cmd.current_dir(repo_root);
    // Ensure UTF-8 / CJK paths are emitted verbatim without octal escaping.
    cmd.args(["-c", "core.quotepath=false"]);
    if read_only {
        cmd.env("GIT_OPTIONAL_LOCKS", "0");
    } else {
        // Never hang waiting for an interactive terminal editor or credential prompt.
        cmd.env("GIT_EDITOR", "true")
            .env("GIT_SEQUENCE_EDITOR", "true")
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null());
    }
    cmd
}

fn run_git_bytes(repo_root: &Path, args: &[&str], read_only: bool) -> Result<Vec<u8>> {
    let output = git_cmd(repo_root, read_only)
        .args(args)
        .output()
        .with_context(|| format!("failed to spawn git {:?}", args))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {}", args.join(" "), stderr.trim());
    }
    Ok(output.stdout)
}

fn run_git_string(repo_root: &Path, args: &[&str], read_only: bool) -> Result<String> {
    let bytes = run_git_bytes(repo_root, args, read_only)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Strip the Windows Win32 verbatim prefix (`\\?\C:\...` -> `C:\...`, `\\?\UNC\server\share` -> `\\server\share`)
/// when safe to do so, so external tools (`git`, `explorer`, `cmd`, `PATH`) and UI display work cleanly on Windows.
/// No-op on non-Windows paths (or paths exceeding traditional MAX_PATH length).
pub fn strip_windows_verbatim_prefix(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else {
        return path;
    };
    strip_windows_verbatim_prefix_str(s)
        .map(PathBuf::from)
        .unwrap_or(path)
}

fn strip_windows_verbatim_prefix_str(s: &str) -> Option<String> {
    if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
        let stripped = format!(r"\\{unc}");
        if stripped.len() < 248 {
            return Some(stripped);
        }
        return None;
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        let bytes = rest.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\'
            && rest.len() < 248
        {
            return Some(rest.to_string());
        }
    }
    None
}

/// Canonicalize `path` (falling back to `path` itself on error) while stripping Windows `\\?\`
/// verbatim prefixes so paths stay compatible with Git for Windows, Explorer, PATH, and UI display.
pub fn canonicalize_clean(path: &Path) -> PathBuf {
    let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    strip_windows_verbatim_prefix(canon)
}

/// Validate that a relative repo path does not escape `repo_root` via `..`, absolute
/// components, or intermediate symlinked directories.
fn safe_repo_join(repo_root: &Path, rel_path: &str) -> Result<PathBuf> {
    let rel = Path::new(rel_path);
    if rel.is_absolute() {
        bail!("refusing absolute path inside repo: {rel_path}");
    }
    let canonical_root = canonicalize_clean(repo_root);
    let mut joined = canonical_root.clone();
    // Push each path component individually so Git's `/` separators always convert to the
    // native OS separator (`\` on Windows), even when `canonical_root` keeps a `\\?\` prefix.
    for comp in rel.components() {
        match comp {
            Component::Normal(seg) => joined.push(seg),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                bail!("refusing unsafe path traversal: {rel_path}");
            }
        }
    }

    // Walk up to the nearest existing ancestor directory and verify it resolves inside canonical_root.
    let mut ancestor = joined.parent();
    while let Some(dir) = ancestor {
        if dir.exists() {
            let canon_dir = strip_windows_verbatim_prefix(fs::canonicalize(dir)?);
            if !canon_dir.starts_with(&canonical_root) {
                bail!("refusing symlinked path outside repository: {rel_path}");
            }
            break;
        }
        ancestor = dir.parent();
    }
    Ok(joined)
}

/// Walk upwards from `path` (file or directory) to locate the Git worktree root.
pub fn discover_repo_root(path: &Path) -> Result<PathBuf> {
    let start = if path.is_file() {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    let mut cmd = Command::new("git");
    configure_no_window(&mut cmd);
    let output = cmd
        .current_dir(start)
        .args(["rev-parse", "--show-toplevel"])
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .with_context(|| format!("failed to discover git repo from {}", start.display()))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("not a git repository ({}): {}", start.display(), err.trim());
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let pb = PathBuf::from(root);
    Ok(canonicalize_clean(&pb))
}

/// Resolve the canonical shared `.git` common directory for a repository or any of its linked worktrees.
/// Two worktrees belonging to the same Git repository always share the same common directory.
pub fn git_common_dir(repo_root: &Path) -> Option<PathBuf> {
    let raw = run_git_string(repo_root, &["rev-parse", "--git-common-dir"], true).ok()?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    let resolved = if p.is_absolute() {
        p
    } else {
        repo_root.join(p)
    };
    Some(canonicalize_clean(&resolved))
}

/// Query high-level repository metadata (branch, HEAD, ahead/behind).
pub fn repo_info(repo_root: &Path) -> Result<RepoInfo> {
    let has_commits = git_cmd(repo_root, true)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    let head_short = if has_commits {
        run_git_string(repo_root, &["rev-parse", "--short", "HEAD"], true)
            .ok()
            .map(|s| s.trim().to_string())
    } else {
        None
    };

    let branch = run_git_string(repo_root, &["symbolic-ref", "--short", "HEAD"], true)
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|_| {
            head_short
                .as_ref()
                .map(|h| format!("detached@{h}"))
                .unwrap_or_else(|| "HEAD".to_string())
        });

    let (ahead, behind) = if has_commits {
        run_git_string(
            repo_root,
            &["rev-list", "--left-right", "--count", "HEAD...@{upstream}"],
            true,
        )
        .ok()
        .and_then(|out| {
            let mut parts = out.split_whitespace();
            let a = parts.next()?.parse::<usize>().ok()?;
            let b = parts.next()?.parse::<usize>().ok()?;
            Some((a, b))
        })
        .unwrap_or((0, 0))
    } else {
        (0, 0)
    };

    Ok(RepoInfo {
        root: repo_root.to_path_buf(),
        branch,
        head_short,
        ahead,
        behind,
        has_commits,
    })
}

/// Discover all linked worktrees belonging to the same Git repository, enriched with
/// dirty file counts, ahead/behind counts relative to the main worktree, and merged/missing flags.
pub fn list_worktrees(repo_root: &Path) -> Result<Vec<WorktreeInfo>> {
    let raw = run_git_string(repo_root, &["worktree", "list", "--porcelain"], true)?;
    let mut worktrees = Vec::new();

    let mut path: Option<PathBuf> = None;
    let mut head = String::new();
    let mut branch: Option<String> = None;
    let mut is_detached = false;
    let mut is_bare = false;
    let mut is_prunable = false;

    let flush = |worktrees: &mut Vec<WorktreeInfo>,
                 path: &mut Option<PathBuf>,
                 head: &mut String,
                 branch: &mut Option<String>,
                 is_detached: &mut bool,
                 is_bare: &mut bool,
                 is_prunable: &mut bool| {
        if let Some(p) = path.take() {
            let exists = p.exists();
            let canonical = if exists {
                canonicalize_clean(&p)
            } else {
                strip_windows_verbatim_prefix(p)
            };
            let is_main = worktrees.is_empty();
            worktrees.push(WorktreeInfo {
                path: canonical,
                head: std::mem::take(head),
                branch: branch.take(),
                is_detached: *is_detached,
                is_bare: *is_bare,
                is_main,
                dirty_count: 0,
                ahead_of_main: 0,
                behind_main: 0,
                is_missing: !exists || *is_prunable,
                is_merged: false,
            });
            *is_detached = false;
            *is_bare = false;
            *is_prunable = false;
        }
    };

    for line in raw.lines() {
        if line.is_empty() {
            flush(
                &mut worktrees,
                &mut path,
                &mut head,
                &mut branch,
                &mut is_detached,
                &mut is_bare,
                &mut is_prunable,
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            flush(
                &mut worktrees,
                &mut path,
                &mut head,
                &mut branch,
                &mut is_detached,
                &mut is_bare,
                &mut is_prunable,
            );
            path = Some(PathBuf::from(rest));
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head = rest.to_string();
        } else if let Some(rest) = line.strip_prefix("branch ") {
            branch = Some(
                rest.strip_prefix("refs/heads/")
                    .unwrap_or(rest)
                    .to_string(),
            );
        } else if line == "detached" {
            is_detached = true;
        } else if line == "bare" {
            is_bare = true;
        } else if line.starts_with("prunable") {
            is_prunable = true;
        }
    }
    flush(
        &mut worktrees,
        &mut path,
        &mut head,
        &mut branch,
        &mut is_detached,
        &mut is_bare,
        &mut is_prunable,
    );

    if worktrees.len() > 1 {
        let main_ref = worktrees
            .iter()
            .find(|w| w.is_main && !w.is_bare)
            .and_then(|w| {
                w.branch
                    .clone()
                    .or_else(|| (!w.head.is_empty()).then(|| w.head.clone()))
            });

        std::thread::scope(|s| {
            for wt in &mut worktrees {
                if wt.is_bare || wt.is_missing {
                    continue;
                }
                let base_ref = main_ref.clone();
                s.spawn(move || {
                    wt.dirty_count = status(&wt.path).map(|v| v.len()).unwrap_or(0);
                    if !wt.is_main
                        && let Some(base) = base_ref.as_deref()
                        && !wt.head.is_empty()
                    {
                        let spec = format!("{base}...{}", wt.head);
                        if let Ok(raw_counts) = run_git_string(
                            repo_root,
                            &["rev-list", "--left-right", "--count", &spec],
                            true,
                        ) {
                            let mut parts = raw_counts.split_whitespace();
                            wt.behind_main = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                            wt.ahead_of_main =
                                parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                            wt.is_merged = wt.ahead_of_main == 0 && wt.dirty_count == 0;
                        }
                    }
                });
            }
        });
    }

    Ok(worktrees)
}

/// Compute all changed files in `repo_root`'s working tree relative to `merge-base(base_ref, HEAD)`,
/// unifying both committed branch edits and uncommitted/untracked working-tree edits into one list.
/// Returns `(merge_base_sha, changed_files)`.
pub fn status_vs_base(repo_root: &Path, base_ref: &str) -> Result<(String, Vec<ChangedFile>)> {
    validate_rev(base_ref)?;
    let mb = run_git_string(repo_root, &["merge-base", base_ref, "HEAD"], true)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            run_git_string(repo_root, &["rev-parse", "--verify", base_ref], true)
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| anyhow!("cannot resolve base revision '{base_ref}'"))?;

    let raw = run_git_bytes(repo_root, &["diff", "--name-status", "-z", "-M", &mb], true)?;
    let mut files = parse_name_status_z(&raw);
    let existing: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();

    if let Ok(untracked_raw) =
        run_git_bytes(repo_root, &["ls-files", "--others", "--exclude-standard", "-z"], true)
    {
        for token in untracked_raw.split(|&b| b == 0).filter(|s| !s.is_empty()) {
            let path = String::from_utf8_lossy(token).into_owned();
            if !existing.contains(&path) {
                files.push(ChangedFile {
                    path,
                    old_path: None,
                    status: FileStatus::Untracked,
                });
            }
        }
    }

    files.sort_by(|a, b| {
        a.status
            .is_unversioned()
            .cmp(&b.status.is_unversioned())
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok((mb, files))
}

/// Read the `base_rev` version (left) and working tree version (right) of a changed file.
pub fn read_working_diff_contents_against(
    repo_root: &Path,
    base_rev: &str,
    file: &ChangedFile,
) -> Result<FileContentPair> {
    validate_rev(base_rev)?;
    let old_bytes = match file.status {
        FileStatus::Untracked | FileStatus::Added => Vec::new(),
        _ => {
            let head_path = file.old_path.as_deref().unwrap_or(&file.path);
            let spec = format!("{base_rev}:{head_path}");
            run_git_bytes(repo_root, &["cat-file", "blob", &spec], true).unwrap_or_default()
        }
    };

    let new_bytes = match file.status {
        FileStatus::Deleted => Vec::new(),
        _ => {
            let disk_path = safe_repo_join(repo_root, &file.path)?;
            match fs::symlink_metadata(&disk_path) {
                Ok(meta) if meta.file_type().is_symlink() => fs::read_link(&disk_path)
                    .map(|p| p.to_string_lossy().into_owned().into_bytes())
                    .unwrap_or_default(),
                Ok(_) => fs::read(&disk_path).unwrap_or_default(),
                Err(_) => Vec::new(),
            }
        }
    };

    build_content_pair(&file.path, file.old_path.clone(), old_bytes, new_bytes)
}

static SNAPSHOT_INDEX_SEQ: AtomicU64 = AtomicU64::new(1);

struct TempFileGuard(PathBuf);

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Capture an immutable, side-effect-free Git tree snapshot of the current working tree
/// (including tracked staged/unstaged modifications, deletions, and non-ignored untracked files)
/// using an isolated temporary `GIT_INDEX_FILE`. Never touches the real `.git/index`, `HEAD`, or refs.
pub fn capture_working_tree_snapshot(
    repo_root: &Path,
    exclude_rel_paths: &[String],
) -> Result<String> {
    let seq = SNAPSHOT_INDEX_SEQ.fetch_add(1, Ordering::Relaxed);
    let temp_index_path = std::env::temp_dir().join(format!(
        "gitty-snap-idx-{}-{seq}",
        std::process::id()
    ));
    let _guard = TempFileGuard(temp_index_path.clone());

    // Seed temporary index from the repository's real index if it exists so Git's stat cache
    // avoids re-hashing unchanged tracked files (works for both main repos and linked worktrees).
    if let Ok(index_rel) = run_git_string(repo_root, &["rev-parse", "--git-path", "index"], true) {
        let trimmed = index_rel.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            let real_index = if p.is_absolute() {
                p
            } else {
                repo_root.join(p)
            };
            if real_index.is_file() {
                let _ = fs::copy(&real_index, &temp_index_path);
            }
        }
    }

    let mut add_cmd = git_cmd(repo_root, true);
    add_cmd.env("GIT_INDEX_FILE", &temp_index_path);
    add_cmd.args(["add", "-A", "--", "."]);
    for rel in exclude_rel_paths {
        let trimmed = rel.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            add_cmd.arg(format!(":(exclude){trimmed}"));
        }
    }
    let add_out = add_cmd
        .output()
        .context("failed to spawn git add -A for snapshot")?;
    if !add_out.status.success() {
        let stderr = String::from_utf8_lossy(&add_out.stderr);
        bail!("git add -A (snapshot) failed: {}", stderr.trim());
    }

    let write_out = git_cmd(repo_root, true)
        .env("GIT_INDEX_FILE", &temp_index_path)
        .arg("write-tree")
        .output()
        .context("failed to spawn git write-tree for snapshot")?;
    if !write_out.status.success() {
        let stderr = String::from_utf8_lossy(&write_out.stderr);
        bail!("git write-tree (snapshot) failed: {}", stderr.trim());
    }

    let tree_sha = String::from_utf8_lossy(&write_out.stdout).trim().to_string();
    if tree_sha.is_empty() {
        bail!("git write-tree returned empty tree SHA");
    }
    validate_rev(&tree_sha)?;
    Ok(tree_sha)
}

fn hash_working_files(repo_root: &Path, paths: &[String]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    if paths.is_empty() {
        return out;
    }

    let mut batch_paths = Vec::new();
    let mut single_paths = Vec::new();
    for p in paths {
        if p.contains('\n') || p.contains('\r') {
            single_paths.push(p.clone());
        } else {
            batch_paths.push(p.clone());
        }
    }

    for chunk in batch_paths.chunks(256) {
        let mut child = match git_cmd(repo_root, true)
            .args(["hash-object", "--stdin-paths"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(_) => {
                single_paths.extend(chunk.iter().cloned());
                continue;
            }
        };
        if let Some(mut stdin) = child.stdin.take() {
            for p in chunk {
                let _ = writeln!(stdin, "{p}");
            }
        }
        if let Ok(output) = child.wait_with_output()
            && output.status.success()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            let lines: Vec<&str> = text.lines().collect();
            if lines.len() == chunk.len() {
                for (p, oid) in chunk.iter().zip(lines) {
                    out.insert(p.clone(), oid.trim().to_string());
                }
                continue;
            }
        }
        single_paths.extend(chunk.iter().cloned());
    }

    for p in single_paths {
        if let Ok(oid) = run_git_string(repo_root, &["hash-object", "--", &p], true) {
            let trimmed = oid.trim();
            if !trimmed.is_empty() {
                out.insert(p, trimmed.to_string());
            }
        }
    }

    out
}

fn read_snapshot_tree_oids(
    repo_root: &Path,
    snapshot_tree: &str,
    paths: &[String],
) -> HashMap<String, String> {
    let mut oids = HashMap::new();
    for chunk in paths.chunks(200) {
        let mut cmd = git_cmd(repo_root, true);
        cmd.args(["ls-tree", "-r", "-z", snapshot_tree, "--"]);
        for p in chunk {
            cmd.arg(p);
        }
        let Ok(output) = cmd.output() else {
            continue;
        };
        if !output.status.success() {
            continue;
        }
        for entry in output.stdout.split(|&b| b == 0).filter(|s| !s.is_empty()) {
            let text = String::from_utf8_lossy(entry);
            if let Some((meta, path)) = text.split_once('\t')
                && let Some(oid) = meta.split_whitespace().last()
            {
                oids.insert(path.to_string(), oid.to_string());
            }
        }
    }
    oids
}

/// Compute all changed files in `repo_root`'s current working tree relative to a previously
/// captured `snapshot_tree` (from `capture_working_tree_snapshot`).
/// Read-only: writes zero Git objects and never modifies `.git/index`.
pub fn status_vs_snapshot(
    repo_root: &Path,
    snapshot_tree: &str,
    exclude_rel_paths: &[String],
) -> Result<Vec<ChangedFile>> {
    validate_rev(snapshot_tree)?;
    let exclude_set: HashSet<&str> = exclude_rel_paths
        .iter()
        .map(|s| s.trim().trim_end_matches('/'))
        .filter(|s| !s.is_empty())
        .collect();

    let raw = run_git_bytes(
        repo_root,
        &["diff", "--name-status", "-z", "-M", snapshot_tree],
        true,
    )?;
    let mut files = parse_name_status_z(&raw);
    if !exclude_set.is_empty() {
        files.retain(|f| !exclude_set.contains(f.path.trim_end_matches('/')));
    }

    let mut untracked = Vec::new();
    if let Ok(untracked_raw) =
        run_git_bytes(repo_root, &["ls-files", "--others", "--exclude-standard", "-z"], true)
    {
        for token in untracked_raw.split(|&b| b == 0).filter(|s| !s.is_empty()) {
            let path = String::from_utf8_lossy(token).into_owned();
            if exclude_set.is_empty() || !exclude_set.contains(path.trim_end_matches('/')) {
                untracked.push(path);
            }
        }
    }

    if !untracked.is_empty() {
        let untracked_set: HashSet<&str> = untracked.iter().map(String::as_str).collect();
        // Files that were untracked at snapshot time exist in `snapshot_tree` but not in real `.git/index`,
        // so `git diff <snapshot_tree>` reports them as Deleted. Reconcile them against disk contents.
        let overlap: Vec<String> = files
            .iter()
            .filter(|f| f.status == FileStatus::Deleted && untracked_set.contains(f.path.as_str()))
            .map(|f| f.path.clone())
            .collect();

        let mut overlap_unchanged: HashSet<String> = HashSet::new();
        let mut overlap_modified: HashSet<String> = HashSet::new();

        if !overlap.is_empty() {
            let mut regular_overlap = Vec::new();
            let mut symlink_overlap = Vec::new();
            for p in &overlap {
                let is_symlink = safe_repo_join(repo_root, p)
                    .ok()
                    .and_then(|dp| fs::symlink_metadata(dp).ok())
                    .is_some_and(|m| m.file_type().is_symlink());
                if is_symlink {
                    symlink_overlap.push(p.clone());
                } else {
                    regular_overlap.push(p.clone());
                }
            }

            if !regular_overlap.is_empty() {
                let snap_oids = read_snapshot_tree_oids(repo_root, snapshot_tree, &regular_overlap);
                let cur_oids = hash_working_files(repo_root, &regular_overlap);
                for p in regular_overlap {
                    if let (Some(so), Some(co)) = (snap_oids.get(&p), cur_oids.get(&p))
                        && so == co
                    {
                        overlap_unchanged.insert(p);
                    } else {
                        overlap_modified.insert(p);
                    }
                }
            }

            for p in symlink_overlap {
                let cur_target = safe_repo_join(repo_root, &p)
                    .ok()
                    .and_then(|dp| fs::read_link(dp).ok())
                    .map(|t| t.to_string_lossy().into_owned().into_bytes());
                let spec = format!("{snapshot_tree}:{p}");
                let snap_target = run_git_bytes(repo_root, &["cat-file", "blob", &spec], true).ok();
                if cur_target.is_some() && cur_target == snap_target {
                    overlap_unchanged.insert(p);
                } else {
                    overlap_modified.insert(p);
                }
            }
        }

        files.retain(|f| {
            !(f.status == FileStatus::Deleted && overlap_unchanged.contains(&f.path))
        });
        for f in &mut files {
            if f.status == FileStatus::Deleted && overlap_modified.contains(&f.path) {
                f.status = FileStatus::Modified;
            }
        }

        let existing_paths: HashSet<String> = files
            .iter()
            .map(|f| f.path.clone())
            .chain(overlap_unchanged)
            .collect();
        for p in untracked {
            if !existing_paths.contains(&p) {
                files.push(ChangedFile {
                    path: p,
                    old_path: None,
                    status: FileStatus::Untracked,
                });
            }
        }
    }

    files.sort_by(|a, b| {
        a.status
            .is_unversioned()
            .cmp(&b.status.is_unversioned())
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok(files)
}

/// Build a sensible default commit message for Squash / Merge of a worktree branch into `base_ref`.
pub fn default_worktree_merge_message(
    repo_root: &Path,
    base_ref: &str,
    source_label: &str,
) -> String {
    if validate_rev(base_ref).is_ok() {
        let range = format!("{base_ref}..HEAD");
        if let Ok(raw) = run_git_string(repo_root, &["log", "--format=%s", "-n", "12", &range], true)
        {
            let subjects: Vec<&str> = raw.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
            if subjects.len() == 1 {
                return subjects[0].to_string();
            } else if subjects.len() > 1 {
                let mut msg = format!("feat({source_label}): merge {} commits", subjects.len());
                msg.push_str("\n\n");
                for s in subjects.iter().rev() {
                    msg.push_str("- ");
                    msg.push_str(s);
                    msg.push('\n');
                }
                return msg.trim_end().to_string();
            }
        }
    }
    format!("feat({source_label}): apply worktree changes")
}

/// List currently unmerged (conflicted) paths in `repo_root`.
pub fn unmerged_conflict_files(repo_root: &Path) -> Vec<String> {
    let Ok(raw) = run_git_bytes(repo_root, &["diff", "--name-only", "--diff-filter=U", "-z"], true)
    else {
        return Vec::new();
    };
    let mut paths: Vec<String> = raw
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

fn git_path_exists(repo_root: &Path, name: &str) -> bool {
    run_git_string(repo_root, &["rev-parse", "--git-path", name], true)
        .ok()
        .map(|s| {
            let p = PathBuf::from(s.trim());
            if p.is_absolute() { p } else { repo_root.join(p) }
        })
        .is_some_and(|p| p.exists())
}

fn read_git_path_text(repo_root: &Path, name: &str) -> Option<String> {
    let rel = run_git_string(repo_root, &["rev-parse", "--git-path", name], true).ok()?;
    let p = PathBuf::from(rel.trim());
    let resolved = if p.is_absolute() { p } else { repo_root.join(p) };
    fs::read_to_string(resolved).ok()
}

/// Returns true when `repo_root` has an active merge/rebase/cherry-pick/revert or unmerged conflict.
/// Git considers a rebase active only while `.git/rebase-merge` or `.git/rebase-apply` exists;
/// a leftover standalone `.git/REBASE_HEAD` file does NOT indicate an active rebase (matches Git's `wt-status.c`).
fn is_rebase_in_progress(repo_root: &Path) -> bool {
    git_path_exists(repo_root, "rebase-merge") || git_path_exists(repo_root, "rebase-apply")
}

/// Returns `true` if the repository currently has an in-progress merge, rebase, cherry-pick,
/// revert, or any unmerged index conflict entries.
pub fn is_merge_in_progress(repo_root: &Path) -> bool {
    if git_path_exists(repo_root, "MERGE_HEAD")
        || is_rebase_in_progress(repo_root)
        || git_path_exists(repo_root, "CHERRY_PICK_HEAD")
        || git_path_exists(repo_root, "REVERT_HEAD")
    {
        return true;
    }
    !unmerged_conflict_files(repo_root).is_empty()
}

fn detect_incoming_merge_label(repo_root: &Path) -> String {
    // 1. Check MERGE_MSG / SQUASH_MSG for branch name (e.g. "Merge branch 'feat/foo'")
    for msg_file in ["MERGE_MSG", "SQUASH_MSG"] {
        if let Some(txt) = read_git_path_text(repo_root, msg_file)
            && let Some(first_line) = txt.lines().find(|l| !l.trim().is_empty())
        {
            if let Some(after_quote) = first_line.split('\'').nth(1)
                && !after_quote.trim().is_empty()
            {
                return format!("{} (Incoming)", after_quote.trim());
            }
            if let Some(rest) = first_line.strip_prefix("Squashed commit of the following:") {
                let _ = rest;
            }
        }
    }
    // 2. Try describing MERGE_HEAD / REBASE_HEAD (only when rebase is active) / CHERRY_PICK_HEAD / REVERT_HEAD
    let rebase_active = is_rebase_in_progress(repo_root);
    for head_ref in ["MERGE_HEAD", "REBASE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        if head_ref == "REBASE_HEAD" && !rebase_active {
            continue;
        }
        if git_path_exists(repo_root, head_ref) {
            if let Ok(name) = run_git_string(
                repo_root,
                &["name-rev", "--name-only", "--exclude=tags/*", head_ref],
                true,
            ) {
                let trimmed = name.trim();
                if !trimmed.is_empty() && trimmed != "undefined" {
                    return format!("{trimmed} (Incoming)");
                }
            }
            if let Ok(short) = run_git_string(repo_root, &["rev-parse", "--short", head_ref], true)
            {
                let trimmed = short.trim();
                if !trimmed.is_empty() {
                    return format!("{trimmed} (Incoming)");
                }
            }
        }
    }
    "Incoming (Theirs)".to_string()
}

/// Read all three Git index merge stages (`:1:` base, `:2:` ours, `:3:` theirs) plus the
/// current working-tree file for a conflicted path.
pub fn read_merge_stages(repo_root: &Path, rel_path: &str) -> Result<MergeStages> {
    let read_stage = |stage: u8| -> Option<Vec<u8>> {
        let spec = format!(":{stage}:{rel_path}");
        run_git_bytes(repo_root, &["cat-file", "blob", &spec], true).ok()
    };

    let base_bytes = read_stage(1);
    let ours_bytes = read_stage(2);
    let theirs_bytes = read_stage(3);

    let disk_path = safe_repo_join(repo_root, rel_path)?;
    let working_bytes = fs::read(&disk_path).unwrap_or_default();

    let is_binary = base_bytes.as_deref().is_some_and(is_binary_bytes)
        || ours_bytes.as_deref().is_some_and(is_binary_bytes)
        || theirs_bytes.as_deref().is_some_and(is_binary_bytes)
        || is_binary_bytes(&working_bytes);

    let ours_branch = run_git_string(repo_root, &["symbolic-ref", "--short", "HEAD"], true)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "HEAD".to_string());
    let ours_label = format!("{ours_branch} (Local)");
    let theirs_label = detect_incoming_merge_label(repo_root);

    let to_text = |opt: Option<Vec<u8>>| -> String {
        if is_binary {
            return String::new();
        }
        match opt {
            Some(b) => String::from_utf8_lossy(&b).into_owned(),
            None => String::new(),
        }
    };

    Ok(MergeStages {
        path: rel_path.to_string(),
        ours_exists: ours_bytes.is_some(),
        theirs_exists: theirs_bytes.is_some(),
        base_text: to_text(base_bytes),
        ours_text: to_text(ours_bytes),
        theirs_text: to_text(theirs_bytes),
        working_text: if is_binary {
            String::new()
        } else {
            String::from_utf8_lossy(&working_bytes).into_owned()
        },
        ours_label,
        theirs_label,
        is_binary,
    })
}

/// Write the resolved merge content to disk atomically and stage it (`git add`) so Git marks
/// the conflict as resolved.
pub fn resolve_conflict_file(
    repo_root: &Path,
    rel_path: &str,
    resolved_content: &str,
) -> Result<()> {
    write_working_file_on_disk(repo_root, rel_path, resolved_content)?;
    run_git_string(repo_root, &["add", "--", rel_path], false)?;
    Ok(())
}

/// Resolve a delete/modify conflict by removing the file from both working tree and index.
pub fn resolve_conflict_delete(repo_root: &Path, rel_path: &str) -> Result<()> {
    let _ = safe_repo_join(repo_root, rel_path)?;
    run_git_string(repo_root, &["rm", "-f", "--", rel_path], false)?;
    Ok(())
}

/// Resolve a binary (or whole-file) conflict by checking out `--ours` or `--theirs` and staging it.
pub fn resolve_conflict_side(repo_root: &Path, rel_path: &str, use_ours: bool) -> Result<()> {
    let _ = safe_repo_join(repo_root, rel_path)?;
    let flag = if use_ours { "--ours" } else { "--theirs" };
    run_git_string(repo_root, &["checkout", flag, "--", rel_path], false)?;
    run_git_string(repo_root, &["add", "--", rel_path], false)?;
    Ok(())
}

/// Abort an in-progress merge, rebase, cherry-pick, revert, or squash-merge conflict cleanly.
pub fn abort_merge(repo_root: &Path) -> Result<()> {
    if git_path_exists(repo_root, "MERGE_HEAD") {
        run_git_string(repo_root, &["merge", "--abort"], false)?;
    } else if is_rebase_in_progress(repo_root) {
        run_git_string(repo_root, &["rebase", "--abort"], false)?;
    } else if git_path_exists(repo_root, "CHERRY_PICK_HEAD") {
        run_git_string(repo_root, &["cherry-pick", "--abort"], false)?;
    } else if git_path_exists(repo_root, "REVERT_HEAD") {
        run_git_string(repo_root, &["revert", "--abort"], false)?;
    } else {
        run_git_string(repo_root, &["reset", "--merge"], false)?;
        if let Ok(squash_msg) =
            run_git_string(repo_root, &["rev-parse", "--git-path", "SQUASH_MSG"], true)
        {
            let p = PathBuf::from(squash_msg.trim());
            let resolved = if p.is_absolute() { p } else { repo_root.join(p) };
            let _ = fs::remove_file(resolved);
        }
    }
    Ok(())
}

/// Remove a linked worktree and optionally delete its local branch.
pub fn remove_worktree(
    main_repo_root: &Path,
    wt_path: &Path,
    force: bool,
    delete_branch: Option<&str>,
) -> Result<()> {
    let clean_wt = strip_windows_verbatim_prefix(wt_path.to_path_buf());
    let wt_str = clean_wt.to_string_lossy().into_owned();
    let mut args = vec!["worktree", "remove"];
    if force {
        args.push("--force");
    }
    args.push(&wt_str);
    run_git_string(main_repo_root, &args, false)?;

    if let Some(branch) = delete_branch
        && !branch.is_empty()
    {
        validate_rev(branch)?;
        let _ = run_git_string(main_repo_root, &["branch", "-D", branch], false);
    }
    Ok(())
}

/// Prune administrative records for missing/deleted worktrees.
pub fn prune_worktrees(repo_root: &Path) -> Result<()> {
    run_git_string(repo_root, &["worktree", "prune"], false)?;
    Ok(())
}

/// Merge a linked worktree into `target_branch` (executed inside `main_wt_path` to respect Git's
/// branch-per-worktree rule), with optional dirty auto-commit and post-merge cleanup.
#[allow(clippy::too_many_arguments)]
pub fn merge_worktree_into_base(
    main_wt_path: &Path,
    source_wt_path: &Path,
    source_branch: Option<&str>,
    target_branch: &str,
    strategy: WorktreeMergeStrategy,
    commit_message: &str,
    auto_commit_dirty: bool,
    cleanup_after_merge: bool,
) -> Result<WorktreeMergeOutcome> {
    validate_rev(target_branch)?;
    if let Some(sb) = source_branch {
        validate_rev(sb)?;
    }

    if is_merge_in_progress(main_wt_path) {
        bail!("Main worktree already has a merge in progress. Resolve or abort it first.");
    }
    let main_dirty = status(main_wt_path)?;
    if !main_dirty.is_empty() {
        bail!(
            "Main worktree has {} uncommitted change(s). Commit or stash them before merging.",
            main_dirty.len()
        );
    }

    // Handle uncommitted changes in the source worktree
    let source_dirty = status(source_wt_path)?;
    if !source_dirty.is_empty() {
        if !auto_commit_dirty {
            bail!(
                "Source worktree has {} uncommitted change(s). Commit them first or enable auto-commit.",
                source_dirty.len()
            );
        }
        let auto_msg = commit_message
            .lines()
            .find(|l| !l.trim().is_empty())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("chore: commit worktree changes before merge");
        run_git_string(source_wt_path, &["add", "-A"], false)?;
        run_git_string(source_wt_path, &["commit", "-m", auto_msg], false)?;
    }

    // Ensure main worktree is checked out on target_branch
    let main_current = run_git_string(main_wt_path, &["rev-parse", "--abbrev-ref", "HEAD"], true)
        .unwrap_or_default();
    if main_current.trim() != target_branch {
        run_git_string(main_wt_path, &["checkout", target_branch], false)?;
    }

    let mut source_rev = match source_branch {
        Some(b) if !b.is_empty() => b.to_string(),
        _ => run_git_string(source_wt_path, &["rev-parse", "HEAD"], false)?
            .trim()
            .to_string(),
    };
    validate_rev(&source_rev)?;

    let final_msg = if commit_message.trim().is_empty() {
        format!("Merge {source_rev} into {target_branch}")
    } else {
        commit_message.trim().to_string()
    };

    match strategy {
        WorktreeMergeStrategy::Squash => {
            let out = git_cmd(main_wt_path, false)
                .args(["merge", "--squash", &source_rev])
                .output()
                .context("failed to spawn git merge --squash")?;
            if !out.status.success() {
                let conflicts = unmerged_conflict_files(main_wt_path);
                if !conflicts.is_empty() {
                    return Ok(WorktreeMergeOutcome::Conflict {
                        conflicted_files: conflicts,
                        rebased_aborted: false,
                    });
                }
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                bail!(
                    "git merge --squash failed: {}",
                    if stderr.is_empty() { stdout } else { stderr }
                );
            }
            // Commit only if squash produced staged changes
            let diff_cached = git_cmd(main_wt_path, true)
                .args(["diff", "--cached", "--quiet"])
                .status()
                .context("failed to check staged squash diff")?;
            if !diff_cached.success() {
                run_git_string(main_wt_path, &["commit", "-m", &final_msg], false)?;
            }
        }
        WorktreeMergeStrategy::MergeCommit => {
            let out = git_cmd(main_wt_path, false)
                .args(["merge", "--no-ff", "-m", &final_msg, &source_rev])
                .output()
                .context("failed to spawn git merge --no-ff")?;
            if !out.status.success() {
                let conflicts = unmerged_conflict_files(main_wt_path);
                if !conflicts.is_empty() {
                    return Ok(WorktreeMergeOutcome::Conflict {
                        conflicted_files: conflicts,
                        rebased_aborted: false,
                    });
                }
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                bail!(
                    "git merge --no-ff failed: {}",
                    if stderr.is_empty() { stdout } else { stderr }
                );
            }
        }
        WorktreeMergeStrategy::RebaseFastForward => {
            let rb = git_cmd(source_wt_path, false)
                .args(["rebase", target_branch])
                .output()
                .context("failed to spawn git rebase")?;
            if !rb.status.success() {
                let conflicts = unmerged_conflict_files(source_wt_path);
                let _ = run_git_string(source_wt_path, &["rebase", "--abort"], false);
                if !conflicts.is_empty() {
                    return Ok(WorktreeMergeOutcome::Conflict {
                        conflicted_files: conflicts,
                        rebased_aborted: true,
                    });
                }
                let stderr = String::from_utf8_lossy(&rb.stderr).trim().to_string();
                let stdout = String::from_utf8_lossy(&rb.stdout).trim().to_string();
                bail!(
                    "git rebase failed: {}",
                    if stderr.is_empty() { stdout } else { stderr }
                );
            }
            if source_branch.is_none() {
                source_rev = run_git_string(source_wt_path, &["rev-parse", "HEAD"], false)?
                    .trim()
                    .to_string();
            }
            run_git_string(main_wt_path, &["merge", "--ff-only", &source_rev], false)?;
        }
    }

    let commit_hash = run_git_string(main_wt_path, &["rev-parse", "--short", "HEAD"], true)
        .unwrap_or_default()
        .trim()
        .to_string();

    let mut cleaned_up = false;
    let mut cleanup_warning = None;
    if cleanup_after_merge {
        let branch_to_delete = source_branch.filter(|b| *b != target_branch);
        match remove_worktree(main_wt_path, source_wt_path, false, branch_to_delete) {
            Ok(()) => cleaned_up = true,
            Err(e) => cleanup_warning = Some(e.to_string()),
        }
    }

    Ok(WorktreeMergeOutcome::Merged {
        commit_hash,
        cleaned_up,
        cleanup_warning,
    })
}

/// Query all working-tree changes in Non-Staging mental model (changes vs HEAD + untracked).
/// Uses `-z` NUL-delimited output so spaces, quotes, and CJK filenames parse losslessly.
pub fn status(repo_root: &Path) -> Result<Vec<ChangedFile>> {
    let raw = run_git_bytes(repo_root, &["status", "--porcelain=v1", "-z", "-uall"], true)?;
    let mut files = Vec::new();
    let mut i = 0usize;

    while i < raw.len() {
        let Some(nul_pos) = raw[i..].iter().position(|&b| b == 0) else {
            break;
        };
        let entry = &raw[i..i + nul_pos];
        i += nul_pos + 1;

        if entry.len() < 4 {
            continue;
        }
        let x = entry[0] as char;
        let y = entry[1] as char;
        let path = String::from_utf8_lossy(&entry[3..]).into_owned();

        // For renames/copies in porcelain v1 `-z`, the NEXT NUL-terminated token is the old path.
        let mut old_path = None;
        if (matches!(x, 'R' | 'C') || matches!(y, 'R' | 'C'))
            && let Some(next_nul) = raw[i..].iter().position(|&b| b == 0)
        {
            let old_bytes = &raw[i..i + next_nul];
            old_path = Some(String::from_utf8_lossy(old_bytes).into_owned());
            i += next_nul + 1;
        }

        let status = classify_xy(x, y);
        files.push(ChangedFile {
            path,
            old_path,
            status,
        });
    }

    // Sort: tracked changes before untracked, then path alphabetical
    files.sort_by(|a, b| {
        a.status
            .is_unversioned()
            .cmp(&b.status.is_unversioned())
            .then_with(|| a.path.cmp(&b.path))
    });

    Ok(files)
}

fn classify_xy(x: char, y: char) -> FileStatus {
    if matches!(
        (x, y),
        ('U', _) | (_, 'U') | ('A', 'A') | ('D', 'D')
    ) {
        return FileStatus::Conflicted;
    }
    if x == '?' && y == '?' {
        return FileStatus::Untracked;
    }
    if x == 'R' || y == 'R' {
        return FileStatus::Renamed;
    }
    if x == 'D' || y == 'D' {
        return FileStatus::Deleted;
    }
    if x == 'A' {
        return FileStatus::Added;
    }
    FileStatus::Modified
}

fn is_binary_bytes(bytes: &[u8]) -> bool {
    let check_len = bytes.len().min(8192);
    bytes[..check_len].contains(&0)
}

/// Read the HEAD version (left) and working tree version (right) of a changed file.
pub fn read_working_diff_contents(repo_root: &Path, file: &ChangedFile) -> Result<FileContentPair> {
    read_working_diff_contents_against(repo_root, "HEAD", file)
}

/// Read blob contents for a file across two commits (`base_ref` -> `target_ref`).
/// If `base_ref` is `None`, treats left side as empty (e.g., root commit).
pub fn read_commit_diff_contents(
    repo_root: &Path,
    base_ref: Option<&str>,
    target_ref: &str,
    file: &ChangedFile,
) -> Result<FileContentPair> {
    validate_rev(target_ref)?;
    if let Some(b) = base_ref {
        validate_rev(b)?;
    }

    let old_bytes = match (base_ref, file.status) {
        (Some(base), status) if status != FileStatus::Added => {
            let p = file.old_path.as_deref().unwrap_or(&file.path);
            let spec = format!("{base}:{p}");
            run_git_bytes(repo_root, &["cat-file", "blob", &spec], true).unwrap_or_default()
        }
        _ => Vec::new(),
    };

    let new_bytes = if file.status == FileStatus::Deleted {
        Vec::new()
    } else {
        let spec = format!("{target_ref}:{}", file.path);
        run_git_bytes(repo_root, &["cat-file", "blob", &spec], true).unwrap_or_default()
    };

    build_content_pair(&file.path, file.old_path.clone(), old_bytes, new_bytes)
}

const MAX_IMAGE_PREVIEW_BYTES: usize = 15 * 1024 * 1024;

fn is_previewable_raster_image(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        ext.as_deref(),
        Some("png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "ico" | "tif" | "tiff")
    )
}

fn build_content_pair(
    path: &str,
    old_path: Option<String>,
    old_bytes: Vec<u8>,
    new_bytes: Vec<u8>,
) -> Result<FileContentPair> {
    let old_size = old_bytes.len();
    let new_size = new_bytes.len();
    let is_image = is_previewable_raster_image(path);
    let is_binary = is_image
        || is_binary_bytes(&old_bytes)
        || is_binary_bytes(&new_bytes)
        || old_size > MAX_TEXT_PREVIEW_BYTES
        || new_size > MAX_TEXT_PREVIEW_BYTES;

    let (old_text, new_text, old_image_bytes, new_image_bytes) = if is_image {
        let ob = (!old_bytes.is_empty() && old_size <= MAX_IMAGE_PREVIEW_BYTES).then_some(old_bytes);
        let nb = (!new_bytes.is_empty() && new_size <= MAX_IMAGE_PREVIEW_BYTES).then_some(new_bytes);
        (String::new(), String::new(), ob, nb)
    } else if is_binary {
        (String::new(), String::new(), None, None)
    } else {
        (
            String::from_utf8_lossy(&old_bytes).into_owned(),
            String::from_utf8_lossy(&new_bytes).into_owned(),
            None,
            None,
        )
    };

    Ok(FileContentPair {
        path: path.to_string(),
        old_path,
        old_text,
        new_text,
        is_binary,
        old_size,
        new_size,
        old_image_bytes,
        new_image_bytes,
    })
}

/// Revert a single hunk on disk safely (verifies file did not change externally,
/// refuses to overwrite symlinks, preserves Unix file permissions, and writes atomically).
pub fn revert_hunk_on_disk(
    repo_root: &Path,
    file: &ChangedFile,
    old_text: &str,
    new_text: &str,
    hunk: &DiffHunk,
) -> Result<String> {
    let disk_path = safe_repo_join(repo_root, &file.path)?;
    let existing_meta = fs::symlink_metadata(&disk_path).ok();
    if let Some(meta) = &existing_meta {
        if meta.file_type().is_symlink() {
            bail!("cannot revert individual hunks on symlink {}", file.path);
        }
        // Guard against clobbering concurrent external edits on disk
        if let Ok(current_bytes) = fs::read(&disk_path) {
            let current_text = String::from_utf8_lossy(&current_bytes);
            if current_text != new_text {
                bail!(
                    "file {} changed on disk since diff was loaded; please refresh and retry",
                    file.path
                );
            }
        }
    }

    let updated = revert_hunk_in_text(old_text, new_text, hunk);
    if let Some(parent) = disk_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = NamedTempFile::new_in(disk_path.parent().unwrap_or(repo_root))?;
    tmp.write_all(updated.as_bytes())?;
    tmp.flush()?;
    if let Some(meta) = existing_meta {
        let _ = fs::set_permissions(tmp.path(), meta.permissions());
    }
    tmp.persist(&disk_path)
        .map_err(|e| anyhow!("failed to persist reverted file {}: {}", file.path, e.error))?;
    Ok(updated)
}

/// Atomically save edited text content to a working-tree file (preserving Unix permissions
/// and blocking symlink escapes).
pub fn write_working_file_on_disk(repo_root: &Path, rel_path: &str, content: &str) -> Result<()> {
    let disk_path = safe_repo_join(repo_root, rel_path)?;
    let existing_meta = fs::symlink_metadata(&disk_path).ok();
    if let Some(meta) = &existing_meta
        && meta.file_type().is_symlink()
    {
        bail!("refusing to overwrite symlink {}", rel_path);
    }
    if let Some(parent) = disk_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = NamedTempFile::new_in(disk_path.parent().unwrap_or(repo_root))?;
    tmp.write_all(content.as_bytes())?;
    tmp.flush()?;
    if let Some(meta) = existing_meta {
        let _ = fs::set_permissions(tmp.path(), meta.permissions());
    }
    tmp.persist(&disk_path)
        .map_err(|e| anyhow!("failed to save {}: {}", rel_path, e.error))?;
    Ok(())
}

/// Roll back a single changed file to HEAD (or remove if untracked/newly added).
pub fn rollback_file(repo_root: &Path, file: &ChangedFile) -> Result<()> {
    let disk_path = safe_repo_join(repo_root, &file.path)?;
    let meta = fs::symlink_metadata(&disk_path).ok();
    match file.status {
        FileStatus::Untracked => {
            if let Some(m) = meta {
                if m.file_type().is_dir() && !m.file_type().is_symlink() {
                    fs::remove_dir_all(&disk_path)?;
                } else {
                    fs::remove_file(&disk_path)?;
                }
            }
        }
        FileStatus::Added => {
            // Unstage if staged, then remove from disk (including broken symlinks)
            let _ = run_git_bytes(repo_root, &["rm", "-f", "--cached", "--", &file.path], false);
            if meta.is_some() {
                fs::remove_file(&disk_path)?;
            }
        }
        FileStatus::Renamed => {
            if let Some(old) = &file.old_path {
                let _ = run_git_bytes(repo_root, &["reset", "HEAD", "--", &file.path, old], false);
                run_git_bytes(repo_root, &["checkout", "HEAD", "--", old], false)?;
            }
            if meta.is_some() {
                fs::remove_file(&disk_path)?;
            }
        }
        FileStatus::Modified | FileStatus::Deleted | FileStatus::Conflicted => {
            run_git_bytes(repo_root, &["checkout", "HEAD", "--", &file.path], false)?;
        }
    }
    Ok(())
}

fn head_file_mode(repo_root: &Path, path: &str) -> String {
    if let Ok(out) = run_git_string(repo_root, &["ls-tree", "HEAD", "--", path], true)
        && let Some(mode) = out.split_whitespace().next()
        && matches!(mode, "100644" | "100755" | "120000")
    {
        return mode.to_string();
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(meta) = fs::metadata(repo_root.join(path))
            && (meta.permissions().mode() & 0o111) != 0
        {
            return "100755".to_string();
        }
    }
    "100644".to_string()
}

fn hash_object_bytes(repo_root: &Path, rel_path: &str, bytes: &[u8]) -> Result<String> {
    let mut child = git_cmd(repo_root, false)
        .args(["hash-object", "-w", "--stdin", "--path", rel_path])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn git hash-object")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        bail!(
            "git hash-object failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Surgical Partial Commit using an isolated temporary `GIT_INDEX_FILE`.
///
/// - Never mutates `.git/index` until commit succeeds.
/// - Runs standard `git commit` so hooks (`pre-commit`, `commit-msg`), GPG signing,
///   and `.gitconfig` work 100% natively.
/// - Supports file-level selection AND per-hunk selection within any modified file!
/// - Supports `--amend` and optional `push_after`.
pub fn commit_partial(
    repo_root: &Path,
    message: &str,
    items: &[PartialFileCommit],
    amend: bool,
    push_after: bool,
) -> Result<CommitOutcome> {
    let trimmed = message.trim();
    if trimmed.is_empty() {
        bail!("Commit message cannot be empty");
    }
    if items.is_empty() && !amend {
        bail!("Select at least one file or hunk to commit");
    }

    let has_head = git_cmd(repo_root, true)
        .args(["rev-parse", "--verify", "HEAD"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false);

    if amend && !has_head {
        bail!("Cannot amend when repository has no commits yet");
    }

    // Create a clean temporary index path inside `.git/` (remove placeholder file so git initializes it cleanly).
    let tmp_dir = tempfile::tempdir().context("failed to create temp dir for partial index")?;
    let tmp_index = tmp_dir.path().join("jetdiff_index");

    // Seed temporary index from HEAD (if HEAD exists).
    if has_head {
        let out = git_cmd(repo_root, false)
            .env("GIT_INDEX_FILE", &tmp_index)
            .args(["read-tree", "HEAD"])
            .output()?;
        if !out.status.success() {
            bail!(
                "git read-tree HEAD failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
    }

    // Apply each selected file / hunk subset onto the isolated temporary index.
    for item in items {
        let file = &item.file;
        match (&item.selected_hunks, file.status) {
            // Whole-file delete
            (None, FileStatus::Deleted) => {
                let out = git_cmd(repo_root, false)
                    .env("GIT_INDEX_FILE", &tmp_index)
                    .args(["update-index", "--force-remove", "--", &file.path])
                    .output()?;
                if !out.status.success() {
                    bail!(
                        "failed to remove {} in temp index: {}",
                        file.path,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            // Whole-file rename: remove old path + add new path
            (None, FileStatus::Renamed) => {
                if let Some(old) = &file.old_path {
                    let _ = git_cmd(repo_root, false)
                        .env("GIT_INDEX_FILE", &tmp_index)
                        .args(["update-index", "--force-remove", "--", old])
                        .output();
                }
                let out = git_cmd(repo_root, false)
                    .env("GIT_INDEX_FILE", &tmp_index)
                    .args(["add", "--", &file.path])
                    .output()?;
                if !out.status.success() {
                    bail!(
                        "failed to add renamed {} in temp index: {}",
                        file.path,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            // Whole-file add / modify / untracked
            (None, _) => {
                let out = git_cmd(repo_root, false)
                    .env("GIT_INDEX_FILE", &tmp_index)
                    .args(["add", "--", &file.path])
                    .output()?;
                if !out.status.success() {
                    bail!(
                        "failed to stage {} in temp index: {}",
                        file.path,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
            // Surgical hunk-level partial commit
            (Some(selected_hunks), _) => {
                if selected_hunks.is_empty() {
                    continue;
                }
                if file.status == FileStatus::Renamed
                    && let Some(old) = &file.old_path
                {
                    let _ = git_cmd(repo_root, false)
                        .env("GIT_INDEX_FILE", &tmp_index)
                        .args(["update-index", "--force-remove", "--", old])
                        .output();
                }

                let disk_path = safe_repo_join(repo_root, &file.path)?;
                let is_symlink = fs::symlink_metadata(&disk_path)
                    .map(|m| m.file_type().is_symlink())
                    .unwrap_or(false);

                let content_pair = read_working_diff_contents(repo_root, file)?;
                if content_pair.is_binary || is_symlink {
                    // Binary files and symlinks cannot be hunk-split; stage whole entry natively.
                    let out = git_cmd(repo_root, false)
                        .env("GIT_INDEX_FILE", &tmp_index)
                        .args(["add", "--", &file.path])
                        .output()?;
                    if !out.status.success() {
                        bail!(
                            "failed to stage {}: {}",
                            file.path,
                            String::from_utf8_lossy(&out.stderr).trim()
                        );
                    }
                    continue;
                }
                let diff = compute_diff(
                    &content_pair.old_text,
                    &content_pair.new_text,
                    DiffOptions {
                        ignore_whitespace: item.ignore_whitespace,
                        fold_unchanged: false,
                        context_lines: 3,
                    },
                    &HashSet::new(),
                );
                let partial_text = build_partial_content(
                    &content_pair.old_text,
                    &content_pair.new_text,
                    &diff.hunks,
                    selected_hunks,
                );
                let oid = hash_object_bytes(repo_root, &file.path, partial_text.as_bytes())?;
                let mode_path = file.old_path.as_deref().unwrap_or(&file.path);
                let mode = head_file_mode(repo_root, mode_path);
                let cacheinfo = format!("{mode},{oid},{}", file.path);
                let out = git_cmd(repo_root, false)
                    .env("GIT_INDEX_FILE", &tmp_index)
                    .args(["update-index", "--add", "--cacheinfo", &cacheinfo])
                    .output()?;
                if !out.status.success() {
                    bail!(
                        "git update-index --cacheinfo failed for {}: {}",
                        file.path,
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
        }
    }

    // Run real `git commit` against the isolated temporary index!
    let mut commit_args = vec!["commit", "-m", trimmed];
    if amend {
        commit_args.push("--amend");
    }
    let commit_out = git_cmd(repo_root, false)
        .env("GIT_INDEX_FILE", &tmp_index)
        .args(&commit_args)
        .output()?;
    if !commit_out.status.success() {
        let stderr = String::from_utf8_lossy(&commit_out.stderr);
        let stdout = String::from_utf8_lossy(&commit_out.stdout);
        let msg = if !stderr.trim().is_empty() {
            stderr.trim().to_string()
        } else {
            stdout.trim().to_string()
        };
        bail!("git commit failed: {msg}");
    }

    // Sync the real `.git/index` to the new HEAD without touching working tree files!
    // Uncommitted hunks stay safely in the working tree.
    run_git_bytes(repo_root, &["read-tree", "HEAD"], false)
        .context("commit succeeded, but failed to sync repository index with new HEAD")?;

    let new_hash = run_git_string(repo_root, &["rev-parse", "--short", "HEAD"], true)
        .unwrap_or_default()
        .trim()
        .to_string();

    let push_error = if push_after {
        push(repo_root).err().map(|e| e.to_string())
    } else {
        None
    };

    Ok(CommitOutcome {
        hash: new_hash,
        push_error,
    })
}

pub fn last_commit_message(repo_root: &Path) -> Result<String> {
    run_git_string(repo_root, &["log", "-1", "--pretty=%B"], true)
        .map(|s| s.trim_end().to_string())
}

pub fn push(repo_root: &Path) -> Result<String> {
    let output = git_cmd(repo_root, false).args(["push"]).output()?;
    if !output.status.success() {
        bail!(
            "git push failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok(if msg.is_empty() {
        "Pushed successfully".to_string()
    } else {
        msg
    })
}

/// Summary of a single commit that will be sent in a push operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushCommitSummary {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    pub relative_time: String,
}

/// Complete push target inspection result used by the Push Commits confirmation dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushTargetInfo {
    pub local_branch: String,
    pub is_detached: bool,
    pub upstream_remote: Option<String>,
    pub upstream_branch: Option<String>,
    pub remotes: Vec<String>,
    pub selected_remote: Option<String>,
    pub target_branch: String,
    pub target_exists_on_remote: bool,
    pub commits: Vec<PushCommitSummary>,
}

/// Strictly validate a branch or remote name passed to `git push` / refspec construction.
pub fn validate_push_ref_name(kind: &str, name: &str) -> Result<()> {
    if name.is_empty()
        || name.starts_with('-')
        || name.chars().any(|c| c.is_whitespace() || c.is_control())
        || name.contains("..")
        || name.contains('~')
        || name.contains('^')
        || name.contains(':')
        || name.contains("@{")
        || name.contains('?')
        || name.contains('*')
        || name.contains('[')
        || name.contains('\\')
        || name.starts_with('/')
        || name.ends_with('/')
        || name.contains("//")
        || name.ends_with(".lock")
        || name == "@"
    {
        bail!("invalid {kind} name: '{name}'");
    }
    Ok(())
}

fn split_upstream_ref(upstream_full: &str, remotes: &[String]) -> Option<(String, String)> {
    let mut sorted_remotes: Vec<&str> = remotes.iter().map(String::as_str).collect();
    sorted_remotes.sort_by_key(|a| std::cmp::Reverse(a.len()));
    for remote in sorted_remotes {
        if let Some(rest) = upstream_full.strip_prefix(remote)
            && let Some(branch) = rest.strip_prefix('/')
            && !branch.is_empty()
        {
            return Some((remote.to_string(), branch.to_string()));
        }
    }
    let (remote, branch) = upstream_full.split_once('/')?;
    if remote.is_empty() || branch.is_empty() {
        return None;
    }
    Some((remote.to_string(), branch.to_string()))
}

fn parse_push_commit_summaries(raw: &str) -> Vec<PushCommitSummary> {
    let now = Utc::now().timestamp();
    let mut commits = Vec::new();
    for rec in raw.split('\x1e') {
        let rec = rec.trim_start_matches(['\n', '\r']);
        if rec.is_empty() {
            continue;
        }
        let cols: Vec<&str> = rec.split('\x1f').collect();
        if cols.len() < 5 {
            continue;
        }
        let hash = cols[0].trim().to_string();
        if hash.is_empty() {
            continue;
        }
        let short_hash = cols[1].trim().to_string();
        let author = cols[2].trim().to_string();
        let ts: i64 = cols[3].trim().parse().unwrap_or(0);
        let subject = cols[4].trim_end_matches(['\r', '\n']).to_string();
        let relative_time = if ts > 0 {
            format_relative_time(now, ts)
        } else {
            String::new()
        };
        commits.push(PushCommitSummary {
            hash,
            short_hash,
            subject,
            author,
            relative_time,
        });
    }
    commits
}

/// Inspect the repository's current branch, upstream tracking state, remotes,
/// target branch existence on remote, and the commits that would be pushed.
pub fn inspect_push_plan(
    repo_root: &Path,
    remote_override: Option<&str>,
    target_branch_override: Option<&str>,
) -> Result<PushTargetInfo> {
    let (local_branch, is_detached) =
        match run_git_string(repo_root, &["symbolic-ref", "--short", "HEAD"], true) {
            Ok(name) if !name.trim().is_empty() => (name.trim().to_string(), false),
            _ => {
                let head_label =
                    run_git_string(repo_root, &["rev-parse", "--short", "HEAD"], true)
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .map(|s| format!("detached@{s}"))
                        .unwrap_or_else(|| "HEAD".to_string());
                (head_label, true)
            }
        };

    let remotes: Vec<String> = run_git_string(repo_root, &["remote"], true)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect();

    let (upstream_remote, upstream_branch) = if !is_detached {
        match run_git_string(
            repo_root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            true,
        ) {
            Ok(raw) => {
                let trimmed = raw.trim();
                if !trimmed.is_empty() && trimmed != "@{u}" {
                    match split_upstream_ref(trimmed, &remotes) {
                        Some((r, b)) => (Some(r), Some(b)),
                        None => (None, None),
                    }
                } else {
                    (None, None)
                }
            }
            Err(_) => (None, None),
        }
    } else {
        (None, None)
    };

    let selected_remote = remote_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            upstream_remote
                .clone()
                .filter(|r| remotes.iter().any(|configured| configured == r))
        })
        .or_else(|| {
            preferred_remote_name(repo_root, (!is_detached).then_some(local_branch.as_str())).ok()
        });

    let target_branch = target_branch_override
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            if selected_remote.is_some() && selected_remote == upstream_remote {
                upstream_branch.clone()
            } else {
                None
            }
        })
        .unwrap_or_else(|| {
            if !is_detached {
                local_branch.clone()
            } else {
                String::new()
            }
        });

    let target_exists_on_remote = if let Some(remote) = selected_remote.as_deref()
        && !target_branch.is_empty()
        && validate_push_ref_name("remote", remote).is_ok()
        && validate_push_ref_name("target branch", &target_branch).is_ok()
    {
        let remote_ref = format!("refs/remotes/{remote}/{target_branch}");
        git_cmd(repo_root, true)
            .args(["show-ref", "--verify", "--quiet", &remote_ref])
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
    } else {
        false
    };

    let commits = if is_detached {
        Vec::new()
    } else {
        const FORMAT_ARG: &str = "--format=%H%x1f%h%x1f%an%x1f%at%x1f%s%x1e";
        let log_res = if target_exists_on_remote
            && let Some(remote) = selected_remote.as_deref()
        {
            let range = format!("refs/remotes/{remote}/{target_branch}..HEAD");
            run_git_string(repo_root, &["log", "-n200", FORMAT_ARG, &range], true)
        } else {
            let has_remote_refs = run_git_string(
                repo_root,
                &["for-each-ref", "--count=1", "--format=%(refname)", "refs/remotes"],
                true,
            )
            .map(|s| !s.trim().is_empty())
            .unwrap_or(false);
            if has_remote_refs {
                run_git_string(
                    repo_root,
                    &["log", "-n200", FORMAT_ARG, "HEAD", "--not", "--remotes"],
                    true,
                )
            } else {
                run_git_string(repo_root, &["log", "-n50", FORMAT_ARG, "HEAD"], true)
            }
        };

        match log_res {
            Ok(raw) => parse_push_commit_summaries(&raw),
            Err(e) => {
                let msg = e.to_string();
                if msg.contains("does not have any commits yet")
                    || msg.contains("bad revision 'HEAD'")
                    || msg.contains("unknown revision")
                {
                    Vec::new()
                } else {
                    return Err(e);
                }
            }
        }
    };

    Ok(PushTargetInfo {
        local_branch,
        is_detached,
        upstream_remote,
        upstream_branch,
        remotes,
        selected_remote,
        target_branch,
        target_exists_on_remote,
        commits,
    })
}

/// Push `local_branch` to `remote`'s `target_branch` using an explicit refspec,
/// optionally setting upstream tracking (`-u`).
pub fn push_to_target(
    repo_root: &Path,
    local_branch: &str,
    remote: &str,
    target_branch: &str,
    set_upstream: bool,
) -> Result<String> {
    validate_push_ref_name("local branch", local_branch)?;
    validate_push_ref_name("remote", remote)?;
    validate_push_ref_name("target branch", target_branch)?;

    let refspec = format!("refs/heads/{local_branch}:refs/heads/{target_branch}");
    let mut cmd = git_cmd(repo_root, false);
    cmd.arg("push");
    if set_upstream {
        cmd.arg("-u");
    }
    cmd.arg(remote).arg(&refspec);

    let output = cmd.output().context("failed to spawn git push")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        bail!("git push failed: {detail}");
    }
    let msg = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Ok(if msg.is_empty() {
        "Pushed successfully".to_string()
    } else {
        msg
    })
}

pub fn pull(repo_root: &Path) -> Result<String> {
    let output = git_cmd(repo_root, false)
        .args(["pull", "--ff-only"])
        .output()?;
    if !output.status.success() {
        bail!(
            "git pull failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let msg = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(if msg.is_empty() {
        "Already up to date".to_string()
    } else {
        msg
    })
}

pub fn fetch(repo_root: &Path) -> Result<String> {
    let output = git_cmd(repo_root, false)
        .args(["fetch", "--all", "--prune"])
        .output()?;
    if !output.status.success() {
        bail!(
            "git fetch failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok("Fetched all remotes".to_string())
}

/// Switch to an existing local branch (`git checkout <branch>`).
pub fn checkout_branch(repo_root: &Path, branch: &str) -> Result<()> {
    let branch = branch.trim();
    if branch.is_empty() || branch.starts_with('-') {
        bail!("invalid branch name: '{branch}'");
    }
    run_git_bytes(repo_root, &["checkout", branch], false)?;
    Ok(())
}

/// Check out a remote branch (e.g. `origin/feature-x`): switches to existing local `feature-x`
/// if present, otherwise creates a tracking local branch via `git checkout --track <remote>`.
pub fn checkout_remote_branch(repo_root: &Path, remote_branch: &str) -> Result<String> {
    let remote = remote_branch.trim();
    if remote.is_empty() || remote.starts_with('-') {
        bail!("invalid remote branch: '{remote}'");
    }
    let local_name = remote
        .split_once('/')
        .map(|(_, rest)| rest)
        .unwrap_or(remote);
    let local_exists = git_cmd(repo_root, true)
        .args([
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{local_name}"),
        ])
        .status()
        .is_ok_and(|s| s.success());
    if local_exists {
        run_git_bytes(repo_root, &["checkout", local_name], false)?;
    } else {
        run_git_bytes(repo_root, &["checkout", "--track", remote], false)?;
    }
    Ok(local_name.to_string())
}

/// Create and immediately switch to a new branch from HEAD (`git checkout -b <name>`).
pub fn create_and_checkout_branch(repo_root: &Path, new_branch: &str) -> Result<()> {
    let name = new_branch.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid branch name: '{name}'");
    }
    run_git_bytes(repo_root, &["checkout", "-b", name], false)?;
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitResetMode {
    Soft,
    Mixed,
    Hard,
}

impl GitResetMode {
    pub fn git_flag(self) -> &'static str {
        match self {
            Self::Soft => "--soft",
            Self::Mixed => "--mixed",
            Self::Hard => "--hard",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Soft => "Soft",
            Self::Mixed => "Mixed",
            Self::Hard => "Hard",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitOpOutcome {
    Clean,
    Conflicts(Vec<String>),
}

fn is_merge_commit(repo_root: &Path, hash: &str) -> bool {
    let second_parent = format!("{hash}^2");
    git_cmd(repo_root, true)
        .args(["rev-parse", "--verify", "--quiet", &second_parent])
        .status()
        .is_ok_and(|s| s.success())
}

/// Cherry-pick a single commit onto the current branch.
/// Returns `GitOpOutcome::Conflicts(paths)` when conflicts occur so the UI can open 3-Way Merge.
pub fn cherry_pick_commit(repo_root: &Path, hash: &str) -> Result<GitOpOutcome> {
    validate_rev(hash)?;
    let args: Vec<&str> = if is_merge_commit(repo_root, hash) {
        vec!["cherry-pick", "-m", "1", hash]
    } else {
        vec!["cherry-pick", hash]
    };
    let out = git_cmd(repo_root, false)
        .args(&args)
        .output()
        .context("failed to run git cherry-pick")?;
    if out.status.success() {
        return Ok(GitOpOutcome::Clean);
    }
    let conflicts = unmerged_conflict_files(repo_root);
    if !conflicts.is_empty() {
        return Ok(GitOpOutcome::Conflicts(conflicts));
    }
    // Empty cherry-pick leaves CHERRY_PICK_HEAD with 0 conflicts — abort cleanly and report clearly.
    if git_path_exists(repo_root, "CHERRY_PICK_HEAD") {
        let _ = run_git_string(repo_root, &["cherry-pick", "--abort"], false);
        bail!("Nothing to cherry-pick — changes are already present on this branch.");
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    bail!("{}", if !stderr.is_empty() { stderr } else { stdout });
}

/// Revert a single commit on the current branch (`git revert --no-edit`).
/// Returns `GitOpOutcome::Conflicts(paths)` when conflicts occur so the UI can open 3-Way Merge.
pub fn revert_commit(repo_root: &Path, hash: &str) -> Result<GitOpOutcome> {
    validate_rev(hash)?;
    let args: Vec<&str> = if is_merge_commit(repo_root, hash) {
        vec!["revert", "--no-edit", "-m", "1", hash]
    } else {
        vec!["revert", "--no-edit", hash]
    };
    let out = git_cmd(repo_root, false)
        .args(&args)
        .output()
        .context("failed to run git revert")?;
    if out.status.success() {
        return Ok(GitOpOutcome::Clean);
    }
    let conflicts = unmerged_conflict_files(repo_root);
    if !conflicts.is_empty() {
        return Ok(GitOpOutcome::Conflicts(conflicts));
    }
    // Empty revert (e.g., commit is not on current branch or already reverted) leaves REVERT_HEAD
    // with 0 conflicts — abort cleanly so the repo never stays stuck in reverting state.
    if git_path_exists(repo_root, "REVERT_HEAD") {
        let _ = run_git_string(repo_root, &["revert", "--abort"], false);
        bail!("Nothing to revert — commit changes are not present on this branch.");
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    bail!("{}", if !stderr.is_empty() { stderr } else { stdout });
}

/// Reset current branch HEAD to `hash` with `--soft`, `--mixed`, or `--hard`.
pub fn reset_branch_to_commit(repo_root: &Path, hash: &str, mode: GitResetMode) -> Result<()> {
    validate_rev(hash)?;
    run_git_string(repo_root, &["reset", mode.git_flag(), hash], false)?;
    Ok(())
}

/// Create a new branch starting at `commit_hash` (optionally checking it out immediately).
pub fn create_branch_at_commit(
    repo_root: &Path,
    new_branch: &str,
    commit_hash: &str,
    checkout: bool,
) -> Result<()> {
    let name = new_branch.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid branch name: '{name}'");
    }
    validate_rev(commit_hash)?;
    if checkout {
        run_git_bytes(repo_root, &["checkout", "-b", name, commit_hash], false)?;
    } else {
        run_git_bytes(repo_root, &["branch", name, commit_hash], false)?;
    }
    Ok(())
}

/// Create a lightweight or annotated tag on `commit_hash`.
pub fn create_tag_at_commit(
    repo_root: &Path,
    tag_name: &str,
    commit_hash: &str,
    message: Option<&str>,
) -> Result<()> {
    let name = tag_name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid tag name: '{name}'");
    }
    validate_rev(commit_hash)?;
    let msg = message.map(str::trim).filter(|m| !m.is_empty());
    if let Some(m) = msg {
        run_git_bytes(repo_root, &["tag", "-a", name, "-m", m, commit_hash], false)?;
    } else {
        run_git_bytes(repo_root, &["tag", name, commit_hash], false)?;
    }
    Ok(())
}

/// Read the full commit message (subject + body) for a specific commit hash.
pub fn full_commit_message(repo_root: &Path, hash: &str) -> Result<String> {
    validate_rev(hash)?;
    let raw = run_git_string(repo_root, &["log", "-1", "--format=%B", hash], true)?;
    Ok(raw.trim_end().to_string())
}

/// Resolve the preferred remote name for pushing/deleting refs (`origin` if configured,
/// otherwise the first remote).
fn preferred_remote_name(repo_root: &Path, branch_hint: Option<&str>) -> Result<String> {
    if let Some(br) = branch_hint {
        let key = format!("branch.{br}.remote");
        if let Ok(r) = run_git_string(repo_root, &["config", "--get", &key], true) {
            let trimmed = r.trim();
            if !trimmed.is_empty() && !trimmed.starts_with('-') {
                return Ok(trimmed.to_string());
            }
        }
    }
    let remotes_raw = run_git_string(repo_root, &["remote"], true)?;
    let remotes: Vec<&str> = remotes_raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if remotes.contains(&"origin") {
        return Ok("origin".to_string());
    }
    remotes
        .first()
        .map(|s| (*s).to_string())
        .ok_or_else(|| anyhow!("No Git remote configured for this repository"))
}

/// Push a specific local branch to its remote and set upstream (`git push -u <remote> <branch>`).
pub fn push_branch(repo_root: &Path, branch: &str) -> Result<String> {
    let name = branch.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid branch name: '{name}'");
    }
    let remote = preferred_remote_name(repo_root, Some(name))?;
    let refspec = format!("refs/heads/{name}:refs/heads/{name}");
    run_git_bytes(repo_root, &["push", "-u", &remote, &refspec], false)?;
    Ok(remote)
}

/// Rename a local branch (`git branch -m <old> <new>`).
pub fn rename_branch(repo_root: &Path, old_branch: &str, new_branch: &str) -> Result<()> {
    let old = old_branch.trim();
    let new = new_branch.trim();
    if old.is_empty() || old.starts_with('-') || old.contains(char::is_whitespace) {
        bail!("invalid branch name: '{old}'");
    }
    if new.is_empty() || new.starts_with('-') || new.contains(char::is_whitespace) {
        bail!("invalid branch name: '{new}'");
    }
    run_git_bytes(repo_root, &["branch", "-m", old, new], false)?;
    Ok(())
}

/// Delete a local branch (`git branch -d` or `-D` when `force = true`).
pub fn delete_local_branch(repo_root: &Path, branch: &str, force: bool) -> Result<()> {
    let name = branch.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid branch name: '{name}'");
    }
    let flag = if force { "-D" } else { "-d" };
    run_git_bytes(repo_root, &["branch", flag, name], false)?;
    Ok(())
}

/// Delete a remote-tracking branch on its remote (e.g. `origin/feat/foo` -> `git push origin --delete feat/foo`).
pub fn delete_remote_branch(repo_root: &Path, remote_branch: &str) -> Result<(String, String)> {
    let trimmed = remote_branch.trim();
    if trimmed.is_empty() || trimmed.starts_with('-') || trimmed.contains(char::is_whitespace) {
        bail!("invalid remote branch: '{trimmed}'");
    }
    let (remote, branch) = trimmed
        .split_once('/')
        .ok_or_else(|| anyhow!("remote branch must include remote prefix: '{trimmed}'"))?;
    if remote.is_empty() || branch.is_empty() || branch.starts_with('-') {
        bail!("invalid remote branch: '{trimmed}'");
    }
    run_git_bytes(repo_root, &["push", remote, "--delete", branch], false)?;
    Ok((remote.to_string(), branch.to_string()))
}

/// Push a single tag to the default remote (`git push <remote> refs/tags/<tag>`).
pub fn push_tag(repo_root: &Path, tag_name: &str) -> Result<String> {
    let name = tag_name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid tag name: '{name}'");
    }
    let remote = preferred_remote_name(repo_root, None)?;
    let refspec = format!("refs/tags/{name}");
    run_git_bytes(repo_root, &["push", &remote, &refspec], false)?;
    Ok(remote)
}

/// Delete a local tag (`git tag -d <tag>`).
pub fn delete_local_tag(repo_root: &Path, tag_name: &str) -> Result<()> {
    let name = tag_name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid tag name: '{name}'");
    }
    run_git_bytes(repo_root, &["tag", "-d", name], false)?;
    Ok(())
}

/// Delete a tag on the default remote (`git push <remote> --delete refs/tags/<tag>`).
pub fn delete_remote_tag(repo_root: &Path, tag_name: &str) -> Result<String> {
    let name = tag_name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains(char::is_whitespace) {
        bail!("invalid tag name: '{name}'");
    }
    let remote = preferred_remote_name(repo_root, None)?;
    let refspec = format!("refs/tags/{name}");
    run_git_bytes(repo_root, &["push", &remote, "--delete", &refspec], false)?;
    Ok(remote)
}

/// Merge a branch/ref into the current HEAD.
/// Returns `GitOpOutcome::Conflicts(files)` when conflicts occur so the UI opens 3-Way Merge.
pub fn merge_ref_into_head(repo_root: &Path, target_ref: &str) -> Result<GitOpOutcome> {
    validate_rev(target_ref)?;
    let out = git_cmd(repo_root, false)
        .args(["merge", target_ref])
        .output()
        .context("failed to run git merge")?;
    if out.status.success() {
        return Ok(GitOpOutcome::Clean);
    }
    let conflicts = unmerged_conflict_files(repo_root);
    if !conflicts.is_empty() || git_path_exists(repo_root, "MERGE_HEAD") {
        return Ok(GitOpOutcome::Conflicts(conflicts));
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    bail!("{}", if !stderr.is_empty() { stderr } else { stdout });
}

/// Rebase current HEAD onto `onto_ref`.
/// Returns `GitOpOutcome::Conflicts(files)` when conflicts occur so the UI opens 3-Way Merge.
pub fn rebase_head_onto(repo_root: &Path, onto_ref: &str) -> Result<GitOpOutcome> {
    validate_rev(onto_ref)?;
    let out = git_cmd(repo_root, false)
        .args(["rebase", onto_ref])
        .output()
        .context("failed to run git rebase")?;
    if out.status.success() {
        return Ok(GitOpOutcome::Clean);
    }
    let conflicts = unmerged_conflict_files(repo_root);
    if !conflicts.is_empty() || is_rebase_in_progress(repo_root) {
        return Ok(GitOpOutcome::Conflicts(conflicts));
    }
    let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
    bail!("{}", if !stderr.is_empty() { stderr } else { stdout });
}

/// Restore a single file from a historical commit into the current working tree & index
/// (`git checkout <hash> -- <path>`).
pub fn restore_file_from_commit(repo_root: &Path, hash: &str, rel_path: &str) -> Result<()> {
    validate_rev(hash)?;
    let _ = safe_repo_join(repo_root, rel_path)?;
    run_git_bytes(repo_root, &["checkout", hash, "--", rel_path], false)?;
    Ok(())
}

/// List local branches, remote branches, and tags for the Log view sidebar.
pub fn list_branches(repo_root: &Path) -> Result<BranchList> {
    let current = run_git_string(repo_root, &["symbolic-ref", "--short", "HEAD"], true)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let local = run_git_string(
        repo_root,
        &["for-each-ref", "--format=%(refname:short)", "refs/heads"],
        true,
    )
    .unwrap_or_default()
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_string)
    .collect();

    let remote = run_git_string(
        repo_root,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes"],
        true,
    )
    .unwrap_or_default()
    .lines()
    .filter(|l| !l.is_empty() && !l.ends_with("/HEAD"))
    .map(str::to_string)
    .collect();

    let tags = run_git_string(
        repo_root,
        &[
            "for-each-ref",
            "--sort=-creatordate",
            "--format=%(refname:short)",
            "refs/tags",
        ],
        true,
    )
    .unwrap_or_default()
    .lines()
    .filter(|l| !l.is_empty())
    .map(str::to_string)
    .collect();

    Ok(BranchList {
        current,
        local,
        remote,
        tags,
    })
}

/// Query Git commit log with topological graph lanes and optional branch/author/message/path filters.
pub fn git_log(repo_root: &Path, filter: &LogFilter) -> Result<Vec<CommitEntry>> {
    let limit = if filter.limit == 0 { 400 } else { filter.limit };
    let limit_arg = format!("-n{limit}");

    // Use ASCII record separator (0x1e) and unit separator (0x1f) for unambiguous parsing.
    let format_arg = "--format=%H%x1f%h%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%D%x1f%s%x1e";

    let mut args: Vec<String> = vec![
        "log".into(),
        "--topo-order".into(),
        limit_arg,
        format_arg.into(),
    ];

    if !filter.authors.is_empty() {
        for a in &filter.authors {
            let trimmed = a.trim();
            if !trimmed.is_empty() {
                args.push(format!("--author={trimmed}"));
            }
        }
    } else if !filter.author.trim().is_empty() {
        args.push(format!("--author={}", filter.author.trim()));
    }
    if let Some(since) = &filter.since
        && !since.trim().is_empty()
    {
        args.push(format!("--since={}", since.trim()));
    }

    // Support searching by commit hash prefix OR message keyword
    let q_trimmed = filter.query.trim();
    let hash_target = if q_trimmed.len() >= 4
        && q_trimmed.len() <= 40
        && q_trimmed.bytes().all(|b| b.is_ascii_hexdigit())
    {
        run_git_string(repo_root, &["rev-parse", "--verify", q_trimmed], true)
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    } else {
        None
    };

    if !q_trimmed.is_empty() && hash_target.is_none() {
        args.push("--regexp-ignore-case".into());
        args.push(format!("--grep={q_trimmed}"));
    }

    if let Some(exact_hash) = hash_target {
        args.push("-n1".into());
        args.push(exact_hash);
    } else if let Some(branch) = &filter.branch {
        let trimmed = branch.trim();
        if !trimmed.is_empty() {
            if trimmed.starts_with('-') {
                bail!("invalid branch filter: {trimmed}");
            }
            args.push(trimmed.to_string());
        } else {
            // Only show real branches, remote branches, tags, and HEAD —
            // never internal tool refs like `refs/t3/orchestration-v2/checkpoints/*`.
            args.push("--branches".into());
            args.push("--remotes".into());
            args.push("--tags".into());
            args.push("HEAD".into());
        }
    } else {
        args.push("--branches".into());
        args.push("--remotes".into());
        args.push("--tags".into());
        args.push("HEAD".into());
    }

    let normalized_path = filter.path.trim().replace('\\', "/");
    let trimmed_path = normalized_path.as_str();
    if !trimmed_path.is_empty()
        && !trimmed_path.contains('*')
        && !trimmed_path.contains('?')
        && !repo_root.join(trimmed_path).is_dir()
    {
        args.push("--follow".into());
    }

    args.push("--".into());
    if !trimmed_path.is_empty() {
        args.push(trimmed_path.to_string());
    }

    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let raw = match run_git_string(repo_root, &arg_refs, true) {
        Ok(s) => s,
        Err(e) => {
            // Unborn repository with no commits yet returns non-zero; handle gracefully.
            if e.to_string().contains("does not have any commits yet") {
                return Ok(Vec::new());
            }
            return Err(e);
        }
    };

    let now = Utc::now().timestamp();
    let mut parsed = Vec::new();
    let mut graph_input = Vec::new();

    for rec in raw.split('\x1e') {
        let rec = rec.trim_start_matches(['\n', '\r']);
        if rec.is_empty() {
            continue;
        }
        let cols: Vec<&str> = rec.split('\x1f').collect();
        if cols.len() < 8 {
            continue;
        }
        let hash = cols[0].to_string();
        let short_hash = cols[1].to_string();
        let parents: Vec<String> = cols[2]
            .split_whitespace()
            .map(str::to_string)
            .collect();
        let author_name = cols[3].to_string();
        let author_email = cols[4].to_string();
        let timestamp = cols[5].parse::<i64>().unwrap_or(0);
        let refs = parse_decorations(cols[6]);
        let subject = cols[7].to_string();

        graph_input.push((hash.clone(), parents.clone()));
        parsed.push((
            hash,
            short_hash,
            parents,
            author_name,
            author_email,
            timestamp,
            refs,
            subject,
        ));
    }

    let graph_rows = compute_commit_graph(&graph_input);
    let mut entries = Vec::with_capacity(parsed.len());
    for ((hash, short_hash, parents, author_name, author_email, timestamp, refs, subject), graph) in
        parsed.into_iter().zip(graph_rows)
    {
        entries.push(CommitEntry {
            hash,
            short_hash,
            parents,
            author_name,
            author_email,
            timestamp,
            relative_time: format_relative_time(now, timestamp),
            subject,
            refs,
            graph,
        });
    }

    Ok(entries)
}

fn parse_decorations(raw: &str) -> Vec<RefBadge> {
    let mut badges = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
        if let Some(branch) = part.strip_prefix("HEAD -> ") {
            badges.push(RefBadge {
                name: branch.to_string(),
                kind: RefKind::Head,
            });
        } else if part == "HEAD" {
            badges.push(RefBadge {
                name: "HEAD".to_string(),
                kind: RefKind::Head,
            });
        } else if let Some(tag) = part.strip_prefix("tag: ") {
            badges.push(RefBadge {
                name: tag.to_string(),
                kind: RefKind::Tag,
            });
        } else if part.contains('/') {
            badges.push(RefBadge {
                name: part.to_string(),
                kind: RefKind::RemoteBranch,
            });
        } else {
            badges.push(RefBadge {
                name: part.to_string(),
                kind: RefKind::LocalBranch,
            });
        }
    }
    badges
}

pub fn format_relative_time(now: i64, ts: i64) -> String {
    let diff = (now - ts).max(0);
    if diff < 60 {
        "just now".to_string()
    } else if diff < 3600 {
        format!("{}m ago", diff / 60)
    } else if diff < 86400 {
        format!("{}h ago", diff / 3600)
    } else if diff < 86400 * 30 {
        format!("{}d ago", diff / 86400)
    } else if let Some(dt) = DateTime::from_timestamp(ts, 0) {
        dt.format("%Y-%m-%d").to_string()
    } else {
        String::new()
    }
}

/// Return all files changed in a single commit (compared to its first parent, including merge commits).
pub fn commit_changed_files(repo_root: &Path, commit_hash: &str) -> Result<Vec<ChangedFile>> {
    validate_rev(commit_hash)?;
    let raw = run_git_bytes(
        repo_root,
        &[
            "diff-tree",
            "--no-commit-id",
            "--name-status",
            "-r",
            "-M",
            "-m",
            "--first-parent",
            "-z",
            "--root",
            commit_hash,
            "--",
        ],
        true,
    )?;
    Ok(parse_name_status_z(&raw))
}

/// Return all files changed between `base_hash` and `target_hash`.
pub fn diff_two_commits_files(
    repo_root: &Path,
    base_hash: &str,
    target_hash: &str,
) -> Result<Vec<ChangedFile>> {
    validate_rev(base_hash)?;
    validate_rev(target_hash)?;
    let raw = run_git_bytes(
        repo_root,
        &[
            "diff",
            "--name-status",
            "-M",
            "-z",
            base_hash,
            target_hash,
            "--",
        ],
        true,
    )?;
    Ok(parse_name_status_z(&raw))
}

/// Aggregate all files modified across any set of selected commits (newest-first),
/// Android Studio style: deduplicates by path while preserving `(oldest_parent_rev, newest_rev)`
/// so clicking any file displays the cumulative diff across the selected commits.
pub fn multi_commit_changed_files(
    repo_root: &Path,
    commits_newest_first: &[(String, Option<String>)],
) -> Result<Vec<MultiCommitFile>> {
    use std::collections::BTreeMap;

    let mut by_path: BTreeMap<String, MultiCommitFile> = BTreeMap::new();
    for (hash, first_parent) in commits_newest_first {
        let files = commit_changed_files(repo_root, hash)?;
        for f in files {
            match by_path.get_mut(&f.path) {
                Some(existing) => {
                    // Since we iterate newest -> oldest, each later hit is an older commit:
                    // move `base_rev` back to this older commit's parent.
                    existing.base_rev = first_parent.clone();
                    if f.status == FileStatus::Added && existing.file.status == FileStatus::Modified {
                        existing.file.status = FileStatus::Added;
                    }
                }
                None => {
                    by_path.insert(
                        f.path.clone(),
                        MultiCommitFile {
                            file: f,
                            base_rev: first_parent.clone(),
                            target_rev: hash.clone(),
                        },
                    );
                }
            }
        }
    }
    Ok(by_path.into_values().collect())
}

/// Discover the root repository plus all Git submodules and nested `.git` sub-repositories.
pub fn discover_sub_repos(repo_root: &Path) -> Vec<SubRepoInfo> {
    let canonical_root = canonicalize_clean(repo_root);
    let root_name = canonical_root
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("repo")
        .to_string();
    let root_meta = repo_info(&canonical_root).ok();
    let root_branch = root_meta
        .as_ref()
        .map(|i| i.branch.clone())
        .unwrap_or_else(|| "HEAD".to_string());
    let root_ahead = root_meta.as_ref().map(|i| i.ahead).unwrap_or(0);
    let root_behind = root_meta.as_ref().map(|i| i.behind).unwrap_or(0);

    let mut seen: HashSet<PathBuf> = HashSet::new();
    seen.insert(canonical_root.clone());

    let mut repos = vec![SubRepoInfo {
        rel_path: String::new(),
        name: root_name,
        root: canonical_root.clone(),
        branch: root_branch,
        ahead: root_ahead,
        behind: root_behind,
        is_root: true,
    }];

    let mut candidate_rel_paths: Vec<String> = Vec::new();

    // 1. Official Git submodules (`git submodule status --recursive`), skipped when `.gitmodules` is absent
    if canonical_root.join(".gitmodules").is_file()
        && let Ok(out) = run_git_string(&canonical_root, &["submodule", "status", "--recursive"], true)
    {
        for line in out.lines() {
            // Format: `[ +-U]<sha1> <path> [(describe)]`
            let trimmed = line.trim_start_matches([' ', '+', '-', 'U']);
            let mut parts = trimmed.split_whitespace();
            let _sha = parts.next();
            if let Some(rel) = parts.next()
                && !rel.is_empty()
            {
                candidate_rel_paths.push(rel.to_string());
            }
        }
    }

    // 2. Scan 1–2 levels deep for nested `.git` repositories (common in Android multi-repo workspaces)
    let skip_dirs = [
        ".git",
        "target",
        "build",
        ".gradle",
        ".idea",
        "node_modules",
        "dist",
    ];
    let mut scan_level = |dir: &Path, rel_prefix: &str, depth: usize| -> Vec<(PathBuf, String)> {
        let mut next = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return next;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if skip_dirs.contains(&name) || name.starts_with('.') {
                continue;
            }
            if !path.is_dir() || path.is_symlink() {
                continue;
            }
            let rel = if rel_prefix.is_empty() {
                name.to_string()
            } else {
                format!("{rel_prefix}/{name}")
            };
            if path.join(".git").exists() {
                candidate_rel_paths.push(rel);
            } else if depth < 2 {
                next.push((path, rel));
            }
        }
        next
    };

    let lvl1 = scan_level(&canonical_root, "", 1);
    for (dir, rel) in lvl1 {
        let _ = scan_level(&dir, &rel, 2);
    }

    candidate_rel_paths.sort();
    candidate_rel_paths.dedup();

    for rel in candidate_rel_paths {
        let sub_path = canonical_root.join(&rel);
        if !sub_path.join(".git").exists() {
            continue;
        }
        let canon = canonicalize_clean(&sub_path);
        if !seen.insert(canon.clone()) {
            continue;
        }
        let sub_meta = repo_info(&canon).ok();
        let branch = sub_meta
            .as_ref()
            .map(|i| i.branch.clone())
            .unwrap_or_else(|| "HEAD".to_string());
        let ahead = sub_meta.as_ref().map(|i| i.ahead).unwrap_or(0);
        let behind = sub_meta.as_ref().map(|i| i.behind).unwrap_or(0);
        repos.push(SubRepoInfo {
            name: rel.clone(),
            rel_path: rel,
            root: canon,
            branch,
            ahead,
            behind,
            is_root: false,
        });
    }

    repos
}

/// List deduplicated authors sorted by commit count (for JetBrains-style User filter popover),
/// alongside the current `git config user.name` for the "Me" quick shortcut.
pub fn list_authors(repo_root: &Path) -> (Vec<AuthorInfo>, Option<String>) {
    let me = run_git_string(repo_root, &["config", "user.name"], true)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let raw = run_git_string(
        repo_root,
        &[
            "shortlog",
            "-sn",
            "--branches",
            "--remotes",
            "--tags",
            "HEAD",
        ],
        true,
    )
    .unwrap_or_default();

    let mut authors = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((count_str, name)) = trimmed.split_once('\t') {
            let count = count_str.trim().parse::<usize>().unwrap_or(1);
            let name = name.trim().to_string();
            if !name.is_empty() {
                authors.push(AuthorInfo {
                    name,
                    commit_count: count,
                });
            }
        }
    }

    (authors, me)
}

/// List top-level non-hidden directories for quick Path filter suggestions in Log view.
pub fn list_top_level_dirs(repo_root: &Path) -> Vec<String> {
    let mut dirs = Vec::new();
    if let Ok(entries) = fs::read_dir(repo_root) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir()
                && let Some(name) = p.file_name().and_then(|n| n.to_str())
                && !name.starts_with('.')
                && !matches!(name, "target" | "build" | "node_modules" | "dist")
            {
                dirs.push(name.to_string());
            }
        }
    }
    dirs.sort();
    dirs
}

/// List all tracked files in the repository (`git ls-files -z`), preserving Unicode filenames.
pub fn list_tracked_files(repo_root: &Path) -> Vec<String> {
    let Ok(raw) = run_git_string(repo_root, &["ls-files", "-z"], true) else {
        return Vec::new();
    };
    let mut files: Vec<String> = raw
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    files.sort();
    files
}

// ─── Quick File Actions (Add to Git, Delete, Copy Patch) ─────────────────────

/// Add a file to Git tracking (`git add -- <path>`), e.g. promoting an Unversioned file to Added.
pub fn add_file_to_git(repo_root: &Path, rel_path: &str) -> Result<()> {
    let _ = safe_repo_join(repo_root, rel_path)?;
    run_git_string(repo_root, &["add", "--", rel_path], false)?;
    Ok(())
}

/// Delete a file from working tree (and index if tracked).
pub fn delete_file_from_repo(repo_root: &Path, file: &ChangedFile) -> Result<()> {
    let full = safe_repo_join(repo_root, &file.path)?;
    if file.status.is_unversioned() {
        if full.is_dir() {
            fs::remove_dir_all(&full)
                .with_context(|| format!("failed to remove directory {}", file.path))?;
        } else if full.exists() {
            fs::remove_file(&full)
                .with_context(|| format!("failed to remove file {}", file.path))?;
        }
    } else {
        run_git_string(repo_root, &["rm", "-f", "--", &file.path], false)?;
    }
    Ok(())
}

/// Generate a unified patch string for a working-tree file (for "Copy as Patch").
pub fn file_patch_text(repo_root: &Path, file: &ChangedFile) -> Result<String> {
    let _ = safe_repo_join(repo_root, &file.path)?;
    if file.status.is_unversioned() {
        let out = git_cmd(repo_root, true)
            .args(["diff", "--no-index", "--", "/dev/null", &file.path])
            .output()
            .context("failed to run git diff --no-index")?;
        // `--no-index` returns exit code 1 when files differ (normal!)
        let txt = String::from_utf8_lossy(&out.stdout).into_owned();
        if !txt.is_empty() {
            return Ok(txt);
        }
        bail!(
            "failed to generate patch: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let out = run_git_string(repo_root, &["diff", "HEAD", "--", &file.path], true)
        .or_else(|_| run_git_string(repo_root, &["diff", "--cached", "--", &file.path], true))?;
    Ok(out)
}

// ─── Native Git Stash Operations ─────────────────────────────────────────────

/// List all entries in `git stash list`.
pub fn list_stashes(repo_root: &Path) -> Result<Vec<StashEntry>> {
    let raw = run_git_string(
        repo_root,
        &["stash", "list", "--format=%gd%x1f%at%x1f%gs"],
        true,
    )
    .unwrap_or_default();
    let now = Utc::now().timestamp();
    let mut entries = Vec::new();
    for (idx, line) in raw.lines().enumerate() {
        let parts: Vec<&str> = line.split('\x1f').collect();
        if parts.len() < 3 {
            continue;
        }
        let reference = parts[0].trim().to_string();
        let timestamp = parts[1].trim().parse::<i64>().unwrap_or(now);
        let raw_msg = parts[2].trim();
        let (branch, message) = parse_stash_subject(raw_msg);
        entries.push(StashEntry {
            index: idx,
            reference,
            branch,
            message,
            timestamp,
            relative_time: format_relative_time(timestamp, now),
        });
    }
    Ok(entries)
}

fn parse_stash_subject(raw: &str) -> (String, String) {
    // Standard git stash formats:
    // "On <branch>: <custom message>"
    // "WIP on <branch>: <hash> <commit subject>"
    for prefix in ["WIP on ", "On "] {
        if let Some(rest) = raw.strip_prefix(prefix)
            && let Some((branch, msg)) = rest.split_once(": ")
        {
            let msg = if msg.trim().is_empty() {
                raw.to_string()
            } else {
                msg.trim().to_string()
            };
            return (branch.trim().to_string(), msg);
        }
    }
    (String::new(), raw.to_string())
}

/// Push working-tree changes into Git stash.
/// If `paths` is non-empty, only those paths are stashed; otherwise all local changes are stashed.
pub fn stash_push(
    repo_root: &Path,
    message: Option<&str>,
    paths: &[String],
    include_untracked: bool,
) -> Result<()> {
    for p in paths {
        let _ = safe_repo_join(repo_root, p)?;
    }
    let mut args: Vec<String> = vec!["stash".into(), "push".into()];
    if include_untracked {
        args.push("--include-untracked".into());
    }
    if let Some(m) = message.map(str::trim).filter(|s| !s.is_empty()) {
        args.push("-m".into());
        args.push(m.to_string());
    }
    if !paths.is_empty() {
        args.push("--".into());
        args.extend(paths.iter().cloned());
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run_git_string(repo_root, &arg_refs, false)?;
    if out.contains("No local changes to save") {
        bail!("No local changes to stash");
    }
    Ok(())
}

/// List files changed inside a stash entry (including untracked files if stashed with `-u`).
pub fn stash_changed_files(repo_root: &Path, stash_ref: &str) -> Result<Vec<ChangedFile>> {
    validate_rev(stash_ref)?;
    let mut files = match run_git_bytes(
        repo_root,
        &[
            "stash",
            "show",
            "--include-untracked",
            "--name-status",
            "-z",
            stash_ref,
        ],
        true,
    ) {
        Ok(raw) if !raw.is_empty() => parse_name_status_z(&raw),
        _ => {
            let parent = format!("{stash_ref}^1");
            let raw = run_git_bytes(
                repo_root,
                &["diff", "--name-status", "-z", &parent, stash_ref],
                true,
            )
            .unwrap_or_default();
            parse_name_status_z(&raw)
        }
    };

    // Ensure untracked files saved in the 3rd parent (`stash@{n}^3`) are always listed even on older Git
    let existing: HashSet<String> = files.iter().map(|f| f.path.clone()).collect();
    let p3 = format!("{stash_ref}^3");
    if let Ok(raw_u) = run_git_bytes(repo_root, &["ls-tree", "-r", "--name-only", "-z", &p3], true)
    {
        for chunk in raw_u.split(|&b| b == 0).filter(|s| !s.is_empty()) {
            let path = String::from_utf8_lossy(chunk).into_owned();
            if !existing.contains(&path) {
                files.push(ChangedFile {
                    path,
                    old_path: None,
                    status: FileStatus::Added,
                });
            }
        }
    }

    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// Read old (`stash@{n}^1`) and new (`stash@{n}` or `stash@{n}^3`) contents of a stashed file.
pub fn read_stash_file_contents(
    repo_root: &Path,
    stash_ref: &str,
    file: &ChangedFile,
) -> Result<FileContentPair> {
    validate_rev(stash_ref)?;
    let _ = safe_repo_join(repo_root, &file.path)?;
    if let Some(old_p) = &file.old_path {
        let _ = safe_repo_join(repo_root, old_p)?;
    }

    let old_path = file.old_path.as_deref().unwrap_or(&file.path);
    let old_spec = format!("{stash_ref}^1:{old_path}");
    let old_bytes = if file.status == FileStatus::Added {
        Vec::new()
    } else {
        run_git_bytes(repo_root, &["cat-file", "blob", &old_spec], true).unwrap_or_default()
    };

    let new_bytes = if file.status == FileStatus::Deleted {
        Vec::new()
    } else {
        let new_spec = format!("{stash_ref}:{}", file.path);
        let untracked_spec = format!("{stash_ref}^3:{}", file.path);
        run_git_bytes(repo_root, &["cat-file", "blob", &new_spec], true)
            .or_else(|_| run_git_bytes(repo_root, &["cat-file", "blob", &untracked_spec], true))
            .unwrap_or_default()
    };

    build_content_pair(&file.path, file.old_path.clone(), old_bytes, new_bytes)
}

pub fn stash_apply(repo_root: &Path, stash_ref: &str) -> Result<()> {
    validate_rev(stash_ref)?;
    run_git_string(repo_root, &["stash", "apply", stash_ref], false)?;
    Ok(())
}

pub fn stash_pop(repo_root: &Path, stash_ref: &str) -> Result<()> {
    validate_rev(stash_ref)?;
    run_git_string(repo_root, &["stash", "pop", stash_ref], false)?;
    Ok(())
}

pub fn stash_drop(repo_root: &Path, stash_ref: &str) -> Result<()> {
    validate_rev(stash_ref)?;
    run_git_string(repo_root, &["stash", "drop", stash_ref], false)?;
    Ok(())
}

// ─── Git Blame (Annotate) ────────────────────────────────────────────────────

/// Run `git blame --line-porcelain` on a file (working tree if `rev` is `None`, or at `rev`).
pub fn git_blame(
    repo_root: &Path,
    rev: Option<&str>,
    rel_path: &str,
) -> Result<Vec<BlameLine>> {
    let _ = safe_repo_join(repo_root, rel_path)?;
    let mut args: Vec<&str> = vec!["blame", "--line-porcelain"];
    if let Some(r) = rev {
        validate_rev(r)?;
        args.push(r);
    }
    args.push("--");
    args.push(rel_path);

    let raw = match run_git_string(repo_root, &args, true) {
        Ok(s) => s,
        Err(_) => return Ok(Vec::new()),
    };

    let now = Utc::now().timestamp();
    let now_year = DateTime::from_timestamp(now, 0)
        .map(|d| d.format("%Y").to_string())
        .unwrap_or_default();

    #[derive(Clone, Default)]
    struct CommitMeta {
        author: String,
        timestamp: i64,
        summary: String,
    }
    let mut meta_cache: std::collections::HashMap<String, CommitMeta> =
        std::collections::HashMap::new();
    let mut lines_out: Vec<BlameLine> = Vec::new();

    let mut cur_hash: Option<String> = None;
    let mut cur_meta = CommitMeta::default();

    for line in raw.lines() {
        if line.starts_with('\t') {
            if let Some(hash) = cur_hash.take() {
                let entry = meta_cache
                    .entry(hash.clone())
                    .or_insert_with(|| cur_meta.clone());
                if !cur_meta.author.is_empty() {
                    entry.author = cur_meta.author.clone();
                }
                if cur_meta.timestamp > 0 {
                    entry.timestamp = cur_meta.timestamp;
                }
                if !cur_meta.summary.is_empty() {
                    entry.summary = cur_meta.summary.clone();
                }
                let is_uncommitted = hash.chars().all(|c| c == '0');
                let short_hash: String = hash.chars().take(7).collect();
                let short_date = if is_uncommitted {
                    "Local".to_string()
                } else {
                    format_short_date(entry.timestamp, &now_year)
                };
                let relative_time = if is_uncommitted {
                    "uncommitted".to_string()
                } else {
                    format_relative_time(entry.timestamp, now)
                };
                lines_out.push(BlameLine {
                    hash,
                    short_hash,
                    author: if is_uncommitted {
                        "Not Committed".to_string()
                    } else {
                        entry.author.clone()
                    },
                    timestamp: entry.timestamp,
                    short_date,
                    relative_time,
                    summary: entry.summary.clone(),
                    is_uncommitted,
                });
            }
            cur_meta = CommitMeta::default();
            continue;
        }

        if cur_hash.is_none() {
            // Header line: `<40-hex-hash> <orig-line> <final-line> [<num-lines>]`
            let mut parts = line.split_whitespace();
            if let Some(h) = parts.next()
                && h.len() == 40
                && h.bytes().all(|b| b.is_ascii_hexdigit())
            {
                cur_hash = Some(h.to_string());
                if let Some(cached) = meta_cache.get(h) {
                    cur_meta = cached.clone();
                }
            }
        } else if let Some(a) = line.strip_prefix("author ") {
            cur_meta.author = a.trim().to_string();
        } else if let Some(t) = line.strip_prefix("author-time ") {
            if let Ok(ts) = t.trim().parse::<i64>() {
                cur_meta.timestamp = ts;
            }
        } else if let Some(s) = line.strip_prefix("summary ") {
            cur_meta.summary = s.trim().to_string();
        }
    }

    Ok(lines_out)
}

fn format_short_date(ts: i64, _now_year: &str) -> String {
    use chrono::Datelike;
    let Some(dt) = DateTime::from_timestamp(ts, 0) else {
        return String::new();
    };
    format!("{}/{}/{}", dt.year(), dt.month(), dt.day())
}

fn validate_rev(rev: &str) -> Result<()> {
    if rev.is_empty() || rev.starts_with('-') {
        bail!("invalid git revision: {rev}");
    }
    Ok(())
}

fn parse_name_status_z(raw: &[u8]) -> Vec<ChangedFile> {
    let mut tokens: Vec<String> = raw
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .map(|s| String::from_utf8_lossy(s).into_owned())
        .collect();

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < tokens.len() {
        let code = &tokens[i];
        let first = code.chars().next().unwrap_or('M');
        if matches!(first, 'R' | 'C') {
            if i + 2 < tokens.len() {
                let old_path = std::mem::take(&mut tokens[i + 1]);
                let new_path = std::mem::take(&mut tokens[i + 2]);
                out.push(ChangedFile {
                    path: new_path,
                    old_path: Some(old_path),
                    status: FileStatus::Renamed,
                });
                i += 3;
                continue;
            }
            break;
        } else if i + 1 < tokens.len() {
            let path = std::mem::take(&mut tokens[i + 1]);
            let status = match first {
                'A' => FileStatus::Added,
                'D' => FileStatus::Deleted,
                'U' => FileStatus::Conflicted,
                _ => FileStatus::Modified,
            };
            out.push(ChangedFile {
                path,
                old_path: None,
                status,
            });
            i += 2;
        } else {
            break;
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn init_temp_repo() -> TempDir {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        run_git_string(root, &["init", "-b", "main"], false).unwrap();
        run_git_string(root, &["config", "user.name", "JetDiff Test"], false).unwrap();
        run_git_string(root, &["config", "user.email", "test@jetdiff.dev"], false).unwrap();
        run_git_string(root, &["config", "commit.gpgsign", "false"], false).unwrap();
        dir
    }

    #[test]
    fn test_status_types_chinese_rename_binary() {
        let dir = init_temp_repo();
        let root = dir.path();

        fs::write(root.join("keep.txt"), "hello\n").unwrap();
        fs::write(root.join("to_delete.txt"), "bye\n").unwrap();
        fs::write(root.join("old_name.kt"), "class Old { val x = 1 }\n").unwrap();
        fs::create_dir_all(root.join("中文目录")).unwrap();
        fs::write(root.join("中文目录/说明.md"), "# 初始标题\n").unwrap();
        fs::write(root.join("icon.bin"), [0u8, 1, 2, 3, 255, 0, 42]).unwrap();

        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial"], false).unwrap();

        // Create every kind of status
        fs::write(root.join("keep.txt"), "hello world\n").unwrap();
        fs::remove_file(root.join("to_delete.txt")).unwrap();
        fs::write(root.join("中文目录/说明.md"), "# 更新标题\n").unwrap();
        fs::write(root.join("untracked_中文.rs"), "fn main() {}\n").unwrap();
        fs::write(root.join("icon.bin"), [0u8, 9, 8, 7, 0, 1]).unwrap();
        run_git_string(root, &["mv", "old_name.kt", "new_name.kt"], false).unwrap();

        let files = status(root).unwrap();
        let find = |p: &str| files.iter().find(|f| f.path == p).cloned();

        assert_eq!(find("keep.txt").unwrap().status, FileStatus::Modified);
        assert_eq!(find("to_delete.txt").unwrap().status, FileStatus::Deleted);
        assert_eq!(find("中文目录/说明.md").unwrap().status, FileStatus::Modified);
        assert_eq!(find("untracked_中文.rs").unwrap().status, FileStatus::Untracked);
        let renamed = find("new_name.kt").unwrap();
        assert_eq!(renamed.status, FileStatus::Renamed);
        assert_eq!(renamed.old_path.as_deref(), Some("old_name.kt"));

        // Verify binary detection
        let bin_pair = read_working_diff_contents(root, &find("icon.bin").unwrap()).unwrap();
        assert!(bin_pair.is_binary);
    }

    #[test]
    fn test_partial_commit_three_hunks_commit_first_and_third_only() {
        let dir = init_temp_repo();
        let root = dir.path();

        let original = "\
fn one() { println!(\"1\"); }
// pad 1
// pad 2
// pad 3
// pad 4
fn two() { println!(\"2\"); }
// pad 5
// pad 6
// pad 7
// pad 8
fn three() { println!(\"3\"); }
";
        let modified = "\
fn one() { println!(\"1-NEW\"); }
// pad 1
// pad 2
// pad 3
// pad 4
fn two() { println!(\"2-KEEP-IN-WORKDIR\"); }
// pad 5
// pad 6
// pad 7
// pad 8
fn three() { println!(\"3-NEW\"); }
";
        fs::write(root.join("sample.rs"), original).unwrap();
        run_git_string(root, &["add", "sample.rs"], false).unwrap();
        run_git_string(root, &["commit", "-m", "base"], false).unwrap();

        fs::write(root.join("sample.rs"), modified).unwrap();
        let changed = status(root).unwrap();
        assert_eq!(changed.len(), 1);
        let file = changed[0].clone();

        // Commit ONLY hunk 0 and hunk 2 (leaving hunk 1 in working tree!)
        let selected: HashSet<usize> = [0, 2].into_iter().collect();
        commit_partial(
            root,
            "partial commit hunks 1 and 3",
            &[PartialFileCommit {
                file: file.clone(),
                selected_hunks: Some(selected),
                ignore_whitespace: false,
            }],
            false,
            false,
        )
        .unwrap();

        // Verify HEAD has hunk 0 & hunk 2 ONLY
        let head_content = run_git_string(root, &["show", "HEAD:sample.rs"], true).unwrap();
        assert!(head_content.contains("1-NEW"));
        assert!(head_content.contains("println!(\"2\")"));
        assert!(!head_content.contains("2-KEEP-IN-WORKDIR"));
        assert!(head_content.contains("3-NEW"));

        // Verify working tree still retains ALL 3 edits, so remaining diff vs HEAD is strictly hunk 2!
        let disk_content = fs::read_to_string(root.join("sample.rs")).unwrap();
        assert_eq!(disk_content, modified);

        let remaining = read_working_diff_contents(root, &file).unwrap();
        let remaining_diff = compute_diff(
            &remaining.old_text,
            &remaining.new_text,
            DiffOptions::default(),
            &HashSet::new(),
        );
        assert_eq!(remaining_diff.hunks.len(), 1);
        assert_eq!(remaining_diff.additions, 1);
        assert_eq!(remaining_diff.deletions, 1);
    }

    #[test]
    fn test_single_hunk_revert_preserves_other_hunks() {
        let dir = init_temp_repo();
        let root = dir.path();

        let original = "a\n1\n2\n3\n4\nb\n5\n6\n7\n8\nc\n";
        let modified = "a-mod\n1\n2\n3\n4\nb-mod\n5\n6\n7\n8\nc-mod\n";
        fs::write(root.join("f.txt"), original).unwrap();
        run_git_string(root, &["add", "f.txt"], false).unwrap();
        run_git_string(root, &["commit", "-m", "base"], false).unwrap();

        fs::write(root.join("f.txt"), modified).unwrap();
        let file = status(root).unwrap().remove(0);
        let pair = read_working_diff_contents(root, &file).unwrap();
        let diff = compute_diff(
            &pair.old_text,
            &pair.new_text,
            DiffOptions::default(),
            &HashSet::new(),
        );
        assert_eq!(diff.hunks.len(), 3);

        // Revert middle hunk (index 1)
        revert_hunk_on_disk(root, &file, &pair.old_text, &pair.new_text, &diff.hunks[1]).unwrap();
        let after = fs::read_to_string(root.join("f.txt")).unwrap();
        assert_eq!(after, "a-mod\n1\n2\n3\n4\nb\n5\n6\n7\n8\nc-mod\n");
    }

    #[test]
    fn test_worktree_discovery_and_isolation() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::write(root.join("readme.md"), "# Main\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "init"], false).unwrap();

        let wt_parent = TempDir::new().unwrap();
        let wt_path = wt_parent.path().join("feature-wt");
        run_git_string(
            root,
            &[
                "worktree",
                "add",
                "-b",
                "feat/worktree",
                wt_path.to_str().unwrap(),
            ],
            false,
        )
        .unwrap();

        let wts = list_worktrees(root).unwrap();
        assert_eq!(wts.len(), 2);
        assert!(wts.iter().any(|w| w.branch.as_deref() == Some("main")));
        assert!(wts.iter().any(|w| w.branch.as_deref() == Some("feat/worktree")));

        // Verify isolation: edit in worktree does not dirty main
        fs::write(wt_path.join("readme.md"), "# Feature Worktree\n").unwrap();
        assert!(status(root).unwrap().is_empty());
        assert_eq!(status(&wt_path).unwrap().len(), 1);
    }

    #[test]
    fn test_log_and_dual_commit_diff() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::write(root.join("a.txt"), "v1\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "first commit"], false).unwrap();

        fs::write(root.join("a.txt"), "v2\n").unwrap();
        fs::write(root.join("b.txt"), "hello\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "second commit"], false).unwrap();

        let log = git_log(root, &LogFilter::default()).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].subject, "second commit");
        assert_eq!(log[1].subject, "first commit");

        let diff_files = diff_two_commits_files(root, &log[1].hash, &log[0].hash).unwrap();
        assert_eq!(diff_files.len(), 2);
        let pair = read_commit_diff_contents(
            root,
            Some(&log[1].hash),
            &log[0].hash,
            &diff_files[0],
        )
        .unwrap();
        assert_eq!(pair.old_text, "v1\n");
        assert_eq!(pair.new_text, "v2\n");
    }

    #[test]
    fn test_subrepo_discovery_multi_commit_union_and_authors() {
        let dir = init_temp_repo();
        let root = dir.path();

        fs::write(root.join("root.txt"), "r1\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "root init"], false).unwrap();

        // Create a nested sub-repository under libs/im_sdk
        let sub_dir = root.join("libs/im_sdk");
        fs::create_dir_all(&sub_dir).unwrap();
        run_git_string(&sub_dir, &["init", "-b", "dev"], false).unwrap();
        run_git_string(&sub_dir, &["config", "user.name", "Alice"], false).unwrap();
        run_git_string(&sub_dir, &["config", "user.email", "alice@test.dev"], false).unwrap();
        fs::write(sub_dir.join("Sdk.kt"), "class Sdk\n").unwrap();
        run_git_string(&sub_dir, &["add", "."], false).unwrap();
        run_git_string(&sub_dir, &["commit", "-m", "sdk init"], false).unwrap();

        let repos = discover_sub_repos(root);
        assert_eq!(repos.len(), 2);
        assert!(repos[0].is_root);
        assert_eq!(repos[1].rel_path, "libs/im_sdk");
        assert_eq!(repos[1].branch, "dev");

        // Multi-commit union + authors test in root repo
        fs::write(root.join("a.txt"), "a1\n").unwrap();
        run_git_string(root, &["add", "a.txt"], false).unwrap();
        run_git_string(root, &["commit", "-m", "add a"], false).unwrap();

        run_git_string(root, &["config", "user.name", "Bob"], false).unwrap();
        fs::write(root.join("a.txt"), "a2\n").unwrap();
        fs::write(root.join("b.txt"), "b1\n").unwrap();
        run_git_string(root, &["add", "a.txt", "b.txt"], false).unwrap();
        run_git_string(root, &["commit", "-m", "update a and add b"], false).unwrap();

        let (authors, me) = list_authors(root);
        assert_eq!(me.as_deref(), Some("Bob"));
        assert!(authors.iter().any(|a| a.name == "Bob"));
        assert!(authors.iter().any(|a| a.name == "JetDiff Test"));

        let log = git_log(root, &LogFilter::default()).unwrap();
        assert_eq!(log.len(), 3);
        let selected = vec![
            (log[0].hash.clone(), log[0].parents.first().cloned()),
            (log[1].hash.clone(), log[1].parents.first().cloned()),
        ];
        let agg = multi_commit_changed_files(root, &selected).unwrap();
        assert_eq!(agg.len(), 2);
        let a_entry = agg.iter().find(|m| m.file.path == "a.txt").unwrap();
        assert_eq!(a_entry.target_rev, log[0].hash);
        assert_eq!(a_entry.base_rev, log[1].parents.first().cloned());

        let bob_only = git_log(
            root,
            &LogFilter {
                authors: vec!["Bob".to_string()],
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(bob_only.len(), 1);
        assert_eq!(bob_only[0].subject, "update a and add b");
    }

    #[test]
    fn test_stash_blame_add_and_patch() {
        let dir = init_temp_repo();
        let root = dir.path();

        // 1. Add-to-git + patch generation on untracked file
        fs::write(root.join("new_feature.kt"), "val x = 1\nval y = 2\n").unwrap();
        let st_before = status(root).unwrap();
        assert_eq!(
            st_before
                .iter()
                .find(|f| f.path == "new_feature.kt")
                .unwrap()
                .status,
            FileStatus::Untracked
        );
        add_file_to_git(root, "new_feature.kt").unwrap();
        let st_after = status(root).unwrap();
        assert_eq!(
            st_after
                .iter()
                .find(|f| f.path == "new_feature.kt")
                .unwrap()
                .status,
            FileStatus::Added
        );
        let patch = file_patch_text(
            root,
            st_after
                .iter()
                .find(|f| f.path == "new_feature.kt")
                .unwrap(),
        )
        .unwrap();
        assert!(patch.contains("+val x = 1"));
        run_git_string(root, &["commit", "-m", "feat: add new_feature"], false).unwrap();

        // 2. Git Blame with committed + uncommitted edits
        fs::write(
            root.join("new_feature.kt"),
            "val x = 1\nval y = 200\nval z = 3\n",
        )
        .unwrap();
        let blame = git_blame(root, None, "new_feature.kt").unwrap();
        assert_eq!(blame.len(), 3);
        assert!(!blame[0].is_uncommitted);
        assert_eq!(blame[0].author, "JetDiff Test");
        assert_eq!(blame[0].summary, "feat: add new_feature");
        assert!(blame[1].is_uncommitted);
        assert!(blame[2].is_uncommitted);

        // 3. Stash push (including untracked) + list + files + contents + pop
        fs::write(root.join("scratch.txt"), "temp work\n").unwrap();
        stash_push(root, Some("wip refactor"), &[], true).unwrap();
        assert!(status(root).unwrap().is_empty());

        let stashes = list_stashes(root).unwrap();
        assert_eq!(stashes.len(), 1);
        assert_eq!(stashes[0].reference, "stash@{0}");
        assert_eq!(stashes[0].message, "wip refactor");

        let sfiles = stash_changed_files(root, "stash@{0}").unwrap();
        assert!(sfiles.iter().any(|f| f.path == "new_feature.kt"));
        assert!(sfiles.iter().any(|f| f.path == "scratch.txt"));

        let f_mod = sfiles.iter().find(|f| f.path == "new_feature.kt").unwrap();
        let pair = read_stash_file_contents(root, "stash@{0}", f_mod).unwrap();
        assert!(pair.old_text.contains("val y = 2"));
        assert!(pair.new_text.contains("val y = 200"));

        let f_unv = sfiles.iter().find(|f| f.path == "scratch.txt").unwrap();
        let pair_u = read_stash_file_contents(root, "stash@{0}", f_unv).unwrap();
        assert!(pair_u.old_text.is_empty());
        assert_eq!(pair_u.new_text, "temp work\n");

        stash_pop(root, "stash@{0}").unwrap();
        assert!(list_stashes(root).unwrap().is_empty());
        assert!(root.join("scratch.txt").exists());
    }

    #[test]
    fn test_branch_create_and_checkout() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::write(root.join("a.txt"), "hello\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial"], false).unwrap();

        let default_branch = repo_info(root).unwrap().branch;
        create_and_checkout_branch(root, "feat/quick-checkout").unwrap();
        assert_eq!(repo_info(root).unwrap().branch, "feat/quick-checkout");

        checkout_branch(root, &default_branch).unwrap();
        assert_eq!(repo_info(root).unwrap().branch, default_branch);
    }

    #[test]
    fn test_single_file_history_follows_renames_and_lists_tracked_files() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/old_name.rs"), "fn alpha() {}\nfn beta() {}\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "add old_name"], false).unwrap();

        fs::rename(root.join("src/old_name.rs"), root.join("src/new_name.rs")).unwrap();
        fs::write(
            root.join("src/new_name.rs"),
            "fn alpha() {}\nfn beta() {}\nfn gamma() {}\n",
        )
        .unwrap();
        run_git_string(root, &["add", "-A"], false).unwrap();
        run_git_string(root, &["commit", "-m", "rename to new_name"], false).unwrap();

        let tracked = list_tracked_files(root);
        assert_eq!(tracked, vec!["src/new_name.rs".to_string()]);

        let commits = git_log(
            root,
            &LogFilter {
                path: "src/new_name.rs".into(),
                limit: 20,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].subject, "rename to new_name");
        assert_eq!(commits[1].subject, "add old_name");
    }

    #[test]
    fn test_worktree_review_vs_base_squash_merge_and_conflict_abort() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::write(root.join("shared.rs"), "pub fn version() -> i32 {\n    1\n}\n").unwrap();
        fs::write(root.join("readme.md"), "# Demo\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial"], false).unwrap();

        // 1. Linked worktree with BOTH committed changes + uncommitted edit + untracked file
        let wt1_parent = TempDir::new().unwrap();
        let wt1 = wt1_parent.path().join("wt-feature");
        run_git_string(
            root,
            &["worktree", "add", "-b", "feat/login", wt1.to_str().unwrap()],
            false,
        )
        .unwrap();

        fs::write(wt1.join("auth.rs"), "pub fn login() -> bool { true }\n").unwrap();
        run_git_string(&wt1, &["add", "."], false).unwrap();
        run_git_string(&wt1, &["commit", "-m", "feat: add auth module"], false).unwrap();

        // Also modify an existing file & add an untracked file without committing
        fs::write(wt1.join("readme.md"), "# Demo\n- Login ready\n").unwrap();
        fs::write(wt1.join("notes.txt"), "agent draft\n").unwrap();

        let wts = list_worktrees(root).unwrap();
        let wt_feat = wts
            .iter()
            .find(|w| w.branch.as_deref() == Some("feat/login"))
            .expect("feat/login worktree");
        assert_eq!(wt_feat.ahead_of_main, 1);
        assert_eq!(wt_feat.dirty_count, 2);
        assert!(!wt_feat.is_merged);

        // status_vs_base should unify committed (auth.rs) + dirty (readme.md) + untracked (notes.txt)
        let (mb, vs_files) = status_vs_base(&wt1, "main").unwrap();
        let paths: Vec<&str> = vs_files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, vec!["auth.rs", "readme.md", "notes.txt"]);

        let readme_f = vs_files.iter().find(|f| f.path == "readme.md").unwrap();
        let pair = read_working_diff_contents_against(&wt1, &mb, readme_f).unwrap();
        assert_eq!(pair.old_text, "# Demo\n");
        assert!(pair.new_text.contains("Login ready"));

        // Squash & Merge with auto-commit dirty + cleanup
        let outcome = merge_worktree_into_base(
            root,
            &wt1,
            Some("feat/login"),
            "main",
            WorktreeMergeStrategy::Squash,
            "feat(login): add login module",
            true,
            true,
        )
        .unwrap();
        match outcome {
            WorktreeMergeOutcome::Merged {
                cleaned_up,
                cleanup_warning,
                ..
            } => {
                assert!(cleaned_up, "cleanup warning: {cleanup_warning:?}");
            }
            other => panic!("expected Merged, got {other:?}"),
        }
        assert!(!wt1.exists());
        assert!(root.join("auth.rs").exists());
        assert!(root.join("notes.txt").exists());
        assert!(fs::read_to_string(root.join("readme.md")).unwrap().contains("Login ready"));

        // 2. Conflict worktree -> Conflict detected + abort_merge cleanly resets main without deleting wt2
        let wt2_parent = TempDir::new().unwrap();
        let wt2 = wt2_parent.path().join("wt-conflict");
        run_git_string(
            root,
            &["worktree", "add", "-b", "fix/conflict", wt2.to_str().unwrap()],
            false,
        )
        .unwrap();

        fs::write(wt2.join("shared.rs"), "pub fn version() -> i32 {\n    99\n}\n").unwrap();
        run_git_string(&wt2, &["add", "."], false).unwrap();
        run_git_string(&wt2, &["commit", "-m", "bump to 99"], false).unwrap();

        // Advance main on the same line
        fs::write(root.join("shared.rs"), "pub fn version() -> i32 {\n    2\n}\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "bump to 2 on main"], false).unwrap();

        let conflict_out = merge_worktree_into_base(
            root,
            &wt2,
            Some("fix/conflict"),
            "main",
            WorktreeMergeStrategy::Squash,
            "fix: conflicting version",
            false,
            true,
        )
        .unwrap();
        match conflict_out {
            WorktreeMergeOutcome::Conflict {
                conflicted_files,
                rebased_aborted,
            } => {
                assert!(!rebased_aborted);
                assert_eq!(conflicted_files, vec!["shared.rs".to_string()]);
            }
            other => panic!("expected Conflict, got {other:?}"),
        }
        // Source worktree must NOT be deleted on conflict
        assert!(wt2.exists());
        assert!(is_merge_in_progress(root));

        abort_merge(root).unwrap();
        assert!(!is_merge_in_progress(root));
        assert!(status(root).unwrap().is_empty());
    }

    #[test]
    fn test_strip_windows_verbatim_prefix_cases() {
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\C:\Users\dev\repo").as_deref(),
            Some(r"C:\Users\dev\repo")
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str(r"\\?\UNC\server\share\repo").as_deref(),
            Some(r"\\server\share\repo")
        );
        assert_eq!(
            strip_windows_verbatim_prefix_str("/Users/dev/repo"),
            None
        );
        let long_path = format!(r"\\?\C:\{}", "a".repeat(260));
        assert_eq!(strip_windows_verbatim_prefix_str(&long_path), None);
    }

    #[test]
    fn test_nested_subdirectory_diff_edit_revert_and_autocrlf_partial_commit() {
        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(root, &["config", "core.autocrlf", "true"], false).unwrap();

        let rel = "src/nested/module.rs";
        fs::create_dir_all(root.join("src").join("nested")).unwrap();
        let base_crlf = "fn a() {}\r\n// 1\r\n// 2\r\n// 3\r\n// 4\r\nfn b() {}\r\n";
        fs::write(root.join("src").join("nested").join("module.rs"), base_crlf).unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial nested"], false).unwrap();

        let edited_crlf = "fn a_new() {}\r\n// 1\r\n// 2\r\n// 3\r\n// 4\r\nfn b_new() {}\r\n";
        write_working_file_on_disk(root, rel, edited_crlf).unwrap();

        let changed = status(root).unwrap();
        let file = changed
            .iter()
            .find(|f| f.path == rel)
            .cloned()
            .expect("nested file changed");

        // Reading working diff on nested path must return full file content (not empty!)
        let pair = read_working_diff_contents(root, &file).unwrap();
        assert!(pair.new_text.contains("a_new"));
        assert!(pair.new_text.contains("b_new"));

        // Partial commit of hunk 0 only: committed blob in HEAD must be clean LF without `\r`
        let selected: HashSet<usize> = [0].into_iter().collect();
        commit_partial(
            root,
            "partial nested crlf commit",
            &[PartialFileCommit {
                file: file.clone(),
                selected_hunks: Some(selected),
                ignore_whitespace: false,
            }],
            false,
            false,
        )
        .unwrap();

        let head_blob = run_git_bytes(root, &["cat-file", "blob", "HEAD:src/nested/module.rs"], true)
            .unwrap();
        assert!(
            !head_blob.contains(&b'\r'),
            "committed blob must not contain raw CR bytes under core.autocrlf=true"
        );
        let head_str = String::from_utf8(head_blob).unwrap();
        assert!(head_str.contains("a_new"));
        assert!(!head_str.contains("b_new"));

        // Revert remaining hunk 0 in CRLF working tree: working file must stay pure CRLF
        let pair_after = read_working_diff_contents(root, &file).unwrap();
        let diff_after = compute_diff(
            &pair_after.old_text,
            &pair_after.new_text,
            DiffOptions::default(),
            &HashSet::new(),
        );
        assert_eq!(diff_after.hunks.len(), 1);
        let reverted = revert_hunk_on_disk(
            root,
            &file,
            &pair_after.old_text,
            &pair_after.new_text,
            &diff_after.hunks[0],
        )
        .unwrap();
        assert!(reverted.contains("\r\n"));
        assert!(!reverted.replace("\r\n", "").contains('\n'));
    }

    #[test]
    fn test_working_tree_snapshot_incremental_diff_and_hunk_revert() {
        let dir = init_temp_repo();
        let root = dir.path();

        // Initial commit
        fs::write(
            root.join("app.rs"),
            "fn a() { 1 }\n// c1\n// c2\n// c3\n// c4\nfn b() { 2 }\n",
        )
        .unwrap();
        fs::write(root.join("untouched.rs"), "const X: i32 = 1;\n").unwrap();
        fs::write(root.join("to_revert.rs"), "orig\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial"], false).unwrap();

        // Round 1 edits BEFORE snapshot (mix of tracked modified, staged, and untracked)
        fs::write(
            root.join("app.rs"),
            "fn a() { 10 }\n// c1\n// c2\n// c3\n// c4\nfn b() { 20 }\n",
        )
        .unwrap();
        fs::write(root.join("to_revert.rs"), "dirty_before_snap\n").unwrap();
        fs::write(root.join("untracked_same.txt"), "stay_same\n").unwrap();
        fs::write(root.join("untracked_mod.txt"), "u_v1\n").unwrap();
        fs::write(root.join("untracked_del.txt"), "gone_soon\n").unwrap();

        let real_status_before = status(root).unwrap();
        let snap_tree = capture_working_tree_snapshot(root, &[]).unwrap();

        // Snapshot MUST NOT touch real git index or status
        let real_status_after = status(root).unwrap();
        assert_eq!(real_status_before.len(), real_status_after.len());

        // Immediately after snapshot, delta MUST be completely empty!
        let delta_empty = status_vs_snapshot(root, &snap_tree, &[]).unwrap();
        assert!(
            delta_empty.is_empty(),
            "expected empty delta immediately after snapshot, got: {delta_empty:?}"
        );

        // Round 2 (AI Agent edits after Copy / Snapshot):
        // - edits both hunks in app.rs
        // - reverts to_revert.rs back to HEAD
        // - modifies untracked_mod.txt
        // - deletes untracked_del.txt
        // - creates brand-new untracked_new.txt
        // - leaves untouched.rs & untracked_same.txt alone
        fs::write(
            root.join("app.rs"),
            "fn a() { 100 }\n// c1\n// c2\n// c3\n// c4\nfn b() { 200 }\n",
        )
        .unwrap();
        fs::write(root.join("to_revert.rs"), "orig\n").unwrap();
        fs::write(root.join("untracked_mod.txt"), "u_v2\n").unwrap();
        fs::remove_file(root.join("untracked_del.txt")).unwrap();
        fs::write(root.join("untracked_new.txt"), "brand_new\n").unwrap();

        let delta = status_vs_snapshot(root, &snap_tree, &[]).unwrap();
        let by_path: HashMap<&str, FileStatus> =
            delta.iter().map(|f| (f.path.as_str(), f.status)).collect();

        assert_eq!(by_path.get("app.rs"), Some(&FileStatus::Modified));
        assert_eq!(by_path.get("to_revert.rs"), Some(&FileStatus::Modified));
        assert_eq!(by_path.get("untracked_mod.txt"), Some(&FileStatus::Modified));
        assert_eq!(by_path.get("untracked_del.txt"), Some(&FileStatus::Deleted));
        assert_eq!(
            by_path.get("untracked_new.txt"),
            Some(&FileStatus::Untracked)
        );
        assert!(
            !by_path.contains_key("untracked_same.txt"),
            "unchanged untracked file must not appear in delta"
        );
        assert!(
            !by_path.contains_key("untouched.rs"),
            "untouched tracked file must not appear in delta"
        );

        // Diff contents for untracked_mod.txt compare snapshot v1 -> current v2
        let umod_file = delta
            .iter()
            .find(|f| f.path == "untracked_mod.txt")
            .unwrap();
        let umod_pair = read_working_diff_contents_against(root, &snap_tree, umod_file).unwrap();
        assert_eq!(umod_pair.old_text, "u_v1\n");
        assert_eq!(umod_pair.new_text, "u_v2\n");

        // Single-hunk revert in snapshot mode reverts ONLY hunk 1 of app.rs back to Round 1 (20),
        // keeping Round 2 hunk 0 (100) AND keeping Round 1 changes intact (NOT reverting to HEAD 2)!
        let app_file = delta.iter().find(|f| f.path == "app.rs").unwrap();
        let app_pair = read_working_diff_contents_against(root, &snap_tree, app_file).unwrap();
        assert!(app_pair.old_text.contains("fn a() { 10 }"));
        assert!(app_pair.old_text.contains("fn b() { 20 }"));
        assert!(app_pair.new_text.contains("fn a() { 100 }"));
        assert!(app_pair.new_text.contains("fn b() { 200 }"));

        let diff = compute_diff(
            &app_pair.old_text,
            &app_pair.new_text,
            DiffOptions::default(),
            &HashSet::new(),
        );
        assert_eq!(diff.hunks.len(), 2);
        let after_revert = revert_hunk_on_disk(
            root,
            app_file,
            &app_pair.old_text,
            &app_pair.new_text,
            &diff.hunks[1],
        )
        .unwrap();
        assert!(after_revert.contains("fn a() { 100 }"));
        assert!(after_revert.contains("fn b() { 20 }"));
        assert!(!after_revert.contains("fn b() { 200 }"));
    }

    #[test]
    fn test_snapshot_unborn_repo_and_subrepo_exclusion() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        run_git_string(root, &["init"], false).unwrap();
        fs::write(root.join("first.txt"), "hello\n").unwrap();

        // Embedded nested sub-repo
        let sub = root.join("submod");
        fs::create_dir_all(&sub).unwrap();
        run_git_string(&sub, &["init"], false).unwrap();
        fs::write(sub.join("inside.txt"), "sub1\n").unwrap();

        let excludes = vec!["submod".to_string()];
        let snap = capture_working_tree_snapshot(root, &excludes).unwrap();
        assert!(status_vs_snapshot(root, &snap, &excludes).unwrap().is_empty());

        fs::write(root.join("first.txt"), "hello world\n").unwrap();
        fs::write(sub.join("inside.txt"), "sub2\n").unwrap();

        let delta = status_vs_snapshot(root, &snap, &excludes).unwrap();
        assert_eq!(delta.len(), 1);
        assert_eq!(delta[0].path, "first.txt");
        assert_eq!(delta[0].status, FileStatus::Modified);
    }

    #[test]
    fn test_snapshot_edge_cases_stage_commit_cjk_and_crlf() {
        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(root, &["config", "core.autocrlf", "true"], false).unwrap();

        let cjk_rel = "src/中文 目录/测试 file.rs";
        fs::create_dir_all(root.join("src").join("中文 目录")).unwrap();
        fs::write(root.join("main.rs"), "fn main() { 1 }\r\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "init"], false).unwrap();

        // Dirty tracked + CRLF untracked + CJK untracked before snapshot
        fs::write(root.join("main.rs"), "fn main() { 2 }\r\n").unwrap();
        fs::write(root.join("crlf_untracked.txt"), "line1\r\nline2\r\n").unwrap();
        fs::write(root.join("src").join("中文 目录").join("测试 file.rs"), "a\n").unwrap();

        let snap = capture_working_tree_snapshot(root, &[]).unwrap();

        // Immediately after snapshot: CRLF + CJK untracked files must report 0 changes
        let delta0 = status_vs_snapshot(root, &snap, &[]).unwrap();
        assert!(delta0.is_empty(), "expected empty delta, got: {delta0:?}");

        // Staging untracked file & committing main.rs WITHOUT changing disk bytes must STILL be 0 delta!
        run_git_string(root, &["add", "crlf_untracked.txt", "main.rs"], false).unwrap();
        run_git_string(root, &["commit", "-m", "commit round 1"], false).unwrap();
        let delta1 = status_vs_snapshot(root, &snap, &[]).unwrap();
        assert!(
            delta1.is_empty(),
            "committing without content changes must keep snapshot delta empty, got: {delta1:?}"
        );

        // Agent edits both committed main.rs and CJK untracked file after commit
        fs::write(root.join("main.rs"), "fn main() { 3 }\r\n").unwrap();
        fs::write(root.join("src").join("中文 目录").join("测试 file.rs"), "a\nb\n").unwrap();

        let delta2 = status_vs_snapshot(root, &snap, &[]).unwrap();
        let paths: HashSet<&str> = delta2.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains("main.rs"));
        assert!(paths.contains(cjk_rel));
        assert!(!paths.contains("crlf_untracked.txt"));

        let cjk_file = delta2.iter().find(|f| f.path == cjk_rel).unwrap();
        let cjk_pair = read_working_diff_contents_against(root, &snap, cjk_file).unwrap();
        assert_eq!(cjk_pair.old_text, "a\n");
        assert_eq!(cjk_pair.new_text, "a\nb\n");
    }

    #[test]
    fn test_read_merge_stages_and_resolve_conflict_file() {
        let dir = init_temp_repo();
        let root = dir.path();

        fs::write(root.join("config.toml"), "port = 8080\ntimeout = 10\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "base"], false).unwrap();

        // Create feature branch with conflicting timeout
        run_git_string(root, &["checkout", "-b", "feat/fast-timeout"], false).unwrap();
        fs::write(root.join("config.toml"), "port = 8080\ntimeout = 5\n").unwrap();
        run_git_string(root, &["commit", "-am", "feat timeout 5"], false).unwrap();

        // Back on main, make conflicting change
        run_git_string(root, &["checkout", "main"], false).unwrap();
        fs::write(root.join("config.toml"), "port = 8080\ntimeout = 30\n").unwrap();
        run_git_string(root, &["commit", "-am", "main timeout 30"], false).unwrap();

        // Merge triggers real Git conflict
        let merge_res = run_git_string(root, &["merge", "feat/fast-timeout"], false);
        assert!(merge_res.is_err());
        assert!(is_merge_in_progress(root));

        let files = status(root).unwrap();
        assert!(
            files
                .iter()
                .any(|f| f.path == "config.toml" && f.status == FileStatus::Conflicted)
        );

        let stages = read_merge_stages(root, "config.toml").unwrap();
        assert!(!stages.is_binary);
        assert!(stages.ours_exists && stages.theirs_exists);
        assert_eq!(stages.base_text, "port = 8080\ntimeout = 10\n");
        assert_eq!(stages.ours_text, "port = 8080\ntimeout = 30\n");
        assert_eq!(stages.theirs_text, "port = 8080\ntimeout = 5\n");
        assert!(stages.ours_label.contains("main"));
        assert!(stages.theirs_label.contains("feat/fast-timeout"));

        // Resolve via 3-way merge engine + write & stage
        let mut doc = jetdiff_diff_engine::compute_merge3(
            &stages.base_text,
            &stages.ours_text,
            &stages.theirs_text,
            &stages.working_text,
        );
        assert_eq!(doc.conflict_count(), 1);
        doc.resolve_conflict(
            0,
            jetdiff_diff_engine::ConflictResolution::Custom(vec!["timeout = 15".to_string()]),
        );
        resolve_conflict_file(root, "config.toml", &doc.assemble_result()).unwrap();

        // File is no longer Conflicted (it is now staged Modified), and working tree holds resolved text
        let after = status(root).unwrap();
        assert!(
            !after.iter().any(|f| f.status == FileStatus::Conflicted),
            "expected zero conflicts after resolve, got: {after:?}"
        );
        assert_eq!(
            fs::read_to_string(root.join("config.toml"))
                .unwrap()
                .replace("\r\n", "\n"),
            "port = 8080\ntimeout = 15\n"
        );
        // Staged blob in the Git index must hold normalized LF content even under core.autocrlf=true
        let staged = run_git_string(root, &["show", ":config.toml"], true).unwrap();
        assert_eq!(staged, "port = 8080\ntimeout = 15\n");
    }

    #[test]
    fn test_log_commit_operations_cherry_pick_revert_reset_branch_tag() {
        let dir = init_temp_repo();
        let root = dir.path();

        fs::write(root.join("app.txt"), "line1\nline2\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(
            root,
            &["commit", "-m", "initial commit\n\ndetailed body line"],
            false,
        )
        .unwrap();
        let c1 = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        assert_eq!(
            full_commit_message(root, &c1).unwrap(),
            "initial commit\n\ndetailed body line"
        );

        // Create a side branch with 2 commits: 1 clean cherry-pickable, 1 conflicting
        run_git_string(root, &["checkout", "-b", "feat/side"], false).unwrap();
        fs::write(root.join("extra.txt"), "from side\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "add extra.txt"], false).unwrap();
        let c_clean = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        fs::write(root.join("app.txt"), "side change\nline2\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "side edits app.txt"], false).unwrap();
        let c_conflict = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        // Return to main and make a conflicting edit on app.txt
        run_git_string(root, &["checkout", "main"], false).unwrap();
        fs::write(root.join("app.txt"), "main change\nline2\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "main edits app.txt"], false).unwrap();
        let c_main = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        // 1. Clean cherry-pick
        assert_eq!(
            cherry_pick_commit(root, &c_clean).unwrap(),
            GitOpOutcome::Clean
        );
        assert_eq!(
            fs::read_to_string(root.join("extra.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "from side\n"
        );

        // 2. Conflicting cherry-pick -> Conflicts + abort_merge recovers cleanly
        let cp_res = cherry_pick_commit(root, &c_conflict).unwrap();
        assert!(matches!(cp_res, GitOpOutcome::Conflicts(ref files) if files.contains(&"app.txt".to_string())));
        assert!(is_merge_in_progress(root));
        abort_merge(root).unwrap();
        assert!(!is_merge_in_progress(root));

        // 3. Clean revert of cherry-picked extra.txt commit
        let picked_head = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();
        assert_eq!(
            revert_commit(root, &picked_head).unwrap(),
            GitOpOutcome::Clean
        );
        assert!(!root.join("extra.txt").exists());

        // 3b. Empty/no-op revert (reverting a commit not on main) must return Err & leave repo clean!
        assert!(revert_commit(root, &c_clean).is_err());
        assert!(!is_merge_in_progress(root));

        // 3c. Conflicting revert must return Conflicts & abort_merge recovers cleanly!
        let rev_conflict = revert_commit(root, &c1).unwrap();
        assert!(matches!(rev_conflict, GitOpOutcome::Conflicts(ref files) if files.contains(&"app.txt".to_string())));
        assert!(is_merge_in_progress(root));
        abort_merge(root).unwrap();
        assert!(!is_merge_in_progress(root));

        // 4. Create branch at historical commit (without checkout, then with checkout)
        create_branch_at_commit(root, "hist/no-co", &c1, false).unwrap();
        let branches = list_branches(root).unwrap();
        assert!(branches.local.contains(&"hist/no-co".to_string()));
        assert_eq!(branches.current.as_deref(), Some("main"));

        // 5. Create lightweight and annotated tags
        create_tag_at_commit(root, "v0.1-light", &c1, None).unwrap();
        create_tag_at_commit(root, "v0.1-ann", &c_main, Some("Release v0.1")).unwrap();
        let branches2 = list_branches(root).unwrap();
        assert!(branches2.tags.contains(&"v0.1-light".to_string()));
        assert!(branches2.tags.contains(&"v0.1-ann".to_string()));

        // 6. Reset Soft -> Mixed -> Hard
        reset_branch_to_commit(root, &c_main, GitResetMode::Soft).unwrap();
        assert_eq!(
            run_git_string(root, &["rev-parse", "HEAD"], true)
                .unwrap()
                .trim(),
            c_main
        );
        reset_branch_to_commit(root, &c1, GitResetMode::Hard).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("app.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "line1\nline2\n"
        );
    }

    #[test]
    fn test_branch_tag_push_rename_delete_merge_rebase_and_restore_file() {
        let bare = TempDir::new().unwrap();
        run_git_string(bare.path(), &["init", "--bare"], false).unwrap();

        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(
            root,
            &["remote", "add", "origin", bare.path().to_str().unwrap()],
            false,
        )
        .unwrap();

        fs::write(root.join("main.txt"), "v1\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "init"], false).unwrap();
        let c1 = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        // Push main to bare origin
        assert_eq!(push_branch(root, "main").unwrap(), "origin");

        // Create feature branch, push, rename, merge, delete local & remote
        create_branch_at_commit(root, "feat/old", &c1, true).unwrap();
        fs::write(root.join("feat.txt"), "hello\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "feat work"], false).unwrap();
        assert_eq!(push_branch(root, "feat/old").unwrap(), "origin");

        rename_branch(root, "feat/old", "feat/new").unwrap();
        let br = list_branches(root).unwrap();
        assert!(br.local.contains(&"feat/new".to_string()));
        assert!(!br.local.contains(&"feat/old".to_string()));
        assert!(br.remote.contains(&"origin/feat/old".to_string()));

        // Delete old remote branch
        let (rem, rem_br) = delete_remote_branch(root, "origin/feat/old").unwrap();
        assert_eq!(rem, "origin");
        assert_eq!(rem_br, "feat/old");

        // Merge feat/new into main & delete local feat/new
        checkout_branch(root, "main").unwrap();
        assert_eq!(
            merge_ref_into_head(root, "feat/new").unwrap(),
            GitOpOutcome::Clean
        );
        assert_eq!(
            fs::read_to_string(root.join("feat.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "hello\n"
        );
        delete_local_branch(root, "feat/new", false).unwrap();

        // Push & delete tag locally and on remote
        create_tag_at_commit(root, "v1.0.0", &c1, Some("Release 1.0")).unwrap();
        assert_eq!(push_tag(root, "v1.0.0").unwrap(), "origin");
        let remote_tags = run_git_string(bare.path(), &["tag", "-l"], true).unwrap();
        assert!(remote_tags.lines().any(|l| l.trim() == "v1.0.0"));

        assert_eq!(delete_remote_tag(root, "v1.0.0").unwrap(), "origin");
        let remote_tags_after = run_git_string(bare.path(), &["tag", "-l"], true).unwrap();
        assert!(!remote_tags_after.lines().any(|l| l.trim() == "v1.0.0"));
        delete_local_tag(root, "v1.0.0").unwrap();

        // Modify main.txt, commit, then restore main.txt from c1
        fs::write(root.join("main.txt"), "v2\n").unwrap();
        run_git_string(root, &["commit", "-am", "v2"], false).unwrap();
        restore_file_from_commit(root, &c1, "main.txt").unwrap();
        assert_eq!(
            fs::read_to_string(root.join("main.txt"))
                .unwrap()
                .replace("\r\n", "\n"),
            "v1\n"
        );
    }

    #[test]
    fn test_inspect_and_push_new_branch_sets_upstream() {
        let bare = TempDir::new().unwrap();
        run_git_string(bare.path(), &["init", "--bare"], false).unwrap();

        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(
            root,
            &["remote", "add", "origin", bare.path().to_str().unwrap()],
            false,
        )
        .unwrap();

        // Initial commit on main (no remote-tracking refs exist yet -> fallback to HEAD log)
        fs::write(root.join("readme.md"), "hello\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "initial commit"], false).unwrap();

        let initial_plan = inspect_push_plan(root, None, None).unwrap();
        assert!(!initial_plan.is_detached);
        assert_eq!(initial_plan.local_branch, "main");
        assert_eq!(initial_plan.upstream_remote, None);
        assert_eq!(initial_plan.upstream_branch, None);
        assert_eq!(initial_plan.selected_remote.as_deref(), Some("origin"));
        assert_eq!(initial_plan.target_branch, "main");
        assert!(!initial_plan.target_exists_on_remote);
        assert_eq!(initial_plan.commits.len(), 1);
        assert_eq!(initial_plan.commits[0].subject, "initial commit");

        // Push main with -u so refs/remotes/origin/main exists
        push_to_target(root, "main", "origin", "main", true).unwrap();

        // Create a new feature branch with slashes in name and add 2 commits
        run_git_string(root, &["checkout", "-b", "feat/push-dialog"], false).unwrap();
        fs::write(root.join("a.txt"), "one\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "feat: first change"], false).unwrap();
        fs::write(root.join("b.txt"), "two\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "feat: second change"], false).unwrap();

        let plan_before = inspect_push_plan(root, None, None).unwrap();
        assert!(!plan_before.is_detached);
        assert_eq!(plan_before.local_branch, "feat/push-dialog");
        assert_eq!(plan_before.upstream_remote, None);
        assert_eq!(plan_before.upstream_branch, None);
        assert_eq!(plan_before.selected_remote.as_deref(), Some("origin"));
        assert_eq!(plan_before.target_branch, "feat/push-dialog");
        assert!(!plan_before.target_exists_on_remote);
        assert_eq!(plan_before.commits.len(), 2);
        assert_eq!(plan_before.commits[0].subject, "feat: second change");
        assert_eq!(plan_before.commits[1].subject, "feat: first change");

        // Push with set_upstream = true
        push_to_target(root, "feat/push-dialog", "origin", "feat/push-dialog", true).unwrap();

        // Verify git upstream @{u} is now origin/feat/push-dialog
        let upstream = run_git_string(
            root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            true,
        )
        .unwrap();
        assert_eq!(upstream.trim(), "origin/feat/push-dialog");

        // Subsequent inspection reports tracked upstream and 0 commits to push
        let plan_after = inspect_push_plan(root, None, None).unwrap();
        assert_eq!(plan_after.upstream_remote.as_deref(), Some("origin"));
        assert_eq!(
            plan_after.upstream_branch.as_deref(),
            Some("feat/push-dialog")
        );
        assert!(plan_after.target_exists_on_remote);
        assert!(plan_after.commits.is_empty());
    }

    #[test]
    fn test_push_to_custom_renamed_target_branch_sets_upstream() {
        let bare = TempDir::new().unwrap();
        run_git_string(bare.path(), &["init", "--bare"], false).unwrap();

        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(
            root,
            &["remote", "add", "origin", bare.path().to_str().unwrap()],
            false,
        )
        .unwrap();

        fs::write(root.join("file.txt"), "v1\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "base"], false).unwrap();
        push_to_target(root, "main", "origin", "main", true).unwrap();

        run_git_string(root, &["checkout", "-b", "local-work"], false).unwrap();
        fs::write(root.join("file.txt"), "v2\n").unwrap();
        run_git_string(root, &["commit", "-am", "custom target commit"], false).unwrap();

        // Preview pushing local-work -> origin:custom/target-branch
        let preview = inspect_push_plan(root, Some("origin"), Some("custom/target-branch")).unwrap();
        assert_eq!(preview.local_branch, "local-work");
        assert_eq!(preview.selected_remote.as_deref(), Some("origin"));
        assert_eq!(preview.target_branch, "custom/target-branch");
        assert!(!preview.target_exists_on_remote);
        assert_eq!(preview.commits.len(), 1);
        assert_eq!(preview.commits[0].subject, "custom target commit");

        // Push to custom target with -u
        push_to_target(root, "local-work", "origin", "custom/target-branch", true).unwrap();

        // Verify bare remote has refs/heads/custom/target-branch
        let remote_ref = run_git_string(
            bare.path(),
            &["show-ref", "--verify", "refs/heads/custom/target-branch"],
            true,
        )
        .unwrap();
        assert!(!remote_ref.trim().is_empty());

        // Verify local @{u} points to origin/custom/target-branch
        let upstream = run_git_string(
            root,
            &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"],
            true,
        )
        .unwrap();
        assert_eq!(upstream.trim(), "origin/custom/target-branch");

        // Subsequent default inspection picks up the renamed upstream branch
        let after = inspect_push_plan(root, None, None).unwrap();
        assert_eq!(after.upstream_remote.as_deref(), Some("origin"));
        assert_eq!(
            after.upstream_branch.as_deref(),
            Some("custom/target-branch")
        );
        assert_eq!(after.target_branch, "custom/target-branch");
        assert!(after.target_exists_on_remote);
        assert!(after.commits.is_empty());
    }

    #[test]
    fn test_inspect_push_plan_existing_tracked_branch_ahead_commits() {
        let bare = TempDir::new().unwrap();
        run_git_string(bare.path(), &["init", "--bare"], false).unwrap();

        let dir = init_temp_repo();
        let root = dir.path();
        run_git_string(
            root,
            &["remote", "add", "origin", bare.path().to_str().unwrap()],
            false,
        )
        .unwrap();

        fs::write(root.join("log.txt"), "0\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "commit 0"], false).unwrap();
        push_to_target(root, "main", "origin", "main", true).unwrap();

        // Add 3 new commits ahead of origin/main
        for i in 1..=3 {
            fs::write(root.join("log.txt"), format!("{i}\n")).unwrap();
            run_git_string(root, &["commit", "-am", &format!("commit {i}")], false).unwrap();
        }

        let plan = inspect_push_plan(root, None, None).unwrap();
        assert_eq!(plan.upstream_remote.as_deref(), Some("origin"));
        assert_eq!(plan.upstream_branch.as_deref(), Some("main"));
        assert!(plan.target_exists_on_remote);
        assert_eq!(plan.commits.len(), 3);
        let subjects: Vec<&str> = plan.commits.iter().map(|c| c.subject.as_str()).collect();
        assert_eq!(subjects, vec!["commit 3", "commit 2", "commit 1"]);
        assert!(plan.commits.iter().all(|c| !c.short_hash.is_empty()));
        assert!(plan.commits.iter().all(|c| c.author == "JetDiff Test"));

        // Detached HEAD is properly reported
        let head_sha = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();
        run_git_string(root, &["checkout", "--detach", &head_sha], false).unwrap();
        let detached = inspect_push_plan(root, None, None).unwrap();
        assert!(detached.is_detached);
        assert!(detached.commits.is_empty());
    }

    #[test]
    fn test_push_to_target_rejects_unsafe_names() {
        let dir = init_temp_repo();
        let root = dir.path();

        let bad_names = [
            "",
            "-u",
            "--force",
            "has space",
            " leading",
            "trailing ",
            "tab\there",
            "foo..bar",
            "foo~1",
            "foo^2",
            "a:b",
            "branch@{0}",
            "/leading-slash",
            "trailing-slash/",
            "double//slash",
            "branch.lock",
            "wild*card",
            "question?mark",
            "bracket[0]",
            "back\\slash",
            "@",
        ];

        for bad in bad_names {
            assert!(
                push_to_target(root, bad, "origin", "main", false).is_err(),
                "expected local_branch '{bad}' to be rejected"
            );
            assert!(
                push_to_target(root, "main", bad, "main", false).is_err(),
                "expected remote '{bad}' to be rejected"
            );
            assert!(
                push_to_target(root, "main", "origin", bad, false).is_err(),
                "expected target_branch '{bad}' to be rejected"
            );
        }
    }

    #[test]
    fn test_stale_rebase_head_does_not_report_merge_in_progress() {
        let dir = init_temp_repo();
        let root = dir.path();
        fs::write(root.join("a.txt"), "hello\n").unwrap();
        run_git_string(root, &["add", "."], false).unwrap();
        run_git_string(root, &["commit", "-m", "init"], false).unwrap();

        let head_oid = run_git_string(root, &["rev-parse", "HEAD"], true)
            .unwrap()
            .trim()
            .to_string();

        // Simulate a stale `.git/REBASE_HEAD` left behind without `rebase-merge/` or `rebase-apply/`.
        fs::write(root.join(".git").join("REBASE_HEAD"), format!("{head_oid}\n")).unwrap();
        assert!(
            !is_merge_in_progress(root),
            "stale REBASE_HEAD without rebase-merge/rebase-apply must not report merge in progress"
        );

        // When `.git/rebase-merge` exists, rebase IS genuinely in progress.
        fs::create_dir_all(root.join(".git").join("rebase-merge")).unwrap();
        assert!(is_merge_in_progress(root));
        fs::remove_dir_all(root.join(".git").join("rebase-merge")).unwrap();
        assert!(!is_merge_in_progress(root));
    }
}
