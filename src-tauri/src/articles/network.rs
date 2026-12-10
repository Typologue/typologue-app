use std::{
    collections::HashSet,
    env,
    io::Read,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, ToSocketAddrs},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc::{self, SyncSender},
    },
    time::{Duration, Instant},
};

use url::{Host, Url};

use crate::{Failure, Result, platform::Platform};

const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_REDIRECTS: usize = 3;
pub(super) const MAX_URL_BYTES: usize = 4096;
const PUBLIC_HTTPS_PORT: u16 = 443;
const DEADLINE: Duration = Duration::from_secs(18);
const RESOLVE_TIMEOUT: Duration = Duration::from_secs(5);
static ACTIVE_FETCHES: AtomicUsize = AtomicUsize::new(0);

struct FetchPermit;

impl FetchPermit {
    fn acquire() -> Result<Self> {
        if ACTIVE_FETCHES.fetch_add(1, Ordering::AcqRel) >= 4 {
            ACTIVE_FETCHES.fetch_sub(1, Ordering::Release);
            return Err(Failure::busy("public article retrieval is busy"));
        }
        Ok(Self)
    }
}

impl Drop for FetchPermit {
    fn drop(&mut self) {
        ACTIVE_FETCHES.fetch_sub(1, Ordering::Release);
    }
}

pub struct Response {
    pub(crate) status: u16,
    location: Option<String>,
    pub media_type: String,
    pub body: String,
}

#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
))]
pub(crate) trait PublicHttps {
    fn get(
        &self,
        host: &str,
        target: &str,
        addresses: &[IpAddr],
        deadline: Instant,
        limit: usize,
    ) -> Result<Vec<u8>>;
}

pub fn validate_url(raw: &str) -> Result<Url> {
    let raw = raw.trim();
    if raw.len() > MAX_URL_BYTES || raw.chars().any(char::is_control) {
        return Err(Failure::invalid("invalid article URL"));
    }
    let mut url = Url::parse(raw).map_err(|_| Failure::invalid("enter a valid article URL"))?;
    url.set_fragment(None);
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(PUBLIC_HTTPS_PORT)
    {
        return Err(Failure::invalid("expected a public HTTPS URL"));
    }
    let public_host = match url.host() {
        Some(Host::Domain(host)) => {
            let host = host.trim_end_matches('.');
            let ending = host.rsplit('.').next().unwrap_or_default();
            host.contains('.')
                && !matches!(
                    ending,
                    "localhost" | "local" | "internal" | "onion" | "invalid" | "test"
                )
                && !host.ends_with(".home.arpa")
                && host != "home.arpa"
        }
        Some(Host::Ipv4(address)) => public_ipv4(address),
        Some(Host::Ipv6(address)) => public_ipv6(address),
        None => false,
    };
    if !public_host {
        return Err(Failure::invalid("expected a public HTTPS host"));
    }
    if let Some(Host::Domain(host)) = url.host()
        && host.ends_with('.')
    {
        let normalized = host.trim_end_matches('.').to_owned();
        url.set_host(Some(&normalized))
            .map_err(|_| Failure::invalid("invalid article host"))?;
    }
    Ok(url)
}

pub fn available(_platform: &dyn Platform) -> bool {
    #[cfg(all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    ))]
    if _platform.public_https().is_some() {
        return true;
    }
    curl().is_some()
}

pub(crate) fn curl() -> Option<&'static Path> {
    static CURL: OnceLock<Option<PathBuf>> = OnceLock::new();
    CURL.get_or_init(|| {
        if !cfg!(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows"
        )) {
            return None;
        }
        let executable = if cfg!(windows) { "curl.exe" } else { "curl" };
        env::var_os("PATH").and_then(|path| {
            env::split_paths(&path)
                .map(|entry| entry.join(executable))
                .find(|file| file.is_absolute() && file.is_file())
        })
    })
    .as_deref()
}

pub fn fetch(_platform: &dyn Platform, url: Url) -> Result<(Url, Response)> {
    let _permit = FetchPermit::acquire()?;
    #[cfg(all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    ))]
    if let Some(client) = _platform.public_https() {
        return fetch_with(url, |url, deadline| download_mobile(client, url, deadline));
    }
    let curl = curl()
        .ok_or_else(|| Failure::missing("public article retrieval needs a desktop curl runtime"))?;
    fetch_with(url, |url, deadline| download(curl, url, deadline))
}

#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
))]
fn download_mobile(client: &dyn PublicHttps, url: &Url, deadline: Instant) -> Result<Response> {
    let addresses = match url.host() {
        Some(Host::Domain(name)) => public_addresses(name, deadline)?,
        Some(Host::Ipv4(address)) => vec![IpAddr::V4(address)],
        Some(Host::Ipv6(address)) => vec![IpAddr::V6(address)],
        None => return Err(Failure::invalid("expected a public HTTPS host")),
    };
    let mut target = url.path().to_owned();
    if let Some(query) = url.query() {
        target.push('?');
        target.push_str(query);
    }
    let limit = MAX_BODY_BYTES + 2 * MAX_HEADER_BYTES;
    let bytes = client.get(
        url.host_str().expect("validated URL has a host"),
        &target,
        &addresses,
        deadline,
        limit,
    )?;
    parse_http_response(&bytes, true)
}

fn fetch_with(
    mut url: Url,
    download: impl Fn(&Url, Instant) -> Result<Response>,
) -> Result<(Url, Response)> {
    let deadline = Instant::now() + DEADLINE;
    for hop in 0..=MAX_REDIRECTS {
        let response = download(&url, deadline)?;
        match response.status {
            200 => return Ok((url, response)),
            301 | 302 | 303 | 307 | 308 if hop < MAX_REDIRECTS => {
                let location = response
                    .location
                    .filter(|value| !value.chars().any(char::is_control))
                    .ok_or_else(|| network_error("the server returned an invalid redirect"))?;
                let target = url
                    .join(&location)
                    .map_err(|_| network_error("the server returned an invalid redirect"))?;
                url = validate_url(target.as_str())?;
            }
            301 | 302 | 303 | 307 | 308 => return Err(network_error("too many article redirects")),
            status @ (401 | 403) => {
                return Err(Failure::new(
                    "public_access_denied",
                    false,
                    format!("the server returned HTTP {status}"),
                ));
            }
            status => return Err(network_error(format!("the server returned HTTP {status}"))),
        }
    }
    Err(network_error("too many article redirects"))
}

struct Query {
    host: String,
    reply: SyncSender<std::io::Result<Vec<IpAddr>>>,
}

fn dns_worker() -> Result<&'static SyncSender<Query>> {
    static DNS: OnceLock<std::io::Result<SyncSender<Query>>> = OnceLock::new();
    DNS.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<Query>(4);
        std::thread::Builder::new()
            .name("typologue-dns".into())
            .spawn(move || {
                while let Ok(Query { host, reply }) = receiver.recv() {
                    let addresses = (host.as_str(), PUBLIC_HTTPS_PORT)
                        .to_socket_addrs()
                        .map(|results| results.map(|address| address.ip()).collect());
                    let _ = reply.send(addresses);
                }
            })?;
        Ok(sender)
    })
    .as_ref()
    .map_err(network_error)
}

pub(crate) fn resolve_addresses(host: &str, deadline: Instant) -> Result<Vec<IpAddr>> {
    let (reply, results) = mpsc::sync_channel(1);
    let wait = remaining(deadline)?.min(RESOLVE_TIMEOUT);
    dns_worker()?
        .try_send(Query {
            host: host.into(),
            reply,
        })
        .map_err(|_| network_error("hostname resolver is busy"))?;
    results
        .recv_timeout(wait)
        .map_err(|_| network_error("hostname resolution timed out"))?
        .map_err(network_error)
}

fn public_addresses(host: &str, deadline: Instant) -> Result<Vec<IpAddr>> {
    let mut addresses = resolve_addresses(host, deadline)?;
    if addresses.is_empty()
        || addresses.iter().any(|address| !match address {
            IpAddr::V4(ip) => public_ipv4(*ip),
            IpAddr::V6(ip) => public_ipv6(*ip),
        })
    {
        return Err(Failure::invalid(
            "the hostname must resolve to public addresses",
        ));
    }
    let mut seen = HashSet::new();
    addresses.retain(|address| seen.insert(*address));
    addresses.truncate(8);
    Ok(addresses)
}

fn public_ipv4(address: Ipv4Addr) -> bool {
    !matches!(
        address.octets(),
        [0 | 10 | 127 | 224..=255, ..]
            | [100, 64..=127, ..]
            | [169, 254, ..]
            | [172, 16..=31, ..]
            | [192, 0, 0 | 2, _]
            | [192, 88, 99, _]
            | [192, 168, ..]
            | [198, 18 | 19, ..]
            | [198, 51, 100, _]
            | [203, 0, 113, _]
    )
}

fn public_ipv6(address: Ipv6Addr) -> bool {
    let segments = address.segments();
    if matches!(segments, [0x64, 0xff9b, 0, 0, 0, 0, ..]) {
        let [.., a, b, c, d] = address.octets();
        return public_ipv4(Ipv4Addr::new(a, b, c, d));
    }
    matches!(segments[0], 0x2000..=0x3fff)
        && !matches!(
            segments,
            [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002 | 0x3fff, ..]
        )
}

pub(crate) fn remaining(deadline: Instant) -> Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| duration.as_millis() > 0)
        .ok_or_else(|| network_error("the download timed out"))
}

fn download(curl: &Path, url: &Url, deadline: Instant) -> Result<Response> {
    let mut command = Command::new(curl);
    command.args([
        "-q",
        "--silent",
        "--include",
        "--globoff",
        "--proxy",
        "",
        "--noproxy",
        "*",
        "--proto",
        "=https",
        "--user-agent",
        concat!("Typologue/", env!("CARGO_PKG_VERSION")),
        "--connect-timeout",
        "5",
        "--max-filesize",
        &MAX_BODY_BYTES.to_string(),
    ]);
    if let Some(Host::Domain(host)) = url.host() {
        let addresses = public_addresses(host, deadline)?
            .into_iter()
            .map(|address| match address {
                IpAddr::V4(ip) => ip.to_string(),
                IpAddr::V6(ip) => format!("[{ip}]"),
            })
            .collect::<Vec<_>>()
            .join(",");
        command.args([
            "--resolve",
            &format!("{host}:{PUBLIC_HTTPS_PORT}:{addresses}"),
        ]);
    }
    let timeout = format!("{:.3}", remaining(deadline)?.as_secs_f64());
    let mut child = command
        .args(["--max-time", &timeout, "--url", url.as_str()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(network_error)?;
    let mut bytes = Vec::new();
    let limit = MAX_HEADER_BYTES + MAX_BODY_BYTES;
    let read = child
        .stdout
        .take()
        .expect("curl stdout is piped")
        .take((limit + 1) as u64)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > limit {
        let _ = child.kill();
        child.wait().map_err(network_error)?;
        return Err(network_error(
            "the article response exceeded its read limit",
        ));
    }
    let status = child.wait().map_err(network_error)?;
    if !status.success() {
        return Err(network_error(format!(
            "article retrieval failed ({status})"
        )));
    }
    parse_response(&bytes)
}

fn parse_response(bytes: &[u8]) -> Result<Response> {
    parse_http_response(bytes, false)
}

fn parse_http_response(bytes: &[u8], wire: bool) -> Result<Response> {
    parse_http_packet(bytes, wire, false)
}

pub(crate) fn parse_http_packet(
    mut bytes: &[u8],
    wire: bool,
    include_error_body: bool,
) -> Result<Response> {
    let mut header_bytes = 0;
    loop {
        let split = bytes
            .get(..bytes.len().min(MAX_HEADER_BYTES))
            .unwrap_or_default()
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .ok_or_else(|| network_error("invalid response headers"))?;
        header_bytes += split + 4;
        if header_bytes > MAX_HEADER_BYTES {
            return Err(network_error(
                "the response headers exceeded their size limit",
            ));
        }
        let headers = String::from_utf8_lossy(&bytes[..split]);
        let mut lines = headers.lines();
        let status = lines
            .next()
            .filter(|line| line.starts_with("HTTP/"))
            .and_then(|line| line.split_ascii_whitespace().nth(1))
            .and_then(|code| code.parse::<u16>().ok())
            .filter(|code| (100..=599).contains(code))
            .ok_or_else(|| network_error("invalid HTTP status"))?;
        bytes = &bytes[split + 4..];
        if (100..200).contains(&status) && status != 101 {
            continue;
        }
        let mut media_type = String::new();
        let mut location = None;
        let mut transfer_encoding = None;
        let mut content_length = None;
        for (name, value) in lines.filter_map(|line| line.split_once(':')) {
            if name.eq_ignore_ascii_case("content-type") {
                media_type = value
                    .split(';')
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
            } else if name.eq_ignore_ascii_case("location") {
                location = Some(value.trim().to_string());
            } else if wire && (status == 200 || include_error_body) {
                let value = value.trim();
                if name.eq_ignore_ascii_case("transfer-encoding")
                    && (transfer_encoding.replace(value).is_some()
                        || !value.eq_ignore_ascii_case("chunked"))
                {
                    return Err(network_error("unsupported HTTP transfer encoding"));
                }
                if name.eq_ignore_ascii_case("content-length") {
                    let length = value
                        .parse::<usize>()
                        .map_err(|_| network_error("invalid HTTP body length"))?;
                    if content_length
                        .replace(length)
                        .is_some_and(|old| length != old)
                    {
                        return Err(network_error("conflicting HTTP body lengths"));
                    }
                }
                if name.eq_ignore_ascii_case("content-encoding")
                    && !value.eq_ignore_ascii_case("identity")
                {
                    return Err(network_error("unsupported HTTP content encoding"));
                }
            }
        }
        let body = if status == 200 || include_error_body {
            if transfer_encoding.is_some() {
                if content_length.is_some() {
                    return Err(network_error("conflicting HTTP body framing"));
                }
                let decoded = decode_chunks(bytes)?;
                return response(status, location, media_type, &decoded);
            }
            if content_length.is_some_and(|length| length != bytes.len()) {
                return Err(network_error("incomplete HTTP body"));
            }
            bytes
        } else {
            &[]
        };
        return response(status, location, media_type, body);
    }
}

fn response(
    status: u16,
    location: Option<String>,
    media_type: String,
    bytes: &[u8],
) -> Result<Response> {
    if bytes.len() > MAX_BODY_BYTES {
        return Err(network_error(
            "the article response exceeded its size limit",
        ));
    }
    let body = std::str::from_utf8(bytes)
        .map_err(|_| network_error("the public response is not UTF-8"))?
        .to_owned();
    Ok(Response {
        status,
        location,
        media_type,
        body,
    })
}

fn decode_chunks(mut bytes: &[u8]) -> Result<Vec<u8>> {
    let mut body = Vec::new();
    let malformed = || network_error("invalid chunked HTTP body");
    loop {
        let end = bytes
            .windows(2)
            .position(|pair| pair == b"\r\n")
            .ok_or_else(malformed)?;
        let line = std::str::from_utf8(&bytes[..end]).map_err(|_| malformed())?;
        let size = line.split(';').next().unwrap_or_default().trim();
        if !size.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(malformed());
        }
        let size = usize::from_str_radix(size, 16).map_err(|_| malformed())?;
        bytes = &bytes[end + 2..];
        if size == 0 {
            let complete = bytes == b"\r\n"
                || (!bytes.starts_with(b"\r\n")
                    && bytes
                        .windows(4)
                        .position(|part| part == b"\r\n\r\n")
                        .is_some_and(|end| end + 4 == bytes.len()));
            return if complete { Ok(body) } else { Err(malformed()) };
        }
        if size > MAX_BODY_BYTES - body.len() {
            return Err(network_error(
                "the article response exceeded its size limit",
            ));
        }
        let chunk = bytes.get(..size).ok_or_else(malformed)?;
        bytes = bytes[size..].strip_prefix(b"\r\n").ok_or_else(malformed)?;
        body.extend_from_slice(chunk);
    }
}

pub(crate) fn network_error(detail: impl std::fmt::Display) -> Failure {
    Failure::new("network_failure", true, detail)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn validates_public_url_and_each_redirect() {
        for blocked in [
            "file:///etc/hosts",
            "http://example.com",
            "https://localhost",
            "https://example.local",
            "https://172.20.2.3",
            "https://100.80.0.1",
            "https://[fd00::1]",
            "https://[::ffff:8.8.8.8]",
            "https://[64:ff9b::192.168.0.1]",
            "https://[64:ff9b::127.0.0.1]",
            "https://[64:ff9b:1::8.8.8.8]",
            "https://2130706433",
            "https://user:pass@example.com",
            "https://example.com:8443",
        ] {
            assert!(validate_url(blocked).is_err(), "{blocked}");
        }
        assert!(validate_url("https://8.8.8.8/").is_ok());
        assert!(validate_url("https://[64:ff9b::8.8.8.8]/").is_ok());
        let url = validate_url("https://www.example.com/a#fragment").unwrap();
        assert_eq!(url.as_str(), "https://www.example.com/a");
        let calls = Cell::new(0);
        assert!(
            fetch_with(url.clone(), |_, _| {
                calls.set(calls.get() + 1);
                parse_response(b"HTTP/2 302\r\nLocation: https://192.168.1.1/\r\n\r\n")
            })
            .is_err()
        );
        assert_eq!(calls.get(), 1);
        let (destination, body) = fetch_with(url, |url, _| {
            if url.path() == "/a" {
                parse_response(b"HTTP/1.1 301 Moved Permanently\r\nLocation: /article\r\n\r\n")
            } else {
                parse_response(
                    b"HTTP/2 200\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>Article</p>",
                )
            }
        })
        .unwrap();
        assert_eq!(destination.path(), "/article");
        assert_eq!(body.media_type, "text/html");
        assert_eq!(body.body, "<p>Article</p>");
    }

    #[test]
    fn classifies_access_denials_after_public_redirects() {
        for wire in [false, true] {
            for (status, code, retryable) in [
                (401, "public_access_denied", false),
                (403, "public_access_denied", false),
                (503, "network_failure", true),
            ] {
                let url = validate_url("https://example.com/article").unwrap();
                let denied = format!("HTTP/1.1 {status}\r\n\r\n");
                let error = fetch_with(url, |url, _| {
                    let bytes = if url.path() == "/article" {
                        b"HTTP/1.1 302\r\nLocation: /news/article\r\n\r\n".as_slice()
                    } else {
                        assert_eq!(url.path(), "/news/article");
                        denied.as_bytes()
                    };
                    parse_http_response(bytes, wire)
                })
                .err()
                .expect("non-success response");
                assert_eq!(error.code, code);
                assert_eq!(error.retryable, retryable);
            }
        }
    }

    #[test]
    fn constrains_response_size_and_encoding() {
        assert!(
            parse_response(b"HTTP/2 103\r\nLink: </font.woff>\r\n\r\nHTTP/2 200\r\n\r\n9").is_ok()
        );
        assert!(parse_response(b"HTTP/2 200\r\n\r\n\xff").is_err());
        let mut long = b"HTTP/2 200\r\n\r\n".to_vec();
        long.resize(MAX_BODY_BYTES + long.len() + 1, b'a');
        assert!(parse_response(&long).is_err());
    }

    #[test]
    fn decodes_raw_mobile_http_framing_before_reading_utf8() {
        let headers = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nTransfer-Encoding: chunked\r\n\r\n";
        let packet = [
            headers.as_slice(),
            b"2;data=1\r\n\xe6\x97\r\n1\r\n\xa5\r\n0\r\nTrailer-Field: ignored\r\n\r\n",
        ]
        .concat();
        let result = parse_http_response(&packet, true).unwrap();
        assert_eq!(result.body, "\u{65e5}");
        assert_eq!(result.media_type, "text/plain");
        for malformed in [
            b"5\r\nshort".as_slice(),
            b"0\r\n\r\nextra\r\n\r\n",
            b"0\r\nTrailer-Field: incomplete\r\n",
            b"200001\r\n",
        ] {
            assert!(parse_http_response(&[headers.as_slice(), malformed].concat(), true).is_err());
        }
        assert!(
            parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\nhey", true).is_err()
        );
        assert!(
            parse_http_response(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nhey", true).is_ok()
        );
        assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n", true).is_err());
    }
}
