use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

const MAX_IPC_LINE_BYTES: u64 = 16 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcRequest {
    pub open_path: PathBuf,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IpcResponse {
    pub ok: bool,
}

fn sanitized_user_suffix() -> String {
    let user = std::env::var("USER")
        .or_else(|_| std::env::var("USERNAME"))
        .unwrap_or_else(|_| "user".to_string());
    user.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

pub fn socket_path() -> PathBuf {
    let sanitized = sanitized_user_suffix();
    #[cfg(unix)]
    {
        std::env::temp_dir().join(format!("gitty-{sanitized}.sock"))
    }
    #[cfg(not(unix))]
    {
        std::env::temp_dir().join(format!("gitty-{sanitized}.port"))
    }
}

/// Attempt to send `path` to an already running Gitty instance.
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
        token: None,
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
            expected_port_file: None,
        },
    ))
}

#[cfg(any(not(unix), test))]
fn generate_session_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    let h1 = RandomState::new().build_hasher().finish();
    let h2 = RandomState::new().build_hasher().finish();
    format!("{h1:016x}{h2:016x}")
}

#[cfg(any(not(unix), test))]
fn parse_port_file(content: &str) -> Option<(u16, String)> {
    let mut parts = content.split_whitespace();
    let port: u16 = parts.next()?.parse().ok()?;
    let token = parts.next()?.to_string();
    if token.is_empty() {
        return None;
    }
    Some((port, token))
}

#[cfg(any(not(unix), test))]
fn try_send_open_path_tcp(port_file: &Path, path: &Path) -> bool {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpStream};
    use std::time::Duration;

    let Ok(raw) = std::fs::read_to_string(port_file) else {
        return false;
    };
    let Some((port, token)) = parse_port_file(&raw) else {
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
        token: Some(token),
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

#[cfg(any(not(unix), test))]
fn start_ipc_server_tcp(port_file: PathBuf) -> Option<(mpsc::Receiver<PathBuf>, IpcServerGuard)> {
    use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
    use std::time::Duration;

    if let Ok(raw) = std::fs::read_to_string(&port_file)
        && let Some((existing_port, _)) = parse_port_file(&raw)
    {
        let existing_addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, existing_port);
        if TcpStream::connect_timeout(&existing_addr.into(), Duration::from_millis(200)).is_ok() {
            return None;
        }
        let _ = std::fs::remove_file(&port_file);
    }

    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).ok()?;
    let port = listener.local_addr().ok()?.port();
    let token = generate_session_token();
    let payload = format!("{port} {token}\n");
    std::fs::write(&port_file, &payload).ok()?;

    let (tx, rx) = mpsc::channel::<PathBuf>();
    let expected_token = token;
    std::thread::Builder::new()
        .name("gitty-ipc-tcp".to_string())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));

                let mut reader = BufReader::new((&stream).take(MAX_IPC_LINE_BYTES));
                let mut line = String::new();
                if reader.read_line(&mut line).is_ok()
                    && let Ok(req) = serde_json::from_str::<IpcRequest>(&line)
                    && req.token.as_deref() == Some(expected_token.as_str())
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
            sock_path: port_file,
            inode: None,
            expected_port_file: Some(payload),
        },
    ))
}

#[cfg(not(unix))]
pub fn try_send_open_path(path: &Path) -> bool {
    try_send_open_path_tcp(&socket_path(), path)
}

#[cfg(not(unix))]
pub fn start_ipc_server() -> Option<(mpsc::Receiver<PathBuf>, IpcServerGuard)> {
    start_ipc_server_tcp(socket_path())
}

pub struct IpcServerGuard {
    sock_path: PathBuf,
    #[cfg_attr(not(unix), allow(dead_code))]
    inode: Option<u64>,
    #[cfg_attr(unix, allow(dead_code))]
    expected_port_file: Option<String>,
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
        if let Some(ref expected) = self.expected_port_file
            && let Ok(actual) = std::fs::read_to_string(&self.sock_path)
            && actual != *expected
        {
            return;
        }
        let _ = std::fs::remove_file(&self.sock_path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn windows_tcp_loopback_ipc_roundtrip_and_token_validation() {
        let port_file = std::env::temp_dir().join(format!(
            "gitty-tcp-ipc-test-{}.port",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&port_file);

        let (rx, guard) = start_ipc_server_tcp(port_file.clone()).expect("start tcp ipc");
        let target = PathBuf::from("/tmp/sample-repo");
        assert!(try_send_open_path_tcp(&port_file, &target));

        let received = rx
            .recv_timeout(Duration::from_secs(2))
            .expect("receive open_path");
        assert_eq!(received, target);

        drop(guard);
        assert!(!port_file.exists());
    }
}
