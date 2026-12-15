<div align="center">

# Gitty

**轻量、原生、1:1 类 JetBrains 体验的 macOS Git 审核与管理工具 —— 基于 Rust + GPUI 构建。**

[English](README.md) | 简体中文

[![macOS](https://img.shields.io/badge/macOS-Apple%20Silicon-000000?logo=apple)](#安装方式)
[![Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-orange?logo=rust)](#源码构建)
[![Release](https://img.shields.io/github/v/release/iteron-me/gitty?label=Release)](https://github.com/iteron-me/gitty/releases)

</div>

Gitty 将开发者最熟悉的 **JetBrains IDE Git 工作流**（Changes 审核、左右对照 Diff、Blame、Stash 与 Git Log）提炼为一个独立、极简的原生 macOS 应用 —— 无需打开臃肿的 IDE，也不依赖 Electron。非常适合配合 AI Coding 工具高频审 Diff，在终端输入 `gitty .` 即可秒开，享受 120fps 的原生 Metal 渲染体验。

![Gitty 暗色模式左右 Diff](docs/screenshots/diff-dark.png)

---

## 核心优势

- **类 JetBrains 左右对照 Diff** — 完整文件上下文展示、居中相邻行号、曲线 Hunk 连接带与词级细粒度高亮，支持按单个 Hunk 精准勾选提交（`✓`）或局部回滚（`»`）。
- **边审 Diff 边直接编辑** — 右侧工作区代码可直接编辑并自动保存，支持拖选多行与 `⌘Z` / `⇧⌘Z` 撤销重做，发现小问题随手改完即可提交，无需切回编辑器。
- **逐行 Git Blame 热度色带** — 一键开启逐行提交日期与作者标注，按时间远近呈现渐变色带，点击任意行直接跳转到 Git Log 对应提交。
- **语法高亮与图片预览** — 内嵌 `JetBrains Mono` 字体，基于 Tree-sitter 支持 Kotlin、Rust、Java、XML、JS/TS、JSON、YAML、TOML、Python 等语法高亮，并支持图片变更前后对比预览。
- **可视化 Git Log 与多选汇总** — 多分支彩色提交图、分支/Tag 侧边栏、类 JetBrains 的 `Text / User / Date / Paths` 组合筛选，并支持多选提交汇总查看所有变更文件。
- **原生 Stash 与子仓库兼容** — 左侧集成 `Changes | Stash` 双标签，自动发现嵌套子仓库/Submodule（支持由内向外联动提交）；底层直连系统 `git` CLI，完整兼容 SSH、GPG 签名、Hooks 与 Worktree。
- **日间 / 夜间 / 跟随系统** — 右上角一键切换三态主题，平滑响应 macOS 系统外观变化。
- **原生极致轻快** — 纯 Rust + GPUI（Metal GPU 渲染），冷启动极快，安装包体克制（`.app` 约 13 MB，`.dmg` 约 4.5 MB），大文件 Diff 依然流畅不卡顿。

---

## 界面预览

### 日间模式与逐行 Git Blame
![Gitty 日间模式与 Git Blame](docs/screenshots/blame-light.png)

### Git Log 分支图与筛选
![Gitty Git Log 与分支图](docs/screenshots/git-log.png)

---

## 常用快捷键

| 快捷键 | 功能 |
| --- | --- |
| `F7` / `⇧F7` | 跳转到下一处 / 上一处变更 |
| `⌘1` / `⌘2` | 切换 Changes / Git Log 视图 |
| `⌘K` | 聚焦提交信息输入框 |
| `⌘↵` | 提交已勾选变更 |
| `⌘⌥Z` | 回滚当前选中文件 |
| `⌘D` | 最大化 / 还原 Diff 区域 |
| `⌘F` | Diff 页内查找 |
| `⌘O` | 打开本地仓库 |
| `⌘=` / `⌘-` / `⌘0` | 缩放代码字号 |

---

## 安装方式

### 下载 DMG（macOS Apple Silicon）

1. 前往 [GitHub Releases](https://github.com/iteron-me/gitty/releases) 下载最新版本的 `.dmg`。
2. 打开 `.dmg`，将 **Gitty.app** 拖入 **Applications（应用程序）**。
3. 由于 CI 产物为自签名（ad-hoc），首次启动如遇到 macOS 安全拦截，在终端执行一次即可：
   ```bash
   xattr -cr /Applications/Gitty.app
   ```
4. *（可选）* 安装 `gitty` 命令行工具，随时在终端用 `gitty .` 打开当前仓库：
   ```bash
   mkdir -p ~/.local/bin
   ln -sf /Applications/Gitty.app/Contents/Resources/bin/gitty ~/.local/bin/gitty
   ```

### 源码构建

需要 Rust stable（`edition = "2024"`）及 macOS 13+。

```bash
# 构建 Gitty.app 并安装到 /Applications/Gitty.app 与 ~/.local/bin/gitty
./scripts/bundle_macos.sh
./scripts/install.sh

# 或直接打包可分发 .dmg 到 dist/
./scripts/create_dmg.sh --build
```
