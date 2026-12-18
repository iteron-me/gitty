use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize)]
struct IpcRequest {
    open_path: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct IpcResponse {
    ok: bool,
}

fn socket_path() -> PathBuf {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_string());
    let sanitized: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    #[cfg(unix)]
    {
        std::env::temp_dir().join(format!("gitty-{sanitized}.sock"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join(format!("gitty-{sanitized}.port"))
    }
}

fn strip_windows_verbatim(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        if let Some(unc) = s.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{unc}"));
        }
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn resolve_target_path(arg: Option<String>) -> Result<PathBuf> {
    let raw = match arg {
        Some(p) => PathBuf::from(p),
        None => std::env::current_dir().context("failed to read current directory")?,
    };
    let abs = strip_windows_verbatim(
        std::fs::canonicalize(&raw)
            .with_context(|| format!("path does not exist: {}", raw.display()))?,
    );
    Ok(if abs.is_file() {
        abs.parent().map(Path::to_path_buf).unwrap_or(abs)
    } else {
        abs
    })
}

#[cfg(unix)]
fn try_send_ipc(path: &Path) -> bool {
    use std::os::unix::net::UnixStream;

    let sock = socket_path();
    let Ok(mut stream) = UnixStream::connect(&sock) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let req = IpcRequest {
        open_path: path.to_path_buf(),
        token: None,
    };
    let Ok(mut payload) = serde_json::to_string(&req) else {
        return false;
    };
    payload.push('\n');
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    if reader.read_line(&mut resp).is_ok()
        && let Ok(parsed) = serde_json::from_str::<IpcResponse>(&resp)
    {
        return parsed.ok;
    }
    false
}

#[cfg(not(unix))]
fn try_send_ipc(path: &Path) -> bool {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};

    let port_file = socket_path();
    let Ok(raw) = std::fs::read_to_string(&port_file) else {
        return false;
    };
    let mut parts = raw.split_whitespace();
    let Some(port) = parts.next().and_then(|s| s.parse::<u16>().ok()) else {
        return false;
    };
    let Some(token) = parts.next().filter(|t| !t.is_empty()) else {
        return false;
    };

    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, port);
    let Ok(mut stream) = TcpStream::connect_timeout(&addr.into(), Duration::from_millis(500))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let req = IpcRequest {
        open_path: path.to_path_buf(),
        token: Some(token.to_string()),
    };
    let Ok(mut payload) = serde_json::to_string(&req) else {
        return false;
    };
    payload.push('\n');
    if stream.write_all(payload.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut reader = BufReader::new(stream);
    let mut resp = String::new();
    if reader.read_line(&mut resp).is_ok()
        && let Ok(parsed) = serde_json::from_str::<IpcResponse>(&resp)
    {
        return parsed.ok;
    }
    false
}

fn find_gitty_binary() -> Option<PathBuf> {
    let self_exe = std::env::current_exe()
        .ok()
        .map(|p| std::fs::canonicalize(&p).unwrap_or(p));
    let is_valid_gui_candidate = |p: &Path| -> bool {
        if !p.is_file() {
            return false;
        }
        if let Some(ref me) = self_exe {
            let cand = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            if &cand == me {
                return false;
            }
        }
        true
    };

    if let Ok(env_bin) = std::env::var("GITTY_BIN") {
        let pb = PathBuf::from(env_bin);
        if is_valid_gui_candidate(&pb) {
            return Some(strip_windows_verbatim(pb));
        }
    }

    // 1. Inside Gitty.app bundle (Contents/Resources/bin/gitty -> Contents/MacOS/Gitty),
    //    Windows install layout ({app}\bin\gitty.exe -> {app}\Gitty.exe),
    //    or dev build sibling (gitty-gui / gitty-gui.exe)
    #[cfg(target_os = "macos")]
    let mut ephemeral_bundle_fallback: Option<PathBuf> = None;

    if let Some(ref resolved) = self_exe
        && let Some(dir) = resolved.parent()
    {
        #[cfg(target_os = "macos")]
        {
            let bundle_bin = dir.join("../../MacOS/Gitty");
            if is_valid_gui_candidate(&bundle_bin) {
                let canon = std::fs::canonicalize(&bundle_bin).unwrap_or(bundle_bin);
                if is_macos_ephemeral_bundle_path(&canon) {
                    // Never prefer an AppTranslocation or /Volumes DMG binary when a real
                    // /Applications or ~/Applications bundle is installed.
                    ephemeral_bundle_fallback = Some(canon);
                } else {
                    return Some(canon);
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            // Avoid `dir.join("..\\Gitty.exe")` because `canonicalize()` returns a `\\?\`
            // verbatim path on Windows, where Win32 APIs do not resolve `..` components.
            let mut win_candidates = Vec::new();
            if let Some(parent) = dir.parent() {
                win_candidates.push(parent.join("Gitty.exe"));
            }
            win_candidates.push(dir.join("gitty-gui.exe"));
            win_candidates.push(dir.join("Gitty.exe"));
            for candidate in win_candidates {
                if is_valid_gui_candidate(&candidate) {
                    return Some(strip_windows_verbatim(candidate));
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let sibling_gui = dir.join("gitty-gui");
            if is_valid_gui_candidate(&sibling_gui) {
                return Some(sibling_gui);
            }
        }
    }

    // 2. Installed platform bundle / application directories
    #[cfg(target_os = "macos")]
    {
        let candidates = [
            PathBuf::from("/Applications/Gitty.app/Contents/MacOS/Gitty"),
            dirs_home()
                .map(|h| h.join("Applications/Gitty.app/Contents/MacOS/Gitty"))
                .unwrap_or_default(),
        ];
        candidates
            .into_iter()
            .find(|c| is_valid_gui_candidate(c))
            .or(ephemeral_bundle_fallback)
    }
    #[cfg(target_os = "windows")]
    {
        let mut candidates = Vec::new();
        if let Some(local_app) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
            candidates.push(local_app.join("Programs\\Gitty\\Gitty.exe"));
            candidates.push(local_app.join("Gitty\\Gitty.exe"));
        }
        if let Some(prog_files) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            candidates.push(prog_files.join("Gitty\\Gitty.exe"));
        }
        candidates.into_iter().find(|c| is_valid_gui_candidate(c))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

#[cfg(target_os = "macos")]
fn is_macos_ephemeral_bundle_path(path: &Path) -> bool {
    if path.starts_with("/Volumes") {
        return true;
    }
    path.components()
        .any(|c| c.as_os_str() == "AppTranslocation")
}

#[cfg(target_os = "macos")]
fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn print_help() {
    println!(
        "gitty — Native macOS & Windows Git Diff & Commit Client\n\n\
         USAGE:\n  gitty [PATH]\n\n\
         Opens PATH (or current Git repository) in Gitty.\n\
         Opens a new window for a different repository, or focuses the existing window for the same repository."
    );
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let first = args.next();
    if matches!(first.as_deref(), Some("-h" | "--help")) {
        print_help();
        return Ok(());
    }
    if matches!(first.as_deref(), Some("-V" | "--version")) {
        println!("gitty {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    let target = resolve_target_path(first)?;

    // Fast path: reuse running Gitty single instance via IPC
    if try_send_ipc(&target) {
        return Ok(());
    }

    // Cold launch Gitty GUI binary detached from terminal
    if let Some(bin) = find_gitty_binary() {
        Command::new(&bin)
            .arg(&target)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("failed to launch {}", bin.display()))?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let status = Command::new("open")
            .args(["-a", "Gitty", "--args"])
            .arg(&target)
            .status()?;
        if status.success() {
            return Ok(());
        }
    }

    bail!(
        "Could not locate Gitty application binary. Reinstall Gitty, build with `cargo build --release`, or set GITTY_BIN."
    )
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    fn detects_app_translocation_and_dmg_volume_paths() {
        assert!(is_macos_ephemeral_bundle_path(Path::new(
            "/private/var/folders/6m/abc/T/AppTranslocation/UUID/d/Gitty.app/Contents/MacOS/Gitty"
        )));
        assert!(is_macos_ephemeral_bundle_path(Path::new(
            "/Volumes/Gitty/Gitty.app/Contents/MacOS/Gitty"
        )));
        assert!(!is_macos_ephemeral_bundle_path(Path::new(
            "/Applications/Gitty.app/Contents/MacOS/Gitty"
        )));
    }
}
