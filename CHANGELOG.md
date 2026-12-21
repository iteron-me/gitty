# Changelog

All notable changes to **Gitty** are documented in this file (English & 简体中文).

## [v0.1.4]

### English
#### New Features
- **File-Level Review Tracking (`Mark Reviewed` & Auto-Advance)**: Track which changed files you have already reviewed without leaving your Diff workflow.
  - Click `Mark Reviewed` next to the file path in the Diff toolbar (or press `⌘⇧R` / `Ctrl+Shift+R`) to mark the current file as `Reviewed` and automatically jump to the next unreviewed file.
  - Files with open AI Review Notes (`Pending` / `Copied`) are automatically treated as reviewed with issues; adding an AI note clears any existing `Reviewed` mark, and any subsequent disk edit automatically invalidates the mark so modified files return to unreviewed.
  - Persists per repository and branch (`~/.config/gitty/reviews/*.marks.json`) across restarts and automatically prunes marks once files are committed or reverted.
- **Sidebar Review Filter Dropdown & Batch Right-Click Marking**: Focus on remaining files in large diffs without adding permanent toolbar clutter.
  - Click the filter icon in the Changes sidebar toolbar to open a compact dropdown filtering `All Files`, `Unreviewed`, `With AI Notes`, or `Reviewed` with live counts, plus a destructive `Reset Reviewed Marks` action.
  - Select multiple files (`⌘` / `Ctrl` / `Shift` click) in Working Changes, Branch Review, or Snapshot Review and right-click to batch-mark or unmark `Reviewed` (ideal for quickly clearing binary assets or images).

#### Improvements
- **Streamlined Diff Toolbar Layout**: Moved `Open in IDE` (`↗ ▾`), `Mark Reviewed` / `Reviewed`, and `Add AI Review Note` (`✨`) right beside the file path and diff stats on the left side of the Diff header, keeping file-specific review actions cleanly separated from view and Git controls on the right.
  - Anchored the external editor picker dropdown directly beneath the `↗ ▾` button in Commit, Stash, and Log diff views.

### 简体中文
#### 新增功能
- **文件级审阅标记（`Mark Reviewed` 与自动跳转下一未审文件）**：在 Diff 审阅过程中直接标记已看文件，进度清晰可控。
  - 点击 Diff 顶栏文件路径右侧的 `Mark Reviewed`（或按快捷键 `⌘⇧R` / `Ctrl+Shift+R`），即可将当前文件标记为绿色 `Reviewed` 并自动跳转到下一个未审文件。
  - 与 AI Review 注释自然打通：无标记且无未处理 AI 注释为「未审」、标记了 `Reviewed` 为「已审通过」、存在未处理 AI 注释为「有问题」；新增 AI 注释会自动清除该文件的已审标记，文件在磁盘被重新修改时也会按内容指纹自动失效回到未审状态。
  - 按仓库与分支持久化保存（`~/.config/gitty/reviews/*.marks.json`），重启不丢失，并在文件提交或还原后自动清理。
- **侧边栏审阅筛选下拉菜单与多选批量标记**：面对大量改动文件时可一键只看未审项，不额外占用侧栏高度。
  - 点击 Changes 侧栏工具栏的漏斗图标，直接向下弹出菜单按 `All Files`、`Unreviewed`、`With AI Notes`、`Reviewed` 筛选并实时显示各自数量；有已审记录时底部提供带红色悬停警示的 `Reset Reviewed Marks`。
  - 在工作区、分支审阅和快照审阅中支持 `⌘` / `Ctrl` / `Shift` 多选文件后右键批量标记或取消 `Reviewed`（特别适合批量跳过图片或静态资源）。

#### 体验优化
- **更顺手的 Diff 工具栏分区布局**：将「在外部 IDE 打开（`↗ ▾`）」、「标记已审（`Mark Reviewed` / `Reviewed`）」与「添加 AI 注释（`✨`）」统一移至文件路径与变更统计右侧，与右侧的视图模式和 Git 工具清晰分离。
  - 外部编辑器切换下拉菜单同步改为紧贴 `↗ ▾` 按钮点击位置向下弹出，覆盖 Commit、Stash 与 Log 全部 Diff 视图。

## [v0.1.3]

### English
#### Improvements
- **Independent Per-Pane Horizontal Scrolling with Axis Locking (Diff & 3-Way Merge)**: Side-by-Side Diff and 3-Way Merge (`Local | Result | Incoming`) now scroll horizontally independently per column instead of moving neighboring panes together.
  - Capture-phase gesture axis locking prevents stray vertical jitter during trackpad horizontal swipes and `Shift + Wheel`, and prevents accidental horizontal drift during vertical scrolling.
  - Bottom horizontal scrollbars now support direct mouse click and drag, and inline editing carets plus `⌘F` / `Ctrl+F` search jumps automatically scroll horizontally to keep the target in view.
- **Full Multi-Line Error Toasts with One-Click Copy**: Long error messages wrap cleanly across multiple lines instead of truncating, include a quick `Copy` icon, and pause auto-dismiss while hovered.
- **Smarter `⌘F` / `Ctrl+F` Diff Search**: Pressing `⌘F` (`Ctrl+F`) with a single-line selection in Diff automatically prefills and highlights matches; reopening search selects the existing query so typing replaces it immediately.
- **Keyboard Commit Selection in File Tree (`Space`)**: Press `Space` while focused on the Changes file tree to toggle commit checkboxes for the active file or multi-selected files alongside `↑` / `↓` navigation.

#### Bug Fixes
- **macOS `gitty` CLI Symlink Under App Translocation**: Prevented `Install gitty CLI` (`>_`) from creating symlinks pointing into ephemeral `AppTranslocation` or mounted `/Volumes/` paths, taught `gitty` CLI to bypass stale translocated symlinks in favor of `/Applications/Gitty.app`, and made the self-updater automatically repair existing broken CLI symlinks on upgrade.

### 简体中文
#### 体验优化
- **Diff 与三栏合并单栏独立横向滚动（带手势轴锁定）**：并排 Diff 与 3-Way Merge（`Local | Result | Incoming`）改为每个代码栏独立横向滚动，不再左右联动。
  - 在事件捕获阶段引入手势方向轴锁定，彻底消除触控板横向滑动与 `Shift + 滚轮` 时的上下画面抖动，以及上下滚动时的意外横向漂移。
  - 底部横向滚动条支持直接鼠标点击/拖动；右侧原地编辑、三栏中间编辑及 `⌘F` / `Ctrl+F` 搜索跳转时自动横向跟随，确保光标与命中词始终留在视野内。
- **错误 Toast 完整换行显示、一键复制与悬停停留**：较长的报错信息不再被单行截断，支持多行完整展示、右侧快捷复制图标，且鼠标悬停在 Toast 上时暂停自动消失。
- **更顺手的 `⌘F` / `Ctrl+F` Diff 搜索**：在 Diff 中选中单行词句后按 `⌘F` 自动填入并立即高亮命中；再次打开搜索框时自动全选旧词，直接输入即替换。
- **左侧文件树按 `Space` 一键勾选提交**：聚焦 Changes 文件树后，可配合 `↑` / `↓` 切文件、按 `Space` 快速勾选或取消当前文件（或已多选文件）的提交状态。

#### 问题修复
- **彻底修复 macOS App Translocation 下的 `gitty` CLI 软链问题**：安装 CLI（`>_`）不再把软链指向只读 `AppTranslocation` 或 `/Volumes/` 镜像路径；`gitty` 命令启动时自动绕过指向隔离路径的旧软链改启 `/Applications/Gitty.app`；自更新完成后也会自动修复既有异常软链。

## [v0.1.2]

### English
#### New Features
- **Diff Overview Gutter & Synchronized Horizontal Scrolling**: Navigate long diffs effortlessly with a 10px right-edge overview gutter and smooth horizontal scrolling across both Side-by-Side and Unified Diff views.
  - The Overview Gutter displays color-coded added, modified, and deleted hunk markers plus search hits alongside a translucent viewport thumb; click or drag anywhere on the strip to jump immediately.
  - Scroll long code lines smoothly with trackpad horizontal swipe or `Shift + Wheel` with synchronized left/right panes, accurate inline editing caret hit-testing, and a minimal bottom scroll indicator.
- **Persistent `Pin` Snapshots Across Restarts**: Pinned incremental review baselines (`Since HH:MM`) now survive closing and reopening Gitty.
  - Snapshots are saved per repository and branch (`~/.config/gitty/review_snapshots.json`), validated on reopen via `git cat-file -e`, and automatically cleared when manually unpinned (`×`) or switching branches.
- **Commit Draft Auto-Save & Recent Commit History**: Never lose an unfinished commit message when switching repositories or restarting, and reuse recent messages in one click.
  - Automatically persists drafts per repository and adds a `History` button next to `AI` in the commit box to pick from recent commit messages.
- **Keyboard Shortcuts Cheatsheet (`⌘/` / `Ctrl+/`)**: Press `⌘/` (`Ctrl+/`) anytime to open a clean reference of navigation, diff, editing, and view shortcuts, paired with subtle quick hints when the working tree is clean.

#### Improvements
- **Persistent Visual & Layout Preferences**: Code font size, sidebar width, Diff view mode (Side-by-Side / Unified), `Fold Unchanged`, `Ignore Whitespace`, Tree/Flat file list mode, and Diff split ratio are now saved automatically across restarts.
- **Click Diff Path to Copy & Cleaner Sync Toasts**: Click the relative file path in the Diff header to copy it immediately, and see concise human-readable summaries after `Fetch` and `Pull`.
- **Faster Unchanged Refresh**: Added early content-fingerprint comparison to skip redundant diff and syntax highlighting work when background refreshes see identical file contents.

#### Bug Fixes
- **macOS Auto-Update Under App Translocation & DMG Launches**: Fixed `No write permission for /private/var/folders/...` when updating macOS installs running inside Gatekeeper's read-only `AppTranslocation` sandbox or directly from a mounted `/Volumes/...` DMG.
  - The updater now automatically targets the writable `/Applications/Gitty.app` (or `~/Applications/Gitty.app`), clears quarantine attributes on install, and relaunches outside the read-only sandbox.

### 简体中文
#### 新增功能
- **Diff 概览槽（Overview Gutter）与同步横向滚动**：在并排 Diff 与单栏 Unified Diff 视图中同时支持 10px 右侧变更概览槽与长代码行同步横向滚动。
  - 右侧概览槽实时标出新增、修改、删除改动块与搜索命中位置，并带半透明可视区滑块；点击或拖动概览槽任意位置即可瞬间跳转。
  - 支持触控板双指左右滑或 `Shift + 滚轮` 同步横向滚动超长代码行，精准兼容右侧原地编辑的光标/选区命中，并在底部显示极简滚动位置条。
- **`Pin` 快照重启持久化**：锚定的「本轮改动」基线快照（`Since HH:MM`）现在在关闭并重启 Gitty 后自动恢复。
  - 按仓库与分支保存在 `~/.config/gitty/review_snapshots.json`，重启打开仓库时自动校验底层 Git tree 对象是否有效；手动点 `×` 清除或切换分支时自动清理。
- **Commit 草稿自动保存与历史记录复用**：切换仓库或重启 Gitty 不再丢失未发出的提交信息，并支持一键复用最近提交记录。
  - 按仓库自动持久化 Commit 输入框草稿；输入框右下角 `AI` 按钮旁新增历史记录图标，点击可快速浏览并填入近期 Commit Message。
- **快捷键速查弹窗（`⌘/` / `Ctrl+/`）**：随时按下 `⌘/`（Windows 为 `Ctrl+/`）打开分组快捷键速查面板；工作区干净的空态界面同步提供轻量化快捷提示。

#### 体验优化
- **界面与布局偏好持久化**：代码字号、左侧栏宽度、并排/单栏 Diff 模式、`Fold Unchanged`、`Ignore Whitespace`、文件树/平铺模式及 Diff 左右分栏比例均会在重启后自动记住。
- **点击 Diff 路径复制与更清爽的同步提示**：点击 Diff 顶栏文件路径即可一键复制相对路径并弹出确认提示；`Fetch` / `Pull` 完成后展示精简清晰的同步摘要。
- **无变化刷新短路提速**：后台刷新时先比对文件内容指纹，内容未变时直接跳过重复的 Diff 计算与语法高亮。

#### 问题修复
- **修复 macOS App Translocation 下自动更新报无写权限的问题**：修复从 GitHub 下载 `.dmg` 安装后因 macOS 隔离属性触发只读 `AppTranslocation` 沙盒（或直接从 `/Volumes/...` 运行）导致自动更新提示 `No write permission for /private/var/folders/...` 的问题。
  - 更新器现会自动识别只读隔离/镜像路径，优先回落到可写的 `/Applications/Gitty.app`（或 `~/Applications/Gitty.app`）完成覆盖安装、清除隔离属性并重启脱离隔离。

## [v0.1.1]

### English
#### New Features
- **JetBrains-Style Push Commits Confirmation Dialog**: Clicking `Push` in the top bar or `Commit & Push` in the sidebar now opens a clear confirmation dialog showing pending commits, source branch, remote, and editable target branch before pushing.
  - Automatically links upstream (`git push -u`) on first push for newly created local branches so you never hit `has no upstream branch` errors.
  - Multi-repository workspaces automatically filter the push list to repositories with pending commits or unpublished branches.
- **Jump to External Editor at Exact Line (`F4`)**: Open any file from Diff, Log, Stash, or 3-Way Merge directly at the current cursor, selection, or active hunk line in your favorite IDE.
  - Auto-detects 17 IDEs across macOS & Windows (Cursor, VS Code, Antigravity, Windsurf, Android Studio, IntelliJ IDEA, RustRover, WebStorm, PyCharm, GoLand, CLion, PhpStorm, RubyMine, Rider, Zed, Sublime Text, Xcode) with project-aware `Auto` matching across 14 ecosystems.
  - Accessible from the Diff toolbar split button (`↗ | ▾` to switch IDE), `F4` shortcut, right-click on any Diff code line (`Open in <IDE> (Line N)`), and file-tree context menus.
- **Focused File Tree Speed Search**: Click the left Changes file tree and start typing directly (or press `⌘F` / `Ctrl+F` while the tree is focused) to fuzzy-filter changed files with live match highlighting and zero permanent UI clutter.
  - Works across Working Changes, `Since HH:MM` Snapshot Review, and `All vs <base>` Branch Review; use `↑` / `↓` to preview matched files and `Esc` to clear.
- **Full Log Panel Context Actions & Full Commit Body**: Right-click commits, local/remote branches, tags, and changed files in the `Log` view for everyday Git operations without leaving Gitty.
  - Supports `Cherry-Pick`, `Revert Commit`, `Reset Current Branch to Here…` (`Soft` / `Mixed` / `Hard`), `New Branch Here…`, `New Tag Here…`, `Checkout` / `Merge into Current` / `Rebase Current onto` / `Rename` / `Push` / `Delete` for branches & tags, and `Restore from Commit` on individual files.
  - Expands full multi-line commit message bodies in the commit detail header and adds a `Load more commits` button for large repositories.

#### Improvements
- **Commit, Push & AI Progress Feedback**: Added smooth rotating loading spinners, active press states, and `Committing…` / `Amending…` / `Pushing…` labels across `Commit`, `Commit & Push`, the `Push` modal, and `AI…` generation, plus automatic Commit Message input focus when submitting with an empty message.

#### Bug Fixes
- **False-Positive `Merge in progress` Banner on Stale `REBASE_HEAD`**: Aligned rebase detection with Git's canonical `.git/rebase-merge` / `.git/rebase-apply` check so leftover standalone `REBASE_HEAD` files no longer trigger a false conflict banner.

### 简体中文
#### 新增功能
- **JetBrains 风格 Push 确认弹窗与自动关联远程分支**：点击顶栏 `Push` 或侧栏 `Commit & Push` 后，弹出清晰的推送确认框，展示待推送提交列表、本地分支、远程仓库与可编辑目标分支名。
  - 新建的本地分支首次推送时自动携带 `-u` 绑定上游分支（upstream），彻底告别 `has no upstream branch` 报错。
  - 多仓/子模块项目自动过滤仅展示存在待推送提交或未发布分支的仓库，避免无效列表干扰。
- **一键跳转到外部编辑器精确行（`F4`）**：在 Commit Diff、Log Diff、Stash 或三栏合并视图中，直接跳转到外部 IDE 对应文件的当前光标/选区/改动行。
  - 自动检测 macOS 与 Windows 共 17 款主流 IDE（Cursor、VS Code、Antigravity、Windsurf、Android Studio、IntelliJ IDEA、RustRover、WebStorm、PyCharm、GoLand、CLion、PhpStorm、RubyMine、Rider、Zed、Sublime Text、Xcode），并在 `Auto` 模式下按 Android / Flutter / iOS / JVM / Rust / Go / Python / C++ / .NET / Unity / Unreal / PHP / Ruby / Web 等 14 类项目特征智能匹配专属 IDE。
  - 支持 4 个快捷入口：Diff 工具栏分组按钮（`↗` 立即跳行、`▾` 切换默认 IDE）、全局快捷键 `F4`、Diff 任意代码行右键菜单（`Open in <IDE> (Line N)`）及文件树右键菜单。
- **左侧文件树聚焦搜索（JetBrains Speed Search）**：点击聚焦左侧变更文件树后直接打字（或在聚焦文件树时按 `⌘F` / `Ctrl+F`），即可实时模糊过滤改动文件并高亮命中字符，平时界面零多余占位。
  - 完整适配 Working Changes、`Since HH:MM` 快照回审与 `vs <base>` 分支评审视图；支持 `↑` / `↓` 在命中结果中直接切换 Diff，按 `Esc` 一键清空还原。
- **Log 面板右键操作闭环与完整提交正文**：在 `Log` 视图右键提交、本地/远程分支、标签及改动文件即可完成常用 Git 操作。
  - 提交右键支持 `Cherry-Pick`、`Revert Commit`、`Reset Current Branch to Here…`（`Soft` / `Mixed` / `Hard`）、`New Branch Here…`、`New Tag Here…`；分支与标签支持检出、合并、变基、重命名、推送与删除；改动文件支持从指定提交恢复（`Restore from Commit`）。
  - 提交详情头部完整展示多行 Commit 正文，并在长历史仓库中支持点击 `Load more commits` 分页加载更多记录。

#### 体验优化
- **Commit / Push / AI 进行态与按压反馈**：为 `Commit`、`Commit & Push`、Push 弹窗按钮及 `AI…` 生成态新增平滑旋转加载动画、按压反馈与 `Committing…` / `Amending…` / `Pushing…` 状态提示；未填提交信息直接点击时自动聚焦回输入框。

#### 问题修复
- **修复残留 `REBASE_HEAD` 导致误报 `Merge in progress`**：对齐 Git 自身标准，仅在 `.git/rebase-merge` 或 `.git/rebase-apply` 存在时判定为 Rebase 进行中，不再因历史残留的单独 `REBASE_HEAD` 文件误弹冲突横幅。

## [v0.1.0]

### English
#### New Features
- **JetBrains-Style 3-Way Merge Conflict Resolver**: Clicking any conflicted file (`!`) or the sidebar `Resolve` banner opens a synchronized 3-column merge view (`Local | Result | Incoming`) with directional gutter controls (`»`, `«`, `×`) and syntax highlighting.
  - One-click toolbar icons let you apply all non-conflicting changes (`»|«`), all non-conflicting left (`»`) or right (`«`) changes, step between conflicts with `F7` / `⇧F7`, or inspect the raw conflict diff (`◫`).
  - Clicking `»` then `«` (or `«` then `»`) on a conflict combines both sides in click order; `✦` in the top toolbar resolves remaining conflicts concurrently via your configured AI backend.
  - The center `Result` pane is always directly editable in-place (caret placement, drag selection, CJK/IME input, and unified `⌘Z` / `⌘⇧Z` undo/redo across both typing and gutter actions), and both `Local` and `Incoming` panes support drag-select and `⌘C` copy.
  - Full coverage for Delete/Modify conflicts (`Accept Deletion`), Binary file conflicts (`Keep Local` / `Keep Incoming`), and auto-advancing to the next conflicted file on `Apply`.
- **Incremental Baseline Snapshot Review (`Pin` / Diff Since Last Copy)**: Pin the current working tree at any time to review only newly introduced changes since your last AI review round.
  - Automatically captures a lightweight Git tree snapshot when clicking `Copy` in `AI Review Notes`, or manually via the `Pin` icon in the sidebar toolbar.
  - Switch seamlessly between `Uncommitted`, `All vs <base>`, and `Since HH:MM` in the scope bar (with `×` to clear), and revert individual hunks back to the pinned snapshot with one click.
- **Post-Upgrade Release Notes Modal**: After upgrading Gitty, a clean bilingual release notes popup highlights what is new on first launch; click the version badge (`v0.1.0`) in the top-right titlebar anytime to reopen it.

#### Improvements
- **Expanded Merge State Detection**: Sidebar conflict banners and `Abort Merge` now handle merge, rebase, cherry-pick, and squash conflict states reliably.

### 简体中文
#### 新增功能
- **JetBrains 风格三栏合并冲突解决器（3-Way Merge）**：在左侧文件树点击任意冲突文件（`!`）或侧栏 `Resolve` 按钮，即可进入 `Local | Result | Incoming` 同步三栏合并视图，支持两侧方向箭头（`»`、`«`、`×`）与完整语法高亮。
  - 顶部极简图标栏提供一键应用全部非冲突改动（`»|«`）、仅应用左侧（`»`）或右侧（`«`）非冲突改动、`F7` / `⇧F7` 冲突跳转，以及 `◫` 切换查看原始冲突 Diff。
  - 冲突区块支持按点击顺序叠加保留双方改动（先点 `»` 再点 `«` 为左+右，反之右+左）；点击顶部 `✦` 可并发调用已配置的 AI 一次性解决剩余冲突。
  - 中间 `Result` 栏常驻支持原地直接编辑（点击定位光标、拖选、中英文 IME 输入法，且与侧边按钮/AI 操作共用统一 `⌘Z` / `⌘⇧Z` 撤销重做栈）；左右参考栏均支持拖选、双击选词、三击选行与 `⌘C` 复制。
  - 完整支持删除/修改冲突（`Accept Deletion`）、二进制文件冲突（二选一保留）以及点击 `Apply` 保存暂存后自动跳转下一个冲突文件。
- **「本轮改动」增量回审（`Pin` / 基线快照对比）**：可随时锚定当前工作区基线，只看 AI 或你新一轮新增的改动，告别在海量未提交文件中反复找变化。
  - 在 `AI Review Notes` 点击 `Copy` 时自动拍下轻量级 Git Tree 快照，也可点击左侧工具栏 `Pin` 图钉图标手动打点。
  - 在顶部范围栏一键切换 `Uncommitted` / `vs <base>` / `Since HH:MM`（右侧 `×` 可随时清除快照），并支持单 Hunk 一键回滚至快照基线。
- **升级后更新日志弹窗**：升级新版本首次打开时自动展示本次更新的双语功能亮点，平时点击右上角版本号（`v0.1.0`）也可随时查看。

#### 体验优化
- **冲突状态检测增强**：侧边栏冲突横幅与 `Abort Merge` 现已全面适配 Merge、Rebase、Cherry-pick 与 Squash 冲突场景。

## [v0.0.9]

### English
- **Windows Launch & Packaging Fix (Issue #1)**:
  - Separated the Windows GUI executable (`Gitty.exe`) and CLI binary (`bin\gitty.exe`) so they no longer overwrite each other on Windows' case-insensitive NTFS filesystem.
  - Added automated PE GUI subsystem (`Subsystem == 2`) and distinct SHA-256 hash verification in `scripts/package_windows.ps1` and CI silent-install smoke tests.
  - Updated the Inno Setup installer and in-app CLI installer to register `{app}\bin` on user `PATH` and automatically clean up legacy `{app}` `PATH` entries, plus hardened CLI lookup against self-recursion.
- **Comprehensive Windows Compatibility & Polish**:
  - Fixed Windows CI compilation error (`unused import: point` under `-D warnings`) and added `cargo clippy` gating to release workflows.
  - Preserved CRLF line endings during inline editing, saving, and single-hunk revert while normalizing LF for Git partial commits.
  - Stripped Windows verbatim `\\?\` path prefixes across Git discovery, file watching, CLI/IPC, and self-update, and normalized backslash separators in `.git` watcher filtering.
  - Added Windows portable ZIP self-update support alongside Inno Setup updates, improved Windows shortcut labels (`Ctrl` / `Shift`), and enhanced Windows AI CLI discovery (`.exe` priority, pnpm/Volta/nvm/Scoop/Bun) with process-tree timeout cleanup.

### 简体中文
- **修复 Windows 启动仅显示黑框无窗口问题（Issue #1）**：
  - 将 Windows GUI 主程序（`Gitty.exe`）与命令行工具（`bin\gitty.exe`）分目录存放，彻底解决 NTFS 文件系统不区分大小写导致 CLI 覆盖 GUI 的问题。
  - 在打包脚本 `scripts/package_windows.ps1` 与 CI 静默安装冒烟测试中增加 PE GUI 子系统（`Subsystem == 2`）与独立 SHA-256 哈希强校验。
  - 更新 Inno Setup 安装包与软件内 CLI 安装逻辑，自动清理旧版遗留的 `{app}` 用户 `PATH` 并注册 `{app}\bin`，同时彻底防止 CLI 自调用循环。
- **全面增强 Windows 兼容性与体验**：
  - 修复 Windows CI 下 `unused import: point` 编译报错，并为发布工作流补齐 `cargo clippy` 检查。
  - 行内编辑、保存及单 Hunk 回滚完整保留 CRLF 换行符，同时在部分提交时正确适配 Git `autocrlf` / LF 规范。
  - 统一清理 Windows `\\?\` 路径前缀并兼容反斜杠路径分隔符（覆盖 Git 发现、文件监听、CLI/IPC 及自更新）。
  - 新增 Windows 绿色便携版（Portable ZIP）内置自更新支持，优化 Windows 平台快捷键提示（`Ctrl` / `Shift`），并完善 Windows AI CLI 自动发现与超时进程树清理。

## [v0.0.8]

### English
- **Multi-Worktree Review & Merge Workflow**:
  - Automatically discovers and live-watches all linked Git worktrees, displaying `uncommitted`, `commits`, `Merged`, and `Missing` status badges inside the unified top-left repo selector with quick switching, removal, and pruning.
  - Added **`Uncommitted` | `All vs <base>`** scope toggle inside linked worktrees (`All vs <base>` diffs against `merge-base`, unifying both committed branch edits and uncommitted changes with full Side-by-Side Diff, inline editing, and `✦` AI Review Notes).
  - Added **`Merge into <base>…`** modal supporting **Squash & Merge** (default, with `✦ AI` commit summary generation), **Merge Commit**, and **Rebase & FF**, plus auto-commit dirty option, post-merge worktree/branch cleanup, dirty main protection, and conflict-safe `Abort Merge` recovery.
- **Independent Multi-Window per Project**:
  - Upgraded to single-process multi-window: opening a different project via CLI (`gitty <path>`), `⌘O`, or Recent Repositories opens a new cascaded window (`Gitty — <repo>`), while opening the same repository or any of its linked worktrees focuses and switches in-place.
  - Moved IPC listener to the app level (closing the first window keeps `gitty` CLI routing alive), added `⌘N` New Window, and synced theme & recent repositories across all open windows.
- **Expanded Syntax Highlighting (150+ Languages)**:
  - Expanded Tree-sitter language grammars and added a Syntect 150+ language fallback alongside a refined theme palette.
- **Documentation & Bilingual Changelog**:
  - Refreshed English & Chinese READMEs and Retina screenshots (with native macOS window controls) and upgraded `CHANGELOG.md` to bilingual English + 简体中文.

### 简体中文
- **多 Worktree 整包审阅与合并闭环**：
  - 自动发现并实时监听全部 linked Git worktree，在左上角统一仓库选择器中展示 `uncommitted`、`commits`、`Merged`、`Missing` 状态徽标，支持一键切换、删除与 `Prune` 清理。
  - 进入子 Worktree 后支持 **`Uncommitted` | `All vs <base>`** 视图切换（`All vs <base>` 基于 `merge-base` 汇总分支已提交与工作区未提交全部改动，完整兼容左右 Diff、行内编辑与 `✦` AI 批注）。
  - 新增 **`Merge into <base>…`** 合并弹窗，支持 **Squash & Merge**（默认推荐，内置 `✦ AI` 一键总结）、**Merge Commit**、**Rebase & FF**，并具备脏改动自动提交、合并后自动清理 Worktree 与分支、主目录脏保护及冲突 `Abort Merge` 一键回退。
- **按项目独立多窗口**：
  - 升级为单进程多窗口架构：通过终端 `gitty <路径>`、`⌘O` 或最近项目打开不同仓库时自动新开错位独立窗口（标题显示 `Gitty — <项目名>`）；打开同一仓库或其子 Worktree 时自动激活原窗口原地切换。
  - 将 IPC 监听提升至应用级（关闭首个窗口不影响后续 `gitty` 唤起），新增 `⌘N` 新建窗口，并支持跨窗口实时同步主题与最近仓库列表。
- **语法高亮大幅扩展（150+ 语言）**：
  - 扩展 Tree-sitter 语法支持，引入 Syntect 150+ 语言兜底高亮并优化配色方案。
- **文档与双语更新日志**：
  - 更新中英文 README 与全套最新 Retina 截图（补齐原生 macOS 窗口按钮），并将 `CHANGELOG.md` 升级为中英双语格式。

## [v0.0.7]

### English
- **AI Commit Message Generator**:
  - Added a compact **`✦ AI`** split trigger in the Commit Box to generate commit messages directly from currently checked files and partial hunk selections, referencing recent repository commit style while skipping lockfiles and binary noise.
  - Added a configurable **AI Commit Settings** modal supporting **`Auto`** (with automatic fallback across detected backends and subprocess timeouts), local CLIs (**Claude**, **Codex**, **Gemini**), and **Custom OpenAI-Compatible API** (with one-click **OpenAI**, **DeepSeek**, and **Ollama** presets) plus `Auto / 中文 / EN` language options.
- **Overhauled Commit Box & Text Input**:
  - Rebuilt `TextInput` on GPUI's native `TextLayout` for accurate glyph-level clicking and drag-selection across wrapped lines, explicit `\n` newlines, and mixed CJK/ASCII text.
  - Added window-level drag-selection with smooth edge auto-scroll, crisp GPU vector caret rendering, vertical `↑`/`↓` cursor navigation preserving target column, line-aware `Home`/`End`/`⌘←`/`⌘→`/`⌘⌫`/triple-click shortcuts, and caret-anchored IME positioning.
- **Diff Navigation & UI Polish**:
  - Fixed Diff hunk/file stepping (`↓` / `F7`, `← X/N files →`) to strictly follow the left sidebar's visual tree order and guard rapid clicks during async Diff loads.
  - Restored the native arrow cursor across Commit, Stash, and Log sidebar/list rows.

### 简体中文
- **AI Commit 生成与配置**：
  - 提交区新增紧凑的 **`✦ AI`** 触发入口，严格基于当前勾选的文件与 Hunk 一键生成提交信息，自动参考仓库近期提交风格并过滤 lockfile 与二进制文件。
  - 新增 **AI Commit 设置弹窗**：支持 **`Auto`** 自动检测与失败回退（含超时保护）、本地 CLI（**Claude** / **Codex** / **Gemini**）及 **自定义 OpenAI 兼容 API**（内置 **OpenAI / DeepSeek / Ollama** 一键预设），并支持 `Auto / 中文 / EN` 输出语言切换。
- **Commit 多行输入框重构**：
  - 基于 GPUI 原生 `TextLayout` 重写，完整修复多行文本、自动换行与中英文混排下的点击定位与拖动选区问题。
  - 新增窗口级拖选边缘自动滚动、GPU 矢量细光标、`↑`/`↓` 保持列位置上下移动、行级 `Home`/`End`/`⌘←`/`⌘→`/`⌘⌫`/三击选中整行，以及输入法候选框光标锚定。
- **Diff 导航与交互打磨**：
  - 修复 Diff 跳转（`↓` / `F7`、`← X/N files →`）顺序与左侧文件树不一致及快速连点跳过文件的问题。
  - 恢复 Commit、Stash 与 Log 侧边栏/列表行的原生箭头鼠标指针。

## [v0.0.6]

### English
- **Single-File & Directory History**:
  - Added one-click **Show File History** button (clock icon) in the Diff toolbar across Commit, Stash, and Log views, plus updated the left file-tree context menu entry (fixing sub-repository path preservation).
  - Enabled automatic `git log --follow` for single-file history so renames and file moves are tracked seamlessly, automatically locking and opening the target file's Diff as you step through commits.
  - Upgraded the Git Log **`Paths`** filter popover to live-search **all tracked files and nested subdirectories** (`git ls-files`), distinguishing `File:` vs `Dir:` filter chips.
- **Popover & Interaction Polish**:
  - Fixed missing hover highlights in Log filter dropdowns (`Paths`, `Repo`, `User`, `Date`) and added `.occlude()` to all floating popovers/menus so hover events no longer bleed through to underlying lists.

### 简体中文
- **单文件与目录历史**：
  - Commit、Stash 与 Log 视图的 Diff 工具栏新增一键 **Show File History** 历史按钮，同步优化左侧文件树右键菜单（修复子仓库路径丢失问题）。
  - 单文件历史自动启用 `git log --follow` 追踪重命名，并在切换提交时自动锁定并展开目标文件的 Diff。
  - 升级 Git Log 的 **`Paths`** 筛选弹窗，支持实时检索全部受控文件与任意层级的子目录，区分展示 `File:` 与 `Dir:` 筛选标签。
- **弹窗与交互优化**：
  - 修复 Log 筛选下拉项缺少悬停高亮的问题，并为所有悬浮弹窗补充 `.occlude()` 遮挡，防止鼠标悬停穿透到底层列表。

## [v0.0.5]

### English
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

### 简体中文
- **AI Review 批注（行内代码评审）**：
  - 支持对单行、多行选区（`⌘⇧C` / `Ctrl+⇧C`）或整文件添加 `✦` 行内批注卡片，通过顶部 `[✦ N | Copy]` 一键导出带代码片段与行号的结构化 Markdown 提示词，并在 AI 修改本地文件后自动流转 `Pending → Copied → Updated` 状态。
- **左侧栏文件多选**：
  - 支持 `⌘+Click` / `Ctrl+Click` 与 `⇧+Click` 多选文件，批量执行 **Add to Git**、**Stash**、**Rollback**、**Delete** 与 **Copy Paths**。
- **左右 Diff 自由拖拽与划选优化**：
  - 支持拖拽中间分隔线调整左右 Diff 栏宽（`20%–80%`，双击恢复 `50/50`）。
  - 升级代码区多行拖动选区为窗口级追踪与边缘自动滚动，鼠标拖出边界不再卡死。
  - 支持记住窗口尺寸与最大化状态，默认窗口尺寸调整为 `1600 × 980`。
- **滚动稳定性**：
  - 消除滚动触底回弹时行内卡片与中间操作图标的抖动问题。

## [v0.0.4]

### English
- **Branch Switcher & Toolbar Refresh**:
  - Added interactive Branch Checkout & Create popover in the top bar.
  - Updated Pull/Push toolbar icons to JetBrains diagonal style and refined flat `Commit ⌘↵` / `Commit & Push` action buttons and hover states.
- **Performance**:
  - Parallelized and offloaded syntax highlighting for faster Diff switching on large files.

### 简体中文
- **分支切换与工具栏焕新**：
  - 顶部栏新增交互式分支筛选、切换与新建弹窗。
  - 更新 Pull/Push 为 JetBrains 斜箭头图标，优化 `Commit ⌘↵` / `Commit & Push` 按钮样式与悬停反馈。
- **性能优化**：
  - 语法高亮改为后台并行计算，大幅提升大文件 Diff 切换速度。

## [v0.0.3]

### English
- **In-App Auto Updater**:
  - Added version pill in the top-right bar with one-click GitHub Release check, download, SHA-256 verification, and restart-to-update flow.
- **Sub-Repository Sync**:
  - Aggregated ahead/behind commit counts across root and sub-repositories and ordered Push/Pull bottom-up so submodule commits land cleanly before the parent repo.

### 简体中文
- **应用内自动更新**：
  - 右上角新增版本号入口，支持一键检测 GitHub Release、后台下载、SHA-256 校验并重启完成更新。
- **子仓库同步增强**：
  - 汇总统计主仓库与子仓库的 ahead/behind 提交数，Push/Pull 自动按自底向上顺序执行，确保子仓库先推送后再推送主仓库引用。

## [v0.0.2]

### English
- **Windows Support**:
  - Added full Windows x64 compatibility, Inno Setup installer, portable ZIP package, and dual-platform CI releases.
- **Sidebar Responsiveness**:
  - Added optimistic file updates, targeted status refreshes, and parallel repository metadata loading.

### 简体中文
- **Windows 平台兼容**：
  - 新增 Windows x64 完整支持、Inno Setup 安装包、绿色便携 ZIP 与双平台 CI 自动发布。
- **侧边栏响应速度优化**：
  - 引入乐观更新、按目标仓库精准刷新状态与并行加载仓库元数据。

## [v0.0.1]

### English
- **Initial Release**:
  - Native Rust + GPUI Git client featuring Commit & Staging, Side-by-Side / Unified Diff with inline editing, Git Blame, Git Stash, Git Log graph, Light/Dark/System themes, and one-click `gitty` CLI installation.

### 简体中文
- **首个版本发布**：
  - 基于 Rust 与 GPUI 构建的原生 Git 客户端，内置 Commit 提交管理、左右/统一 Diff 与行内实时编辑、Git Blame、Git Stash、Git Log 分支图、日间/夜间/跟随系统主题，以及一键安装 `gitty` 命令行工具。
