#[cfg(not(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
)))]
use std::{
    io::{Read, Write},
    process::{Command, Stdio},
};

use serde_json::Value;
use url::Url;

use super::super::validate_url;
use crate::{Failure, Result, articles::network};

#[cfg(not(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
)))]
const LIMIT: usize = 1024 * 1024;

pub(crate) struct Response {
    pub status: u16,
    pub body: Value,
}

impl Response {
    pub(crate) fn success(self) -> Result<Value> {
        if (200..300).contains(&self.status) {
            Ok(self.body)
        } else {
            Err(network::network_error(format!(
                "provider returned HTTP {}",
                self.status
            )))
        }
    }
}

// Supply credentials and learner text over the pipe, outside the process
// argument list. Only constant option names are used to construct this config.
#[cfg(not(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
)))]
fn option(config: &mut String, name: &str, value: &str) -> Result<()> {
    if value.chars().any(char::is_control) {
        return Err(Failure::invalid(
            "provider request contains a control character",
        ));
    }
    config.push_str(name);
    config.push_str(" = \"");
    for c in value.chars() {
        if matches!(c, '"' | '\\') {
            config.push('\\');
        }
        config.push(c);
    }
    config.push_str("\"\n");
    Ok(())
}

pub(crate) fn request(
    url: &Url,
    headers: &[(&str, String)],
    body: Option<(&str, &str)>,
    timeout_ms: u32,
) -> Result<Response> {
    validate_url(url.as_str())?;
    if let Some((_, body)) = body
        && (body.starts_with('@') || body.len() > 256 * 1024)
    {
        return Err(Failure::invalid("invalid provider request body"));
    }
    #[cfg(all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    ))]
    {
        super::mobile::request(url, headers, body, timeout_ms)
    }
    #[cfg(not(all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    )))]
    {
        desktop_request(url, headers, body, timeout_ms)
    }
}

#[cfg(not(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
)))]
fn desktop_request(
    url: &Url,
    headers: &[(&str, String)],
    body: Option<(&str, &str)>,
    timeout_ms: u32,
) -> Result<Response> {
    let mut config = String::new();
    option(&mut config, "url", url.as_str())?;
    for (key, value) in headers {
        option(&mut config, "header", &format!("{key}: {value}"))?;
    }
    if let Some((mime, body)) = body {
        option(&mut config, "header", &format!("Content-Type: {mime}"))?;
        option(&mut config, "data-binary", body)?;
    }
    let curl = network::curl()
        .ok_or_else(|| Failure::missing("provider requests require a curl runtime"))?;
    let mut command = Command::new(curl);
    command.args([
        "-q",
        "--silent",
        "--globoff",
        "--proxy",
        "",
        "--noproxy",
        "*",
        "--proto",
        "=https,http",
        "--max-redirs",
        "0",
        "--max-filesize",
        &LIMIT.to_string(),
        "--max-time",
        &format!("{:.3}", f64::from(timeout_ms) / 1000.0),
        "--write-out",
        "\n%{http_code}",
        "--config",
        "-",
    ]);
    if url.scheme() == "http" && url.host_str() == Some("localhost") {
        command.args([
            "--resolve",
            &format!(
                "localhost:{}:127.0.0.1",
                url.port_or_known_default().unwrap_or(80)
            ),
        ]);
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| network::network_error("could not start provider transport"))?;
    let mut bytes = Vec::new();
    let written = child
        .stdin
        .take()
        .expect("piped stdin")
        .write_all(config.as_bytes());
    let result = written.and_then(|_| {
        child
            .stdout
            .take()
            .expect("piped stdout")
            .take((LIMIT + 5) as u64)
            .read_to_end(&mut bytes)
    });
    if result.is_err() || bytes.len() > LIMIT + 4 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(network::network_error(
            "provider response exceeded the transport limit",
        ));
    }
    if !child.wait().map_err(network::network_error)?.success() {
        return Err(network::network_error(
            "provider connection failed or timed out",
        ));
    }
    let split = bytes
        .iter()
        .rposition(|&b| b == b'\n')
        .ok_or_else(|| network::network_error("missing provider HTTP status"))?;
    let body = &bytes[..split];
    let status = std::str::from_utf8(&bytes[split + 1..])
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| network::network_error("invalid provider HTTP status"))?;
    let body = match serde_json::from_slice(body) {
        Ok(json) => json,
        Err(_) if !(200..300).contains(&status) => Value::Null,
        Err(_) => return Err(network::network_error("invalid provider JSON response")),
    };
    Ok(Response { status, body })
}
