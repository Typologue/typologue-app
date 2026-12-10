use std::{
    net::{IpAddr, Ipv4Addr},
    time::{Duration, Instant},
};

use serde_json::Value;
use url::{Host, Position, Url};

use super::http::Response;
use crate::{Failure, Result, articles::network};

pub(super) fn request(
    url: &Url,
    headers: &[(&str, String)],
    body: Option<(&str, &str)>,
    timeout_ms: u32,
) -> Result<Response> {
    super::super::validate_url(url.as_str())?;
    let deadline = Instant::now() + Duration::from_millis(timeout_ms.into());
    let host = url
        .host_str()
        .ok_or_else(|| Failure::invalid("missing provider hostname"))?;
    let addresses = match url.host() {
        Some(Host::Ipv4(ip)) => vec![IpAddr::V4(ip)],
        Some(Host::Ipv6(ip)) => vec![IpAddr::V6(ip)],
        Some(Host::Domain("localhost")) => vec![IpAddr::V4(Ipv4Addr::LOCALHOST)],
        Some(Host::Domain(domain)) => network::resolve_addresses(domain, deadline)?,
        None => return Err(Failure::invalid("missing provider hostname")),
    };
    // Never replay a POST after an ambiguous socket failure.
    let first = addresses
        .first()
        .ok_or_else(|| network::network_error("provider hostname has no addresses"))?;
    let method = if body.is_some() { "POST" } else { "GET" };
    let target = &url[Position::BeforePath..];
    let authority = &url[Position::BeforeHost..Position::AfterPort];
    let mut packet = format!(
        "{method} {target} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nAccept-Encoding: identity\r\n"
    );
    for (key, value) in headers {
        if value.chars().any(char::is_control) {
            return Err(Failure::invalid("invalid provider header"));
        }
        packet.push_str(&format!("{key}: {value}\r\n"));
    }
    if let Some((mime, body)) = body {
        if body.len() > 256 * 1024 {
            return Err(Failure::invalid("provider input exceeds request limit"));
        }
        packet.push_str(&format!(
            "Content-Type: {mime}\r\nContent-Length: {}\r\n\r\n",
            body.len()
        ));
        packet.push_str(body);
    } else {
        packet.push_str("\r\n");
    }
    #[cfg(target_os = "android")]
    use crate::platform::android::socket_request;
    #[cfg(target_os = "ios")]
    use crate::platform::ios::network::socket_request;
    let raw = socket_request(
        host,
        url.port_or_known_default()
            .ok_or_else(|| Failure::invalid("missing provider port"))?,
        url.scheme() == "https",
        std::slice::from_ref(first),
        packet.as_bytes(),
        deadline,
        1024 * 1024 + 64 * 1024,
    )?;
    let parsed = network::parse_http_packet(&raw, true, true)?;
    let body = match serde_json::from_str(&parsed.body) {
        Ok(value) => value,
        Err(_) if !(200..300).contains(&parsed.status) => Value::Null,
        Err(_) => return Err(network::network_error("invalid provider JSON response")),
    };
    Ok(Response {
        body,
        status: parsed.status,
    })
}
