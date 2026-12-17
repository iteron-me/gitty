use std::collections::HashSet;
use std::path::PathBuf;

use gpui::ScrollHandle;
use jetdiff_git_core::{PushTargetInfo, validate_push_ref_name};

#[derive(Debug, Clone)]
pub(crate) struct PushRepoItem {
    pub repo_rel: String,
    pub repo_name: String,
    pub repo_root: PathBuf,
    pub is_root: bool,
    pub loading: bool,
    pub inspect_gen: u64,
    pub plan: Option<PushTargetInfo>,
    pub inspect_error: Option<String>,
    pub selected_remote: Option<String>,
    pub target_branch: String,
    pub checked: bool,
}

pub(crate) struct PushModalState {
    pub modal_gen: u64,
    pub initial_loading: bool,
    pub repos: Vec<PushRepoItem>,
    pub active_index: usize,
    pub pushing: bool,
    pub error: Option<String>,
    pub commits_scroll: ScrollHandle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PushOutcomeSummary {
    pub repo_rel: String,
    pub repo_name: String,
    pub local_branch: String,
    pub remote: String,
    pub target_branch: String,
    pub upstream_linked_newly: bool,
}

/// Returns `true` when the currently selected remote + target branch matches the branch's
/// existing configured upstream.
pub(crate) fn matches_existing_upstream(
    plan: &PushTargetInfo,
    selected_remote: Option<&str>,
    target_branch: &str,
) -> bool {
    let trimmed = target_branch.trim();
    !trimmed.is_empty()
        && plan.upstream_remote.is_some()
        && plan.upstream_remote.as_deref() == selected_remote
        && plan.upstream_branch.as_deref() == Some(trimmed)
}

/// Returns `true` when a repository has unpushed commits or is on an unpublished local branch
/// that should be shown in the Push dialog.
pub(crate) fn repo_has_pending_push(plan: &PushTargetInfo) -> bool {
    !plan.is_detached
        && (!plan.commits.is_empty()
            || (plan.upstream_remote.is_none()
                && !plan.target_exists_on_remote
                && !plan.remotes.is_empty()))
}

/// Filter inspected repositories down to only those with pending commits / unpublished branches
/// (or explicitly requested via `preferred_rels`, e.g. from `Commit & Push`).
/// Falls back to keeping only the root repository when every repository is already up to date.
pub(crate) fn filter_push_repos(
    items: Vec<PushRepoItem>,
    preferred_rels: Option<&HashSet<String>>,
) -> Vec<PushRepoItem> {
    if items.len() <= 1 {
        return items;
    }

    let mut filtered: Vec<PushRepoItem> = items
        .iter()
        .filter(|item| {
            let is_preferred = preferred_rels.is_some_and(|set| set.contains(&item.repo_rel));
            let has_pending = item.plan.as_ref().is_some_and(repo_has_pending_push);
            is_preferred || has_pending
        })
        .cloned()
        .collect();

    if filtered.is_empty() {
        if let Some(root) = items.into_iter().find(|item| item.is_root) {
            return vec![root];
        }
        return Vec::new();
    }

    let has_preferred = preferred_rels.is_some_and(|set| {
        filtered
            .iter()
            .any(|item| set.contains(&item.repo_rel))
    });
    let only_one = filtered.len() == 1;
    for item in &mut filtered {
        item.checked = if only_one || !has_preferred {
            true
        } else {
            preferred_rels.is_some_and(|set| set.contains(&item.repo_rel))
        };
    }

    filtered
}

/// Validate whether a single repository entry is ready to be pushed.
/// Returns `Err(reason)` with a concise user-facing warning when Push should be disabled.
pub(crate) fn validate_repo_push_readiness(item: &PushRepoItem) -> Result<(), String> {
    if let Some(err) = &item.inspect_error {
        return Err(err.clone());
    }
    let Some(plan) = &item.plan else {
        return Err("Inspecting repository state…".to_string());
    };
    if plan.is_detached {
        return Err("HEAD is detached — checkout a branch before pushing.".to_string());
    }
    if plan.remotes.is_empty() || item.selected_remote.is_none() {
        return Err(
            "No Git remote configured for this repository. Add a remote first.".to_string(),
        );
    }
    let target = item.target_branch.trim();
    if target.is_empty() {
        return Err("Target branch name cannot be empty.".to_string());
    }
    if let Err(err) = validate_push_ref_name("target branch", target) {
        return Err(err.to_string());
    }
    if let Some(remote) = item.selected_remote.as_deref()
        && let Err(err) = validate_push_ref_name("remote", remote)
    {
        return Err(err.to_string());
    }
    Ok(())
}

/// Build a concise `StatusBanner` message summarizing one or more completed pushes.
pub(crate) fn format_push_success_banner(outcomes: &[PushOutcomeSummary]) -> String {
    if outcomes.is_empty() {
        return "Pushed successfully".to_string();
    }
    if outcomes.len() == 1 {
        let o = &outcomes[0];
        let upstream_note = if o.upstream_linked_newly {
            " (upstream set)"
        } else {
            ""
        };
        if o.local_branch == o.target_branch {
            format!(
                "Pushed {} → {}/{}{}",
                o.local_branch, o.remote, o.target_branch, upstream_note
            )
        } else {
            format!(
                "Pushed {} → {}:{}{}",
                o.local_branch, o.remote, o.target_branch, upstream_note
            )
        }
    } else {
        let parts: Vec<String> = outcomes
            .iter()
            .map(|o| format!("{}: {}/{}", o.repo_name, o.remote, o.target_branch))
            .collect();
        format!("Pushed {} repos ({})", outcomes.len(), parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jetdiff_git_core::PushCommitSummary;

    fn sample_plan(
        upstream_remote: Option<&str>,
        upstream_branch: Option<&str>,
        commits_count: usize,
    ) -> PushTargetInfo {
        let commits = (0..commits_count)
            .map(|i| PushCommitSummary {
                hash: format!("deadbeef{i:032}"),
                short_hash: format!("deadb{i:02}"),
                subject: format!("commit {i}"),
                author: "Tester".to_string(),
                relative_time: "1m ago".to_string(),
            })
            .collect();
        PushTargetInfo {
            local_branch: "feat/push".to_string(),
            is_detached: false,
            upstream_remote: upstream_remote.map(str::to_string),
            upstream_branch: upstream_branch.map(str::to_string),
            remotes: vec!["origin".to_string(), "upstream".to_string()],
            selected_remote: Some("origin".to_string()),
            target_branch: "feat/push".to_string(),
            target_exists_on_remote: upstream_remote.is_some(),
            commits,
        }
    }

    fn sample_item(
        repo_rel: &str,
        repo_name: &str,
        is_root: bool,
        plan: Option<PushTargetInfo>,
    ) -> PushRepoItem {
        let selected_remote = plan.as_ref().and_then(|p| p.selected_remote.clone());
        let target_branch = plan
            .as_ref()
            .map(|p| p.target_branch.clone())
            .unwrap_or_default();
        PushRepoItem {
            repo_rel: repo_rel.to_string(),
            repo_name: repo_name.to_string(),
            repo_root: PathBuf::from(format!("/tmp/{repo_name}")),
            is_root,
            loading: false,
            inspect_gen: 1,
            plan,
            inspect_error: None,
            selected_remote,
            target_branch,
            checked: true,
        }
    }

    #[test]
    fn test_filter_push_repos_hides_unchanged_subrepos() {
        let clean_sub = sample_item(
            "libs/clean",
            "clean",
            false,
            Some(sample_plan(Some("origin"), Some("main"), 0)),
        );
        let mut detached_sub_plan = sample_plan(None, None, 0);
        detached_sub_plan.is_detached = true;
        let detached_sub = sample_item("libs/detached", "detached", false, Some(detached_sub_plan));
        let dirty_sub = sample_item(
            "libs/dirty",
            "dirty",
            false,
            Some(sample_plan(Some("origin"), Some("main"), 2)),
        );
        let root_new_branch = sample_item("", "root", true, Some(sample_plan(None, None, 1)));

        let filtered = filter_push_repos(
            vec![
                clean_sub.clone(),
                detached_sub.clone(),
                dirty_sub,
                root_new_branch,
            ],
            None,
        );
        let names: Vec<&str> = filtered.iter().map(|r| r.repo_name.as_str()).collect();
        assert_eq!(names, vec!["dirty", "root"]);
        assert!(filtered.iter().all(|r| r.checked));

        // When all repos are up to date, fall back to only the root repo.
        let clean_root = sample_item(
            "",
            "root",
            true,
            Some(sample_plan(Some("origin"), Some("main"), 0)),
        );
        let fallback = filter_push_repos(vec![clean_sub, detached_sub, clean_root], None);
        assert_eq!(fallback.len(), 1);
        assert!(fallback[0].is_root);
    }

    #[test]
    fn test_matches_existing_upstream_checks_remote_and_branch() {
        let has_up = sample_plan(Some("origin"), Some("feat/push"), 1);
        assert!(matches_existing_upstream(
            &has_up,
            Some("origin"),
            "feat/push"
        ));
        assert!(!matches_existing_upstream(
            &has_up,
            Some("upstream"),
            "feat/push"
        ));
        assert!(!matches_existing_upstream(
            &has_up,
            Some("origin"),
            "other"
        ));
    }

    #[test]
    fn test_validate_repo_push_readiness_edge_cases() {
        let mut detached_plan = sample_plan(None, None, 0);
        detached_plan.is_detached = true;
        assert!(
            validate_repo_push_readiness(&sample_item("", "gitty", true, Some(detached_plan)))
                .unwrap_err()
                .contains("detached")
        );

        let mut no_remote_plan = sample_plan(None, None, 0);
        no_remote_plan.remotes.clear();
        no_remote_plan.selected_remote = None;
        assert!(
            validate_repo_push_readiness(&sample_item("", "gitty", true, Some(no_remote_plan)))
                .unwrap_err()
                .contains("No Git remote")
        );

        let mut empty_target = sample_item("", "gitty", true, Some(sample_plan(None, None, 1)));
        empty_target.target_branch = "   ".to_string();
        assert!(
            validate_repo_push_readiness(&empty_target)
                .unwrap_err()
                .contains("empty")
        );

        let mut bad_target = sample_item("", "gitty", true, Some(sample_plan(None, None, 1)));
        bad_target.target_branch = "feat..bad".to_string();
        assert!(validate_repo_push_readiness(&bad_target).is_err());

        let valid = sample_item("", "gitty", true, Some(sample_plan(None, None, 1)));
        assert!(validate_repo_push_readiness(&valid).is_ok());
    }

    #[test]
    fn test_format_push_success_banner() {
        let single_u = format_push_success_banner(&[PushOutcomeSummary {
            repo_rel: String::new(),
            repo_name: "gitty".to_string(),
            local_branch: "feat/x".to_string(),
            remote: "origin".to_string(),
            target_branch: "feat/x".to_string(),
            upstream_linked_newly: true,
        }]);
        assert_eq!(single_u, "Pushed feat/x → origin/feat/x (upstream set)");

        let single_renamed = format_push_success_banner(&[PushOutcomeSummary {
            repo_rel: String::new(),
            repo_name: "gitty".to_string(),
            local_branch: "local".to_string(),
            remote: "origin".to_string(),
            target_branch: "custom".to_string(),
            upstream_linked_newly: false,
        }]);
        assert_eq!(single_renamed, "Pushed local → origin:custom");

        let multi = format_push_success_banner(&[
            PushOutcomeSummary {
                repo_rel: "sub".to_string(),
                repo_name: "sub".to_string(),
                local_branch: "main".to_string(),
                remote: "origin".to_string(),
                target_branch: "main".to_string(),
                upstream_linked_newly: true,
            },
            PushOutcomeSummary {
                repo_rel: String::new(),
                repo_name: "root".to_string(),
                local_branch: "main".to_string(),
                remote: "origin".to_string(),
                target_branch: "main".to_string(),
                upstream_linked_newly: false,
            },
        ]);
        assert_eq!(multi, "Pushed 2 repos (sub: origin/main, root: origin/main)");
    }
}
