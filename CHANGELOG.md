# Changelog

All notable changes to **Gitty** are documented in this file.

## [v0.0.7]

- **AI Commit Message Generator**:
  - Added one-click **`✦ AI`** split trigger in the Commit Box to generate commit messages directly from currently checked files and partial hunk selections, referencing recent repository commit style while skipping lockfiles and binary noise.
  - Added a configurable **AI Commit Settings** modal supporting **`Auto`** (with automatic fallback across detected backends and subprocess timeouts), local CLIs (**Claude**, **Codex**, **Gemini**), and **Custom OpenAI-Compatible API** (with one-click **OpenAI**, **DeepSeek**, and **Ollama** presets) plus `Auto / 中文 / EN` language options.
- **Overhauled Commit Box & Text Input**:
  - Rebuilt `TextInput` on GPUI's native `TextLayout` for accurate glyph-level clicking and drag-selection across wrapped lines, explicit `\n` newlines, and mixed CJK/ASCII text.
  - Added window-level drag-selection with smooth edge auto-scroll, crisp GPU vector caret rendering, vertical `↑`/`↓` cursor navigation preserving target column, line-aware `Home`/`End`/`⌘←`/`⌘→`/`⌘⌫`/triple-click shortcuts, and caret-anchored IME positioning.
- **Diff Navigation & UI Polish**:
  - Fixed Diff hunk/file stepping (`↓` / `F7`, `← X/N files →`) to strictly follow the left sidebar's visual tree order and guard rapid clicks during async Diff loads.
  - Restored the native arrow cursor across Commit, Stash, and Log sidebar/list rows.

## [v0.0.6]

- **Single-File & Directory History**:
  - Added one-click **Show File History** button (clock icon) in the Diff toolbar across Commit, Stash, and Log views, plus updated the left file-tree context menu entry (fixing sub-repository path preservation).
  - Enabled automatic `git log --follow` for single-file history so renames and file moves are tracked seamlessly, automatically locking and opening the target file's Diff as you step through commits.
  - Upgraded the Git Log **`Paths`** filter popover to live-search **all tracked files and nested subdirectories** (`git ls-files`), distinguishing `File:` vs `Dir:` filter chips.
- **Popover & Interaction Polish**:
  - Fixed missing hover highlights in Log filter dropdowns (`Paths`, `Repo`, `User`, `Date`) and added `.occlude()` to all floating popovers/menus so hover events no longer bleed through to underlying lists.

## [v0.0.5]

- **AI Review Notes (Inline Code Annotations)**:
  - Annotate any single line, multi-line selection, or whole file with inline `✦` review cards (`⌘⇧C` / `Ctrl+⇧C`), export structured Markdown prompts from the top-bar `[✦ N | Copy]` capsule, and track automatic `Pending → Copied → Updated` status as your AI agent edits disk files.
- **Left Sidebar Multi-Select**:
  - Added `⌘+Click` / `Ctrl+Click` and `⇧+Click` multi-selection in Changes with batch **Add to Git**, **Stash**, **Rollback**, **Delete**, and **Copy Paths**.
- **Draggable Side-by-Side Diff Split & Drag-Select Polish**:
  - Added draggable left/right divider border lines to resize Side-by-Side Diff panes (`20%–80%`, double-click to reset `50/50`).
  - Upgraded multi-line code drag-selection to window-level tracking with smooth edge auto-scroll so dragging into the gutter, opposite pane, or sidebar never stalls.
  - Added window size/maximized persistence and bumped default window size to `1600 × 980`.
- **Scroll Stability**:
  - Eliminated overscroll jitter on inline cards and center-gutter controls by clamping scroll reads and syncing dual panes synchronously.

## [v0.0.4]

- **Branch Switcher & Toolbar Refresh**:
  - Added interactive Branch Checkout & Create popover in the top bar.
  - Updated Pull/Push toolbar icons to JetBrains diagonal style and refined flat `Commit ⌘↵` / `Commit & Push` action buttons and hover states.
- **Performance**:
  - Parallelized and offloaded syntax highlighting for faster Diff switching on large files.

## [v0.0.3]

- **In-App Auto Updater**:
  - Added version pill in the top-right bar with one-click GitHub Release check, download, SHA-256 verification, and restart-to-update flow.
- **Sub-Repository Sync**:
  - Aggregated ahead/behind commit counts across root and sub-repositories and ordered Push/Pull bottom-up so submodule commits land cleanly before the parent repo.

## [v0.0.2]

- **Windows Support**:
  - Added full Windows x64 compatibility, Inno Setup installer, portable ZIP package, and dual-platform CI releases.
- **Sidebar Responsiveness**:
  - Added optimistic file updates, targeted status refreshes, and parallel repository metadata loading.

## [v0.0.1]

- **Initial Release**:
  - Native Rust + GPUI Git client featuring Commit & Staging, Side-by-Side / Unified Diff with inline editing, Git Blame, Git Stash, Git Log graph, Light/Dark/System themes, and one-click `gitty` CLI installation.
