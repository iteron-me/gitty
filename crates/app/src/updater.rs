use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

const GITHUB_LATEST_RELEASE_API: &str =
    "https://api.github.com/repos/iteron-me/gitty/releases/latest";
const GITHUB_LATEST_RELEASE_WEB: &str = "https://github.com/iteron-me/gitty/releases/latest";

pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone)]
pub struct UpdateRelease {
    pub tag: String,
    pub version: String,
    pub asset_name: String,
    pub download_url: String,
    pub sha256_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct PreparedUpdate {
    pub tag: String,
    pub staged_path: PathBuf,
    pub temp_dir: PathBuf,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[cfg(target_os = "windows")]
fn configure_no_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(target_os = "windows"))]
fn configure_no_window(_cmd: &mut Command) {}

fn curl_binary() -> &'static str {
    if cfg!(target_os = "windows") {
        "curl.exe"
    } else {
        "curl"
    }
}

/// Parse SemVer `vX.Y.Z[-prerelease]` into `(major, minor, patch, prerelease)`.
pub fn parse_semver(raw: &str) -> Option<(u64, u64, u64, Option<String>)> {
    let trimmed = raw.trim().strip_prefix('v').unwrap_or(raw.trim());
    let (core, pre) = match trimmed.split_once('-') {
        Some((c, p)) => (c, Some(p.to_string())),
        None => (trimmed, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch, pre))
}

/// Returns `true` if `candidate` is strictly newer than `current`.
pub fn is_newer_version(current: &str, candidate: &str) -> bool {
    let Some((cmaj, cmin, cpat, cpre)) = parse_semver(current) else {
        return false;
    };
    let Some((lmaj, lmin, lpat, lpre)) = parse_semver(candidate) else {
        return false;
    };
    match (lmaj, lmin, lpat).cmp(&(cmaj, cmin, cpat)) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => match (cpre, lpre) {
            (Some(_), None) => true,
            (Some(c), Some(l)) => l > c,
            _ => false,
        },
    }
}

fn is_allowed_download_url(url: &str) -> bool {
    url.starts_with("https://github.com/iteron-me/gitty/")
        || url.starts_with("https://objects.githubusercontent.com/")
        || url.starts_with("https://release-assets.githubusercontent.com/")
}

#[cfg(target_os = "windows")]
fn is_windows_portable_install() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| !dir.join("unins000.exe").is_file()))
        .unwrap_or(false)
}

fn expected_asset_suffixes() -> &'static [&'static str] {
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    {
        &["-macos-arm64.dmg"]
    }
    #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
    {
        &["-macos-x86_64.dmg", "-macos-arm64.dmg"]
    }
    #[cfg(target_os = "windows")]
    {
        if is_windows_portable_install() {
            &["-windows-x64-portable.zip"]
        } else {
            &["-windows-x64-setup.exe"]
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        &[]
    }
}

fn select_release_for_platform(
    json: &str,
    current_version: &str,
    suffixes: &[&str],
) -> Result<Option<UpdateRelease>> {
    let release: GithubRelease =
        serde_json::from_str(json).context("failed to parse GitHub release JSON")?;
    if release.draft || release.prerelease {
        return Ok(None);
    }
    if !is_newer_version(current_version, &release.tag_name) {
        return Ok(None);
    }

    let asset = suffixes.iter().find_map(|suffix| {
        release
            .assets
            .iter()
            .find(|a| a.name.ends_with(suffix) && is_allowed_download_url(&a.browser_download_url))
    });
    let Some(asset) = asset else {
        return Ok(None);
    };

    let sha_name = format!("{}.sha256", asset.name);
    let sha256_url = release
        .assets
        .iter()
        .find(|a| a.name == sha_name && is_allowed_download_url(&a.browser_download_url))
        .map(|a| a.browser_download_url.clone());

    let version = release
        .tag_name
        .trim()
        .strip_prefix('v')
        .unwrap_or(release.tag_name.trim())
        .to_string();

    Ok(Some(UpdateRelease {
        tag: release.tag_name,
        version,
        asset_name: asset.name.clone(),
        download_url: asset.browser_download_url.clone(),
        sha256_url,
    }))
}

fn extract_tag_from_release_url(url: &str) -> Option<String> {
    let (_, tag) = url.trim().rsplit_once("/releases/tag/")?;
    let clean = tag.trim().trim_end_matches('/');
    if clean.is_empty() || clean.contains('/') {
        return None;
    }
    Some(clean.to_string())
}

fn url_exists_head(url: &str) -> bool {
    if !is_allowed_download_url(url) {
        return false;
    }
    let mut cmd = Command::new(curl_binary());
    configure_no_window(&mut cmd);
    cmd.args([
        "-fsSIL",
        "--connect-timeout",
        "8",
        "--max-time",
        "12",
        "-H",
        &format!("User-Agent: Gitty/{CURRENT_VERSION}"),
        url,
    ])
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .status()
    .is_ok_and(|s| s.success())
}

/// Fallback check using `github.com/.../releases/latest` redirect — avoids `api.github.com`
/// 60 req/hr unauthenticated IP rate limits on shared VPNs / corporate NATs.
fn check_via_web_redirect(suffixes: &[&str]) -> Result<Option<UpdateRelease>> {
    let mut cmd = Command::new(curl_binary());
    configure_no_window(&mut cmd);
    let out = cmd
        .args([
            "-fsSL",
            "-o",
            if cfg!(target_os = "windows") {
                "NUL"
            } else {
                "/dev/null"
            },
            "-w",
            "%{url_effective}",
            "--connect-timeout",
            "8",
            "--max-time",
            "15",
            "-H",
            &format!("User-Agent: Gitty/{CURRENT_VERSION}"),
            GITHUB_LATEST_RELEASE_WEB,
        ])
        .output()
        .context("failed to invoke curl for release redirect check")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("release redirect check failed: {}", stderr.trim());
    }

    let final_url = String::from_utf8_lossy(&out.stdout);
    let Some(tag) = extract_tag_from_release_url(&final_url) else {
        return Ok(None);
    };
    if !is_newer_version(CURRENT_VERSION, &tag) {
        return Ok(None);
    }
    let version = tag.strip_prefix('v').unwrap_or(&tag).to_string();

    for suffix in suffixes {
        let asset_name = format!("Gitty-{tag}{suffix}");
        let download_url =
            format!("https://github.com/iteron-me/gitty/releases/download/{tag}/{asset_name}");
        if url_exists_head(&download_url) {
            let sha_url = format!("{download_url}.sha256");
            let sha256_url = url_exists_head(&sha_url).then_some(sha_url);
            return Ok(Some(UpdateRelease {
                tag,
                version,
                asset_name,
                download_url,
                sha256_url,
            }));
        }
    }
    Ok(None)
}

/// Check GitHub Releases for a newer version compatible with the current platform.
pub fn check_for_update() -> Result<Option<UpdateRelease>> {
    let suffixes = expected_asset_suffixes();
    if suffixes.is_empty() {
        return Ok(None);
    }
    if let Ok(custom_api) = std::env::var("GITTY_UPDATE_API_URL") {
        let mut cmd = Command::new(curl_binary());
        configure_no_window(&mut cmd);
        let out = cmd
            .args([
                "-fsSL",
                "--connect-timeout",
                "8",
                "--max-time",
                "15",
                "-H",
                "Accept: application/vnd.github+json",
                "-H",
                &format!("User-Agent: Gitty/{CURRENT_VERSION}"),
                &custom_api,
            ])
            .output()
            .context("failed to invoke curl for custom update API")?;
        if !out.status.success() {
            bail!(
                "update check failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        return select_release_for_platform(
            &String::from_utf8_lossy(&out.stdout),
            CURRENT_VERSION,
            suffixes,
        );
    }

    // Prefer web redirect (no 60 req/hr GitHub API IP limit), fall back to GitHub REST API.
    if let Ok(res) = check_via_web_redirect(suffixes) {
        return Ok(res);
    }

    let mut cmd = Command::new(curl_binary());
    configure_no_window(&mut cmd);
    let out = cmd
        .args([
            "-fsSL",
            "--connect-timeout",
            "8",
            "--max-time",
            "15",
            "-H",
            "Accept: application/vnd.github+json",
            "-H",
            &format!("User-Agent: Gitty/{CURRENT_VERSION}"),
            GITHUB_LATEST_RELEASE_API,
        ])
        .output()
        .context("failed to invoke curl for update check")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("update check failed: {}", stderr.trim());
    }

    let body = String::from_utf8_lossy(&out.stdout);
    select_release_for_platform(&body, CURRENT_VERSION, suffixes)
}

fn download_file(url: &str, dest: &Path) -> Result<()> {
    if !is_allowed_download_url(url) {
        bail!("refusing untrusted download URL: {url}");
    }
    let mut cmd = Command::new(curl_binary());
    configure_no_window(&mut cmd);
    let out = cmd
        .args([
            "-fSL",
            "--connect-timeout",
            "15",
            "--max-time",
            "300",
            "-H",
            &format!("User-Agent: Gitty/{CURRENT_VERSION}"),
            "-o",
        ])
        .arg(dest)
        .arg(url)
        .output()
        .context("failed to invoke curl for download")?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        bail!("download failed: {}", stderr.trim());
    }
    Ok(())
}

/// Download the release asset, verify SHA-256 (if published), and stage it for restart.
pub fn download_and_prepare_update(release: &UpdateRelease) -> Result<PreparedUpdate> {
    let temp_dir = std::env::temp_dir().join(format!(
        "gitty-update-{}-{}",
        release.version,
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir)?;

    let asset_path = temp_dir.join(&release.asset_name);
    download_file(&release.download_url, &asset_path)?;

    if let Some(ref sha_url) = release.sha256_url {
        let sha_path = temp_dir.join(format!("{}.sha256", release.asset_name));
        download_file(sha_url, &sha_path)?;
        let expected_raw = std::fs::read_to_string(&sha_path)?;
        let expected = expected_raw
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if expected.len() == 64 {
            let bytes = std::fs::read(&asset_path)?;
            let actual = sha256_hex(&bytes);
            if actual != expected {
                let _ = std::fs::remove_dir_all(&temp_dir);
                bail!("SHA-256 checksum mismatch (expected {expected}, got {actual})");
            }
        }
        let _ = std::fs::remove_file(&sha_path);
    }

    #[cfg(target_os = "macos")]
    {
        let mount_dir = temp_dir.join("mnt");
        std::fs::create_dir_all(&mount_dir)?;

        let attach = Command::new("hdiutil")
            .args(["attach", "-nobrowse", "-readonly", "-mountpoint"])
            .arg(&mount_dir)
            .arg(&asset_path)
            .output()
            .context("failed to mount update DMG")?;
        if !attach.status.success() {
            let _ = std::fs::remove_dir_all(&temp_dir);
            bail!(
                "hdiutil attach failed: {}",
                String::from_utf8_lossy(&attach.stderr).trim()
            );
        }

        let staged_app = temp_dir.join("Gitty.app");
        let copy_res = Command::new("ditto")
            .arg(mount_dir.join("Gitty.app"))
            .arg(&staged_app)
            .output();

        // Always detach the DMG before handling copy result
        let _ = Command::new("hdiutil")
            .args(["detach", "-force"])
            .arg(&mount_dir)
            .output();
        let _ = std::fs::remove_file(&asset_path);

        let copy_out = copy_res.context("failed to extract Gitty.app from DMG")?;
        if !copy_out.status.success() || !staged_app.join("Contents/MacOS/Gitty").is_file() {
            let _ = std::fs::remove_dir_all(&temp_dir);
            bail!(
                "failed to extract Gitty.app: {}",
                String::from_utf8_lossy(&copy_out.stderr).trim()
            );
        }

        let _ = Command::new("xattr").args(["-cr"]).arg(&staged_app).status();

        Ok(PreparedUpdate {
            tag: release.tag.clone(),
            staged_path: staged_app,
            temp_dir,
        })
    }

    #[cfg(target_os = "windows")]
    {
        Ok(PreparedUpdate {
            tag: release.tag.clone(),
            staged_path: asset_path,
            temp_dir,
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        bail!("self-update is not supported on this platform")
    }
}

#[cfg(target_os = "macos")]
fn is_macos_translocated_or_mounted_path(path: &Path) -> bool {
    if path.starts_with("/Volumes") {
        return true;
    }
    path.components()
        .any(|c| c.as_os_str() == "AppTranslocation")
}

#[cfg(target_os = "macos")]
fn is_dir_writable_probe(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    let probe = dir.join(format!(".gitty-update-probe-{}", std::process::id()));
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        true
    } else {
        false
    }
}

#[cfg(target_os = "macos")]
fn select_macos_target_app_bundle_with<FExists, FWritable>(
    exe_path: Option<&Path>,
    system_apps: &Path,
    user_apps: Option<&Path>,
    exists_dir: FExists,
    is_writable: FWritable,
) -> PathBuf
where
    FExists: Fn(&Path) -> bool,
    FWritable: Fn(&Path) -> bool,
{
    if let Some(exe) = exe_path {
        for ancestor in exe.ancestors() {
            if ancestor.extension().and_then(|e| e.to_str()) == Some("app") {
                if !is_macos_translocated_or_mounted_path(ancestor) {
                    return ancestor.to_path_buf();
                }
                break;
            }
        }
    }

    let system_app = system_apps.join("Gitty.app");
    let user_app = user_apps.map(|d| d.join("Gitty.app"));

    // 1. Prefer an existing writable installation (/Applications first, then ~/Applications).
    if exists_dir(&system_app) && is_writable(system_apps) {
        return system_app;
    }
    if let (Some(u_apps), Some(u_app)) = (user_apps, &user_app)
        && exists_dir(u_app)
        && is_writable(u_apps)
    {
        return u_app.clone();
    }

    // 2. Otherwise fall back to the first writable Applications folder.
    if is_writable(system_apps) {
        return system_app;
    }
    if let (Some(u_apps), Some(u_app)) = (user_apps, &user_app)
        && is_writable(u_apps)
    {
        return u_app.clone();
    }

    system_app
}

#[cfg(target_os = "macos")]
fn resolve_macos_target_app_bundle() -> PathBuf {
    let resolved_exe = std::env::current_exe()
        .ok()
        .map(|exe| std::fs::canonicalize(&exe).unwrap_or(exe));
    let user_apps = std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Applications"));
    select_macos_target_app_bundle_with(
        resolved_exe.as_deref(),
        Path::new("/Applications"),
        user_apps.as_deref(),
        |p| p.is_dir(),
        |dir| {
            if !dir.exists() && user_apps.as_deref() == Some(dir) {
                let _ = std::fs::create_dir_all(dir);
            }
            is_dir_writable_probe(dir)
        },
    )
}

/// Spawn a detached platform installer/swapper helper so the caller can immediately quit
/// and relaunch into the newly installed version.
pub fn spawn_apply_and_restart(
    prepared: &PreparedUpdate,
    reopen_repo: Option<&Path>,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let target_app = resolve_macos_target_app_bundle();
        let parent_dir = target_app
            .parent()
            .ok_or_else(|| anyhow::anyhow!("invalid target app path: {}", target_app.display()))?;

        // Quick writability probe before quitting so we can surface an error cleanly if blocked.
        if !is_dir_writable_probe(parent_dir) {
            bail!(
                "No write permission for {} — move Gitty.app to /Applications or update manually.",
                parent_dir.display()
            );
        }

        let pid = std::process::id().to_string();
        let reopen_arg = reopen_repo
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_default();

        let script = r#"
OLD_PID="$1"
STAGED_APP="$2"
TARGET_APP="$3"
TEMP_DIR="$4"
REOPEN_REPO="$5"

# Wait for running Gitty process to exit cleanly
i=0
while kill -0 "$OLD_PID" 2>/dev/null && [ "$i" -lt 100 ]; do
    sleep 0.1
    i=$((i + 1))
done

BACKUP="${TARGET_APP}.old.$$"
if [ -d "$TARGET_APP" ]; then
    mv "$TARGET_APP" "$BACKUP" || exit 1
fi

if mv "$STAGED_APP" "$TARGET_APP"; then
    rm -rf "$BACKUP"
    xattr -cr "$TARGET_APP" 2>/dev/null || true
    # Heal any previously installed CLI symlink pointing into AppTranslocation or a DMG volume
    NEW_CLI="$TARGET_APP/Contents/Resources/bin/gitty"
    if [ -x "$NEW_CLI" ]; then
        for LINK_PATH in /opt/homebrew/bin/gitty /usr/local/bin/gitty "$HOME/.local/bin/gitty"; do
            if [ -L "$LINK_PATH" ]; then
                CUR_TARGET="$(readlink "$LINK_PATH" 2>/dev/null || true)"
                case "$CUR_TARGET" in
                    *AppTranslocation*|/Volumes/*)
                        ln -sf "$NEW_CLI" "$LINK_PATH" 2>/dev/null || true
                        ;;
                esac
            fi
        done
    fi
    rm -rf "$TEMP_DIR"
    if [ -n "$REOPEN_REPO" ]; then
        open -n "$TARGET_APP" --args "$REOPEN_REPO"
    else
        open -n "$TARGET_APP"
    fi
else
    # Roll back on failure
    if [ -d "$BACKUP" ]; then
        mv "$BACKUP" "$TARGET_APP"
    fi
    exit 1
fi
"#;

        Command::new("/bin/sh")
            .args(["-c", script, "gitty-updater"])
            .arg(&pid)
            .arg(&prepared.staged_path)
            .arg(&target_app)
            .arg(&prepared.temp_dir)
            .arg(&reopen_arg)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to spawn macOS updater helper")?;

        Ok(())
    }

    #[cfg(target_os = "windows")]
    {
        let pid = std::process::id();
        let staged_clean =
            jetdiff_git_core::strip_windows_verbatim_prefix(prepared.staged_path.clone());
        let temp_clean =
            jetdiff_git_core::strip_windows_verbatim_prefix(prepared.temp_dir.clone());
        let exe_clean = jetdiff_git_core::strip_windows_verbatim_prefix(
            std::env::current_exe().unwrap_or_else(|_| PathBuf::from("Gitty.exe")),
        );
        let exe_dir_clean = exe_clean
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));

        let setup_path = staged_clean.to_string_lossy().replace('\'', "''");
        let temp_dir = temp_clean.to_string_lossy().replace('\'', "''");
        let exe_path = exe_clean.to_string_lossy().replace('\'', "''");
        let exe_dir = exe_dir_clean.to_string_lossy().replace('\'', "''");
        let reopen_arg = reopen_repo
            .map(|p| {
                jetdiff_git_core::strip_windows_verbatim_prefix(p.to_path_buf())
                    .to_string_lossy()
                    .replace('\'', "''")
            })
            .unwrap_or_default();

        let is_portable_zip = staged_clean
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip"));

        let ps_script = if is_portable_zip {
            format!(
                "try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{}}; \
                 Start-Sleep -Milliseconds 300; \
                 try {{ \
                   Expand-Archive -Path '{setup_path}' -DestinationPath '{exe_dir}' -Force; \
                   if ('{reopen_arg}' -ne '') {{ Start-Process -FilePath '{exe_path}' -ArgumentList '\"{reopen_arg}\"' }} \
                   else {{ Start-Process -FilePath '{exe_path}' }} \
                 }} finally {{ \
                   Remove-Item -Recurse -Force '{temp_dir}' -ErrorAction SilentlyContinue \
                 }}"
            )
        } else {
            format!(
                "try {{ Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue }} catch {{}}; \
                 $p = Start-Process -FilePath '{setup_path}' -ArgumentList '/SILENT','/NORESTART','/CLOSEAPPLICATIONS','\"/DIR={exe_dir}\"' -Wait -PassThru; \
                 if ($p.ExitCode -eq 0) {{ \
                   if ('{reopen_arg}' -ne '') {{ Start-Process -FilePath '{exe_path}' -ArgumentList '\"{reopen_arg}\"' }} \
                   else {{ Start-Process -FilePath '{exe_path}' }} \
                 }}; \
                 Remove-Item -Recurse -Force '{temp_dir}' -ErrorAction SilentlyContinue"
            )
        };

        let mut cmd = Command::new("powershell");
        configure_no_window(&mut cmd);
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps_script])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .context("failed to spawn Windows updater helper")?;

        Ok(())
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = (prepared, reopen_repo);
        bail!("self-update is not supported on this platform")
    }
}

/// Pure-Rust FIPS 180-4 SHA-256 hex digest (zero external crates).
pub fn sha256_hex(data: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];

    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];

    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((data.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while (padded.len() % 64) != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for (i, word) in w.iter_mut().take(16).enumerate() {
            let off = i * 4;
            *word = u32::from_be_bytes([
                chunk[off],
                chunk[off + 1],
                chunk[off + 2],
                chunk[off + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = String::with_capacity(64);
    for word in h {
        use std::fmt::Write;
        let _ = write!(&mut out, "{word:08x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_comparison_handles_multi_digit_and_prerelease() {
        assert!(is_newer_version("0.0.1", "v0.0.2"));
        assert!(is_newer_version("0.0.2", "v0.0.10"));
        assert!(is_newer_version("0.0.9", "v0.1.0"));
        assert!(is_newer_version("0.1.0-rc.1", "v0.1.0"));
        assert!(!is_newer_version("0.0.2", "v0.0.2"));
        assert!(!is_newer_version("0.1.0", "v0.0.9"));
        assert!(!is_newer_version("0.1.0", "invalid"));
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
    }

    #[test]
    fn extracts_tag_from_github_release_redirect_url() {
        assert_eq!(
            extract_tag_from_release_url(
                "https://github.com/iteron-me/gitty/releases/tag/v0.0.3"
            )
            .as_deref(),
            Some("v0.0.3")
        );
        assert_eq!(
            extract_tag_from_release_url("https://github.com/iteron-me/gitty/releases"),
            None
        );
    }

    #[test]
    fn release_selector_picks_matching_platform_asset_and_rejects_untrusted_urls() {
        let sample = r#"{
            "tag_name": "v0.0.3",
            "draft": false,
            "prerelease": false,
            "html_url": "https://github.com/iteron-me/gitty/releases/tag/v0.0.3",
            "assets": [
                {
                    "name": "Gitty-v0.0.3-macos-arm64.dmg",
                    "browser_download_url": "https://github.com/iteron-me/gitty/releases/download/v0.0.3/Gitty-v0.0.3-macos-arm64.dmg"
                },
                {
                    "name": "Gitty-v0.0.3-macos-arm64.dmg.sha256",
                    "browser_download_url": "https://github.com/iteron-me/gitty/releases/download/v0.0.3/Gitty-v0.0.3-macos-arm64.dmg.sha256"
                },
                {
                    "name": "Gitty-v0.0.3-windows-x64-setup.exe",
                    "browser_download_url": "https://github.com/iteron-me/gitty/releases/download/v0.0.3/Gitty-v0.0.3-windows-x64-setup.exe"
                },
                {
                    "name": "Gitty-v0.0.3-windows-x64-portable.zip",
                    "browser_download_url": "https://github.com/iteron-me/gitty/releases/download/v0.0.3/Gitty-v0.0.3-windows-x64-portable.zip"
                }
            ]
        }"#;

        let mac = select_release_for_platform(sample, "0.0.2", &["-macos-arm64.dmg"])
            .unwrap()
            .expect("should pick mac dmg");
        assert_eq!(mac.version, "0.0.3");
        assert!(mac.sha256_url.is_some());

        let win = select_release_for_platform(sample, "0.0.2", &["-windows-x64-setup.exe"])
            .unwrap()
            .expect("should pick win setup");
        assert_eq!(win.asset_name, "Gitty-v0.0.3-windows-x64-setup.exe");

        let win_portable =
            select_release_for_platform(sample, "0.0.2", &["-windows-x64-portable.zip"])
                .unwrap()
                .expect("should pick win portable zip");
        assert_eq!(win_portable.asset_name, "Gitty-v0.0.3-windows-x64-portable.zip");

        // Already up to date -> None
        assert!(
            select_release_for_platform(sample, "0.0.3", &["-macos-arm64.dmg"])
                .unwrap()
                .is_none()
        );

        // Untrusted URL -> rejected
        let evil = sample.replace("https://github.com/iteron-me/gitty/", "https://evil.example/");
        assert!(
            select_release_for_platform(&evil, "0.0.2", &["-macos-arm64.dmg"])
                .unwrap()
                .is_none()
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_target_bundle_escapes_app_translocation_and_dmg_volumes() {
        let sys_apps = Path::new("/Applications");
        let user_apps = Path::new("/Users/test/Applications");

        // Normal install inside /Applications or custom writable dir -> kept as-is
        assert_eq!(
            select_macos_target_app_bundle_with(
                Some(Path::new("/Applications/Gitty.app/Contents/MacOS/Gitty")),
                sys_apps,
                Some(user_apps),
                |_| true,
                |_| true,
            ),
            PathBuf::from("/Applications/Gitty.app")
        );
        assert_eq!(
            select_macos_target_app_bundle_with(
                Some(Path::new("/Users/test/Apps/Gitty.app/Contents/MacOS/Gitty")),
                sys_apps,
                Some(user_apps),
                |_| true,
                |_| true,
            ),
            PathBuf::from("/Users/test/Apps/Gitty.app")
        );

        // App Translocation read-only sandbox -> redirects to writable /Applications/Gitty.app
        assert_eq!(
            select_macos_target_app_bundle_with(
                Some(Path::new(
                    "/private/var/folders/ab/cdef/T/AppTranslocation/1234-5678/d/Gitty.app/Contents/MacOS/Gitty"
                )),
                sys_apps,
                Some(user_apps),
                |p| p == Path::new("/Applications/Gitty.app"),
                |p| p == sys_apps,
            ),
            PathBuf::from("/Applications/Gitty.app")
        );

        // App Translocation when /Applications is not writable -> falls back to ~/Applications/Gitty.app
        assert_eq!(
            select_macos_target_app_bundle_with(
                Some(Path::new(
                    "/private/var/folders/ab/cdef/T/AppTranslocation/1234-5678/d/Gitty.app/Contents/MacOS/Gitty"
                )),
                sys_apps,
                Some(user_apps),
                |p| p == Path::new("/Users/test/Applications/Gitty.app"),
                |p| p == user_apps,
            ),
            PathBuf::from("/Users/test/Applications/Gitty.app")
        );

        // Launched directly from mounted DMG under /Volumes -> redirects to /Applications/Gitty.app
        assert_eq!(
            select_macos_target_app_bundle_with(
                Some(Path::new("/Volumes/Gitty/Gitty.app/Contents/MacOS/Gitty")),
                sys_apps,
                Some(user_apps),
                |_| false,
                |p| p == sys_apps,
            ),
            PathBuf::from("/Applications/Gitty.app")
        );
    }
}
