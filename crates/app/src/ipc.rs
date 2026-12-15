use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

const MAX_IPC_LINE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequest {
    pub open_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
}

pub fn socket_path() -> PathBuf {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_string());
    let sanitized: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    std::env::temp_dir().join(format!("gitty-{sanitized}.sock"))
}

/// Attempt to send `path` to an already running JetDiff instance.
/// Returns `true` only if an existing instance explicitly acknowledged the request.
#[cfg(unix)]
pub fn try_send_open_path(path: &Path) -> bool {
    use std::os::unix::net::UnixStream;
    use std::time::Duration;

    let sock = socket_path();
    let Ok(mut stream) = UnixStream::connect(&sock) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_millis(800)));
    let _ = stream.set_write_timeout(Some(Duration::from_millis(800)));

    let req = IpcRequest {
        open_path: path.to_path_buf(),
    };
    let Ok(mut line) = serde_json::to_string(&req) else {
        return false;
    };
    line.push('\n');
    if stream.write_all(line.as_bytes()).is_err() {
        return false;
    }
    let _ = stream.flush();

    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE_BYTES));
    let mut resp_line = String::new();
    if reader.read_line(&mut resp_line).is_ok()
        && let Ok(resp) = serde_json::from_str::<IpcResponse>(&resp_line)
    {
        return resp.ok;
    }
    false
}

#[cfg(not(unix))]
pub fn try_send_open_path(_path: &Path) -> bool {
    false
}

/// Start single-instance Unix Domain Socket listener in a background thread.
/// Hardened with `0600` socket permissions, per-connection 500ms I/O timeouts,
/// 16KB line cap, and inode-verified cleanup on drop.
#[cfg(unix)]
pub fn start_ipc_server() -> Option<(mpsc::Receiver<PathBuf>, IpcServerGuard)> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::time::Duration;

    let sock = socket_path();
    // Only remove a stale socket if nobody is actively listening on it.
    if sock.exists() {
        if UnixStream::connect(&sock).is_ok() {
            return None;
        }
        let _ = std::fs::remove_file(&sock);
    }

    let listener = UnixListener::bind(&sock).ok()?;
    let _ = std::fs::set_permissions(&sock, std::fs::Permissions::from_mode(0o600));
    let inode = std::fs::metadata(&sock).ok().map(|m| m.ino());
    let (tx, rx) = mpsc::channel::<PathBuf>();

    std::thread::Builder::new()
        .name("jetdiff-ipc".to_string())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

                let mut reader = BufReader::new((&stream).take(MAX_IPC_LINE_BYTES));
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok()
                    && let Ok(req) = serde_json::from_str::<IpcRequest>(&line)
                {
                    let _ = tx.send(req.open_path);
                    let resp = serde_json::to_string(&IpcResponse { ok: true })
                        .unwrap_or_else(|_| "{\"ok\":true}".to_string());
                    let mut writer = &stream;
                    let _ = writer.write_all(format!("{resp}\n").as_bytes());
                    let _ = writer.flush();
                }
            }
        })
        .ok()?;

    Some((
        rx,
        IpcServerGuard {
            sock_path: sock,
            inode,
        },
    ))
}

#[cfg(not(unix))]
pub fn start_ipc_server() -> Option<(mpsc::Receiver<PathBuf>, IpcServerGuard)> {
    let (_tx, rx) = mpsc::channel();
    Some((
        rx,
        IpcServerGuard {
            sock_path: socket_path(),
            inode: None,
        },
    ))
}

pub struct IpcServerGuard {
    sock_path: PathBuf,
    inode: Option<u64>,
}

impl Drop for IpcServerGuard {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if let Some(expected_ino) = self.inode
                && let Ok(meta) = std::fs::metadata(&self.sock_path)
                && meta.ino() != expected_ino
            {
                return;
            }
        }
        let _ = std::fs::remove_file(&self.sock_path);
    }
}
