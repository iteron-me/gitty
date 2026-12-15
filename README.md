# Gitty

A fast, minimalist, native macOS Git Diff, Commit, Stash & Log client built with **Rust + GPUI** (Metal GPU rendering).

## Features

- **Focused IDE-Grade Workflow**: Dedicated **Changes / Stash** sidebar and **Git Log** history view without bloated dashboards.
- **JetBrains-Style Side-by-Side Diff**: Full-file context with center-adjacent line numbers, word-level diff highlights, inline right-pane editing with auto-save, Undo/Redo, and syntax highlighting (Rust, Kotlin, Java, XML, JS/TS, JSON, YAML, TOML, Python, and image diff preview).
- **Per-Line Git Blame**: Color-coded recency heat-map with click-to-jump into Git Log.
- **Multi-Repo & Submodule Support**: Automatically discovers nested Git repositories/submodules and supports bottom-up commits and multi-repo log filtering.
- **Native Git Stash**: Stash working changes, expand individual stashes to inspect diffs, and apply/pop/drop in place.
- **Light / Dark / System Theme**: Three-state theme switcher with embedded `JetBrains Mono` typography.
- **CLI Companion**: Launch any repository directly via `gitty .`.

## Installation

### Download Release (macOS Apple Silicon)

Download the latest `.dmg` from [GitHub Releases](https://github.com/iteron-me/gitty/releases), open it, and drag **Gitty.app** to **Applications**.

If macOS Gatekeeper warns about an unidentified developer on first launch (ad-hoc signed build), run:

```bash
xattr -cr /Applications/Gitty.app
```

Optional CLI installation:

```bash
mkdir -p ~/.local/bin
ln -sf /Applications/Gitty.app/Contents/Resources/bin/gitty ~/.local/bin/gitty
```

### Build from Source

Requires Rust stable (`edition = "2024"`) and macOS 13+.

```bash
# Build Gitty.app + install to /Applications/Gitty.app & ~/.local/bin/gitty
./scripts/bundle_macos.sh
./scripts/install.sh

# Or build a distributable DMG in dist/
./scripts/create_dmg.sh --build
```

## Release Process

Pushing a version tag matching `v*` (for example `v0.1.0`) triggers [`.github/workflows/release.yml`](.github/workflows/release.yml) to run workspace tests, build `Gitty.app`, package `Gitty-v<version>-macos-arm64.dmg` + `.sha256`, and publish a GitHub Release automatically.

To cut a release locally:

```bash
./scripts/release.sh 0.1.0
```
