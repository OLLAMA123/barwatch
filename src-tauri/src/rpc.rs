//! Local RPC between the tray process and the short-lived UI process.
//!
//! The tray process never loads a web view. The dashboard and settings run in a second
//! process of the same binary (`--ui`) that exits when its window closes, so all WebKit
//! memory goes back to the OS. The UI process asks the tray process for data over a Unix
//! socket in the per-user temp directory (mode 0600), one JSON request per connection.

use serde_json::{json, Value};
use std::{io, os::unix::fs::PermissionsExt, path::PathBuf, time::Duration};
use tauri::AppHandle;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream},
    time::timeout,
};

/// Largest request we accept (settings are the biggest payload).
const MAX_REQUEST: u64 = 64 * 1024;

pub fn socket_path() -> PathBuf {
    std::env::var_os("BARWATCH_SOCK").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("barwatch.sock"))
}

/// True when another tray process already answers on the socket (single-instance guard).
pub fn another_instance_running() -> bool {
    use std::io::{Read, Write};
    let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket_path()) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_millis(400)));
    let _ = s.set_write_timeout(Some(Duration::from_millis(400)));
    let mut buf = String::new();
    s.write_all(b"{\"cmd\":\"ping\"}\n").is_ok() && s.read_to_string(&mut buf).is_ok() && buf.contains("pong")
}

/// Starts the server. Requests are answered by `crate::app::dispatch`.
pub fn serve(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let path = socket_path();
        let _ = std::fs::remove_file(&path);
        let listener = match UnixListener::bind(&path) {
            Ok(l) => l,
            Err(e) => return eprintln!("barwatch: cannot open {}: {e}", path.display()),
        };
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        loop {
            let Ok((stream, _)) = listener.accept().await else { continue };
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = handle(app, stream).await;
            });
        }
    });
}

async fn handle(app: AppHandle, stream: UnixStream) -> io::Result<()> {
    let (read, mut write) = stream.into_split();
    let mut line = String::new();
    timeout(Duration::from_secs(5), BufReader::new(read.take(MAX_REQUEST)).read_line(&mut line))
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
    let reply = match serde_json::from_str::<Value>(&line) {
        Ok(req) => match crate::app::dispatch(&app, req["cmd"].as_str().unwrap_or(""), req["args"].clone()).await {
            Ok(v) => json!({ "ok": v }),
            Err(e) => json!({ "err": e }),
        },
        Err(_) => json!({ "err": "malformed request" }),
    };
    write.write_all(format!("{reply}\n").as_bytes()).await
}

/// Blocking client for the command line (`barwatch toggle`, ...). No async runtime needed.
pub fn call_blocking(cmd: &str, args: Value) -> Result<Value, String> {
    use std::io::{BufRead, BufReader, Write};
    let mut s = std::os::unix::net::UnixStream::connect(socket_path()).map_err(|_| "Top Frame is not running".to_string())?;
    let _ = s.set_read_timeout(Some(Duration::from_secs(180)));
    writeln!(s, "{}", json!({ "cmd": cmd, "args": args })).map_err(|e| e.to_string())?;
    let mut line = String::new();
    BufReader::new(s).read_line(&mut line).map_err(|e| e.to_string())?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    match reply.get("err") {
        Some(e) => Err(e.as_str().unwrap_or("error").to_string()),
        None => Ok(reply["ok"].clone()),
    }
}

/// Client side, used by the UI process.
pub async fn call(cmd: &str, args: Value) -> Result<Value, String> {
    let io_err = |e: io::Error| format!("cannot reach the Top Frame menu bar process: {e}");
    let mut stream = timeout(Duration::from_secs(3), UnixStream::connect(socket_path()))
        .await
        .map_err(|_| "the Top Frame menu bar process is not responding".to_string())?
        .map_err(io_err)?;
    let req = json!({ "cmd": cmd, "args": args });
    stream.write_all(format!("{req}\n").as_bytes()).await.map_err(io_err)?;
    let mut line = String::new();
    // Generous: changing DNS waits for the administrator password dialog.
    timeout(Duration::from_secs(180), BufReader::new(stream).read_line(&mut line))
        .await
        .map_err(|_| "timed out waiting for the menu bar process".to_string())?
        .map_err(io_err)?;
    let reply: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    match reply.get("err") {
        Some(e) => Err(e.as_str().unwrap_or("error").to_string()),
        None => Ok(reply["ok"].clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn request_roundtrip_over_a_socket() {
        let path = std::env::temp_dir().join(format!("barwatch-test-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let (r, mut w) = s.into_split();
            let mut line = String::new();
            BufReader::new(r).read_line(&mut line).await.unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            w.write_all(format!("{}\n", json!({ "ok": req["args"] })).as_bytes()).await.unwrap();
        });
        std::env::set_var("BARWATCH_SOCK", &path);
        let out = call("echo", json!({ "n": 7 })).await.unwrap();
        assert_eq!(out["n"], 7);
        let _ = std::fs::remove_file(&path);
    }
}
