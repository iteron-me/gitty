<div align="center">

# Gitty

**A native Git client for macOS & Windows modeled after the JetBrains Git workflow, built with Rust and GPUI.**

English | [简体中文](README.zh-CN.md) | [Changelog](CHANGELOG.md)

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#installation)
[![Windows](https://img.shields.io/badge/Windows-x64-0078D6?logo=windows)](#installation)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#build-from-source)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty extracts the core JetBrains Git workflow — Changes, Side-by-Side Diff, Blame, Stash, Multi-Worktree Review, and Git Log — into a standalone native desktop app powered by GPU rendering, without the overhead of a full IDE or Electron.

![Gitty Side-by-Side Diff (Dark & Light)](docs/screenshots/hero-split.png)

## Features

- **Side-by-Side Diff & Inline Editing** — Per-hunk staging/rollback, draggable split divider, word-level highlights, Tree-sitter syntax, image preview, and direct right-pane editing with auto-save.
- **AI Commit Message** — Generate commit messages in one click (`✦ AI`) strictly from checked files and selected hunks. Auto-detects local `Claude`, `Codex`, and `Gemini` CLIs with automatic fallback, or connects to any OpenAI-compatible API (OpenAI, DeepSeek, Ollama) with `Auto / 中文 / EN` language options.
- **AI Review Notes** — Add inline single-line, multi-line (`⌘⇧C`), or file-level review notes while auditing diffs, copy them as a structured Markdown prompt with line-numbered code context for any AI coding agent, and automatically collapse notes as `Updated` once edits land.
- **Baseline Snapshot & Incremental Review** — Pin the current working tree at any time via the sidebar **Pin** icon (or automatically when copying AI review notes) to create a zero-side-effect baseline snapshot, then switch to **`Since HH:MM`** to inspect only subsequent edits and revert individual hunks (`»`) back to the snapshot.
- **Multi-Worktree Review & Merge** — Automatically tracks all linked worktrees with live `uncommitted` / `commits` / `Merged` status badges. Review any worktree in **`All vs main`** mode (unifying committed + uncommitted changes with inline editing & AI Review Notes), then **`Merge into main…`** via Squash, Merge Commit, or Rebase with optional auto-cleanup and conflict protection.
- **Git Blame, Log & Stash** — Per-line Blame heat-map with click-to-jump into Git Log, single-file & directory history (`--follow`), `Text / User / Date / Paths` filters, multi-commit inspection, native Stash, and sub-repository support.
- **Multi-Window, Fast & Native** — Pure Rust + GPUI, single-process multi-window per project (`gitty .` opens a new window for different projects and focuses/switches in-place for the same repo), Light / Dark / System themes, and one-click `gitty` CLI installation.

## Screenshots

### AI Review Notes, Prompt Export & Incremental Snapshot

![AI Review Notes, Prompt Export, and Baseline Snapshot](docs/screenshots/ai-review.png)

### Multi-Worktree Review & Merge

![Multi-Worktree Review and Merge](docs/screenshots/worktree-review.png)

### Light Mode & Git Blame

![Light Mode and Git Blame](docs/screenshots/blame-light.png)

### Git Log & Branch Graph

![Git Log and Branch Graph](docs/screenshots/git-log.png)

## Installation

### macOS (Apple Silicon)

1. Download the latest `.dmg` from [GitHub Releases](https://github.com/iteron-me/gitty/releases) and drag **Gitty.app** to **Applications**.
2. If macOS Gatekeeper warns on first launch (ad-hoc signed build), run:
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
3. **CLI (`gitty .`)**: Click the `>_` icon in the top-right bar to install the `gitty` command.

### Windows (x64)

1. Download and run `Gitty-v*-windows-x64-setup.exe` from [GitHub Releases](https://github.com/iteron-me/gitty/releases) (automatically adds `gitty` CLI to `PATH`), or extract the portable `.zip`.
2. Requires [Git for Windows](https://git-scm.com/download/win) on `PATH`.

### Build from Source

Requires Rust stable (`edition = "2024"`).

```bash
# macOS
./scripts/bundle_macos.sh && ./scripts/install.sh

# Windows (PowerShell)
./scripts/package_windows.ps1
```
