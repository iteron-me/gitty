use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};

/// Background filesystem watcher with 200ms debounce.
/// Dropping the guard cleanly stops the watcher and background thread.
pub struct RepoWatcher {
    _watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
}

impl Drop for RepoWatcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn should_ignore_path(repo_root: &Path, path: &Path) -> bool {
    let rel = path.strip_prefix(repo_root).unwrap_or(path);

    // Ignore build output directories at any depth (e.g. target/, app/build/, node_modules/)
    for comp in rel.components() {
        if let Component::Normal(os) = comp
            && let Some(name) = os.to_str()
            && matches!(
                name,
                "target" | "node_modules" | "build" | ".gradle" | ".idea" | "dist"
            )
        {
            return true;
        }
    }

    // Normalize `\` -> `/` so `.git\...` filtering works identically on Windows and Unix.
    let s = rel.to_string_lossy().replace('\\', "/");
    if s == ".git" || s.starts_with(".git/") || s.contains("/.git/") {
        if s.contains("/logs/") {
            return true;
        }
        if s.ends_with("/HEAD")
            || s == ".git/HEAD"
            || s.ends_with("/index")
            || s == ".git/index"
            || s.ends_with("/MERGE_HEAD")
            || s.contains("/refs/")
            || s.ends_with("/packed-refs")
            || s == ".git/worktrees"
            || s.starts_with(".git/worktrees/")
            || s.contains("/.git/worktrees")
        {
            return false;
        }
        return true;
    }

    false
}

/// Resolve the gitdir for linked worktrees (where `<repo_root>/.git` is a pointer file).
fn resolve_linked_gitdir(repo_root: &Path) -> Option<PathBuf> {
    let dot_git = repo_root.join(".git");
    if dot_git.is_file()
        && let Ok(txt) = std::fs::read_to_string(&dot_git)
        && let Some(raw) = txt.trim().strip_prefix("gitdir:")
    {
        let raw_path = PathBuf::from(raw.trim());
        let resolved = if raw_path.is_absolute() {
            raw_path
        } else {
            repo_root.join(raw_path)
        };
        return Some(jetdiff_git_core::canonicalize_clean(&resolved));
    }
    None
}

/// Start watching `repo_root` (plus linked worktree gitdir if applicable),
/// invoking `on_change` (debounced at 200ms) on a background thread.
pub fn start_repo_watcher(
    repo_root: PathBuf,
    on_change: impl Fn() + Send + 'static,
) -> anyhow::Result<RepoWatcher> {
    let canonical_root = jetdiff_git_core::canonicalize_clean(&repo_root);
    let linked_gitdir = resolve_linked_gitdir(&canonical_root);

    let (tx, rx) = mpsc::channel::<()>();
    let root_for_filter = canonical_root.clone();

    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        if let Ok(event) = res {
            let relevant = event
                .paths
                .iter()
                .any(|p| !should_ignore_path(&root_for_filter, p));
            if relevant {
                let _ = tx.send(());
            }
        }
    })?;

    watcher.watch(&canonical_root, RecursiveMode::Recursive)?;
    if let Some(gitdir) = linked_gitdir {
        let _ = watcher.watch(&gitdir, RecursiveMode::NonRecursive);
        // Also watch `<common_git_dir>/worktrees` so sibling worktree creation/removal is detected live.
        if let Some(worktrees_dir) = gitdir.parent() {
            let _ = watcher.watch(worktrees_dir, RecursiveMode::NonRecursive);
        }
    }

    let stop = Arc::new(AtomicBool::new(false));
    let stop_flag = stop.clone();

    std::thread::Builder::new()
        .name("jetdiff-watcher".to_string())
        .spawn(move || {
            let debounce = Duration::from_millis(200);
            let mut pending_since: Option<Instant> = None;

            loop {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                let timeout = if let Some(since) = pending_since {
                    debounce.saturating_sub(since.elapsed())
                } else {
                    Duration::from_millis(250)
                };

                match rx.recv_timeout(timeout) {
                    Ok(()) => {
                        pending_since = Some(Instant::now());
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        if let Some(since) = pending_since
                            && since.elapsed() >= debounce
                        {
                            pending_since = None;
                            on_change();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })?;

    Ok(RepoWatcher {
        _watcher: watcher,
        stop,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_ignore_git_internals_with_both_slash_styles() {
        let root = Path::new("/repo");
        // Unix-style paths
        assert!(should_ignore_path(root, Path::new("/repo/.git/objects/ab/1234")));
        assert!(should_ignore_path(root, Path::new("/repo/.git/index.lock")));
        assert!(!should_ignore_path(root, Path::new("/repo/.git/HEAD")));
        assert!(!should_ignore_path(root, Path::new("/repo/.git/index")));
        assert!(!should_ignore_path(root, Path::new("/repo/.git/refs/heads/main")));
        assert!(!should_ignore_path(root, Path::new("/repo/.git/worktrees/wt1")));

        // Simulated Windows backslash relative paths (tested on all platforms)
        assert!(should_ignore_path(root, Path::new(r".git\objects\ab\1234")));
        assert!(should_ignore_path(root, Path::new(r".git\index.lock")));
        assert!(should_ignore_path(root, Path::new(r".git\logs\HEAD")));
        assert!(!should_ignore_path(root, Path::new(r".git\HEAD")));
        assert!(!should_ignore_path(root, Path::new(r".git\index")));
        assert!(!should_ignore_path(root, Path::new(r".git\refs\heads\main")));
        assert!(!should_ignore_path(root, Path::new(r".git\worktrees\wt1")));
    }
}
