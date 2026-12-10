use std::{
    fs,
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{Failure, Result};

const DEFAULT_IDLE_UNLOAD_SECS: u64 = 60;
const HEALTH_POLL_INTERVAL: Duration = Duration::from_millis(80);
const STARTUP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_HTTP_RESPONSE_BYTES: usize = 512 * 1024;

struct RunningServer {
    child: Child,
    port: u16,
    api_key: String,
    key_dir: PathBuf,
    last_used: Instant,
}

impl RunningServer {
    fn shutdown(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.key_dir);
    }
}

pub(super) struct WarmServer {
    server_bin: PathBuf,
    model: PathBuf,
    threads: usize,
    idle_ttl: Duration,
    state: Arc<Mutex<Option<RunningServer>>>,
    stop: Arc<AtomicBool>,
    watchdog: Option<JoinHandle<()>>,
}

impl WarmServer {
    pub(super) fn new(server_bin: PathBuf, model: PathBuf, threads: usize) -> Self {
        let idle_secs = std::env::var("TYPOLOGUE_INFERENCE_IDLE_SECS")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|&s| (1..=3600).contains(&s))
            .unwrap_or(DEFAULT_IDLE_UNLOAD_SECS);
        let idle_ttl = Duration::from_secs(idle_secs);
        let state: Arc<Mutex<Option<RunningServer>>> = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let w_state = Arc::clone(&state);
        let w_stop = Arc::clone(&stop);
        let watchdog = thread::spawn(move || {
            while !w_stop.load(Ordering::Relaxed) {
                thread::sleep(Duration::from_millis(500));
                if w_stop.load(Ordering::Relaxed) {
                    break;
                }
                if let Ok(mut guard) = w_state.try_lock()
                    && let Some(running) = guard.as_mut()
                {
                    let exited = matches!(running.child.try_wait(), Ok(Some(_)));
                    if exited || running.last_used.elapsed() >= idle_ttl {
                        running.shutdown();
                        *guard = None;
                    }
                }
            }
        });
        Self {
            server_bin,
            model,
            threads,
            idle_ttl,
            state,
            stop,
            watchdog: Some(watchdog),
        }
    }

    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        self.state
            .lock()
            .ok()
            .and_then(|mut g| {
                if let Some(running) = g.as_mut() {
                    if matches!(running.child.try_wait(), Ok(Some(_))) {
                        running.shutdown();
                        *g = None;
                        return Some(false);
                    }
                    return Some(true);
                }
                Some(false)
            })
            .unwrap_or(false)
    }

    pub(super) fn generate(
        &self,
        prompt: &str,
        grammar: Option<&str>,
        max_tokens: u32,
        timeout: Duration,
    ) -> Result<String> {
        let mut guard = self.state.lock().map_err(Failure::inference)?;
        if let Some(running) = guard.as_mut()
            && matches!(running.child.try_wait(), Ok(Some(_)))
        {
            running.shutdown();
            *guard = None;
        }
        if guard.is_none() {
            let started = self.spawn_server()?;
            *guard = Some(started);
        }
        let running = guard.as_mut().expect("warm server started");
        running.last_used = Instant::now();

        let mut payload = json!({
            "prompt": prompt,
            "n_predict": max_tokens.clamp(1, 512),
            "temperature": 0.0,
            "seed": 0,
            "cache_prompt": true,
            "stop": ["<|im_end|>", "<|endoftext|>"]
        });
        if let Some(g) = grammar {
            payload["grammar"] = Value::String(g.to_owned());
        }
        let body_str = payload.to_string();
        let response = loopback_http(
            running.port,
            "POST",
            "/completion",
            Some(&running.api_key),
            Some(&body_str),
            timeout,
        );
        running.last_used = Instant::now();
        match response {
            Ok((200, raw)) => {
                let parsed: Value = serde_json::from_slice(&raw).map_err(Failure::inference)?;
                let content = parsed
                    .get("content")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .trim_end_matches("[end of text]")
                    .trim();
                if content.is_empty() {
                    return Err(Failure::inference("warm server returned no text"));
                }
                Ok(content.to_owned())
            }
            Ok((status, raw)) => {
                let detail = String::from_utf8_lossy(&raw);
                Err(Failure::inference(format!(
                    "warm inference server returned HTTP {status}: {}",
                    detail.chars().take(160).collect::<String>()
                )))
            }
            Err(err) => {
                // Recycle server cleanly after transport error/timeout so next call starts fresh.
                running.shutdown();
                *guard = None;
                Err(Failure::inference(err))
            }
        }
    }

    fn spawn_server(&self) -> Result<RunningServer> {
        let port = pick_ephemeral_port()?;
        let (key_dir, key_file, api_key) = create_ephemeral_key_file()?;
        let mut command = Command::new(&self.server_bin);
        command
            .args([
                "--model",
                self.model
                    .to_str()
                    .ok_or_else(|| Failure::inference("non-UTF-8 model path"))?,
                "--host",
                "127.0.0.1",
                "--port",
                &port.to_string(),
                "--api-key-file",
                key_file
                    .to_str()
                    .ok_or_else(|| Failure::inference("non-UTF-8 key path"))?,
                "--ctx-size",
                "1536",
                "--threads",
                &self.threads.to_string(),
                "--threads-batch",
                &self.threads.to_string(),
                "--gpu-layers",
                "0",
                "--parallel",
                "1",
                "--cache-reuse",
                "64",
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());

        if let Some(parent) = self.server_bin.parent() {
            #[cfg(target_os = "linux")]
            {
                let mut ld = parent.as_os_str().to_os_string();
                if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH") {
                    ld.push(":");
                    ld.push(existing);
                }
                command.env("LD_LIBRARY_PATH", ld);
            }
        }

        let child = command.spawn().map_err(|err| {
            let _ = fs::remove_dir_all(&key_dir);
            Failure::inference(format!("failed to start warm llama-server: {err}"))
        })?;

        let mut running = RunningServer {
            child,
            port,
            api_key,
            key_dir,
            last_used: Instant::now(),
        };

        let deadline = Instant::now() + STARTUP_TIMEOUT;
        loop {
            if matches!(running.child.try_wait(), Ok(Some(_))) {
                running.shutdown();
                return Err(Failure::inference(
                    "warm llama-server exited before becoming ready",
                ));
            }
            if let Ok((200, _)) = loopback_http(
                running.port,
                "GET",
                "/health",
                Some(&running.api_key),
                None,
                Duration::from_millis(500),
            ) {
                running.last_used = Instant::now();
                return Ok(running);
            }
            if Instant::now() >= deadline {
                running.shutdown();
                return Err(Failure::inference(
                    "warm llama-server timed out waiting for /health",
                ));
            }
            thread::sleep(HEALTH_POLL_INTERVAL);
        }
    }

    #[allow(dead_code)]
    pub(super) fn idle_ttl(&self) -> Duration {
        self.idle_ttl
    }
}

impl Drop for WarmServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Ok(mut guard) = self.state.lock()
            && let Some(running) = guard.as_mut()
        {
            running.shutdown();
            *guard = None;
        }
        if let Some(handle) = self.watchdog.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn discover_server_binary(completion_runner: &Path) -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os("TYPOLOGUE_LLAMA_SERVER") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            return Some(p);
        }
    }
    let dir = completion_runner.parent()?;
    let candidates: &[&str] = if cfg!(windows) {
        &["llama-server-avx2.exe", "llama-server.exe"]
    } else {
        &["llama-server-avx2", "llama-server"]
    };
    candidates
        .iter()
        .map(|name| dir.join(name))
        .find(|p| p.is_file())
}

fn pick_ephemeral_port() -> Result<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").map_err(Failure::inference)?;
    let port = listener.local_addr().map_err(Failure::inference)?.port();
    Ok(port)
}

fn create_ephemeral_key_file() -> Result<(PathBuf, PathBuf, String)> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Failure::inference)?
        .as_nanos();
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let dir = std::env::temp_dir().join(format!("typologue-warm-{pid}-{stamp}-{seq}"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&dir)
            .map_err(Failure::inference)?;
    }
    #[cfg(not(unix))]
    fs::create_dir_all(&dir).map_err(Failure::inference)?;

    let mut digest = Sha256::new();
    digest.update(pid.to_le_bytes());
    digest.update(stamp.to_le_bytes());
    digest.update(seq.to_le_bytes());
    let key = format!("tl_{:x}", digest.finalize());
    let file = dir.join("key");
    fs::write(&file, format!("{key}\n")).map_err(Failure::inference)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&file, fs::Permissions::from_mode(0o600));
    }
    Ok((dir, file, key))
}

fn loopback_http(
    port: u16,
    method: &str,
    path: &str,
    bearer: Option<&str>,
    body: Option<&str>,
    timeout: Duration,
) -> io::Result<(u16, Vec<u8>)> {
    let mut stream = TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
        timeout.min(Duration::from_secs(3)),
    )?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout.min(Duration::from_secs(5))))?;

    let body_bytes = body.map(str::as_bytes).unwrap_or(&[]);
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body_bytes.len()
    );
    if !body_bytes.is_empty() {
        req.push_str("Content-Type: application/json\r\n");
    }
    if let Some(tok) = bearer {
        req.push_str(&format!("Authorization: Bearer {tok}\r\n"));
    }
    req.push_str("\r\n");
    stream.write_all(req.as_bytes())?;
    if !body_bytes.is_empty() {
        stream.write_all(body_bytes)?;
    }
    stream.flush()?;

    let mut raw = Vec::new();
    stream
        .take((MAX_HTTP_RESPONSE_BYTES + 1) as u64)
        .read_to_end(&mut raw)?;
    if raw.len() > MAX_HTTP_RESPONSE_BYTES {
        return Err(io::Error::other("loopback HTTP response exceeded limit"));
    }
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| io::Error::other("malformed loopback HTTP response"))?;
    let header_str = std::str::from_utf8(&raw[..split])
        .map_err(|_| io::Error::other("non-UTF-8 loopback HTTP headers"))?;
    let status: u16 = header_str
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| io::Error::other("missing loopback HTTP status"))?;
    let payload = &raw[split + 4..];
    let decoded = if header_str
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked")
    {
        decode_chunked(payload)?
    } else {
        payload.to_vec()
    };
    Ok((status, decoded))
}

fn decode_chunked(mut data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let line_end = data
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or_else(|| io::Error::other("malformed chunked header"))?;
        let size_hex = std::str::from_utf8(&data[..line_end])
            .map_err(|_| io::Error::other("invalid chunk size"))?
            .split(';')
            .next()
            .unwrap_or("")
            .trim();
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| io::Error::other("invalid chunk hex size"))?;
        data = &data[line_end + 2..];
        if size == 0 {
            break;
        }
        if data.len() < size + 2 {
            return Err(io::Error::other("truncated chunk body"));
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lazy_server_starts_stopped_and_decodes_chunked_loopback_http() {
        let server = WarmServer::new(
            PathBuf::from("/nonexistent/llama-server"),
            PathBuf::from("/nonexistent/model.gguf"),
            2,
        );
        assert!(!server.is_running());

        let chunked = b"7\r\n{\"ok\": \r\n5\r\ntrue}\r\n0\r\n\r\n";
        let decoded = decode_chunked(chunked).unwrap();
        assert_eq!(decoded, br#"{"ok": true}"#);
    }

    #[test]
    fn loopback_http_talks_to_local_listener() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut req = Vec::new();
            let mut buf = [0u8; 512];
            while !req.windows(15).any(|w| w == br#"{"prompt":"hi"}"#) {
                let n = sock.read(&mut buf).unwrap();
                if n == 0 {
                    break;
                }
                req.extend_from_slice(&buf[..n]);
            }
            let req = String::from_utf8_lossy(&req);
            assert!(req.contains("Authorization: Bearer secret-tok"));
            let body = r#"{"content":"2"}"#;
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            );
            sock.write_all(resp.as_bytes()).unwrap();
            sock.flush().unwrap();
            let _ = sock.shutdown(std::net::Shutdown::Write);
        });
        let (status, body) = loopback_http(
            port,
            "POST",
            "/completion",
            Some("secret-tok"),
            Some(r#"{"prompt":"hi"}"#),
            Duration::from_secs(2),
        )
        .unwrap();
        handle.join().unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, br#"{"content":"2"}"#);
    }
}
