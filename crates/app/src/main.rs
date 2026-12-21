#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod ai_commit;
mod app_view;
mod code_editor;
mod diff_pane;
mod external_editor;
mod ipc;
mod log_pane;
mod merge_pane;
mod push_modal;
mod release_notes;
mod review;
mod text_input;
mod ui_helpers;
mod updater;
mod watcher;

use std::path::PathBuf;

use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowHandle, WindowId, WindowOptions,
    prelude::*, px, size,
};
#[cfg(target_os = "macos")]
use gpui::point;
use jetdiff_git_core::{discover_repo_root, git_common_dir};
use jetdiff_theme::register_embedded_fonts;

use crate::app_view::{
    ActiveView, AddReviewComment, CloseWindow, EscapeAction, ExecuteCommit, FocusCommitMessage,
    JetDiffApp, JumpToSource, LaunchOptions, NewWindow, NextDiff, OpenPushModal, OpenRepository,
    ToggleShortcutsHelp,
    PrevDiff,
    QuitApp, RedoAction, RefreshRepo, RollbackSelected, SaveInlineEdits, SavedWindowGeometry,
    SwitchToCommit, SwitchToLog, ThemePreference, ToggleFileReviewed,
    ToggleFind, ToggleMaximizeDiff, UndoAction,
    ZoomIn, ZoomOut, ZoomReset, load_saved_window_geometry, normalize_optional_initial_path,
};
#[cfg(target_os = "macos")]
use crate::app_view::{HideApp, MinimizeWindow};

struct IpcGuardGlobal(Option<crate::ipc::IpcServerGuard>);
impl gpui::Global for IpcGuardGlobal {}

fn parse_cli_args() -> (LaunchOptions, bool, Option<PathBuf>) {
    let mut path: Option<PathBuf> = None;
    let mut initial_view = ActiveView::Commit;
    let mut compare_top_two = false;
    let mut select_file: Option<String> = None;
    let mut initial_blame = false;
    let mut initial_stash = false;
    let mut force_welcome = false;
    let mut initial_theme: Option<ThemePreference> = None;
    let mut show_release_notes = false;
    let mut isolated = false;
    let mut snapshot_out: Option<PathBuf> = None;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--view" => {
                if let Some(v) = args.next()
                    && v.eq_ignore_ascii_case("log")
                {
                    initial_view = ActiveView::Log;
                }
            }
            "--compare-top-two" => {
                compare_top_two = true;
                initial_view = ActiveView::Log;
            }
            "--select-file" => {
                select_file = args.next();
            }
            "--blame" => {
                initial_blame = true;
            }
            "--stash" => {
                initial_stash = true;
            }
            "--welcome" => {
                force_welcome = true;
            }
            "--theme" => {
                if let Some(t) = args.next() {
                    initial_theme = match t.to_ascii_lowercase().as_str() {
                        "light" => Some(ThemePreference::Light),
                        "dark" => Some(ThemePreference::Dark),
                        "system" | "auto" => Some(ThemePreference::System),
                        _ => None,
                    };
                }
            }
            "--release-notes" => {
                show_release_notes = true;
            }
            "--isolated" => {
                isolated = true;
            }
            "--snapshot-out" => {
                snapshot_out = args.next().map(PathBuf::from);
                isolated = true;
            }
            a if a.starts_with('-') => {}
            p => {
                path = Some(PathBuf::from(p));
            }
        }
    }

    let initial_path = if force_welcome {
        None
    } else {
        normalize_optional_initial_path(path)
    };

    (
        LaunchOptions {
            initial_path,
            initial_view,
            compare_top_two,
            select_file,
            initial_blame,
            initial_stash,
            initial_theme,
            persist_window_geometry: snapshot_out.is_none(),
            show_release_notes,
        },
        isolated,
        snapshot_out,
    )
}

#[cfg(target_os = "macos")]
fn bind_jetbrains_shortcuts(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f7", NextDiff, None),
        KeyBinding::new("shift-f7", PrevDiff, None),
        KeyBinding::new("f4", JumpToSource, None),
        KeyBinding::new("cmd-d", ToggleMaximizeDiff, None),
        KeyBinding::new("cmd-alt-z", RollbackSelected, None),
        KeyBinding::new("cmd-k", FocusCommitMessage, None),
        KeyBinding::new("cmd-shift-k", OpenPushModal, None),
        KeyBinding::new("cmd-enter", ExecuteCommit, None),
        KeyBinding::new("cmd-f", ToggleFind, None),
        KeyBinding::new("cmd-shift-c", AddReviewComment, None),
        KeyBinding::new("cmd-shift-r", ToggleFileReviewed, None),
        KeyBinding::new("escape", EscapeAction, None),
        KeyBinding::new("cmd-1", SwitchToCommit, None),
        KeyBinding::new("cmd-2", SwitchToLog, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
        KeyBinding::new("cmd-n", NewWindow, None),
        KeyBinding::new("cmd-o", OpenRepository, None),
        KeyBinding::new("cmd-r", RefreshRepo, None),
        KeyBinding::new("cmd-s", SaveInlineEdits, None),
        KeyBinding::new("cmd-z", UndoAction, None),
        KeyBinding::new("cmd-shift-z", RedoAction, None),
        KeyBinding::new("cmd-/", ToggleShortcutsHelp, None),
        KeyBinding::new("cmd-q", QuitApp, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-m", MinimizeWindow, None),
        KeyBinding::new("cmd-h", HideApp, None),
    ]);
}

#[cfg(not(target_os = "macos"))]
fn bind_jetbrains_shortcuts(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f7", NextDiff, None),
        KeyBinding::new("shift-f7", PrevDiff, None),
        KeyBinding::new("f4", JumpToSource, None),
        KeyBinding::new("ctrl-d", ToggleMaximizeDiff, None),
        KeyBinding::new("ctrl-alt-z", RollbackSelected, None),
        KeyBinding::new("ctrl-k", FocusCommitMessage, None),
        KeyBinding::new("ctrl-shift-k", OpenPushModal, None),
        KeyBinding::new("ctrl-enter", ExecuteCommit, None),
        KeyBinding::new("ctrl-f", ToggleFind, None),
        KeyBinding::new("ctrl-shift-c", AddReviewComment, None),
        KeyBinding::new("ctrl-shift-r", ToggleFileReviewed, None),
        KeyBinding::new("escape", EscapeAction, None),
        KeyBinding::new("ctrl-1", SwitchToCommit, None),
        KeyBinding::new("ctrl-2", SwitchToLog, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ZoomReset, None),
        KeyBinding::new("ctrl-n", NewWindow, None),
        KeyBinding::new("ctrl-o", OpenRepository, None),
        KeyBinding::new("ctrl-r", RefreshRepo, None),
        KeyBinding::new("ctrl-s", SaveInlineEdits, None),
        KeyBinding::new("ctrl-z", UndoAction, None),
        KeyBinding::new("ctrl-shift-z", RedoAction, None),
        KeyBinding::new("ctrl-y", RedoAction, None),
        KeyBinding::new("ctrl-/", ToggleShortcutsHelp, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("ctrl-w", CloseWindow, None),
    ]);
}

fn build_window_options(
    geom: SavedWindowGeometry,
    cascade_index: usize,
    cx: &App,
) -> WindowOptions {
    let mut bounds = Bounds::centered(None, size(px(geom.width), px(geom.height)), cx);
    if !geom.maximized && cascade_index > 0 {
        let step = ((cascade_index % 6) as f32) * 26.0;
        bounds.origin.x += px(step);
        bounds.origin.y += px(step);
    }
    let window_bounds = if geom.maximized {
        WindowBounds::Maximized(bounds)
    } else {
        WindowBounds::Windowed(bounds)
    };
    let titlebar = {
        #[cfg(target_os = "macos")]
        {
            Some(TitlebarOptions {
                title: Some("Gitty".into()),
                appears_transparent: true,
                traffic_light_position: Some(point(px(12.0), px(13.0))),
            })
        }
        #[cfg(not(target_os = "macos"))]
        {
            Some(TitlebarOptions {
                title: Some("Gitty".into()),
                appears_transparent: false,
                traffic_light_position: None,
            })
        }
    };
    WindowOptions {
        window_bounds: Some(window_bounds),
        titlebar,
        focus: true,
        show: true,
        ..Default::default()
    }
}

/// Open a brand-new independent Gitty window (sharing the single process & GPU context).
pub fn open_gitty_window(opts: LaunchOptions, cx: &mut App) {
    let geom = load_saved_window_geometry();
    let cascade_idx = cx.windows().len();
    let win_opts = build_window_options(geom, cascade_idx, cx);
    let opening = cx.open_window(win_opts, move |window, cx| {
        cx.new(|cx| JetDiffApp::new(opts, window, cx))
    });
    cx.spawn(async move |_| {
        if let Err(err) = opening.await {
            eprintln!("Gitty: failed to open window: {err}");
        }
    })
    .detach();
    cx.activate(true);
}

/// Route a project path according to Gitty's multi-window rules:
/// - Same repository (or any linked worktree of an already-open repository) -> focus & switch in that window.
/// - Empty Welcome window -> open in that Welcome window.
/// - Different project -> open a new independent window.
pub fn open_or_focus_project(
    path: PathBuf,
    requester_window: Option<WindowId>,
    cx: &mut App,
) {
    let path_display = path.display().to_string();
    cx.spawn(async move |cx| {
        let resolved = cx
            .background_executor()
            .spawn(async move {
                let root = discover_repo_root(&path)?;
                let common_dir = git_common_dir(&root).unwrap_or_else(|| root.clone());
                anyhow::Ok((root, common_dir))
            })
            .await;

        cx.update(|cx| {
            let live_windows: Vec<WindowHandle<JetDiffApp>> = cx
                .windows()
                .into_iter()
                .filter_map(|w| w.downcast::<JetDiffApp>())
                .collect();

            let (root, common_dir) = match resolved {
                Ok(v) => v,
                Err(_) => {
                    let msg = format!(
                        "“{path_display}” is not a Git repository. Please choose a folder containing a .git repository.",
                    );
                    let target = requester_window
                        .and_then(|id| live_windows.iter().find(|w| w.window_id() == id).copied())
                        .or_else(|| live_windows.first().copied());
                    if let Some(win) = target {
                        let _ = win.update(cx, |app, window, cx| {
                            app.show_open_repo_error(msg, cx);
                            window.activate_window();
                        });
                    }
                    return;
                }
            };

            // 1. Same repository family (exact root or linked worktree of the same repo) -> switch & focus that window
            for win in &live_windows {
                let is_same_project = win
                    .read_with(cx, |app, _| {
                        app.repo_common_dir() == Some(common_dir.as_path())
                            || app.repo_root() == Some(root.as_path())
                    })
                    .unwrap_or(false);
                if is_same_project {
                    let _ = win.update(cx, |app, window, cx| {
                        app.open_repository_path(root.clone(), cx);
                        window.activate_window();
                    });
                    cx.activate(true);
                    return;
                }
            }

            // 2. Empty Welcome window (prefer requester window if it's empty) -> reuse it
            let empty_win = requester_window
                .and_then(|id| live_windows.iter().find(|w| w.window_id() == id).copied())
                .filter(|w| w.read_with(cx, |app, _| app.repo_root().is_none()).unwrap_or(false))
                .or_else(|| {
                    live_windows
                        .iter()
                        .copied()
                        .find(|w| w.read_with(cx, |app, _| app.repo_root().is_none()).unwrap_or(false))
                });
            if let Some(win) = empty_win {
                let _ = win.update(cx, |app, window, cx| {
                    app.open_repository_path(root.clone(), cx);
                    window.activate_window();
                });
                cx.activate(true);
                return;
            }

            // 3. Different project -> open a brand-new independent window
            open_gitty_window(LaunchOptions::for_path(root), cx);
        });
    })
    .detach();
}

fn main() {
    let (launch_opts, isolated, snapshot_out) = parse_cli_args();
    #[cfg(not(feature = "snapshot"))]
    let _ = &snapshot_out;

    // Single-instance IPC fast path: forward path to running Gitty (which opens a new window or focuses existing) and exit.
    if !isolated
        && let Some(ref open_path) = launch_opts.initial_path
        && ipc::try_send_open_path(open_path)
    {
        return;
    }

    let ipc_bundle = if isolated {
        None
    } else {
        ipc::start_ipc_server()
    };

    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(err) = register_embedded_fonts(cx.text_system()) {
                eprintln!("Gitty: failed to load embedded JetBrains Mono fonts: {err}");
            }

            bind_jetbrains_shortcuts(cx);

            // Keep IPC server alive at App level across all windows (closing the first window never kills IPC!)
            if let Some((ipc_rx, ipc_guard)) = ipc_bundle {
                cx.set_global(IpcGuardGlobal(Some(ipc_guard)));
                cx.on_app_quit(|cx| {
                    if cx.has_global::<IpcGuardGlobal>() {
                        cx.global_mut::<IpcGuardGlobal>().0 = None;
                    }
                    async {}
                })
                .detach();

                cx.spawn(async move |cx| {
                    loop {
                        cx.background_executor()
                            .timer(std::time::Duration::from_millis(120))
                            .await;
                        let mut incoming = Vec::new();
                        while let Ok(p) = ipc_rx.try_recv() {
                            incoming.push(p);
                        }
                        if !incoming.is_empty() {
                            cx.update(|cx| {
                                for p in incoming {
                                    open_or_focus_project(p, None, cx);
                                }
                            });
                        }
                    }
                })
                .detach();
            }

            let geom = if snapshot_out.is_some() {
                SavedWindowGeometry {
                    width: 1420.0,
                    height: 880.0,
                    maximized: false,
                }
            } else {
                load_saved_window_geometry()
            };
            let opts = launch_opts.clone();
            let win_opts = build_window_options(geom, 0, cx);
            let opening = cx.open_window(win_opts, move |window, cx| {
                cx.new(|cx| JetDiffApp::new(opts, window, cx))
            });

            cx.spawn(async move |cx| {
                let handle = match opening.await {
                    Ok(h) => h,
                    Err(err) => {
                        eprintln!("Gitty: failed to open main window: {err}");
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };

                #[cfg(feature = "snapshot")]
                if let Some(out_path) = snapshot_out {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(900))
                        .await;
                    let _ = handle.update(cx, |_, window, _| {
                        match window.render_to_image() {
                            Ok(img) => {
                                if let Err(err) = img.save(&out_path) {
                                    eprintln!("JetDiff snapshot save failed: {err}");
                                } else {
                                    println!("SNAPSHOT_SAVED={}", out_path.display());
                                }
                            }
                            Err(err) => {
                                eprintln!("JetDiff render_to_image failed: {err}");
                            }
                        }
                    });
                    cx.update(|cx| cx.quit());
                }
                #[cfg(not(feature = "snapshot"))]
                let _ = handle;
            })
            .detach();

            cx.activate(true);
        });
}
