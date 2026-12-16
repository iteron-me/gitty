<div align="center">

# Gitty

**面向 macOS 与 Windows 的原生 Git 客户端，复刻 JetBrains Git 工作流，基于 Rust 与 GPUI 构建。**

[English](README.md) | 简体中文

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#安装)
[![Windows](https://img.shields.io/badge/Windows-x64-0078D6?logo=windows)](#安装)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#源码构建)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty 将 JetBrains IDE 的核心 Git 体验（Changes、左右对照 Diff、Blame、Stash 与 Git Log）独立为轻量级原生桌面应用，基于 GPU 渲染，无需启动重型 IDE 或 Electron。

![Gitty 左右对照 Diff（暗色 / 亮色模式）](docs/screenshots/hero-split.png)

## 特性

- **左右 Diff 与行内编辑** — 支持按 Hunk 勾选提交/回滚、词级高亮、语法高亮与图片预览，右侧可直接编辑并自动保存。
- **AI Review 批注** — 审阅 Diff 时可直接对单行、多行（`⌘⇧C`）或整文件添加 `✦` 批注，一键复制为带路径、行号与代码片段的结构化 Markdown 提示词交给任意 AI Coding Agent；代码修改后自动折叠为 `Updated` 确认条，提交或回滚后自动清理。
- **Git Blame** — 逐行时间热度色带标注，点击直接跳转 Git Log 对应提交。
- **Git Log 与 Stash** — 多分支提交图、`Text / User / Date / Paths` 筛选、多选提交汇总、原生 Stash 与子仓库支持。
- **原生 `git` CLI** — 完整兼容 SSH、GPG 签名、Hooks 与 Worktree。
- **轻量原生** — Rust + GPUI 构建（`.app` 约 13 MB），支持日间/夜间/跟随系统主题，内置 `gitty` 命令行一键安装。

## 截图

### AI Review 批注与提示词导出

![AI Review 批注与结构化 Prompt 复制](docs/screenshots/ai-review.png)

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
