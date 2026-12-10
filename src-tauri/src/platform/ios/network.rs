use std::{
    ffi::{CString, c_char},
    net::IpAddr,
    time::Instant,
};

use crate::{
    Result,
    articles::network::{PublicHttps, network_error, remaining},
};

use super::speech::Ios;

unsafe extern "C" {
    fn typologue_ios_http(
        address: *const c_char,
        server_name: *const c_char,
        port: u16,
        secure: bool,
        request: *const u8,
        request_length: usize,
        timeout_ms: u64,
        response: *mut u8,
        response_limit: usize,
        response_length: *mut usize,
    ) -> i32;
}

impl PublicHttps for Ios {
    fn get(
        &self,
        host: &str,
        target: &str,
        addresses: &[IpAddr],
        deadline: Instant,
        limit: usize,
    ) -> Result<Vec<u8>> {
        let request = format!(
            "GET {target} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Typologue/{}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",
            env!("CARGO_PKG_VERSION"),
        );
        socket_request(
            host,
            443,
            true,
            addresses,
            request.as_bytes(),
            deadline,
            limit,
        )
    }
}

pub(crate) fn socket_request(
    host: &str,
    port: u16,
    secure: bool,
    addresses: &[IpAddr],
    request: &[u8],
    deadline: Instant,
    limit: usize,
) -> Result<Vec<u8>> {
    let server_name = CString::new(host.trim_matches(['[', ']']))
        .map_err(|_| network_error("invalid HTTPS server name"))?;
    let mut response = vec![0; limit];
    for address in addresses {
        let address = CString::new(address.to_string()).expect("an IP address has no null byte");
        let timeout = remaining(deadline)?;
        let mut length = 0;
        // The bridge owns its asynchronous state and copies into the Rust buffer before returning.
        let status = unsafe {
            typologue_ios_http(
                address.as_ptr(),
                server_name.as_ptr(),
                port,
                secure,
                request.as_ptr(),
                request.len(),
                timeout.as_millis() as u64,
                response.as_mut_ptr(),
                response.len(),
                &mut length,
            )
        };
        match status {
            0 if length <= limit => {
                response.truncate(length);
                return Ok(response);
            }
            1 => continue,
            2 => return Err(network_error("the download timed out")),
            3 => {
                return Err(network_error(
                    "the article response exceeded its read limit",
                ));
            }
            _ => return Err(network_error("iOS returned an invalid public response")),
        }
    }
    Err(network_error("iOS could not retrieve the public response"))
}
