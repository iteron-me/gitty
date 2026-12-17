<div align="center">

# Gitty

**面向 macOS 与 Windows 的原生 Git 客户端，复刻 JetBrains Git 工作流，基于 Rust 与 GPUI 构建。**

[English](README.md) | 简体中文 | [更新日志](CHANGELOG.md)

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#安装)
[![Windows](https://img.shields.io/badge/Windows-x64-0078D6?logo=windows)](#安装)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#源码构建)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty 将 JetBrains IDE 的核心 Git 体验（Changes、左右对照 Diff、Blame、Stash、多 Worktree 审阅与 Git Log）独立为轻量级原生桌面应用，基于 GPU 渲染，无需启动重型 IDE 或 Electron。

![Gitty 左右对照 Diff（暗色 / 亮色模式）](docs/screenshots/hero-split.png)

## 特性

- **左右 Diff 与行内编辑** — 支持按 Hunk 勾选提交/回滚、左右分栏拖拽、词级高亮、语法高亮与图片预览，右侧可直接编辑并自动保存。
- **AI Commit 生成** — 点击提交区 **`✦ AI`**，严格基于当前勾选的文件与 Hunk 一键生成提交信息；自动检测本机 `Claude` / `Codex` / `Gemini` CLI 并支持自动回退，也可配置任意 OpenAI 兼容接口（OpenAI / DeepSeek / Ollama），支持 `Auto / 中文 / EN` 语言切换。
- **AI Review 批注** — 审阅 Diff 时可直接对单行、多行（`⌘⇧C`）或整文件添加 `✦` 批注，一键复制为带路径、行号与代码片段的结构化 Markdown 提示词交给任意 AI Coding Agent；代码修改后自动折叠为 `Updated` 确认条。
- **增量快照回审（Baseline Snapshot）** — 点击侧栏 **Pin 图钉**（或复制 AI 批注时自动触发）即可锁定零副作用的工作区基线快照，切入 **`Since HH:MM`** 只查看后续新增改动，并支持单 Hunk 一键回滚（`»`）至快照状态。
- **多 Worktree 审阅与合并** — 自动感知并实时展示全部 Worktree 状态（`uncommitted` / `commits` / `Merged`）；切入子 Worktree 支持 **`All vs main`** 整包审阅模式（汇总已提交与未提交全部改动，支持行内编辑与 AI 批注），审完可一键 **`Merge into main…`**（支持 Squash / Merge Commit / Rebase、自动清理 Worktree 与冲突保护）。
- **Git Blame、Log 与 Stash** — 逐行 Blame 时间热度色带点击直达提交、单文件/目录历史（`--follow`）、`Text / User / Date / Paths` 筛选、多选提交汇总、原生 Stash 与子仓库支持。
- **多窗口与轻量原生** — 纯 Rust + GPUI 构建，支持按项目自动开启独立窗口（同一仓库与 Worktree 自动复用并激活原窗口），日间/夜间/跟随系统主题，内置 `gitty` 命令行一键安装。

## 截图

### AI Review 批注、提示词导出与增量快照回审

![AI Review 批注、提示词复制与增量快照回审](docs/screenshots/ai-review.png)

### 多 Worktree 整包审阅与合并

![多 Worktree 整包审阅与合并](docs/screenshots/worktree-review.png)

### 日间模式与 Git Blame

![日间模式与 Git Blame](docs/screenshots/blame-light.png)

### Git Log 与分支图

![Git Log 与分支图](docs/screenshots/git-log.png)

## 安装

### macOS（Apple Silicon）

1. 前往 [GitHub Releases](https://github.com/iteron-me/gitty/releases) 下载 `.dmg`，将 **Gitty.app** 拖入 **Applications**。
2. 首次启动如遇 macOS 安全拦截（自签名构建），执行一次：
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
3. **命令行工具（`gitty .`）**：点击右上角 `>_` 图标即可一键安装 `gitty` 命令。

### Windows（x64）

1. 前往 [GitHub Releases](https://github.com/iteron-me/gitty/releases) 下载 `Gitty-v*-windows-x64-setup.exe` 安装（自动将 `gitty` 加入 `PATH`），或下载免安装 `.zip`。
2. 需本机已安装 [Git for Windows](https://git-scm.com/download/win)。

### 源码构建

需要 Rust stable（`edition = "2024"`）。

```bash
# macOS
./scripts/bundle_macos.sh && ./scripts/install.sh

# Windows (PowerShell)
./scripts/package_windows.ps1
```
