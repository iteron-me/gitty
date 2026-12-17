use std::collections::HashSet;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use jetdiff_diff_engine::{DiffOptions, SideRow, compute_diff};
use jetdiff_git_core::{ChangedFile, FileStatus, read_working_diff_contents_against};
use serde::{Deserialize, Serialize};

const MAX_TOTAL_DIFF_BYTES: usize = 10_000;
const MAX_SINGLE_FILE_DIFF_BYTES: usize = 2_800;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AiProviderKind {
    #[default]
    Auto,
    ClaudeCli,
    CodexCli,
    GeminiCli,
    CustomApi,
}

impl AiProviderKind {
    pub fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::ClaudeCli => "Claude CLI",
            Self::CodexCli => "Codex CLI",
            Self::GeminiCli => "Gemini CLI",
            Self::CustomApi => "Custom API",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum CommitLanguage {
    #[default]
    Auto,
    Chinese,
    English,
}

impl CommitLanguage {
    pub const ALL: [Self; 3] = [Self::Auto, Self::Chinese, Self::English];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiCommitConfig {
    pub provider: AiProviderKind,
    pub language: CommitLanguage,
    /// Optional model override for CLI backends (e.g. `haiku` for Claude, blank for CLI default).
    pub cli_model: String,
    /// OpenAI-compatible API base URL (e.g. `https://api.openai.com/v1`, `https://api.deepseek.com/v1`, `http://127.0.0.1:11434/v1`).
    pub api_base_url: String,
    pub api_key: String,
    pub api_model: String,
}

impl Default for AiCommitConfig {
    fn default() -> Self {
        Self {
            provider: AiProviderKind::Auto,
            language: CommitLanguage::Auto,
            cli_model: String::new(),
            api_base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            api_model: "gpt-4o-mini".to_string(),
        }
    }
}

impl AiCommitConfig {
    pub fn has_custom_api_configured(&self) -> bool {
        let base = self.api_base_url.trim();
        let model = self.api_model.trim();
        if base.is_empty() || model.is_empty() {
            return false;
        }
        // Local endpoints (Ollama / LM Studio / vLLM) do not require an API key; remote endpoints do.
        let is_local = base.contains("127.0.0.1") || base.contains("localhost");
        is_local || !self.api_key.trim().is_empty()
    }
}

#[derive(Debug, Clone, Default)]
pub struct DetectedAiBackends {
    pub claude_cli: Option<PathBuf>,
    pub codex_cli: Option<PathBuf>,
    pub gemini_cli: Option<PathBuf>,
    pub env_openai_key: bool,
    pub env_deepseek_key: bool,
}

#[derive(Debug, Clone)]
pub enum ResolvedBackend {
    ClaudeCli {
        bin: PathBuf,
        model: Option<String>,
    },
    CodexCli {
        bin: PathBuf,
        model: Option<String>,
    },
    GeminiCli {
        bin: PathBuf,
        model: Option<String>,
    },
    OpenAiCompat {
        label: String,
        endpoint: String,
        api_key: String,
        model: String,
    },
}

impl ResolvedBackend {
    pub fn display_name(&self) -> String {
        match self {
            Self::ClaudeCli { model, .. } => match model {
                Some(m) => format!("Claude CLI ({m})"),
                None => "Claude CLI".to_string(),
            },
            Self::CodexCli { model, .. } => match model {
                Some(m) => format!("Codex CLI ({m})"),
                None => "Codex CLI".to_string(),
            },
            Self::GeminiCli { model, .. } => match model {
                Some(m) => format!("Gemini CLI ({m})"),
                None => "Gemini CLI".to_string(),
            },
            Self::OpenAiCompat { label, model, .. } => format!("{label} ({model})"),
        }
    }
}

/// One checked file (plus optional partial hunk selection) to summarize into a commit message.
#[derive(Debug, Clone)]
pub struct CommitDiffTarget {
    pub repo_root: PathBuf,
    pub repo_label: Option<String>,
    pub file: ChangedFile,
    pub selected_hunks: Option<HashSet<usize>>,
    /// Base revision to diff against (`None` defaults to `"HEAD"`).
    pub base_rev: Option<String>,
}

#[cfg(target_os = "windows")]
fn configure_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_cmd: &mut Command) {}

fn user_home_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(PathBuf::from))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
}

pub fn ai_config_path() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
        return Some(appdata.join("gitty").join("ai.json"));
    }
    user_home_dir().map(|h| h.join(".config/gitty/ai.json"))
}

pub fn load_ai_config() -> AiCommitConfig {
    let Some(path) = ai_config_path() else {
        return AiCommitConfig::default();
    };
    let Ok(raw) = fs::read_to_string(&path) else {
        return AiCommitConfig::default();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

pub fn save_ai_config(cfg: &AiCommitConfig) -> Result<()> {
    let Some(path) = ai_config_path() else {
        bail!("Cannot determine config directory");
    };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(cfg)?;
    fs::write(&path, json)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

/// Locate a CLI binary across `PATH` and common macOS/Linux/Windows install directories
/// (GUI apps launched from Finder/Spotlight do not inherit shell PATH additions like Homebrew).
pub fn find_cli_binary(name: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    if let Some(path_var) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path_var));
    }

    #[cfg(not(target_os = "windows"))]
    {
        for std_dir in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"] {
            dirs.push(PathBuf::from(std_dir));
        }
        if let Some(home) = user_home_dir() {
            for rel in [
                ".local/bin",
                ".npm-global/bin",
                ".volta/bin",
                ".asdf/shims",
                ".cargo/bin",
                ".bun/bin",
            ] {
                dirs.push(home.join(rel));
            }
            // Check nvm current/latest node bin if present
            let nvm_dir = home.join(".nvm/versions/node");
            if let Ok(entries) = fs::read_dir(nvm_dir) {
                let mut versions: Vec<PathBuf> = entries
                    .flatten()
                    .map(|e| e.path().join("bin"))
                    .filter(|p| p.is_dir())
                    .collect();
                versions.sort();
                versions.reverse();
                dirs.extend(versions);
            }
        }
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA").map(PathBuf::from) {
            dirs.push(appdata.join("npm"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            dirs.push(local.join("Programs").join("claude"));
            dirs.push(local.join("pnpm"));
            dirs.push(local.join("Volta").join("bin"));
        }
        if let Some(nvm_symlink) = std::env::var_os("NVM_SYMLINK").map(PathBuf::from) {
            dirs.push(nvm_symlink);
        }
        if let Some(home) = user_home_dir() {
            dirs.push(home.join(".local").join("bin"));
            dirs.push(home.join(".cargo").join("bin"));
            dirs.push(home.join("scoop").join("shims"));
            dirs.push(home.join(".bun").join("bin"));
        }
    }

    let candidates: Vec<String> = if cfg!(target_os = "windows") {
        // Prefer native `.exe` (e.g. Claude Code native binary) over npm `.cmd` wrappers.
        vec![format!("{name}.exe"), format!("{name}.cmd"), name.to_string()]
    } else {
        vec![name.to_string()]
    };

    for dir in dirs {
        for cand in &candidates {
            let p = dir.join(cand);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

pub fn detect_ai_backends() -> DetectedAiBackends {
    DetectedAiBackends {
        claude_cli: find_cli_binary("claude"),
        codex_cli: find_cli_binary("codex"),
        gemini_cli: find_cli_binary("gemini"),
        env_openai_key: std::env::var("OPENAI_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty()),
        env_deepseek_key: std::env::var("DEEPSEEK_API_KEY")
            .ok()
            .is_some_and(|v| !v.trim().is_empty()),
    }
}

pub fn normalize_chat_completions_url(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/chat/completions") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{trimmed}/chat/completions")
    } else {
        format!("{trimmed}/v1/chat/completions")
    }
}

/// Resolve the ordered list of candidate backends to try.
/// Explicit provider selection returns at most 1 backend; `Auto` returns all available
/// backends in priority order so a broken/unauthenticated CLI automatically falls back.
pub fn resolve_candidate_backends(
    config: &AiCommitConfig,
    detected: &DetectedAiBackends,
) -> Vec<ResolvedBackend> {
    let cli_model_override = config.cli_model.trim();
    let opt_model = || (!cli_model_override.is_empty()).then(|| cli_model_override.to_string());

    let make_claude = |bin: &PathBuf| ResolvedBackend::ClaudeCli {
        bin: bin.clone(),
        model: opt_model(),
    };
    let make_codex = |bin: &PathBuf| ResolvedBackend::CodexCli {
        bin: bin.clone(),
        model: opt_model(),
    };
    let make_gemini = |bin: &PathBuf| ResolvedBackend::GeminiCli {
        bin: bin.clone(),
        model: opt_model(),
    };
    let make_custom_api = || {
        if !config.has_custom_api_configured() {
            return None;
        }
        Some(ResolvedBackend::OpenAiCompat {
            label: "Custom API".to_string(),
            endpoint: normalize_chat_completions_url(&config.api_base_url),
            api_key: config.api_key.trim().to_string(),
            model: config.api_model.trim().to_string(),
        })
    };

    match config.provider {
        AiProviderKind::ClaudeCli => detected.claude_cli.as_ref().map(make_claude).into_iter().collect(),
        AiProviderKind::CodexCli => detected.codex_cli.as_ref().map(make_codex).into_iter().collect(),
        AiProviderKind::GeminiCli => detected.gemini_cli.as_ref().map(make_gemini).into_iter().collect(),
        AiProviderKind::CustomApi => make_custom_api().into_iter().collect(),
        AiProviderKind::Auto => {
            let mut list = Vec::new();
            if let Some(custom) = make_custom_api() {
                list.push(custom);
            }
            if let Some(bin) = &detected.claude_cli {
                list.push(make_claude(bin));
            }
            if let Some(bin) = &detected.codex_cli {
                list.push(make_codex(bin));
            }
            if let Some(bin) = &detected.gemini_cli {
                list.push(make_gemini(bin));
            }
            if detected.env_openai_key
                && let Ok(key) = std::env::var("OPENAI_API_KEY")
                && !key.trim().is_empty()
            {
                list.push(ResolvedBackend::OpenAiCompat {
                    label: "OpenAI Env".to_string(),
                    endpoint: "https://api.openai.com/v1/chat/completions".to_string(),
                    api_key: key.trim().to_string(),
                    model: "gpt-4o-mini".to_string(),
                });
            }
            if detected.env_deepseek_key
                && let Ok(key) = std::env::var("DEEPSEEK_API_KEY")
                && !key.trim().is_empty()
            {
                list.push(ResolvedBackend::OpenAiCompat {
                    label: "DeepSeek Env".to_string(),
                    endpoint: "https://api.deepseek.com/v1/chat/completions".to_string(),
                    api_key: key.trim().to_string(),
                    model: "deepseek-chat".to_string(),
                });
            }
            list
        }
    }
}

pub fn resolve_backend(
    config: &AiCommitConfig,
    detected: &DetectedAiBackends,
) -> Option<ResolvedBackend> {
    resolve_candidate_backends(config, detected).into_iter().next()
}

fn is_noise_diff_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    matches!(
        base,
        "cargo.lock"
            | "package-lock.json"
            | "yarn.lock"
            | "pnpm-lock.yaml"
            | "composer.lock"
            | "gemfile.lock"
            | "poetry.lock"
            | "uv.lock"
            | "gradle.lockfile"
            | "podfile.lock"
    ) || lower.ends_with(".pbxproj")
        || lower.ends_with(".min.js")
        || lower.ends_with(".min.css")
        || lower.ends_with(".map")
        || lower.ends_with(".svg")
}

fn status_tag(status: FileStatus) -> &'static str {
    if status.is_unversioned() || status == FileStatus::Added {
        "A"
    } else if status == FileStatus::Deleted {
        "D"
    } else if status == FileStatus::Renamed {
        "R"
    } else {
        "M"
    }
}

fn read_recent_commit_subjects(repo_root: &Path, count: usize) -> Vec<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(repo_root)
        .args(["log", "-n", &count.to_string(), "--pretty=format:%s"]);
    configure_no_window(&mut cmd);
    let Ok(out) = cmd.output() else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// Build a compact, token-budgeted diff summary strictly for the checked files/hunks.
pub fn build_commit_prompt(
    targets: &[CommitDiffTarget],
    recent_subjects: &[String],
    language: CommitLanguage,
) -> String {
    let mut file_stat_lines: Vec<String> = Vec::new();
    let mut file_patches: Vec<(String, String)> = Vec::new();

    let diff_opts = DiffOptions {
        ignore_whitespace: false,
        fold_unchanged: false,
        context_lines: 2,
    };
    let empty_folds = HashSet::new();

    for target in targets {
        let display_path = match &target.repo_label {
            Some(lbl) if !lbl.is_empty() => format!("{lbl}/{}", target.file.path),
            _ => target.file.path.clone(),
        };
        let tag = status_tag(target.file.status);

        if is_noise_diff_file(&target.file.path) {
            file_stat_lines.push(format!("{tag} {display_path} (generated/lockfile omitted)"));
            continue;
        }

        let base = target.base_rev.as_deref().unwrap_or("HEAD");
        let Ok(pair) = read_working_diff_contents_against(&target.repo_root, base, &target.file)
        else {
            file_stat_lines.push(format!("{tag} {display_path}"));
            continue;
        };

        if pair.is_binary {
            file_stat_lines.push(format!("{tag} {display_path} (binary)"));
            continue;
        }

        let file_diff = compute_diff(&pair.old_text, &pair.new_text, diff_opts, &empty_folds);
        let mut adds = 0usize;
        let mut dels = 0usize;
        let mut patch = String::new();

        for hunk in &file_diff.hunks {
            if let Some(ref allowed) = target.selected_hunks
                && !allowed.contains(&hunk.id)
            {
                continue;
            }
            patch.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                hunk.old_lines.start + 1,
                hunk.old_lines.len(),
                hunk.new_lines.start + 1,
                hunk.new_lines.len()
            ));
            for row_idx in hunk.left_side_rows.clone() {
                if let Some(SideRow::Line { cell, .. }) = file_diff.left_rows.get(row_idx) {
                    dels += 1;
                    patch.push('-');
                    patch.push_str(&cell.text);
                    patch.push('\n');
                }
            }
            for row_idx in hunk.right_side_rows.clone() {
                if let Some(SideRow::Line { cell, .. }) = file_diff.right_rows.get(row_idx) {
                    adds += 1;
                    patch.push('+');
                    patch.push_str(&cell.text);
                    patch.push('\n');
                }
            }
        }

        file_stat_lines.push(format!("{tag} {display_path} (+{adds} -{dels})"));
        if !patch.is_empty() {
            file_patches.push((display_path, patch));
        }
    }

    let lang_instruction = match language {
        CommitLanguage::Auto => {
            if recent_subjects.is_empty() {
                "Write a concise Conventional Commit message in English (e.g. `feat: ...` or `fix: ...`)."
            } else {
                "Match the exact language (Chinese or English) and style/convention used in the recent repository commits below."
            }
        }
        CommitLanguage::Chinese => {
            "Write the commit message in concise Simplified Chinese (e.g. `feat: ...` or `fix: ...`)."
        }
        CommitLanguage::English => {
            "Write the commit message in concise English using Conventional Commits style (e.g. `feat: ...` or `fix: ...`)."
        }
    };

    let mut prompt = String::new();
    prompt.push_str(
        "You are a Git commit message generator. Output ONLY the commit message text — no markdown code fences, no quotes, no preamble, no explanation.\n",
    );
    prompt.push_str(lang_instruction);
    prompt.push_str(
        "\nKeep the subject line under 72 characters, clear and specific to what actually changed. Add a brief bulleted body ONLY if multiple distinct areas changed; otherwise output a single subject line.\n",
    );

    if !recent_subjects.is_empty() {
        prompt.push_str("\nRecent commits in this repository (for style & language reference):\n");
        for s in recent_subjects.iter().take(5) {
            prompt.push_str("- ");
            prompt.push_str(s);
            prompt.push('\n');
        }
    }

    prompt.push_str("\nChanged files selected for commit:\n");
    for line in &file_stat_lines {
        prompt.push_str("- ");
        prompt.push_str(line);
        prompt.push('\n');
    }

    if !file_patches.is_empty() {
        prompt.push_str("\nSelected diff hunks:\n");
        let per_file_cap = (MAX_TOTAL_DIFF_BYTES / file_patches.len().max(1))
            .clamp(500, MAX_SINGLE_FILE_DIFF_BYTES);
        let mut used = 0usize;

        for (path, patch) in file_patches {
            if used >= MAX_TOTAL_DIFF_BYTES {
                prompt.push_str("\n... (remaining diffs omitted for brevity)\n");
                break;
            }
            let remaining = MAX_TOTAL_DIFF_BYTES - used;
            let budget = per_file_cap.min(remaining);
            let header = format!("\n--- {path} ---\n");
            prompt.push_str(&header);
            used += header.len();

            if patch.len() <= budget {
                prompt.push_str(&patch);
                used += patch.len();
            } else {
                let mut end = budget;
                while end > 0 && !patch.is_char_boundary(end) {
                    end -= 1;
                }
                prompt.push_str(&patch[..end]);
                prompt.push_str("\n... (truncated)\n");
                used += end + 16;
            }
        }
    }

    prompt
}

/// Clean LLM response into a ready-to-commit plain text message.
pub fn sanitize_commit_message(raw: &str) -> String {
    let mut text = raw.trim().to_string();

    // Strip wrapping ```...``` fences if the model ignored instructions
    if text.starts_with("```") {
        if let Some(first_nl) = text.find('\n') {
            text = text[first_nl + 1..].to_string();
        }
        if let Some(stripped) = text.trim_end().strip_suffix("```") {
            text = stripped.trim().to_string();
        }
    }

    // Strip common chatty prefixes
    for prefix in [
        "Commit message:",
        "commit message:",
        "Suggested commit message:",
        "提交信息：",
        "提交信息:",
    ] {
        if let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim().to_string();
        }
    }

    // Strip wrapping quotes if the entire message is quoted
    if ((text.starts_with('"') && text.ends_with('"'))
        || (text.starts_with('`') && text.ends_with('`')))
        && text.len() >= 2
    {
        text = text[1..text.len() - 1].trim().to_string();
    }

    text.trim().to_string()
}

fn augmented_path_env(bin: &Path) -> Option<String> {
    let bin_dir = bin.parent()?;
    let mut dirs = vec![bin_dir.to_path_buf()];
    #[cfg(not(target_os = "windows"))]
    {
        for extra in ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin"] {
            let p = PathBuf::from(extra);
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    if let Some(existing) = std::env::var_os("PATH") {
        for p in std::env::split_paths(&existing) {
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
    }
    std::env::join_paths(dirs)
        .ok()
        .map(|s| s.to_string_lossy().into_owned())
}

fn wait_child_with_timeout(
    mut child: Child,
    timeout: Duration,
    label: &str,
) -> Result<(bool, String, String)> {
    let stdout_handle = child.stdout.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });
    let stderr_handle = child.stderr.take().map(|mut r| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = r.read_to_end(&mut buf);
            String::from_utf8_lossy(&buf).into_owned()
        })
    });

    let start = Instant::now();
    let status = loop {
        match child.try_wait()? {
            Some(st) => break st,
            None => {
                if start.elapsed() >= timeout {
                    // On Windows, npm CLI shims run via `cmd.exe -> node.exe`; kill the whole
                    // process tree so descendant processes don't keep stdout/stderr pipes open
                    // and deadlock the reader threads.
                    #[cfg(target_os = "windows")]
                    {
                        let mut tk = Command::new("taskkill");
                        configure_no_window(&mut tk);
                        let _ = tk
                            .args(["/F", "/T", "/PID", &child.id().to_string()])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status();
                    }
                    let _ = child.kill();
                    let _ = child.wait();
                    drop(stdout_handle);
                    drop(stderr_handle);
                    bail!("{label} timed out after {}s", timeout.as_secs());
                }
                std::thread::sleep(Duration::from_millis(40));
            }
        }
    };

    let stdout = stdout_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr = stderr_handle
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    Ok((status.success(), stdout, stderr))
}

fn summarize_cli_error(label: &str, stderr: &str, stdout: &str) -> String {
    let raw = if !stderr.trim().is_empty() {
        stderr.trim()
    } else {
        stdout.trim()
    };
    let line = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("unknown error");
    let clipped: String = line.chars().take(160).collect();
    format!("{label} failed: {clipped}")
}

fn run_claude_cli(
    bin: &Path,
    model: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let mut cmd = Command::new(bin);
    cmd.args([
        "-p",
        "--no-session-persistence",
        "--tools",
        "",
        "--output-format",
        "text",
    ]);
    if let Some(m) = model {
        cmd.args(["--model", m]);
    }
    if let Some(path_val) = augmented_path_env(bin) {
        cmd.env("PATH", path_val);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_no_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to start Claude CLI at {}", bin.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let (ok, stdout, stderr) = wait_child_with_timeout(child, timeout, "Claude CLI")?;
    if !ok {
        bail!("{}", summarize_cli_error("Claude CLI", &stderr, &stdout));
    }
    Ok(stdout)
}

fn run_codex_cli(
    bin: &Path,
    model: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let out_file = std::env::temp_dir().join(format!(
        "gitty-codex-commit-{}-{}.txt",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));

    let mut cmd = Command::new(bin);
    cmd.args([
        "exec",
        "--ephemeral",
        "--skip-git-repo-check",
        "-s",
        "read-only",
        "-o",
    ])
    .arg(&out_file);
    if let Some(m) = model {
        cmd.args(["-m", m]);
    }
    cmd.arg("-");
    if let Some(path_val) = augmented_path_env(bin) {
        cmd.env("PATH", path_val);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_no_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to start Codex CLI at {}", bin.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let wait_res = wait_child_with_timeout(child, timeout, "Codex CLI");
    let file_text = fs::read_to_string(&out_file).ok();
    let _ = fs::remove_file(&out_file);

    let (ok, stdout, stderr) = wait_res?;
    if !ok {
        bail!("{}", summarize_cli_error("Codex CLI", &stderr, &stdout));
    }
    if let Some(text) = file_text
        && !text.trim().is_empty()
    {
        return Ok(text);
    }
    Ok(stdout)
}

fn run_gemini_cli(
    bin: &Path,
    model: Option<&str>,
    prompt: &str,
    timeout: Duration,
) -> Result<String> {
    let mut cmd = Command::new(bin);
    if let Some(m) = model {
        cmd.args(["-m", m]);
    }
    cmd.args(["-p", ""]);
    if let Some(path_val) = augmented_path_env(bin) {
        cmd.env("PATH", path_val);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_no_window(&mut cmd);

    let mut child = cmd
        .spawn()
        .with_context(|| format!("Failed to start Gemini CLI at {}", bin.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let (ok, stdout, stderr) = wait_child_with_timeout(child, timeout, "Gemini CLI")?;
    if !ok {
        bail!("{}", summarize_cli_error("Gemini CLI", &stderr, &stdout));
    }
    Ok(stdout)
}

fn curl_binary() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    }
}

fn run_openai_compat_api(
    endpoint: &str,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    prompt: &str,
) -> Result<String> {
    let body_json = serde_json::json!({
        "model": model,
        "temperature": 0.2,
        "messages": [
            {
                "role": "system",
                "content": system_prompt
            },
            {
                "role": "user",
                "content": prompt
            }
        ]
    });
    let payload_path = std::env::temp_dir().join(format!(
        "gitty-ai-req-{}-{}.json",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    fs::write(&payload_path, serde_json::to_vec(&body_json)?)?;

    // Pass Authorization header via curl stdin config (`-K -`) so API keys never appear in `ps`.
    let mut curl_cfg = String::from("header = \"Content-Type: application/json\"\n");
    if !api_key.is_empty() {
        let escaped_key = api_key.replace('\\', "\\\\").replace('"', "\\\"");
        curl_cfg.push_str(&format!("header = \"Authorization: Bearer {escaped_key}\"\n"));
    }

    let mut cmd = Command::new(curl_binary());
    cmd.args([
        "-sS",
        "--max-time",
        "45",
        "-X",
        "POST",
        "-K",
        "-",
        "--data-binary",
    ])
    .arg(format!("@{}", payload_path.display()))
    .arg(endpoint);
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    configure_no_window(&mut cmd);

    let spawn_res = cmd.spawn();
    let mut child = match spawn_res {
        Ok(c) => c,
        Err(err) => {
            let _ = fs::remove_file(&payload_path);
            return Err(err).context("Failed to spawn curl for AI API request");
        }
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(curl_cfg.as_bytes());
    }
    let output = child.wait_with_output()?;
    let _ = fs::remove_file(&payload_path);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("AI API network error: {}", stderr.trim());
    }

    let raw = String::from_utf8_lossy(&output.stdout);
    let parsed: serde_json::Value = serde_json::from_str(&raw).with_context(|| {
        let preview: String = raw.chars().take(180).collect();
        format!("Invalid JSON from AI API: {preview}")
    })?;

    if let Some(err_msg) = parsed
        .pointer("/error/message")
        .and_then(|v| v.as_str())
        .or_else(|| parsed.get("error").and_then(|v| v.as_str()))
    {
        bail!("AI API error: {err_msg}");
    }

    let content = parsed
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow::anyhow!("AI API returned no message content"))?;
    Ok(content.to_string())
}

/// Generate a commit message on a background thread for the checked files/hunks.
/// In `Auto` mode, automatically falls back across detected backends if an earlier CLI fails.
pub fn generate_commit_message(
    primary_repo_root: &Path,
    targets: &[CommitDiffTarget],
    config: &AiCommitConfig,
    detected: &DetectedAiBackends,
) -> Result<(String, String)> {
    if targets.is_empty() {
        bail!("Check at least one changed file first.");
    }
    let candidates = resolve_candidate_backends(config, detected);
    if candidates.is_empty() {
        bail!("No AI provider ready. Configure a provider in AI Commit settings.");
    }
    let recent = read_recent_commit_subjects(primary_repo_root, 5);
    let prompt = build_commit_prompt(targets, &recent, config.language);
    let total = candidates.len();
    let mut last_err: Option<anyhow::Error> = None;

    for (idx, backend) in candidates.into_iter().enumerate() {
        let has_fallback = idx + 1 < total;
        let timeout = if has_fallback {
            Duration::from_secs(18)
        } else {
            Duration::from_secs(45)
        };
        let backend_name = backend.display_name();
        let attempt = match &backend {
            ResolvedBackend::ClaudeCli { bin, model } => {
                run_claude_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::CodexCli { bin, model } => {
                run_codex_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::GeminiCli { bin, model } => {
                run_gemini_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::OpenAiCompat {
                endpoint,
                api_key,
                model,
                ..
            } => run_openai_compat_api(
                endpoint,
                api_key,
                model,
                "You write clear, accurate Git commit messages. Return ONLY the commit message text with no markdown fences or explanation.",
                &prompt,
            ),
        };
        match attempt {
            Ok(raw) => {
                let cleaned = sanitize_commit_message(&raw);
                if !cleaned.is_empty() {
                    return Ok((cleaned, backend_name));
                }
                last_err = Some(anyhow::anyhow!(
                    "{backend_name} returned an empty commit message."
                ));
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("Failed to generate commit message")))
}

fn sanitize_ai_merge_lines(raw: &str) -> Result<Vec<String>> {
    let normalized = raw.replace("\r\n", "\n");
    let mut lines: Vec<&str> = normalized.lines().collect();

    while lines.first().is_some_and(|l| l.trim().is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }

    if lines.len() >= 2
        && lines.first().is_some_and(|l| l.trim_start().starts_with("```"))
        && lines.last().is_some_and(|l| l.trim() == "```")
    {
        lines.remove(0);
        lines.pop();
    }

    if lines.iter().any(|l| {
        let t = l.trim_start();
        t.starts_with("<<<<<<<") || t.starts_with("=======") || t.starts_with(">>>>>>>")
    }) {
        bail!("AI output still contained Git conflict markers");
    }

    Ok(lines.into_iter().map(str::to_string).collect())
}

/// Resolve a single 3-way merge conflict block using the user's configured AI provider
/// (with automatic fallback across detected local CLIs / custom OpenAI-compatible APIs).
pub fn resolve_conflict_with_ai(
    file_path: &str,
    conflict: &jetdiff_diff_engine::ConflictContext,
    ours_label: &str,
    theirs_label: &str,
    config: &AiCommitConfig,
    detected: &DetectedAiBackends,
) -> Result<(Vec<String>, String)> {
    let candidates = resolve_candidate_backends(config, detected);
    if candidates.is_empty() {
        bail!("No AI provider ready. Configure a provider in AI settings.");
    }

    let mut prompt = String::new();
    prompt.push_str("You are resolving a Git 3-way merge conflict in a source file.\n");
    prompt.push_str(
        "Merge BOTH intentions cleanly when compatible, or choose the most correct logic.\n",
    );
    prompt.push_str("CRITICAL RULES:\n");
    prompt.push_str("- Output ONLY the exact replacement lines for the conflicting region.\n");
    prompt.push_str("- Do NOT include surrounding context lines, explanations, or conflict markers (<<<<<<< / ======= / >>>>>>>).\n");
    prompt.push_str("- Preserve exact indentation and syntax style.\n\n");
    prompt.push_str(&format!("File: {file_path}\n\n"));

    if !conflict.before_lines.is_empty() {
        prompt.push_str("=== CONTEXT BEFORE ===\n");
        for l in &conflict.before_lines {
            prompt.push_str(l);
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    if !conflict.base_lines.is_empty() {
        prompt.push_str("=== BASE (COMMON ANCESTOR) ===\n");
        for l in &conflict.base_lines {
            prompt.push_str(l);
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    prompt.push_str(&format!("=== OURS ({ours_label}) ===\n"));
    for l in &conflict.ours_lines {
        prompt.push_str(l);
        prompt.push('\n');
    }
    prompt.push('\n');
    prompt.push_str(&format!("=== THEIRS ({theirs_label}) ===\n"));
    for l in &conflict.theirs_lines {
        prompt.push_str(l);
        prompt.push('\n');
    }
    prompt.push('\n');
    if !conflict.after_lines.is_empty() {
        prompt.push_str("=== CONTEXT AFTER ===\n");
        for l in &conflict.after_lines {
            prompt.push_str(l);
            prompt.push('\n');
        }
        prompt.push('\n');
    }
    prompt.push_str("Return ONLY the resolved replacement lines:");

    let sys_prompt = "You are an expert code merge resolver. Return ONLY the resolved replacement code lines for the conflict block, with exact indentation and no markdown fences or explanation.";
    let total = candidates.len();
    let mut last_err: Option<anyhow::Error> = None;

    for (idx, backend) in candidates.into_iter().enumerate() {
        let timeout = if idx + 1 < total {
            Duration::from_secs(20)
        } else {
            Duration::from_secs(45)
        };
        let backend_name = backend.display_name();
        let attempt = match &backend {
            ResolvedBackend::ClaudeCli { bin, model } => {
                run_claude_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::CodexCli { bin, model } => {
                run_codex_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::GeminiCli { bin, model } => {
                run_gemini_cli(bin, model.as_deref(), &prompt, timeout)
            }
            ResolvedBackend::OpenAiCompat {
                endpoint,
                api_key,
                model,
                ..
            } => run_openai_compat_api(endpoint, api_key, model, sys_prompt, &prompt),
        };
        match attempt {
            Ok(raw) => match sanitize_ai_merge_lines(&raw) {
                Ok(lines) => return Ok((lines, backend_name)),
                Err(err) => last_err = Some(err),
            },
            Err(err) => last_err = Some(err),
        }
    }

    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("AI conflict resolution failed")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_fences_prefixes_and_quotes() {
        assert_eq!(
            sanitize_commit_message("```\nfeat(ui): add AI commit button\n```"),
            "feat(ui): add AI commit button"
        );
        assert_eq!(
            sanitize_commit_message("Commit message: \"fix: handle empty diff\""),
            "fix: handle empty diff"
        );
        assert_eq!(
            sanitize_commit_message("提交信息：fix: 修复目录切换问题"),
            "fix: 修复目录切换问题"
        );
    }

    #[test]
    fn normalizes_openai_compatible_endpoints() {
        assert_eq!(
            normalize_chat_completions_url("https://api.openai.com/v1"),
            "https://api.openai.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_completions_url("https://api.deepseek.com/"),
            "https://api.deepseek.com/v1/chat/completions"
        );
        assert_eq!(
            normalize_chat_completions_url("http://127.0.0.1:11434/v1/chat/completions"),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
    }

    #[test]
    fn auto_resolution_prefers_configured_custom_api_then_cli() {
        let detected = DetectedAiBackends {
            claude_cli: Some(PathBuf::from("/opt/homebrew/bin/claude")),
            codex_cli: Some(PathBuf::from("/opt/homebrew/bin/codex")),
            gemini_cli: None,
            env_openai_key: false,
            env_deepseek_key: false,
        };

        // Default config has empty api_key -> Auto selects Claude CLI
        let cfg = AiCommitConfig::default();
        let resolved = resolve_backend(&cfg, &detected).unwrap();
        assert!(matches!(resolved, ResolvedBackend::ClaudeCli { .. }));

        // Local Ollama URL (no API key needed) -> Auto selects Custom API
        let ollama = AiCommitConfig {
            api_base_url: "http://127.0.0.1:11434/v1".to_string(),
            api_model: "qwen2.5-coder:7b".to_string(),
            ..Default::default()
        };
        let resolved_ollama = resolve_backend(&ollama, &detected).unwrap();
        assert!(matches!(resolved_ollama, ResolvedBackend::OpenAiCompat { .. }));

        // Explicit Codex selection overrides Claude CLI
        let codex_cfg = AiCommitConfig {
            provider: AiProviderKind::CodexCli,
            ..Default::default()
        };
        let resolved_codex = resolve_backend(&codex_cfg, &detected).unwrap();
        assert!(matches!(resolved_codex, ResolvedBackend::CodexCli { .. }));
    }

    #[test]
    fn skips_lockfiles_in_diff_prompt() {
        assert!(is_noise_diff_file("Cargo.lock"));
        assert!(is_noise_diff_file("frontend/package-lock.json"));
        assert!(!is_noise_diff_file("crates/app/src/app_view.rs"));
    }

    #[test]
    fn sanitize_ai_merge_preserves_indent_and_rejects_markers() {
        let fenced = "```rust\n    let x = a + b;\n    let y = x * 2;\n```\n";
        assert_eq!(
            sanitize_ai_merge_lines(fenced).unwrap(),
            vec!["    let x = a + b;", "    let y = x * 2;"]
        );
        let bad = "<<<<<<< HEAD\na\n=======\nb\n>>>>>>> feat\n";
        assert!(sanitize_ai_merge_lines(bad).is_err());
    }
}
