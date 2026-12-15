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

fn resolve_target_path(arg: Option<String>) -> Result<PathBuf> {
    let raw = match arg {
        Some(p) => PathBuf::from(p),
        None => std::env::current_dir().context("failed to read current directory")?,
    };
    let abs = std::fs::canonicalize(&raw)
        .with_context(|| format!("path does not exist: {}", raw.display()))?;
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
    if let Ok(env_bin) = std::env::var("GITTY_BIN") {
        let pb = PathBuf::from(env_bin);
        if pb.is_file() {
            return Some(pb);
        }
    }

    // 1. Inside Gitty.app bundle (Contents/Resources/bin/gitty -> Contents/MacOS/Gitty)
    //    or sibling GUI binary (gitty-gui / Gitty.exe / gitty-gui.exe)
    if let Ok(exe) = std::env::current_exe() {
        let resolved = std::fs::canonicalize(&exe).unwrap_or(exe);
        if let Some(dir) = resolved.parent() {
            #[cfg(target_os = "macos")]
            {
                let bundle_bin = dir.join("../../MacOS/Gitty");
                if bundle_bin.is_file() {
                    return Some(bundle_bin);
                }
            }
            #[cfg(target_os = "windows")]
            for name in ["Gitty.exe", "gitty-gui.exe"] {
                let sibling = dir.join(name);
                if sibling.is_file() {
                    return Some(sibling);
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let sibling_gui = dir.join("gitty-gui");
                if sibling_gui.is_file() {
                    return Some(sibling_gui);
                }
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
        candidates.into_iter().find(|c| c.is_file())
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
        candidates.into_iter().find(|c| c.is_file())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        None
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

fn print_help() {
    println!(
        "gitty — Native macOS Git Diff & Commit Client\n\n\
         USAGE:\n  gitty [PATH]\n\n\
         Opens PATH (or current Git repository) in Gitty.\n\
         If Gitty is already running, focuses the existing window and switches/adds a tab via IPC."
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
        "Could not locate Gitty application binary. Build with `cargo build --release` or install Gitty.app to /Applications."
    )
}
