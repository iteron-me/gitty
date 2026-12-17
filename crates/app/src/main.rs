#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

mod ai_commit;
mod app_view;
mod code_editor;
mod diff_pane;
mod ipc;
mod log_pane;
mod review;
mod text_input;
mod ui_helpers;
mod updater;
mod watcher;

use std::path::PathBuf;

#[cfg(target_os = "macos")]
use gpui::point;
use gpui::{
    App, Bounds, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions, prelude::*, px, size,
};
use jetdiff_theme::register_embedded_fonts;

use crate::app_view::{
    ActiveView, AddReviewComment, CloseWindow, EscapeAction, ExecuteCommit, FocusCommitMessage,
    JetDiffApp, LaunchOptions, NextDiff, OpenRepository, PrevDiff, QuitApp, RedoAction,
    RefreshRepo, RollbackSelected, SaveInlineEdits, SavedWindowGeometry, SwitchToCommit,
    SwitchToLog, ThemePreference, ToggleFind, ToggleMaximizeDiff, UndoAction, ZoomIn, ZoomOut,
    ZoomReset, load_saved_window_geometry, normalize_optional_initial_path,
};
#[cfg(target_os = "macos")]
use crate::app_view::{HideApp, MinimizeWindow};

fn parse_cli_args() -> (LaunchOptions, bool, Option<PathBuf>) {
    let mut path: Option<PathBuf> = None;
    let mut initial_view = ActiveView::Commit;
    let mut compare_top_two = false;
    let mut select_file: Option<String> = None;
    let mut initial_blame = false;
    let mut initial_stash = false;
    let mut force_welcome = false;
    let mut initial_theme: Option<ThemePreference> = None;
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
        KeyBinding::new("cmd-d", ToggleMaximizeDiff, None),
        KeyBinding::new("cmd-alt-z", RollbackSelected, None),
        KeyBinding::new("cmd-k", FocusCommitMessage, None),
        KeyBinding::new("cmd-enter", ExecuteCommit, None),
        KeyBinding::new("cmd-f", ToggleFind, None),
        KeyBinding::new("cmd-shift-c", AddReviewComment, None),
        KeyBinding::new("escape", EscapeAction, None),
        KeyBinding::new("cmd-1", SwitchToCommit, None),
        KeyBinding::new("cmd-2", SwitchToLog, None),
        KeyBinding::new("cmd-=", ZoomIn, None),
        KeyBinding::new("cmd-+", ZoomIn, None),
        KeyBinding::new("cmd--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomReset, None),
        KeyBinding::new("cmd-o", OpenRepository, None),
        KeyBinding::new("cmd-r", RefreshRepo, None),
        KeyBinding::new("cmd-s", SaveInlineEdits, None),
        KeyBinding::new("cmd-z", UndoAction, None),
        KeyBinding::new("cmd-shift-z", RedoAction, None),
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
        KeyBinding::new("ctrl-d", ToggleMaximizeDiff, None),
        KeyBinding::new("ctrl-alt-z", RollbackSelected, None),
        KeyBinding::new("ctrl-k", FocusCommitMessage, None),
        KeyBinding::new("ctrl-enter", ExecuteCommit, None),
        KeyBinding::new("ctrl-f", ToggleFind, None),
        KeyBinding::new("ctrl-shift-c", AddReviewComment, None),
        KeyBinding::new("escape", EscapeAction, None),
        KeyBinding::new("ctrl-1", SwitchToCommit, None),
        KeyBinding::new("ctrl-2", SwitchToLog, None),
        KeyBinding::new("ctrl-=", ZoomIn, None),
        KeyBinding::new("ctrl-+", ZoomIn, None),
        KeyBinding::new("ctrl--", ZoomOut, None),
        KeyBinding::new("ctrl-0", ZoomReset, None),
        KeyBinding::new("ctrl-o", OpenRepository, None),
        KeyBinding::new("ctrl-r", RefreshRepo, None),
        KeyBinding::new("ctrl-s", SaveInlineEdits, None),
        KeyBinding::new("ctrl-z", UndoAction, None),
        KeyBinding::new("ctrl-shift-z", RedoAction, None),
        KeyBinding::new("ctrl-y", RedoAction, None),
        KeyBinding::new("ctrl-q", QuitApp, None),
        KeyBinding::new("ctrl-w", CloseWindow, None),
    ]);
}

fn main() {
    let (launch_opts, isolated, snapshot_out) = parse_cli_args();
    #[cfg(not(feature = "snapshot"))]
    let _ = &snapshot_out;

    // Single-instance IPC fast path: forward path to running Gitty and exit immediately.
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

    let (ipc_rx, _ipc_guard) = match ipc_bundle {
        Some((rx, guard)) => (Some(rx), Some(guard)),
        None => (None, None),
    };

    gpui_platform::application()
        .with_quit_mode(gpui::QuitMode::LastWindowClosed)
        .run(move |cx: &mut App| {
            if let Err(err) = register_embedded_fonts(cx.text_system()) {
                eprintln!("Gitty: failed to load embedded JetBrains Mono fonts: {err}");
            }

            bind_jetbrains_shortcuts(cx);

            let geom = if snapshot_out.is_some() {
                SavedWindowGeometry {
                    width: 1420.0,
                    height: 880.0,
                    maximized: false,
                }
            } else {
                load_saved_window_geometry()
            };
            let bounds = Bounds::centered(None, size(px(geom.width), px(geom.height)), cx);
            let window_bounds = if geom.maximized {
                WindowBounds::Maximized(bounds)
            } else {
                WindowBounds::Windowed(bounds)
            };
            let opts = launch_opts.clone();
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
            let opening = cx.open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    titlebar,
                    focus: true,
                    show: true,
                    ..Default::default()
                },
                move |window, cx| cx.new(|cx| JetDiffApp::new(opts, ipc_rx, _ipc_guard, window, cx)),
            );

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
