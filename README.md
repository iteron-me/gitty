<div align="center">

# Gitty

**A native macOS Git client modeled after the JetBrains Git workflow, built with Rust and GPUI.**

English | [简体中文](README.zh-CN.md)

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#installation)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#build-from-source)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty extracts the core JetBrains Git workflow — Changes, Side-by-Side Diff, Blame, Stash, and Git Log — into a standalone native macOS app powered by Metal GPU rendering, without the overhead of a full IDE or Electron.

![Gitty Side-by-Side Diff](docs/screenshots/diff-dark.png)

## Features

- **Side-by-Side Diff & Inline Editing** — Per-hunk staging/rollback, word-level highlights, Tree-sitter syntax, image preview, and direct right-pane editing with auto-save.
- **Git Blame** — Per-line recency heat-map with click-to-jump into Git Log.
- **Git Log & Stash** — Multi-branch graph, `Text / User / Date / Paths` filters, multi-commit inspection, native Stash, and sub-repository support.
- **System `git` Backend** — Full compatibility with SSH, GPG signing, hooks, and worktrees.
- **Fast & Native** — Pure Rust + GPUI (~13 MB `.app`), Light / Dark / System themes, and one-click `gitty` CLI installation.

## Screenshots

![Light Mode and Git Blame](docs/screenshots/blame-light.png)

![Git Log and Branch Graph](docs/screenshots/git-log.png)

## Installation

### DMG (macOS Apple Silicon)

1. Download the latest `.dmg` from [GitHub Releases](https://github.com/iteron-me/gitty/releases) and drag **Gitty.app** to **Applications**.
2. If macOS Gatekeeper warns on first launch (ad-hoc signed build), run:
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
3. **CLI (`gitty .`)**: Click the `>_` icon in Gitty's top-right bar to install the `gitty` command automatically (the icon disappears once installed).

### Build from Source

Requires Rust stable (`edition = "2024"`) and macOS 13+.

```bash
./scripts/bundle_macos.sh && ./scripts/install.sh
```
