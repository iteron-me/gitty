<div align="center">

# Gitty

**A native macOS Git client modeled after the JetBrains Git workflow, built with Rust and GPUI.**

English | [简体中文](README.zh-CN.md)

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#installation)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#build-from-source)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty extracts the core **JetBrains Git workflow** — Changes, Side-by-Side Diff, Blame, Stash, and Git Log — into a standalone native macOS application powered by Metal GPU rendering. Designed for fast diff review and everyday Git operations without the overhead of a full IDE or Electron, it pairs naturally with terminal-first and AI-assisted development workflows.

![Gitty Side-by-Side Diff in Dark Mode](docs/screenshots/diff-dark.png)

---

## Why Gitty?

- **JetBrains-Grade Side-by-Side Diff** — Full-file context with center-adjacent line numbers, curved hunk connectors, word-level change highlights, and one-click per-hunk staging (`✓`) or rollback (`»`).
- **Edit Inline While Reviewing** — Fix typos or tweak code directly in the right diff pane with auto-save, multi-line selection, and `⌘Z` / `⇧⌘Z` Undo/Redo — no context switching required.
- **Per-Line Git Blame Heat-Map** — Toggle inline `YYYY/M/D` blame annotations shaded by recency, and click any line to jump straight to that commit in Git Log.
- **Rich Syntax & Media Diffs** — Embedded `JetBrains Mono` typography with Tree-sitter highlighting (Kotlin, Rust, Java, XML, JS/TS, JSON, YAML, TOML, Python) plus side-by-side image diff previews.
- **Visual Git Log & Filtering** — Multi-branch lane graph, branch/tag tree, JetBrains-style `Text / User / Date / Paths` filters, and multi-commit selection to view aggregated file changes.
- **Native Stash & Sub-Repositories** — Dedicated `Changes | Stash` tabs, automatic discovery of nested sub-repositories/submodules, and a system `git` CLI backend (full support for SSH, GPG signing, hooks, and worktrees).
- **Light, Dark & System Themes** — One-click 3-state theme switcher in the top bar that adapts smoothly to macOS appearance.
- **Native Metal Performance** — Pure Rust + GPUI GPU rendering (~13 MB `.app`, ~4.5 MB `.dmg`), instant cold start, and smooth scrolling on large diffs.

---

## Screenshots

### Light Mode & Per-Line Git Blame
![Gitty Light Mode with Git Blame](docs/screenshots/blame-light.png)

### Git Log, Branch Graph & Filters
![Gitty Git Log and Branch Graph](docs/screenshots/git-log.png)

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `F7` / `⇧F7` | Next / previous diff hunk |
| `⌘1` / `⌘2` | Switch between Changes and Git Log |
| `⌘K` | Focus commit message |
| `⌘↵` | Commit selected changes |
| `⌘⌥Z` | Rollback selected file |
| `⌘D` | Toggle maximized diff view |
| `⌘F` | Find in diff |
| `⌘O` | Open repository |
| `⌘=` / `⌘-` / `⌘0` | Zoom code font size |

---

## Installation

### Download DMG (macOS Apple Silicon)

1. Download the latest `.dmg` from [GitHub Releases](https://github.com/iteron-me/gitty/releases).
2. Open the DMG and drag **Gitty.app** into **Applications**.
3. Since CI builds are ad-hoc signed, if macOS Gatekeeper warns on first launch, run:
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
4. **One-Click CLI Tool (`gitty .`)**: On launch, if the `gitty` command isn't installed yet, a terminal icon (`>_`) appears in the top-right bar — click it to install the CLI automatically (the icon disappears once installed).

### Build from Source

Requires Rust stable (`edition = "2024"`) and macOS 13+.

```bash
# Build Gitty.app and install to /Applications/Gitty.app + ~/.local/bin/gitty
./scripts/bundle_macos.sh
./scripts/install.sh

# Or package a distributable .dmg in dist/
./scripts/create_dmg.sh --build
```
