use std::{
    collections::HashMap,
    fs::{File, OpenOptions, TryLockError},
    io::{BufRead, BufReader, Read, Write},
    net::{TcpListener, TcpStream},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use url::{Url, form_urlencoded};

use super::{OAuthConfig, Profile, connection, profile, validate_url, wire::http};
use crate::{Application, Failure, Result};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[cfg(unix)]
fn random_secret() -> Result<String> {
    let mut bytes = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut bytes))
        .map_err(Failure::storage)?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

#[cfg(windows)]
fn random_secret() -> Result<String> {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(
            provider: *mut std::ffi::c_void,
            buffer: *mut u8,
            size: u32,
            flags: u32,
        ) -> i32;
    }
    let mut bytes = [0u8; 32];
    // The system-preferred RNG fills exactly the supplied writable buffer.
    if unsafe {
        BCryptGenRandom(
            std::ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len() as u32,
            2,
        )
    } < 0
    {
        return Err(Failure::missing("system random generator failed"));
    }
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

fn safe_token(raw: &str) -> bool {
    !raw.is_empty() && raw.len() <= 16384 && raw.bytes().all(|b| matches!(b, 33..=126))
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Tokens {
    access_token: String,
    refresh_token: Option<String>,
    expires_at: Option<u64>,
}

impl Tokens {
    fn read(response: &Value, previous: Option<String>) -> Result<Self> {
        let access_token = response["access_token"]
            .as_str()
            .filter(|s| safe_token(s))
            .ok_or_else(|| Failure::missing("provider returned invalid access token"))?;
        let refresh_token = match response.get("refresh_token") {
            Some(value) if !value.is_null() => Some(
                value
                    .as_str()
                    .filter(|s| safe_token(s))
                    .ok_or_else(|| Failure::missing("provider returned invalid refresh token"))?
                    .into(),
            ),
            _ => previous,
        };
        let expires_at = match response.get("expires_in") {
            Some(v) => Some(
                now().saturating_add(
                    v.as_u64()
                        .ok_or_else(|| Failure::missing("invalid token lifetime"))?,
                ),
            ),
            None => None,
        };
        Ok(Self {
            access_token: access_token.to_string(),
            refresh_token,
            expires_at,
        })
    }
    fn encode(&self) -> Result<String> {
        serde_json::to_string(self).map_err(Failure::storage)
    }
}

fn token_request(
    config: &OAuthConfig,
    timeout: u32,
    url: &str,
    params: &[(&str, &str)],
) -> Result<http::Response> {
    let body = form_urlencoded::Serializer::new(String::new())
        .append_pair("client_id", &config.client_id)
        .extend_pairs(params.iter().copied())
        .finish();
    http::request(
        &validate_url(url)?,
        &[],
        Some(("application/x-www-form-urlencoded", &body)),
        timeout,
    )
}

fn check_profile(db: &Connection, expected: &Profile) -> Result<()> {
    let current = profile(db, &expected.id)?;
    if current.auth_mode != expected.auth_mode
        || current.protocol != expected.protocol
        || current.base_url != expected.base_url
        || current.oauth_config != expected.oauth_config
    {
        return Err(Failure::invalid(
            "provider configuration changed; retry the request",
        ));
    }
    Ok(())
}

fn signed_out() -> Failure {
    Failure::missing("sign in to the provider subscription")
}

fn payload(db: &Connection, id: &str, kind: &str) -> Result<Option<String>> {
    db.query_row("SELECT secret_payload FROM remote_provider_credentials WHERE profile_id=?1 AND credential_kind=?2",
        params![id,kind],|r|r.get(0)).optional().map_err(Failure::storage)
}

fn refresh_lock(db: &Connection, p: &Profile) -> Result<File> {
    let directory = db
        .path()
        .and_then(|path| Path::new(path).parent())
        .ok_or_else(|| Failure::storage("missing study database directory"))?;
    // Independent daemon and shell processes open the same lock file. Leave
    // it in place so competing file handles always refer to the same inode.
    let name = format!(".oauth-refresh-{:x}.lock", Sha256::digest(p.id.as_bytes()));
    let mut options = OpenOptions::new();
    options.create(true).read(true).write(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let file = options
        .open(directory.join(name))
        .map_err(Failure::storage)?;
    let deadline = Instant::now() + Duration::from_millis(p.timeout_ms.into());
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(TryLockError::WouldBlock) if Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(15));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(Failure::busy("subscription refresh is in progress"));
            }
            Err(TryLockError::Error(error)) => return Err(Failure::storage(error)),
        }
    }
}

pub(super) fn credential(db: &Connection, p: &Profile) -> Result<String> {
    let kind = if p.auth_mode == "api_key" {
        "api_key"
    } else {
        "oauth_tokens"
    };
    let mut guard = None;
    let (raw, mut tokens, refresh) = loop {
        // Read identity and credential in one snapshot. If another process
        // just refreshed, the second read will see its rotated credentials.
        let tx = db.unchecked_transaction().map_err(Failure::storage)?;
        check_profile(&tx, p)?;
        let raw = payload(&tx, &p.id, kind)?;
        tx.commit().map_err(Failure::storage)?;
        if kind == "api_key" {
            return raw.ok_or_else(|| Failure::missing("configure a provider API key"));
        }
        let raw = raw.ok_or_else(signed_out)?;
        let mut tokens: Tokens = serde_json::from_str(&raw).map_err(|_| signed_out())?;
        if tokens.expires_at.is_none_or(|exp| exp > now() + 60) {
            return Ok(tokens.access_token);
        }
        let Some(refresh) = tokens.refresh_token.take() else {
            return if tokens.expires_at.is_some_and(|exp| exp > now()) {
                Ok(tokens.access_token)
            } else {
                Err(signed_out())
            };
        };
        if guard.is_some() {
            break (raw, tokens, refresh);
        }
        guard = Some(refresh_lock(db, p)?);
    };
    let config = p.oauth_config.as_ref().ok_or_else(signed_out)?;
    let result = token_request(
        config,
        p.timeout_ms,
        &config.token_url,
        &[("grant_type", "refresh_token"), ("refresh_token", &refresh)],
    )
    .and_then(http::Response::success)
    .and_then(|v| Tokens::read(&v, Some(refresh)));
    let failed = result.is_err();
    let next = result.unwrap_or_else(|_| {
        tokens.expires_at = Some(1);
        tokens
    });
    let tx = rusqlite::Transaction::new_unchecked(db, rusqlite::TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    check_profile(&tx, p)?;
    let changed=tx.execute("UPDATE remote_provider_credentials SET secret_payload=?1,updated_at=?2 WHERE profile_id=?3 AND credential_kind='oauth_tokens' AND secret_payload=?4",
        params![next.encode()?,now(),p.id,raw]).map_err(Failure::storage)?;
    tx.commit().map_err(Failure::storage)?;
    if changed == 0 || failed {
        return Err(signed_out());
    }
    Ok(next.access_token)
}

struct Callback {
    cancel: Arc<AtomicBool>,
    result: Receiver<Result<String>>,
}

impl Drop for Callback {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

fn receive_callback(mut stream: TcpStream, state: &str) -> Option<Result<String>> {
    stream.set_read_timeout(Some(Duration::from_secs(1))).ok()?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .ok()?;
    let mut line = String::new();
    let read = BufReader::new((&stream).take(8192))
        .read_line(&mut line)
        .ok()?;
    if read >= 8192 {
        return None;
    }
    let mut parts = line.split_ascii_whitespace();
    let target = parts
        .next()
        .filter(|s| *s == "GET")
        .and_then(|_| parts.next());
    let callback = target
        .filter(|t| t.starts_with("/callback?"))
        .and_then(|t| Url::parse(&format!("http://127.0.0.1{t}")).ok())
        .and_then(|url| {
            let find = |key: &str| {
                let mut values = url.query_pairs().filter(|(k, _)| k == key);
                let first = values.next()?.1.into_owned();
                values.next().is_none().then_some(first)
            };
            if find("state").as_deref() != Some(state) {
                return None;
            }
            Some(
                find("code")
                    .filter(|s| safe_token(s) && s.len() <= 4096)
                    .ok_or_else(|| Failure::missing("provider authorization was declined")),
            )
        });
    let (status, text) = if callback.is_some() {
        ("200 OK", "Return to Typologue to finish signing in.")
    } else {
        ("400 Bad Request", "Invalid authorization callback.")
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    );
    callback
}

fn listen_pkce(state: String) -> Result<(String, Callback)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .map_err(|_| Failure::missing("could not bind OAuth loopback callback"))?;
    listener.set_nonblocking(true).map_err(Failure::storage)?;
    let redirect = format!(
        "http://{}/callback",
        listener.local_addr().map_err(Failure::storage)?
    );
    let (reply, result) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let stop = Arc::clone(&cancel);
    thread::Builder::new()
        .name("typologue-oauth-callback".into())
        .spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(600);
            while !stop.load(Ordering::Acquire) && Instant::now() < deadline {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if let Some(result) = receive_callback(stream, &state) {
                            let _ = reply.send(result);
                            break;
                        }
                    }
                    Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                        thread::sleep(Duration::from_millis(30))
                    }
                    Err(_) => break,
                }
            }
        })
        .map_err(Failure::storage)?;
    Ok((redirect, Callback { cancel, result }))
}

enum Grant {
    Pkce {
        callback: Callback,
        redirect: String,
        verifier: String,
    },
    Device {
        code: String,
        interval: u64,
        next: Instant,
    },
    Finished(&'static str),
}

struct Session {
    profile: Profile,
    expires_at: u64,
    grant: Mutex<Grant>,
}

#[derive(Default)]
pub(crate) struct Sessions(Mutex<HashMap<String, Arc<Session>>>);

impl Sessions {
    pub(crate) fn invalidate(&self, db: &Connection, id: &str) -> Result<()> {
        let mut sessions = self.0.lock().map_err(Failure::storage)?;
        let current: Option<String> = db
            .query_row(
                "SELECT session_digest FROM remote_provider_auth_attempts WHERE profile_id=?1",
                [id],
                |row| row.get(0),
            )
            .optional()
            .map_err(Failure::storage)?;
        // A newer login might already have registered after the profile edit committed.
        sessions.retain(|key, session| {
            session.profile.id != id
                || current.as_ref().is_some_and(|digest| {
                    *digest == URL_SAFE_NO_PAD.encode(Sha256::digest(key.as_bytes()))
                })
        });
        Ok(())
    }
    pub(crate) fn clear(&self) -> Result<()> {
        self.0.lock().map_err(Failure::storage)?.clear();
        Ok(())
    }
}

// Only the current attempt's digest is persisted. Independent engine processes
// can revoke pending sign-ins without sharing a verifier, device code or state.
pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_provider_auth_attempts (
            profile_id TEXT PRIMARY KEY REFERENCES remote_provider_profiles(id) ON DELETE CASCADE,
            session_digest TEXT NOT NULL
        )",
    )
    .map_err(Failure::storage)
}

fn session_current(db: &Connection, id: &str, digest: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM remote_provider_auth_attempts WHERE profile_id=?1 AND session_digest=?2)",
        params![id,digest],
        |row|row.get(0),
    ).map_err(Failure::storage)
}

pub(crate) fn start(app: &Application, id: &str) -> Result<Value> {
    let db = connection(app)?;
    let p = profile(&db, id)?;
    if p.auth_mode != "subscription_oauth" {
        return Err(Failure::invalid("profile does not use subscription OAuth"));
    }
    let config = p
        .oauth_config
        .as_ref()
        .ok_or_else(|| Failure::invalid("configure provider subscription endpoints"))?;
    let session_id = random_secret()?;
    let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(session_id.as_bytes()));
    let tx = rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    check_profile(&tx, &p)?;
    tx.execute(
        "INSERT INTO remote_provider_auth_attempts (profile_id,session_digest) VALUES (?1,?2)
         ON CONFLICT(profile_id) DO UPDATE SET session_digest=excluded.session_digest",
        params![id, digest],
    )
    .map_err(Failure::storage)?;
    tx.commit().map_err(Failure::storage)?;
    let mode = config
        .mode
        .as_deref()
        .unwrap_or(if config.authorize_url.is_some() {
            "pkce_loopback"
        } else {
            "device_code"
        });
    let scope = config.scopes.join(" ");
    let (grant, url, expires_at, user_code) = match mode {
        "pkce_loopback" => {
            let mut url = validate_url(
                config
                    .authorize_url
                    .as_deref()
                    .ok_or_else(|| Failure::invalid("missing authorization endpoint"))?,
            )?;
            let state = random_secret()?;
            let verifier = random_secret()?;
            let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
            let (redirect, callback) = listen_pkce(state.clone())?;
            url.query_pairs_mut()
                .append_pair("response_type", "code")
                .append_pair("client_id", &config.client_id)
                .append_pair("redirect_uri", &redirect)
                .append_pair("code_challenge_method", "S256")
                .append_pair("code_challenge", &challenge)
                .append_pair("state", &state);
            if !scope.is_empty() {
                url.query_pairs_mut().append_pair("scope", &scope);
            }
            (
                Grant::Pkce {
                    callback,
                    redirect,
                    verifier,
                },
                url,
                now() + 600,
                None,
            )
        }
        "device_code" => {
            let endpoint = config
                .device_code_url
                .as_deref()
                .ok_or_else(|| Failure::invalid("missing device authorization endpoint"))?;
            let body =
                token_request(config, p.timeout_ms, endpoint, &[("scope", &scope)])?.success()?;
            let device_error =
                || Failure::inference("invalid provider device authorization response");
            let user_code = body["user_code"]
                .as_str()
                .filter(|v| safe_token(v) && v.len() <= 128)
                .ok_or_else(device_error)?
                .to_owned();
            let code = body["device_code"]
                .as_str()
                .filter(|v| safe_token(v))
                .ok_or_else(device_error)?
                .to_owned();
            let url = validate_url(
                body["verification_uri_complete"]
                    .as_str()
                    .or_else(|| body["verification_uri"].as_str())
                    .ok_or_else(device_error)?,
            )?;
            let expires_at = now()
                + body["expires_in"]
                    .as_u64()
                    .filter(|d| *d > 0)
                    .ok_or_else(device_error)?
                    .min(3600);
            let interval = body
                .get("interval")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 3600);
            (
                Grant::Device {
                    code,
                    interval,
                    next: Instant::now() + Duration::from_secs(interval),
                },
                url,
                expires_at,
                Some(user_code),
            )
        }
        _ => return Err(Failure::invalid("unknown OAuth mode")),
    };
    let mut reply = json!({"mode":mode,"authSessionId":session_id,"authorizeUrl":url.as_str(),"expiresAt":expires_at});
    if let Some(code) = user_code {
        reply["userCode"] = code.into();
    }
    let mut sessions = app.oauth_sessions.0.lock().map_err(Failure::storage)?;
    if !session_current(&db, id, &digest)? {
        return Err(Failure::invalid("subscription authorization was canceled"));
    }
    sessions.retain(|_, s| s.expires_at > now() && s.profile.id != id);
    if sessions.len() >= 16 {
        return Err(Failure::busy("too many active provider sign-ins"));
    }
    sessions.insert(
        session_id,
        Arc::new(Session {
            profile: p,
            expires_at,
            grant: Mutex::new(grant),
        }),
    );
    Ok(reply)
}

fn grant_tokens(p: &Profile, grant: &mut Grant) -> Result<Option<Tokens>> {
    let config = p.oauth_config.as_ref().ok_or_else(signed_out)?;
    let response = match grant {
        Grant::Pkce {
            callback,
            redirect,
            verifier,
        } => {
            let code = match callback.result.try_recv() {
                Ok(result) => result?,
                Err(TryRecvError::Empty) => return Ok(None),
                Err(TryRecvError::Disconnected) => {
                    return Err(Failure::missing("OAuth callback expired"));
                }
            };
            token_request(
                config,
                p.timeout_ms,
                &config.token_url,
                &[
                    ("grant_type", "authorization_code"),
                    ("code", &code),
                    ("code_verifier", verifier),
                    ("redirect_uri", redirect),
                ],
            )?
        }
        Grant::Device {
            code,
            interval,
            next,
        } => {
            if Instant::now() < *next {
                return Ok(None);
            }
            let request = token_request(
                config,
                p.timeout_ms,
                &config.token_url,
                &[
                    ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                    ("device_code", code),
                ],
            );
            let response = match request {
                Ok(response) => response,
                Err(error) if error.code == "network_failure" => {
                    // RFC 8628 section 3.5 backs off on connection timeouts.
                    *interval = (*interval * 2).min(3600);
                    *next = Instant::now() + Duration::from_secs(*interval);
                    return Ok(None);
                }
                Err(error) => return Err(error),
            };
            if response.status == 400 {
                match response.body["error"].as_str() {
                    Some("slow_down") => *interval += 5,
                    Some("authorization_pending") => {}
                    Some("expired_token") => {
                        *grant = Grant::Finished("expired");
                        return Ok(None);
                    }
                    _ => return Err(Failure::missing("provider device authorization failed")),
                }
                *next = Instant::now() + Duration::from_secs(*interval);
                return Ok(None);
            }
            response
        }
        Grant::Finished(_) => return Ok(None),
    };
    Ok(Some(Tokens::read(&response.success()?, None)?))
}

pub(crate) fn poll(app: &Application, session_id: &str) -> Result<Value> {
    let session = app
        .oauth_sessions
        .0
        .lock()
        .map_err(Failure::storage)?
        .get(session_id)
        .cloned();
    let Some(session) = session else {
        return Ok(json!({"status":"expired"}));
    };
    let mut grant = match session.grant.try_lock() {
        Ok(grant) => grant,
        Err(std::sync::TryLockError::WouldBlock) => return Ok(json!({"status":"pending"})),
        Err(err) => return Err(Failure::storage(err)),
    };
    let db = connection(app)?;
    let p = &session.profile;
    let digest = URL_SAFE_NO_PAD.encode(Sha256::digest(session_id.as_bytes()));
    if session.expires_at <= now() || !session_current(&db, &p.id, &digest)? {
        *grant = Grant::Finished("expired");
    }
    match grant_tokens(p, &mut grant) {
        Err(_) => *grant = Grant::Finished("failed"),
        Ok(Some(tokens)) => {
            // Keep cancellation and completion ordered across the final write.
            let sessions = app.oauth_sessions.0.lock().map_err(Failure::storage)?;
            if !sessions
                .get(session_id)
                .is_some_and(|s| Arc::ptr_eq(s, &session))
            {
                return Ok(json!({"status":"expired"}));
            }
            let tx =
                rusqlite::Transaction::new_unchecked(&db, rusqlite::TransactionBehavior::Immediate)
                    .map_err(Failure::storage)?;
            if session.expires_at <= now() || !session_current(&tx, &p.id, &digest)? {
                *grant = Grant::Finished("expired");
                return Ok(json!({"status":"expired"}));
            }
            check_profile(&tx, p)?;
            tx.execute(
                "UPDATE remote_provider_profiles SET credential_hint='Subscription' WHERE id=?1",
                [&p.id],
            )
            .map_err(Failure::storage)?;
            tx.execute("INSERT INTO remote_provider_credentials (profile_id,credential_kind,secret_payload,updated_at)
                VALUES (?1,'oauth_tokens',?2,?3) ON CONFLICT(profile_id) DO UPDATE SET credential_kind='oauth_tokens',secret_payload=excluded.secret_payload,updated_at=excluded.updated_at",
                params![p.id,tokens.encode()?,now()]).map_err(Failure::storage)?;
            tx.commit().map_err(Failure::storage)?;
            *grant = Grant::Finished("completed");
        }
        Ok(None) => {}
    }
    match *grant {
        Grant::Finished("completed") => {
            Ok(json!({"status":"completed","profile":profile(&db,&p.id)?}))
        }
        Grant::Finished("failed") => Ok(
            json!({"status":"failed","error":"Subscription authorization failed. Start sign-in again."}),
        ),
        Grant::Finished(status) => Ok(json!({"status":status})),
        _ => Ok(json!({"status":"pending"})),
    }
}

pub(crate) fn sign_out(app: &Application, id: &str) -> Result<Value> {
    let mut db = connection(app)?;
    let mut sessions = app.oauth_sessions.0.lock().map_err(Failure::storage)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    if profile(&tx, id)?.auth_mode != "subscription_oauth" {
        return Err(Failure::invalid("profile does not use subscription OAuth"));
    }
    tx.execute(
        "DELETE FROM remote_provider_auth_attempts WHERE profile_id=?1",
        [id],
    )
    .map_err(Failure::storage)?;
    tx.execute("DELETE FROM remote_provider_credentials WHERE profile_id=?1 AND credential_kind='oauth_tokens'", [id])
        .map_err(Failure::storage)?;
    tx.execute(
        "UPDATE remote_provider_profiles SET credential_hint=NULL WHERE id=?1",
        [id],
    )
    .map_err(Failure::storage)?;
    let result = profile(&tx, id)?;
    tx.commit().map_err(Failure::storage)?;
    sessions.retain(|_, s| s.profile.id != id);
    Ok(json!(result))
}
