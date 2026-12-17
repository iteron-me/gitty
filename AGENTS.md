# Gitty Project Instructions

## Repository & Git Account Rules

- **GitHub Repository**: `https://github.com/iteron-me/gitty`
- **Local SSH Remote**: `git@github-iteron-me:iteron-me/gitty.git` (uses the `Host github-iteron-me` alias in `~/.ssh/config`)
- **Required Repo-Local Git Identity** (NEVER modify global `~/.gitconfig`):
  - `user.name = iteron-me`
  - `user.email = iteron.me@gmail.com`
- Before any commit or push, verify `git config --local user.name` is `iteron-me` and `git remote get-url origin` uses `github-iteron-me:iteron-me/gitty.git`.

## Build & Verification Commands

Make sure Cargo is on `PATH` (`export PATH="$HOME/.cargo/bin:$PATH"`):

- Lint: `cargo clippy --workspace --all-targets -- -D warnings`
- Test (native): `cargo test --workspace`
- Test (Windows CRLF simulation, REQUIRED after any `git-core` / `diff-engine` change):
  `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.autocrlf GIT_CONFIG_VALUE_0=true cargo test --workspace`
- Build local `.app`: `./scripts/bundle_macos.sh`
- Install locally (`/Applications/Gitty.app` + `~/.local/bin/gitty`): `./scripts/install.sh`
- Build local `.dmg`: `./scripts/create_dmg.sh --build`

> **Cross-platform test rule**: GitHub Actions `windows-latest` defaults to `core.autocrlf=true`. Any integration test reading working-tree files written by `git` (`checkout`, `merge`, `cherry-pick`, `reset`, etc.) MUST pass under both `core.autocrlf=false` and `core.autocrlf=true` (normalize `\r\n` when asserting content, or assert CRLF preservation explicitly).

## Release Workflow ("发布 xxx 版本")

Whenever the user asks to release a version (for example: **"发布 v0.1.0 版本"**, **"发布 0.2.0 版本"**, **"发个 v0.1.1"**):

1. **Normalize the version**:
   - Strip any leading `v` for SemVer (`VERSION`, e.g. `0.1.0`) and prefix `v` for the Git tag (`TAG`, e.g. `v0.1.0`).
   - Confirm `VERSION` is valid SemVer (`X.Y.Z` or `X.Y.Z-prerelease`).
2. **Pre-flight checks**:
   - Confirm current branch is `main` and working tree is clean (`git status --porcelain`). If there are uncommitted changes that belong to the release, ask or commit them cleanly first (do not silently discard user edits).
   - Confirm repo-local git identity is `iteron-me` / `iteron.me@gmail.com` and `origin` is `git@github-iteron-me:iteron-me/gitty.git`.
   - Confirm `TAG` does not already exist locally (`git tag -l "$TAG"`) or on remote (`git ls-remote --tags origin "refs/tags/$TAG"`).
   - Fetch/sync with `origin/main` (`git fetch origin --tags`) to avoid non-fast-forward push failures.
3. **Execute release**:
   - **3a. Update `CHANGELOG.md`**: Add a detailed, user-facing bilingual (`### English` + `### 简体中文`) `## [<TAG>]` section at the top of `CHANGELOG.md` following the **Changelog Specification** below, and commit it (`docs(changelog): add <TAG> release notes`) before cutting the release. Both `.github/workflows/release.yml` (GitHub Release description) and the in-app post-upgrade release notes modal (`crates/app/src/release_notes.rs`) parse `## [<TAG>]` directly from `CHANGELOG.md`, and `cargo test --workspace` verifies that the current version has a valid bilingual entry.
   - **3b. Run `./scripts/release.sh <VERSION>`** (automates version bump, local + remote cross-platform quality gates, and gated tag push):
     - **Version bump**: Updates `[workspace.package] version = "<VERSION>"` in root `Cargo.toml` (all workspace crates inherit `version.workspace = true`, and `scripts/bundle_macos.sh` reads `CFBundleShortVersionString` dynamically from `Cargo.toml` / `VERSION`).
     - **Local quality gates**: Runs `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, and `GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=core.autocrlf GIT_CONFIG_VALUE_0=true cargo test --workspace` (Windows CRLF simulation, also refreshes `Cargo.lock`). Aborts on any warning or test failure.
     - **Release commit & push `main` first**: Commits `Cargo.toml` / `Cargo.lock` with `chore(release): <TAG>` and pushes `main` to `origin` **before creating any tag**.
     - **Remote cross-platform CI gate (HARD GATE)**: Waits for GitHub Actions `CI` (`.github/workflows/ci.yml`: `check-macos` + `check-windows`, including Windows clippy, tests, installer build, and silent-install smoke test) to finish with `success` for the pushed `HEAD` commit. **NEVER create or push `<TAG>` while `CI` is pending or failed.**
     - **Annotated tag & push**: Only after `CI` passes on both macOS and Windows does the script create `git tag -a <TAG> -m "Release <TAG>"` and run `git push origin <TAG>`.
4. **CI & Release Verification**:
   - Pushing `v*` automatically triggers `.github/workflows/release.yml` on GitHub Actions (`macos-15` + `windows-latest`), which runs `cargo test --workspace`, packages `Gitty-<TAG>-macos-arm64.dmg`, `Gitty-<TAG>-windows-x64-setup.exe`, `Gitty-<TAG>-windows-x64-portable.zip` + `.sha256`, and publishes them to the GitHub Release.
   - Verify the triggered `release.yml` workflow status (`gh run list --repo iteron-me/gitty --workflow release.yml -L 3` / `gh run watch`) and report the pushed commit SHA, tag name, CI status, and direct links:
     - Actions: `https://github.com/iteron-me/gitty/actions`
     - Release: `https://github.com/iteron-me/gitty/releases/tag/<TAG>`
   - *(Optional)* If the user also wants the local machine updated, run `./scripts/bundle_macos.sh && ./scripts/install.sh`.

## Changelog Specification (`CHANGELOG.md`)

Because `CHANGELOG.md` is the single source of truth for both **GitHub Releases** and the **in-app post-upgrade release notes modal** (`crates/app/src/release_notes.rs`), every new version entry **MUST** strictly follow this structure:

```markdown
## [vX.Y.Z]

### English
#### New Features
- **Feature Title**: One-sentence summary of what the user can do and where to find it.
  - Key workflow detail, shortcut (`⌘⇧C`), or UI entry point (`Pin` button in sidebar toolbar).
#### Improvements
- **Improvement Title**: User-visible enhancement and why it helps.
#### Bug Fixes
- **Fix Title**: What broke for the user and how it behaves now.

### 简体中文
#### 新增功能
- **功能标题**：一句话说明新增能力与使用入口。
  - 关键交互细节、快捷键（`⌘⇧C`）或按钮位置（侧栏工具栏 `Pin` 图钉图标）。
#### 体验优化
- **优化标题**：用户可感知的体验或性能提升。
#### 问题修复
- **修复标题**：修复了什么现象以及现在的正确表现。
```

Rules for writing high-quality entries:
1. **Heading format (parser-enforced)**:
   - Version heading must be `## [vX.Y.Z]` (an optional date suffix like `## [vX.Y.Z] - YYYY-MM-DD` is also allowed).
   - Must contain both `### English` and `### 简体中文` subsections with matching coverage.
   - Use standard `####` category headings (`New Features` / `Improvements` / `Bug Fixes` and `新增功能` / `体验优化` / `问题修复`); omit any category that has no items in that release.
2. **List & inline formatting**:
   - Top-level bullets start with `- **Short Title**: ...` (Chinese: `- **简短标题**：...`).
   - Use 2-space indented sub-bullets (`  - ...`) for concrete sub-points, entry points, or shortcuts; avoid deeper nesting (max 2 levels).
   - Wrap UI labels, commands, shortcuts, filenames, and CLI flags in inline backticks (`` `...` ``) and key titles in `**...**` — the in-app modal renders both with rich typography. Avoid raw Markdown tables, images, or code fences inside version notes.
3. **User-facing clarity**:
   - Explain **where the feature lives** and **what problem it solves** from the user's perspective, rather than dumping raw commit messages or internal function names.
   - Keep entries detailed enough that a user reading only the post-upgrade popup immediately knows how to try every new feature.
