use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, FontStyle, FontWeight, MouseButton, PathBuilder, Pixels, Point,
    ScrollHandle, SharedString, UniformListScrollHandle, Window, canvas, div, point, prelude::*,
    px, uniform_list,
};
use jetdiff_git_core::{
    AuthorInfo, BranchList, ChangedFile, CommitEntry, FileTreeNode, GraphRow, SubRepoInfo,
};
use jetdiff_theme::{JetBrainsDarkTheme, icons, metrics};

use crate::text_input::TextInput;
use crate::ui_helpers::{
    checkbox_visual, code_font, file_status_color, file_type_icon, folder_icon, icon_button,
    ref_badge_colors, toolbar_pill, tree_chevron,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogFilterMenu {
    Repo,
    User,
    Date,
    Paths,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogRefKind {
    Local,
    Remote,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateRangePreset {
    All,
    Last24Hours,
    Last7Days,
    Last30Days,
    Last3Months,
}

impl DateRangePreset {
    pub const ALL_PRESETS: [Self; 5] = [
        Self::All,
        Self::Last24Hours,
        Self::Last7Days,
        Self::Last30Days,
        Self::Last3Months,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All Time",
            Self::Last24Hours => "Last 24 hours",
            Self::Last7Days => "Last 7 days",
            Self::Last30Days => "Last 30 days",
            Self::Last3Months => "Last 3 months",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::All => "Date",
            Self::Last24Hours => "24h",
            Self::Last7Days => "7d",
            Self::Last30Days => "30d",
            Self::Last3Months => "3m",
        }
    }

    pub fn git_since(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::Last24Hours => Some("24 hours ago"),
            Self::Last7Days => Some("7 days ago"),
            Self::Last30Days => Some("30 days ago"),
            Self::Last3Months => Some("3 months ago"),
        }
    }
}

pub type LogActionCb = Arc<dyn Fn(&mut Window, &mut App)>;
pub type BranchSelectCb = Arc<dyn Fn(Option<String>, &mut Window, &mut App)>;
/// `(idx, cmd_held, shift_held, window, cx)`
pub type CommitClickCb = Arc<dyn Fn(usize, bool, bool, &mut Window, &mut App)>;
/// `(idx, position, window, cx)`
pub type CommitContextMenuCb = Arc<dyn Fn(usize, Point<Pixels>, &mut Window, &mut App)>;
/// `(kind, name, is_head, position, window, cx)`
pub type RefContextMenuCb =
    Arc<dyn Fn(LogRefKind, String, bool, Point<Pixels>, &mut Window, &mut App)>;
/// `(file, position, window, cx)`
pub type LogFileContextMenuCb = Arc<dyn Fn(ChangedFile, Point<Pixels>, &mut Window, &mut App)>;
pub type DirToggleCb = Arc<dyn Fn(String, &mut Window, &mut App)>;
pub type FileSelectCb = Arc<dyn Fn(ChangedFile, &mut Window, &mut App)>;
pub type MenuToggleCb = Arc<dyn Fn(Option<LogFilterMenu>, &mut Window, &mut App)>;
pub type StringSelectCb = Arc<dyn Fn(String, &mut Window, &mut App)>;
pub type DateSelectCb = Arc<dyn Fn(DateRangePreset, &mut Window, &mut App)>;

pub struct LogCallbacks {
    pub on_toggle_branches: LogActionCb,
    pub on_select_branch: BranchSelectCb,
    pub on_ref_context_menu: RefContextMenuCb,
    pub on_select_log_repo: StringSelectCb,
    pub on_toggle_author: StringSelectCb,
    pub on_clear_authors: LogActionCb,
    pub on_select_date: DateSelectCb,
    pub on_set_path_quick: StringSelectCb,
    pub on_clear_path: LogActionCb,
    pub on_toggle_filter_menu: MenuToggleCb,
    pub on_clear_filters: LogActionCb,
    pub on_click_commit: CommitClickCb,
    pub on_commit_context_menu: CommitContextMenuCb,
    pub on_copy_commit_hash: StringSelectCb,
    pub on_load_more: LogActionCb,
    pub on_clear_selection: LogActionCb,
    pub on_toggle_log_dir: DirToggleCb,
    pub on_select_log_file: FileSelectCb,
    pub on_log_file_context_menu: LogFileContextMenuCb,
}

pub struct LogRenderProps<'a> {
    pub show_branches: bool,
    pub sub_repos: &'a [SubRepoInfo],
    pub active_log_repo_rel: &'a str,
    pub branches: &'a BranchList,
    pub selected_branch: Option<&'a str>,
    pub authors: &'a [AuthorInfo],
    pub current_git_user: Option<&'a str>,
    pub selected_authors: &'a HashSet<String>,
    pub author_search_input: &'a Entity<TextInput>,
    pub author_search_query: &'a str,
    pub selected_date: DateRangePreset,
    pub query_input: &'a Entity<TextInput>,
    pub path_input: &'a Entity<TextInput>,
    /// Active path/file filter currently applied to `git log` (committed filter).
    pub path_filter: &'a str,
    pub path_filter_is_dir: bool,
    /// Live search text typed inside the `Paths` popover.
    pub path_search_query: &'a str,
    pub top_level_dirs: &'a [String],
    pub tracked_dirs: &'a [String],
    pub tracked_files: &'a [String],
    pub open_filter_menu: Option<LogFilterMenu>,
    pub commits: &'a Arc<Vec<CommitEntry>>,
    pub loading: bool,
    pub can_load_more: bool,
    pub selected_commit_indices: &'a [usize],
    pub selected_commit_full_message: Option<&'a str>,
    pub scroll_handle: &'a UniformListScrollHandle,
    pub branches_scroll: &'a ScrollHandle,
    pub files_scroll: &'a UniformListScrollHandle,
    pub commit_files: &'a [ChangedFile],
    pub commit_file_tree: &'a [FileTreeNode],
    pub collapsed_dirs: &'a HashSet<String>,
    pub selected_log_file: Option<&'a str>,
    pub diff_element: Option<AnyElement>,
    pub maximized_diff: bool,
    pub theme: JetBrainsDarkTheme,
    pub callbacks: LogCallbacks,
}

/// Extract all unique parent directory paths (sorted) from `git ls-files` tracked file paths.
pub fn extract_tracked_dirs(files: &[String]) -> Vec<String> {
    let mut dirs: BTreeSet<&str> = BTreeSet::new();
    for f in files {
        let mut idx = 0;
        while let Some(rel) = f[idx..].find('/') {
            let slash = idx + rel;
            if slash > 0 {
                dirs.insert(&f[..slash]);
            }
            idx = slash + 1;
        }
    }
    dirs.into_iter().map(str::to_string).collect()
}

/// Filter folders (at any depth) and tracked repository files by case-insensitive tokens,
/// prioritizing exact/prefix basename matches so users can jump straight to any folder or file's history.
pub fn filter_repo_paths<'a>(
    query: &str,
    top_dirs: &'a [String],
    all_dirs: &'a [String],
    files: &'a [String],
    limit: usize,
) -> Vec<(&'a str, bool)> {
    let trimmed = query.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return top_dirs
            .iter()
            .take(limit)
            .map(|d| (d.as_str(), true))
            .collect();
    }

    let normalized_query = trimmed.replace('\\', "/");
    let tokens: Vec<String> = normalized_query
        .split_whitespace()
        .map(|t| t.to_ascii_lowercase())
        .collect();
    let full_lower = normalized_query.to_ascii_lowercase();

    let mut scored: Vec<(u8, u8, usize, &'a str, bool)> = Vec::new();
    let search_dirs = if all_dirs.is_empty() { top_dirs } else { all_dirs };
    for d in search_dirs {
        let dl = d.to_ascii_lowercase();
        if !tokens.iter().all(|t| dl.contains(t.as_str())) {
            continue;
        }
        let base_lower = dl.rsplit('/').next().unwrap_or(&dl);
        let tier = if dl == full_lower || base_lower == full_lower {
            0
        } else if base_lower.starts_with(&full_lower) {
            1
        } else if tokens.iter().all(|t| base_lower.contains(t.as_str())) {
            2
        } else {
            3
        };
        // Prefer directory slightly over file on identical tier & length (0 vs 1)
        scored.push((tier, 0, d.len(), d.as_str(), true));
    }
    for f in files {
        let fl = f.to_ascii_lowercase();
        if !tokens.iter().all(|t| fl.contains(t.as_str())) {
            continue;
        }
        let base_lower = fl.rsplit('/').next().unwrap_or(&fl);
        let tier = if fl == full_lower || base_lower == full_lower {
            0
        } else if base_lower.starts_with(&full_lower) {
            1
        } else if tokens.iter().all(|t| base_lower.contains(t.as_str())) {
            2
        } else {
            3
        };
        scored.push((tier, 1, f.len(), f.as_str(), false));
    }

    scored.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then(a.2.cmp(&b.2))
            .then(a.1.cmp(&b.1))
            .then(a.3.cmp(b.3))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, _, path, is_dir)| (path, is_dir))
        .collect()
}

/// Paint one row of the topological Commit Graph using GPUI vector paths.
fn render_graph_cell(
    graph: GraphRow,
    row_h: f32,
    row_bg: gpui::Hsla,
    theme: JetBrainsDarkTheme,
) -> AnyElement {
    let lane_w = 14.0f32;
    let lanes = graph.max_lanes.clamp(1, 8);
    let cell_w = (lanes as f32 * lane_w + 12.0).max(28.0);

    canvas(
        move |_bounds, _window, _cx| (),
        move |bounds, (), window, _cx| {
            let ox: f32 = bounds.origin.x.into();
            let oy: f32 = bounds.origin.y.into();
            let mid_y = oy + row_h * 0.5;
            let bot_y = oy + row_h;

            let lane_x = |l: usize| ox + 10.0 + l as f32 * lane_w;

            // 1. Pass-through vertical lines
            for &(l, color_idx) in &graph.pass_through_lanes {
                if l >= 8 {
                    continue;
                }
                let x = lane_x(l);
                let mut p = PathBuilder::stroke(px(1.8));
                p.move_to(point(px(x), px(oy)));
                p.line_to(point(px(x), px(bot_y)));
                if let Ok(path) = p.build() {
                    window.paint_path(path, theme.graph_lane_color(color_idx));
                }
            }

            let cx = lane_x(graph.lane.min(7));

            // 2. Incoming edges (top -> commit node)
            for &(from_l, color_idx) in &graph.incoming_edges {
                let fx = lane_x(from_l.min(7));
                let mut p = PathBuilder::stroke(px(1.8));
                p.move_to(point(px(fx), px(oy)));
                if from_l == graph.lane {
                    p.line_to(point(px(cx), px(mid_y)));
                } else {
                    p.cubic_bezier_to(
                        point(px(cx), px(mid_y)),
                        point(px(fx), px(oy + row_h * 0.35)),
                        point(px(cx), px(oy + row_h * 0.15)),
                    );
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, theme.graph_lane_color(color_idx));
                }
            }

            // 3. Outgoing edges (commit node -> bottom)
            for &(to_l, color_idx) in &graph.outgoing_edges {
                let tx = lane_x(to_l.min(7));
                let mut p = PathBuilder::stroke(px(1.8));
                p.move_to(point(px(cx), px(mid_y)));
                if to_l == graph.lane {
                    p.line_to(point(px(tx), px(bot_y)));
                } else {
                    p.cubic_bezier_to(
                        point(px(tx), px(bot_y)),
                        point(px(cx), px(mid_y + row_h * 0.35)),
                        point(px(tx), px(mid_y + row_h * 0.15)),
                    );
                }
                if let Ok(path) = p.build() {
                    window.paint_path(path, theme.graph_lane_color(color_idx));
                }
            }

            // 4. Commit node dot (outer halo matching row background + colored circle)
            let node_color = theme.graph_lane_color(graph.lane_color);
            paint_circle(window, cx, mid_y, 5.2, row_bg);
            paint_circle(window, cx, mid_y, 3.6, node_color);
        },
    )
    .w(px(cell_w))
    .h(px(row_h))
    .flex_shrink_0()
    .into_any_element()
}

fn paint_circle(window: &mut Window, cx: f32, cy: f32, r: f32, color: gpui::Hsla) {
    // Smooth 12-segment polygon circle (sub-pixel accurate at r ~ 3.6..5.2px)
    let mut pts = Vec::with_capacity(12);
    for i in 0..12 {
        let angle = (i as f32 / 12.0) * std::f32::consts::TAU;
        pts.push(point(px(cx + r * angle.cos()), px(cy + r * angle.sin())));
    }
    let mut builder = PathBuilder::fill();
    builder.add_polygon(&pts, true);
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

pub fn render_log_view(props: LogRenderProps<'_>) -> AnyElement {
    let theme = props.theme;
    let callbacks = props.callbacks;

    // If Diff is maximized inside Log view, render Diff full-bleed!
    if props.maximized_diff
        && let Some(diff_el) = props.diff_element
    {
        return div()
            .flex_1()
            .size_full()
            .flex()
            .flex_col()
            .child(diff_el)
            .into_any_element();
    }

    // 1. JetBrains-style Interactive Filter Bar (Text or hash + Repo / Branch / User / Date / Paths chips)
    let on_toggle_b = callbacks.on_toggle_branches.clone();
    let on_clear = callbacks.on_clear_filters.clone();

    let has_sub_repos = props.sub_repos.len() > 1;
    let active_repo_name = props
        .sub_repos
        .iter()
        .find(|r| r.rel_path == props.active_log_repo_rel)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| "Repo".to_string());

    let user_chip_label = match props.selected_authors.len() {
        0 => "User".to_string(),
        1 => {
            let only = props.selected_authors.iter().next().cloned().unwrap_or_default();
            format!("User: {only}")
        }
        n => format!("User: {n} selected"),
    };
    let date_chip_label = if props.selected_date == DateRangePreset::All {
        "Date".to_string()
    } else {
        format!("Date: {}", props.selected_date.short_label())
    };
    let active_path = props.path_filter.trim();
    let paths_chip_label = if active_path.is_empty() {
        "Paths".to_string()
    } else {
        let base = active_path.rsplit('/').next().unwrap_or(active_path);
        if props.path_filter_is_dir {
            format!("Dir: {base}")
        } else {
            format!("File: {base}")
        }
    };
    let any_filter_active = props.selected_branch.is_some()
        || !props.selected_authors.is_empty()
        || props.selected_date != DateRangePreset::All
        || !active_path.is_empty();

    let render_filter_chip = |id: &'static str,
                              label: String,
                              active: bool,
                              menu_kind: LogFilterMenu,
                              clear_cb: Option<LogActionCb>| {
        let is_open = props.open_filter_menu == Some(menu_kind);
        let toggle_cb = callbacks.on_toggle_filter_menu.clone();
        let mut chip = div()
            .id(id)
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(5.0))
            .bg(if is_open || active {
                theme.list_selected
            } else {
                gpui::transparent_black()
            })
            .border_1()
            .border_color(if is_open {
                theme.border_focus
            } else if active {
                theme.border_strong
            } else {
                gpui::transparent_black()
            })
            .hover(|s| {
                s.bg(if is_open || active {
                    theme.list_selected
                } else {
                    theme.list_hover
                })
            })
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(5.0))
            .text_size(px(12.0))
            .text_color(if active || is_open {
                theme.text_bright
            } else {
                theme.text_secondary
            })
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                toggle_cb(
                    if is_open { None } else { Some(menu_kind) },
                    window,
                    cx,
                );
                cx.stop_propagation();
            })
            .child(label);

        if let Some(ccb) = clear_cb {
            chip = chip.child(
                div()
                    .id(SharedString::from(format!("{id}-clear")))
                    .px(px(2.0))
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .hover(|s| s.text_color(theme.text_bright))
                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                        ccb(window, cx);
                        cx.stop_propagation();
                    })
                    .child("✕"),
            );
        } else {
            chip = chip.child(
                gpui::svg()
                    .data(icons::CHEVRON_DOWN)
                    .size(px(11.0))
                    .text_color(theme.text_muted),
            );
        }
        chip
    };

    let mut filter_bar = div()
        .h(px(36.0))
        .w_full()
        .flex_shrink_0()
        .bg(theme.toolbar_bg)
        .border_b_1()
        .border_color(theme.border)
        .px(px(10.0))
        .flex()
        .items_center()
        .gap(px(6.0))
        .child(
            icon_button(
                "log-toggle-branches",
                icons::SIDEBAR,
                props.show_branches,
                "Toggle Branches Sidebar",
                None,
                &theme,
            )
            .on_mouse_down(MouseButton::Left, move |_, window, cx| on_toggle_b(window, cx)),
        )
        .child(div().w(px(225.0)).child(props.query_input.clone()));

    if has_sub_repos {
        filter_bar = filter_bar.child(render_filter_chip(
            "log-chip-repo",
            format!("Repo: {active_repo_name}"),
            !props.active_log_repo_rel.is_empty(),
            LogFilterMenu::Repo,
            None,
        ));
    }

    if let Some(branch) = props.selected_branch {
        let clear_b = callbacks.on_select_branch.clone();
        filter_bar = filter_bar.child(
            div()
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(5.0))
                .bg(theme.badge_branch_bg)
                .border_1()
                .border_color(theme.border_strong)
                .flex()
                .items_center()
                .gap(px(5.0))
                .text_size(px(12.0))
                .text_color(theme.badge_branch_fg)
                .child(format!("Branch: {branch}"))
                .child(
                    div()
                        .id("log-chip-branch-clear")
                        .cursor_pointer()
                        .text_size(px(10.5))
                        .text_color(theme.text_muted)
                        .hover(|s| s.text_color(theme.text_bright))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            clear_b(None, window, cx);
                            cx.stop_propagation();
                        })
                        .child("✕"),
                ),
        );
    }

    filter_bar = filter_bar
        .child(render_filter_chip(
            "log-chip-user",
            user_chip_label,
            !props.selected_authors.is_empty(),
            LogFilterMenu::User,
            if props.selected_authors.is_empty() {
                None
            } else {
                Some(callbacks.on_clear_authors.clone())
            },
        ))
        .child(render_filter_chip(
            "log-chip-date",
            date_chip_label,
            props.selected_date != DateRangePreset::All,
            LogFilterMenu::Date,
            if props.selected_date == DateRangePreset::All {
                None
            } else {
                let dcb = callbacks.on_select_date.clone();
                #[allow(clippy::arc_with_non_send_sync)]
                let clear_cb: LogActionCb = Arc::new(move |w, cx| dcb(DateRangePreset::All, w, cx));
                Some(clear_cb)
            },
        ))
        .child({
            let mut paths_chip = render_filter_chip(
                "log-chip-paths",
                paths_chip_label,
                !active_path.is_empty(),
                LogFilterMenu::Paths,
                if active_path.is_empty() {
                    None
                } else {
                    Some(callbacks.on_clear_path.clone())
                },
            );
            if !active_path.is_empty() {
                let full_tip = active_path.to_string();
                let tip_title = if props.path_filter_is_dir {
                    "Directory History"
                } else {
                    "File History (follows renames)"
                };
                paths_chip = paths_chip.tooltip(move |_, cx| {
                    let p = full_tip.clone();
                    cx.new(move |_| {
                        crate::ui_helpers::GittyTooltip::with_detail(tip_title.to_string(), p)
                    })
                    .into()
                });
            }
            paths_chip
        });

    if any_filter_active {
        filter_bar = filter_bar.child(
            toolbar_pill("Reset", false, &theme).on_mouse_down(
                MouseButton::Left,
                move |_, window, cx| on_clear(window, cx),
            ),
        );
    }

    // Popover overlay for active filter dropdown (Repo / User / Date / Paths)
    let filter_popover: Option<AnyElement> = match props.open_filter_menu {
        Some(LogFilterMenu::Repo) => {
            let mut menu = div()
                .id("log-popover-repo")
                .absolute()
                .top(px(40.0))
                .left(px(268.0))
                .w(px(250.0))
                .max_h(px(320.0))
                .overflow_hidden()
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .rounded(px(8.0))
                .shadow_lg()
                .py(px(5.0))
                .flex()
                .flex_col()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

            for (idx, repo) in props.sub_repos.iter().enumerate() {
                let active = repo.rel_path == props.active_log_repo_rel;
                let rel = repo.rel_path.clone();
                let sel_cb = callbacks.on_select_log_repo.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("log-repo-item-{idx}")))
                        .h(px(28.0))
                        .flex_shrink_0()
                        .px(px(10.0))
                        .mx(px(4.0))
                        .rounded(px(5.0))
                        .bg(if active {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(theme.list_selected))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            sel_cb(rel.clone(), window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(12.5))
                                .text_color(if active {
                                    theme.text_bright
                                } else {
                                    theme.text_primary
                                })
                                .child(repo.name.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .text_color(theme.badge_branch_fg)
                                .child(repo.branch.clone()),
                        ),
                );
            }
            Some(menu.into_any_element())
        }
        Some(LogFilterMenu::User) => {
            let q = props.author_search_query.trim().to_lowercase();
            let mut menu = div()
                .id("log-popover-user")
                .absolute()
                .top(px(40.0))
                .left(px(if has_sub_repos { 340.0 } else { 268.0 }))
                .w(px(260.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .rounded(px(8.0))
                .shadow_lg()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(4.0))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(props.author_search_input.clone());

            if let Some(me) = props.current_git_user {
                let checked = props.selected_authors.contains(me);
                let me_name = me.to_string();
                let tcb = callbacks.on_toggle_author.clone();
                menu = menu.child(
                    div()
                        .id("log-user-me")
                        .h(px(26.0))
                        .flex_shrink_0()
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(theme.list_selected))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(7.0))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            tcb(me_name.clone(), window, cx);
                            cx.stop_propagation();
                        })
                        .child(checkbox_visual(
                            if checked {
                                jetdiff_git_core::CheckState::Checked
                            } else {
                                jetdiff_git_core::CheckState::Unchecked
                            },
                            &theme,
                        ))
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.git_modified)
                                .child(format!("Me ({me})")),
                        ),
                );
                menu = menu.child(div().h(px(1.0)).w_full().bg(theme.border));
            }

            let mut list_box = div()
                .id("log-user-list")
                .max_h(px(240.0))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(1.0));

            let mut shown = 0usize;
            for a in props.authors {
                if !q.is_empty() && !a.name.to_lowercase().contains(&q) {
                    continue;
                }
                shown += 1;
                let checked = props.selected_authors.contains(&a.name);
                let name = a.name.clone();
                let tcb = callbacks.on_toggle_author.clone();
                list_box = list_box.child(
                    div()
                        .id(SharedString::from(format!("log-user-item-{shown}")))
                        .h(px(25.0))
                        .flex_shrink_0()
                        .px(px(6.0))
                        .rounded(px(4.0))
                        .hover(|s| s.bg(theme.list_selected))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(6.0))
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            tcb(name.clone(), window, cx);
                            cx.stop_propagation();
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .min_w_0()
                                .overflow_hidden()
                                .child(checkbox_visual(
                                    if checked {
                                        jetdiff_git_core::CheckState::Checked
                                    } else {
                                        jetdiff_git_core::CheckState::Unchecked
                                    },
                                    &theme,
                                ))
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_size(px(12.5))
                                        .text_color(if checked {
                                            theme.text_bright
                                        } else {
                                            theme.text_primary
                                        })
                                        .child(a.name.clone()),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(a.commit_count.to_string()),
                        ),
                );
            }
            if shown == 0 {
                list_box = list_box.child(
                    div()
                        .py(px(10.0))
                        .flex()
                        .justify_center()
                        .text_size(px(12.0))
                        .text_color(theme.text_muted)
                        .child("No matching authors"),
                );
            }
            Some(menu.child(list_box).into_any_element())
        }
        Some(LogFilterMenu::Date) => {
            let mut menu = div()
                .id("log-popover-date")
                .absolute()
                .top(px(40.0))
                .left(px(if has_sub_repos { 415.0 } else { 340.0 }))
                .w(px(176.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .rounded(px(10.0))
                .shadow_lg()
                .py(px(5.0))
                .flex()
                .flex_col()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());

            for preset in DateRangePreset::ALL_PRESETS {
                let active = props.selected_date == preset;
                let dcb = callbacks.on_select_date.clone();
                menu = menu.child(
                    div()
                        .id(SharedString::from(format!("log-date-{}", preset.short_label())))
                        .h(px(27.0))
                        .flex_shrink_0()
                        .px(px(10.0))
                        .mx(px(4.0))
                        .rounded(px(6.0))
                        .bg(if active {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(theme.list_selected))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .text_size(px(12.5))
                        .text_color(if active {
                            theme.text_bright
                        } else {
                            theme.text_primary
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            dcb(preset, window, cx);
                            cx.stop_propagation();
                        })
                        .child(preset.label()),
                );
            }
            Some(menu.into_any_element())
        }
        Some(LogFilterMenu::Paths) => {
            let search_q = props.path_search_query.trim();
            let matches = filter_repo_paths(
                search_q,
                props.top_level_dirs,
                props.tracked_dirs,
                props.tracked_files,
                40,
            );

            let mut menu = div()
                .id("log-popover-paths")
                .absolute()
                .top(px(40.0))
                .left(px(if has_sub_repos { 460.0 } else { 385.0 }))
                .w(px(360.0))
                .bg(theme.surface_elevated)
                .border_1()
                .border_color(theme.border_strong)
                .rounded(px(8.0))
                .shadow_lg()
                .p(px(6.0))
                .flex()
                .flex_col()
                .gap(px(5.0))
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(props.path_input.clone());

            let hint_text = if search_q.is_empty() {
                if props.tracked_files.is_empty() {
                    "Folders".to_string()
                } else {
                    format!(
                        "Folders · type to search {} folders & {} files",
                        props.tracked_dirs.len(),
                        props.tracked_files.len()
                    )
                }
            } else if matches.is_empty() {
                format!("No matches for \"{search_q}\" · Enter to filter raw path")
            } else {
                format!("{} matches · Enter to view history", matches.len())
            };
            menu = menu.child(
                div()
                    .px(px(6.0))
                    .text_size(px(10.5))
                    .text_color(theme.text_muted)
                    .child(hint_text),
            );

            if !matches.is_empty() {
                let mut results_box = div()
                    .id("log-paths-results")
                    .max_h(px(280.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap(px(1.0));
                for (idx, (path_str, is_dir)) in matches.into_iter().enumerate() {
                    let active = active_path == path_str;
                    let target_path = path_str.to_string();
                    let tip_path = target_path.clone();
                    let pcb = callbacks.on_set_path_quick.clone();
                    let (dir_part, name_part) = match path_str.rsplit_once('/') {
                        Some((d, f)) => (Some(d.to_string()), f.to_string()),
                        None => (None, path_str.to_string()),
                    };

                    let mut row = div()
                        .id(SharedString::from(format!("log-path-item-{idx}")))
                        .h(px(26.0))
                        .flex_shrink_0()
                        .px(px(6.0))
                        .rounded(px(4.5))
                        .bg(if active {
                            theme.list_selected
                        } else {
                            gpui::transparent_black()
                        })
                        .hover(|s| s.bg(theme.list_selected))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .overflow_hidden()
                        .tooltip(move |_, cx| {
                            let p = tip_path.clone();
                            cx.new(move |_| crate::ui_helpers::GittyTooltip::new(p, None))
                                .into()
                        })
                        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                            pcb(target_path.clone(), window, cx);
                            cx.stop_propagation();
                        })
                        .child(if is_dir {
                            folder_icon(true, &theme)
                        } else {
                            file_type_icon(path_str, &theme)
                        })
                        .child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.5))
                                .text_color(if active {
                                    theme.text_bright
                                } else {
                                    theme.text_primary
                                })
                                .whitespace_nowrap()
                                .child(name_part),
                        );
                    if let Some(dp) = dir_part {
                        row = row.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.0))
                                .text_color(theme.text_muted)
                                .child(dp),
                        );
                    }
                    results_box = results_box.child(row);
                }
                menu = menu.child(results_box);
            }
            Some(menu.into_any_element())
        }
        None => None,
    };

    // 2. Left Collapsible Branches Sidebar
    let branches_panel = if props.show_branches {
        let mut list = div()
            .id("log-branches-scroll")
            .w(px(196.0))
            .h_full()
            .flex_shrink_0()
            .bg(theme.panel_bg)
            .border_r_1()
            .border_color(theme.border)
            .flex()
            .flex_col()
            .py(px(6.0))
            .overflow_y_scroll()
            .track_scroll(props.branches_scroll);

        // "All Branches" item
        let on_sel_all = callbacks.on_select_branch.clone();
        let all_active = props.selected_branch.is_none();
        list = list.child(
            div()
                .id("log-all-branches")
                .h(px(26.0))
                .flex_shrink_0()
                .px(px(10.0))
                .mx(px(6.0))
                .rounded(px(6.0))
                .bg(if all_active {
                    theme.list_selected
                } else {
                    gpui::transparent_black()
                })
                .hover(|s| {
                    s.bg(if all_active {
                        theme.list_selected
                    } else {
                        theme.list_hover
                    })
                })
                .flex()
                .items_center()
                .text_size(px(12.0))
                .font_weight(if all_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if all_active {
                    theme.text_bright
                } else {
                    theme.text_primary
                })
                .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                    on_sel_all(None, window, cx);
                })
                .child("All Branches"),
        );

        // Local
        if !props.branches.local.is_empty() {
            list = list.child(section_header(
                format!("LOCAL ({})", props.branches.local.len()),
                &theme,
            ));
            for b in &props.branches.local {
                let active = props.selected_branch == Some(b.as_str());
                let is_head = props.branches.current.as_deref() == Some(b.as_str());
                let cb = callbacks.on_select_branch.clone();
                let rcb = callbacks.on_ref_context_menu.clone();
                let b_owned = b.clone();
                let b_ctx = b.clone();
                list = list.child(branch_item(
                    "local",
                    b,
                    active,
                    is_head,
                    theme.git_modified,
                    &theme,
                    move |w, cx| {
                        cb(Some(b_owned.clone()), w, cx);
                    },
                    move |pos, w, cx| {
                        rcb(LogRefKind::Local, b_ctx.clone(), is_head, pos, w, cx);
                    },
                ));
            }
        }

        // Remote
        if !props.branches.remote.is_empty() {
            list = list.child(section_header(
                format!("REMOTE ({})", props.branches.remote.len()),
                &theme,
            ));
            for b in &props.branches.remote {
                let active = props.selected_branch == Some(b.as_str());
                let cb = callbacks.on_select_branch.clone();
                let rcb = callbacks.on_ref_context_menu.clone();
                let b_owned = b.clone();
                let b_ctx = b.clone();
                list = list.child(branch_item(
                    "remote",
                    b,
                    active,
                    false,
                    theme.badge_remote_fg,
                    &theme,
                    move |w, cx| {
                        cb(Some(b_owned.clone()), w, cx);
                    },
                    move |pos, w, cx| {
                        rcb(LogRefKind::Remote, b_ctx.clone(), false, pos, w, cx);
                    },
                ));
            }
        }

        // Tags
        if !props.branches.tags.is_empty() {
            list = list.child(section_header(
                format!("TAGS ({})", props.branches.tags.len()),
                &theme,
            ));
            for t in &props.branches.tags {
                let active = props.selected_branch == Some(t.as_str());
                let cb = callbacks.on_select_branch.clone();
                let rcb = callbacks.on_ref_context_menu.clone();
                let t_owned = t.clone();
                let t_ctx = t.clone();
                list = list.child(branch_item(
                    "tag",
                    t,
                    active,
                    false,
                    theme.badge_tag_fg,
                    &theme,
                    move |w, cx| {
                        cb(Some(t_owned.clone()), w, cx);
                    },
                    move |pos, w, cx| {
                        rcb(LogRefKind::Tag, t_ctx.clone(), false, pos, w, cx);
                    },
                ));
            }
        }

        Some(list)
    } else {
        None
    };

    // 3. Center Virtualized Commit Graph List
    let commits_arc = props.commits.clone();
    let selected_set: HashSet<usize> = props.selected_commit_indices.iter().copied().collect();
    let on_click_commit = callbacks.on_click_commit.clone();
    let on_ctx_commit = callbacks.on_commit_context_menu.clone();
    let on_load_more = callbacks.on_load_more.clone();
    let row_h = metrics::LOG_ROW_HEIGHT;
    let commit_count = commits_arc.len();
    let total_list_rows = commit_count + usize::from(props.can_load_more);
    let loading_more = props.loading;

    let graph_list: AnyElement = if props.loading && commit_count == 0 {
        div()
            .flex_1()
            .bg(theme.editor_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme.text_muted)
            .child("Loading commit history…")
            .into_any_element()
    } else if commit_count == 0 {
        div()
            .flex_1()
            .bg(theme.editor_bg)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.5))
            .text_color(theme.text_muted)
            .child("No matching commits")
            .into_any_element()
    } else {
        uniform_list("log-commit-list", total_list_rows, move |range, _window, _cx| {
            range
                .map(|idx| {
                    if idx >= commit_count {
                        let more_cb = on_load_more.clone();
                        return div()
                            .id("log-load-more-row")
                            .h(px(row_h))
                            .w_full()
                            .bg(theme.editor_bg)
                            .hover(|s| s.bg(theme.list_hover))
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(12.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.border_focus)
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                if !loading_more {
                                    more_cb(window, cx);
                                }
                            })
                            .child(if loading_more {
                                "Loading more commits…"
                            } else {
                                "Load older commits…"
                            })
                            .into_any_element();
                    }
                    let c = &commits_arc[idx];
                    let is_selected = selected_set.contains(&idx);
                    let click_cb = on_click_commit.clone();
                    let ctx_cb = on_ctx_commit.clone();

                    let mut badges_row = div().flex().items_center().gap(px(4.0)).flex_shrink_0();
                    for r in c.refs.iter().take(3) {
                        let (bg, fg) = ref_badge_colors(&r.kind, &theme);
                        badges_row = badges_row.child(
                            div()
                                .px(px(5.0))
                                .h(px(16.0))
                                .rounded(px(3.0))
                                .bg(bg)
                                .flex()
                                .items_center()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(fg)
                                .child(r.name.clone()),
                        );
                    }

                    let row_bg = if is_selected {
                        theme.list_selected
                    } else {
                        theme.editor_bg
                    };
                    div()
                        .id(SharedString::from(format!("commit-row-{idx}")))
                        .h(px(row_h))
                        .w_full()
                        .bg(row_bg)
                        .hover(|s| {
                            s.bg(if is_selected {
                                theme.list_selected
                            } else {
                                theme.list_hover
                            })
                        })
                        .pr(px(10.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                            let cmd = ev.modifiers.platform || ev.modifiers.control;
                            let shift = ev.modifiers.shift;
                            click_cb(idx, cmd, shift, window, cx);
                        })
                        .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                            ctx_cb(idx, ev.position, window, cx);
                            cx.stop_propagation();
                        })
                        .child(render_graph_cell(c.graph.clone(), row_h, row_bg, theme))
                        .child(badges_row)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(12.5))
                                .text_color(if is_selected {
                                    theme.text_bright
                                } else {
                                    theme.text_primary
                                })
                                .child(c.subject.clone()),
                        )
                        .child(
                            div()
                                .w(px(108.0))
                                .flex_shrink_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_size(px(11.5))
                                .text_color(if is_selected {
                                    theme.text_bright
                                } else {
                                    theme.text_secondary
                                })
                                .child(c.author_name.clone()),
                        )
                        .child(
                            div()
                                .w(px(64.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .text_size(px(11.0))
                                .text_color(if is_selected {
                                    theme.text_primary
                                } else {
                                    theme.text_muted
                                })
                                .child(c.relative_time.clone()),
                        )
                        .child(
                            div()
                                .w(px(58.0))
                                .flex_shrink_0()
                                .flex()
                                .justify_end()
                                .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                                .text_size(px(11.0))
                                .text_color(if is_selected {
                                    theme.text_bright
                                } else {
                                    theme.line_number_active
                                })
                                .child(c.short_hash.clone()),
                        )
                        .into_any_element()
                })
                .collect()
        })
        .track_scroll(props.scroll_handle)
        .size_full()
        .into_any_element()
    };

    // 4. Right Commit Changed Files Tree Panel (310px)
    let mut detail_header = div()
        .w_full()
        .px(px(10.0))
        .py(px(8.0))
        .bg(theme.toolbar_bg)
        .border_b_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .gap(px(4.0));

    match props.selected_commit_indices {
        indices if indices.len() >= 2 => {
            let clear_cb = callbacks.on_clear_selection.clone();
            detail_header = detail_header
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.git_modified)
                                .child(format!("{} commits selected", indices.len())),
                        )
                        .child(
                            toolbar_pill("Single", false, &theme).on_mouse_down(
                                MouseButton::Left,
                                move |_, window, cx| clear_cb(window, cx),
                            ),
                        ),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.text_muted)
                        .child(format!(
                            "{} files changed across selected commits",
                            props.commit_files.len()
                        )),
                );
        }
        [idx] => {
            if let Some(c) = props.commits.get(*idx) {
                let copy_cb = callbacks.on_copy_commit_hash.clone();
                let full_hash = c.hash.clone();
                let body_text = props.selected_commit_full_message.and_then(|full| {
                    let trimmed = full.trim();
                    let rest = trimmed
                        .split_once('\n')
                        .map(|(_, r)| r.trim())
                        .unwrap_or("");
                    (!rest.is_empty()).then(|| rest.to_string())
                });
                detail_header = detail_header
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.text_bright)
                            .child(c.subject.clone()),
                    )
                    .when_some(body_text, |el, body| {
                        el.child(
                            div()
                                .id("log-commit-body-scroll")
                                .w_full()
                                .max_h(px(74.0))
                                .overflow_y_scroll()
                                .px(px(6.0))
                                .py(px(4.0))
                                .rounded(px(4.5))
                                .bg(theme.editor_bg)
                                .border_1()
                                .border_color(theme.border)
                                .text_size(px(11.0))
                                .text_color(theme.text_secondary)
                                .child(body),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .text_size(px(11.0))
                            .text_color(theme.text_muted)
                            .child(
                                div()
                                    .id("log-detail-copy-hash")
                                    .px(px(4.0))
                                    .py(px(1.0))
                                    .rounded(px(3.5))
                                    .hover(|s| s.bg(theme.list_hover))
                                    .cursor_pointer()
                                    .font(code_font(FontWeight::NORMAL, FontStyle::Normal))
                                    .text_color(theme.badge_branch_fg)
                                    .tooltip(|_, cx| {
                                        cx.new(|_| {
                                            crate::ui_helpers::GittyTooltip::new(
                                                "Copy Commit Hash",
                                                None,
                                            )
                                        })
                                        .into()
                                    })
                                    .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                        copy_cb(full_hash.clone(), window, cx);
                                        cx.stop_propagation();
                                    })
                                    .child(c.short_hash.clone()),
                            )
                            .child(c.author_name.clone())
                            .child(c.relative_time.clone())
                            .child(format!("• {} files", props.commit_files.len())),
                    );
            }
        }
        _ => {
            detail_header = detail_header.child(
                div()
                    .text_size(px(12.0))
                    .text_color(theme.text_muted)
                    .child("Select a commit to inspect changed files"),
            );
        }
    }

    let mut flat_log_rows: Vec<FlatLogTreeRow> = Vec::new();
    collect_flat_log_rows(
        props.commit_file_tree,
        0,
        props.collapsed_dirs,
        &mut flat_log_rows,
    );
    let flat_log_rows = Arc::new(flat_log_rows);
    let log_file_row_count = flat_log_rows.len();
    let selected_log_owned = props.selected_log_file.map(str::to_string);
    let on_toggle_dir = callbacks.on_toggle_log_dir.clone();
    let on_select_file = callbacks.on_select_log_file.clone();
    let on_file_ctx = callbacks.on_log_file_context_menu.clone();

    let files_list_el = uniform_list(
        "log-files-uniform-list",
        log_file_row_count,
        move |range, _window, _cx| {
            range
                .map(|idx| match &flat_log_rows[idx] {
                    FlatLogTreeRow::Dir {
                        name,
                        full_path,
                        file_count,
                        depth,
                        collapsed,
                    } => {
                        let indent = 8.0 + *depth as f32 * 14.0;
                        let dir_key = full_path.clone();
                        let toggle_cb = on_toggle_dir.clone();
                        div()
                            .h(px(metrics::TREE_ROW_HEIGHT))
                            .w_full()
                            .flex_shrink_0()
                            .pl(px(indent))
                            .pr(px(8.0))
                            .hover(|s| s.bg(theme.list_hover))
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .overflow_hidden()
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                toggle_cb(dir_key.clone(), window, cx);
                            })
                            .child(tree_chevron(*collapsed, &theme))
                            .child(folder_icon(*collapsed, &theme))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_size(px(13.0))
                                    .text_color(theme.text_secondary)
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.5))
                                    .text_color(theme.text_muted)
                                    .child(format!("{file_count}")),
                            )
                            .into_any_element()
                    }
                    FlatLogTreeRow::File { name, file, depth } => {
                        let indent = 8.0 + *depth as f32 * 14.0 + 12.0;
                        let is_selected = selected_log_owned.as_deref() == Some(file.path.as_str());
                        let file_clone = file.clone();
                        let file_ctx = file.clone();
                        let sel_cb = on_select_file.clone();
                        let fctx_cb = on_file_ctx.clone();
                        let status_color = file_status_color(file.status, &theme);
                        div()
                            .h(px(metrics::TREE_ROW_HEIGHT))
                            .w_full()
                            .flex_shrink_0()
                            .pl(px(indent))
                            .pr(px(8.0))
                            .bg(if is_selected {
                                theme.list_selected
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
                            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                                sel_cb(file_clone.clone(), window, cx);
                            })
                            .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
                                fctx_cb(file_ctx.clone(), ev.position, window, cx);
                                cx.stop_propagation();
                            })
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
                                    .child(name.clone()),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(status_color)
                                    .child(file.status.short_label()),
                            )
                            .into_any_element()
                    }
                })
                .collect()
        },
    )
    .track_scroll(props.files_scroll)
    .size_full();

    let files_panel = div()
        .w(px(310.0))
        .h_full()
        .flex_shrink_0()
        .bg(theme.panel_bg)
        .border_l_1()
        .border_color(theme.border)
        .flex()
        .flex_col()
        .child(detail_header)
        .child(div().flex_1().min_h_0().w_full().py(px(4.0)).child(files_list_el));

    let mut top_split = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .overflow_hidden();

    if let Some(bp) = branches_panel {
        top_split = top_split.child(bp);
    }
    top_split = top_split
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .bg(theme.editor_bg)
                .child(graph_list),
        )
        .child(files_panel);

    let close_menu_cb = callbacks.on_toggle_filter_menu.clone();
    let has_popover = filter_popover.is_some();
    let mut root = div()
        .relative()
        .flex_1()
        .size_full()
        .min_h_0()
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| {
            if has_popover {
                close_menu_cb(None, window, cx);
            }
        })
        .child(filter_bar);

    if let Some(diff_el) = props.diff_element {
        // Proportional split: gracefully adapts when window is resized shorter
        root = root
            .child(
                div()
                    .flex_1()
                    .min_h(px(120.0))
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(top_split),
            )
            .child(div().h(px(1.0)).w_full().flex_shrink_0().bg(theme.border_strong))
            .child(
                div()
                    .flex_1()
                    .min_h(px(140.0))
                    .w_full()
                    .flex()
                    .overflow_hidden()
                    .child(diff_el),
            );
    } else {
        root = root.child(top_split);
    }

    if let Some(pop) = filter_popover {
        root = root.child(pop);
    }

    root.into_any_element()
}

fn section_header(title: String, theme: &JetBrainsDarkTheme) -> AnyElement {
    div()
        .flex_shrink_0()
        .mt(px(8.0))
        .mb(px(2.0))
        .px(px(12.0))
        .text_size(px(10.0))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme.text_muted)
        .child(title)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn branch_item(
    kind_prefix: &'static str,
    name: &str,
    active: bool,
    is_head: bool,
    dot_color: gpui::Hsla,
    theme: &JetBrainsDarkTheme,
    on_click: impl Fn(&mut Window, &mut App) + 'static,
    on_right_click: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
) -> AnyElement {
    div()
        .id(SharedString::from(format!("log-ref-{kind_prefix}-{name}")))
        .h(px(25.0))
        .flex_shrink_0()
        .px(px(10.0))
        .mx(px(6.0))
        .rounded(px(6.0))
        .bg(if active {
            theme.list_selected
        } else {
            gpui::transparent_black()
        })
        .hover(|s| {
            s.bg(if active {
                theme.list_selected
            } else {
                theme.list_hover
            })
        })
        .flex()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, move |_, window, cx| on_click(window, cx))
        .on_mouse_down(MouseButton::Right, move |ev, window, cx| {
            on_right_click(ev.position, window, cx);
            cx.stop_propagation();
        })
        .child(
            div()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(3.0))
                .flex_shrink_0()
                .bg(dot_color),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(12.0))
                .font_weight(if is_head || active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .text_color(if active || is_head {
                    theme.text_bright
                } else {
                    theme.text_primary
                })
                .child(name.to_string()),
        )
        .into_any_element()
}

enum FlatLogTreeRow {
    Dir {
        name: String,
        full_path: String,
        file_count: usize,
        depth: usize,
        collapsed: bool,
    },
    File {
        name: String,
        file: ChangedFile,
        depth: usize,
    },
}

fn collect_flat_log_rows(
    nodes: &[FileTreeNode],
    depth: usize,
    collapsed_dirs: &HashSet<String>,
    out: &mut Vec<FlatLogTreeRow>,
) {
    for node in nodes {
        match node {
            FileTreeNode::Directory {
                name,
                full_path,
                children,
                file_count,
            } => {
                let collapsed = collapsed_dirs.contains(full_path);
                out.push(FlatLogTreeRow::Dir {
                    name: name.clone(),
                    full_path: full_path.clone(),
                    file_count: *file_count,
                    depth,
                    collapsed,
                });
                if !collapsed {
                    collect_flat_log_rows(children, depth + 1, collapsed_dirs, out);
                }
            }
            FileTreeNode::File { name, file } => {
                out.push(FlatLogTreeRow::File {
                    name: name.clone(),
                    file: file.clone(),
                    depth,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_repo_paths_supports_nested_dirs_and_files() {
        let top_dirs = vec!["crates".to_string(), "docs".to_string()];
        let files = vec![
            "crates/app/src/app_view.rs".to_string(),
            "crates/app/src/diff_pane.rs".to_string(),
            "docs/app_view_notes.md".to_string(),
            "Cargo.toml".to_string(),
        ];
        let all_dirs = extract_tracked_dirs(&files);
        assert_eq!(
            all_dirs,
            vec!["crates", "crates/app", "crates/app/src", "docs"]
        );

        // Empty query returns top-level folders
        let empty = filter_repo_paths("", &top_dirs, &all_dirs, &files, 10);
        assert_eq!(empty, vec![("crates", true), ("docs", true)]);

        // Searching a nested folder name ranks that folder first
        let nested_dir = filter_repo_paths("src", &top_dirs, &all_dirs, &files, 10);
        assert_eq!(nested_dir[0], ("crates/app/src", true));

        // Exact filename ranks first
        let exact = filter_repo_paths("app_view.rs", &top_dirs, &all_dirs, &files, 10);
        assert_eq!(exact[0], ("crates/app/src/app_view.rs", false));

        // Multi-token path + filename query matches cleanly
        let multi = filter_repo_paths("app diff", &top_dirs, &all_dirs, &files, 10);
        assert_eq!(multi, vec![("crates/app/src/diff_pane.rs", false)]);

        // Windows backslash paths pasted from Explorer/IDE match Git forward-slash paths
        let win_path = filter_repo_paths(r"crates\app\src\app_view.rs", &top_dirs, &all_dirs, &files, 10);
        assert_eq!(win_path, vec![("crates/app/src/app_view.rs", false)]);
    }
}
