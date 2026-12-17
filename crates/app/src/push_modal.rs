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
    pub set_upstream: bool,
    pub set_upstream_user_overridden: bool,
    pub checked: bool,
}

pub(crate) struct PushModalState {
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
    pub set_upstream: bool,
}

/// Default `-u` (`--set-upstream`) checkbox state:
/// - Automatically checked (`true`) when the current branch has **no upstream yet**.
/// - Unchecked (`false`) when an upstream already exists (so pushing to a different remote/branch
///   does not silently overwrite tracking, and pushing to the already-tracked target needs no `-u`).
pub(crate) fn default_set_upstream(
    plan: &PushTargetInfo,
    _selected_remote: Option<&str>,
    _target_branch: &str,
) -> bool {
    plan.upstream_remote.is_none()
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
        let upstream_note = if o.set_upstream {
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
            .map(|o| {
                if o.set_upstream {
                    format!("{}: {}/{} (-u)", o.repo_name, o.remote, o.target_branch)
                } else {
                    format!("{}: {}/{}", o.repo_name, o.remote, o.target_branch)
                }
            })
            .collect();
        format!("Pushed {} repos ({})", outcomes.len(), parts.join(", "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_plan(upstream_remote: Option<&str>, upstream_branch: Option<&str>) -> PushTargetInfo {
        PushTargetInfo {
            local_branch: "feat/push".to_string(),
            is_detached: false,
            upstream_remote: upstream_remote.map(str::to_string),
            upstream_branch: upstream_branch.map(str::to_string),
            remotes: vec!["origin".to_string(), "upstream".to_string()],
            selected_remote: Some("origin".to_string()),
            target_branch: "feat/push".to_string(),
            target_exists_on_remote: upstream_remote.is_some(),
            commits: Vec::new(),
        }
    }

    fn sample_item(plan: Option<PushTargetInfo>) -> PushRepoItem {
        let selected_remote = plan.as_ref().and_then(|p| p.selected_remote.clone());
        let target_branch = plan
            .as_ref()
            .map(|p| p.target_branch.clone())
            .unwrap_or_default();
        PushRepoItem {
            repo_rel: String::new(),
            repo_name: "gitty".to_string(),
            repo_root: PathBuf::from("/tmp/gitty"),
            is_root: true,
            loading: false,
            inspect_gen: 1,
            plan,
            inspect_error: None,
            selected_remote,
            target_branch,
            set_upstream: true,
            set_upstream_user_overridden: false,
            checked: true,
        }
    }

    #[test]
    fn test_default_set_upstream_auto_checked_only_without_upstream() {
        let no_up = sample_plan(None, None);
        assert!(default_set_upstream(&no_up, Some("origin"), "feat/push"));

        let has_up = sample_plan(Some("origin"), Some("feat/push"));
        assert!(!default_set_upstream(&has_up, Some("origin"), "feat/push"));
        assert!(!default_set_upstream(
            &has_up,
            Some("upstream"),
            "other-branch"
        ));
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
    }

    #[test]
    fn test_validate_repo_push_readiness_edge_cases() {
        let mut detached_plan = sample_plan(None, None);
        detached_plan.is_detached = true;
        assert!(
            validate_repo_push_readiness(&sample_item(Some(detached_plan)))
                .unwrap_err()
                .contains("detached")
        );

        let mut no_remote_plan = sample_plan(None, None);
        no_remote_plan.remotes.clear();
        no_remote_plan.selected_remote = None;
        assert!(
            validate_repo_push_readiness(&sample_item(Some(no_remote_plan)))
                .unwrap_err()
                .contains("No Git remote")
        );

        let mut empty_target = sample_item(Some(sample_plan(None, None)));
        empty_target.target_branch = "   ".to_string();
        assert!(
            validate_repo_push_readiness(&empty_target)
                .unwrap_err()
                .contains("empty")
        );

        let mut bad_target = sample_item(Some(sample_plan(None, None)));
        bad_target.target_branch = "feat..bad".to_string();
        assert!(validate_repo_push_readiness(&bad_target).is_err());

        let valid = sample_item(Some(sample_plan(None, None)));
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
            set_upstream: true,
        }]);
        assert_eq!(single_u, "Pushed feat/x → origin/feat/x (upstream set)");

        let single_renamed = format_push_success_banner(&[PushOutcomeSummary {
            repo_rel: String::new(),
            repo_name: "gitty".to_string(),
            local_branch: "local".to_string(),
            remote: "origin".to_string(),
            target_branch: "custom".to_string(),
            set_upstream: false,
        }]);
        assert_eq!(single_renamed, "Pushed local → origin:custom");

        let multi = format_push_success_banner(&[
            PushOutcomeSummary {
                repo_rel: "sub".to_string(),
                repo_name: "sub".to_string(),
                local_branch: "main".to_string(),
                remote: "origin".to_string(),
                target_branch: "main".to_string(),
                set_upstream: true,
            },
            PushOutcomeSummary {
                repo_rel: String::new(),
                repo_name: "root".to_string(),
                local_branch: "main".to_string(),
                remote: "origin".to_string(),
                target_branch: "main".to_string(),
                set_upstream: false,
            },
        ]);
        assert_eq!(multi, "Pushed 2 repos (sub: origin/main (-u), root: origin/main)");
    }
}
