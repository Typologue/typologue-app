use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use url::{Host, Url};

use crate::{Failure, Result};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OAuthConfig {
    pub client_id: String,
    pub authorize_url: Option<String>,
    pub token_url: String,
    pub device_code_url: Option<String>,
    pub mode: Option<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    #[serde(default)]
    pub id: String,
    pub name: String,
    pub protocol: String,
    #[serde(default = "api_key")]
    pub auth_mode: String,
    #[serde(default)]
    pub base_url: String,
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default = "off")]
    pub reasoning_control: String,
    #[serde(default = "timeout")]
    pub timeout_ms: u32,
    #[serde(default = "token_limit")]
    pub max_output_tokens: u32,
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub oauth_config: Option<OAuthConfig>,
    #[serde(default)]
    pub credential_status: String,
    #[serde(default)]
    pub credential_hint: Option<String>,
}

fn api_key() -> String {
    "api_key".into()
}
fn off() -> String {
    "off".into()
}
fn timeout() -> u32 {
    20_000
}
fn token_limit() -> u32 {
    512
}
fn enabled() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SaveProfile {
    profile: Profile,
    api_key: Option<String>,
}

pub(super) fn valid_text(text: &str, max_chars: usize) -> bool {
    !text.is_empty()
        && text.trim() == text
        && text.chars().count() <= max_chars
        && !text.chars().any(char::is_control)
}

pub(super) fn valid_model(model: &str) -> bool {
    valid_text(model, 256) && !model.chars().any(char::is_whitespace)
}

pub(super) fn valid_reasoning(value: &str) -> bool {
    matches!(value, "off" | "minimal" | "low" | "medium" | "high")
}

pub(crate) fn validate_url(value: &str) -> Result<Url> {
    let invalid = || Failure::invalid("expected HTTPS or a loopback HTTP provider URL");
    if !valid_text(value, 4096) || value.contains('\\') || !value.contains("://") {
        return Err(invalid());
    }
    let url = Url::parse(value).map_err(|_| invalid())?;
    if url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err(invalid());
    }
    let authority = value
        .split_once("://")
        .and_then(|(_, rest)| rest.split(['/', '?', '#']).next())
        .ok_or_else(invalid)?;
    let host_literal = authority
        .strip_suffix(&format!(":{}", url.port_or_known_default().unwrap_or(0)))
        .unwrap_or(authority);
    let loopback = match url.host() {
        Some(Host::Domain("localhost")) => host_literal.eq_ignore_ascii_case("localhost"),
        Some(Host::Ipv4(ip)) => ip == std::net::Ipv4Addr::LOCALHOST && host_literal == "127.0.0.1",
        Some(Host::Ipv6(ip)) => ip == std::net::Ipv6Addr::LOCALHOST && host_literal == "[::1]",
        _ => false,
    };
    if url.scheme() == "https" || url.scheme() == "http" && loopback {
        Ok(url)
    } else {
        Err(invalid())
    }
}

impl Profile {
    pub(super) fn validate(&mut self) -> Result<()> {
        if self.id.is_empty()
            || self.id.len() > 128
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
            || !valid_text(&self.name, 80)
            || !valid_model(&self.default_model)
            || self.models.len() > 2048
            || self.models.iter().any(|m| !valid_model(m))
            || !valid_reasoning(&self.reasoning_control)
            || !(5000..=120000).contains(&self.timeout_ms)
            || !(64..=4096).contains(&self.max_output_tokens)
            || !matches!(self.auth_mode.as_str(), "api_key" | "subscription_oauth")
        {
            return Err(Failure::invalid("invalid remote provider profile"));
        }
        let default_url = match self.protocol.as_str() {
            "openai_compatible" => "https://api.openai.com/v1",
            "anthropic" => "https://api.anthropic.com/v1",
            "gemini" => "https://generativelanguage.googleapis.com/v1beta",
            _ => return Err(Failure::invalid("unknown remote protocol")),
        };
        if self.base_url.is_empty() {
            self.base_url = default_url.to_owned();
        }
        let url = validate_url(&self.base_url)?;
        if url.query().is_some() {
            return Err(Failure::invalid(
                "provider base URL must have no query string",
            ));
        }
        self.base_url = url.as_str().trim_end_matches('/').to_owned();
        if let Some(config) = &self.oauth_config {
            if !valid_text(&config.client_id, 512)
                || config.scopes.len() > 64
                || config
                    .scopes
                    .iter()
                    .any(|s| !valid_text(s, 256) || s.contains(' '))
                || !matches!(
                    config.mode.as_deref(),
                    None | Some("pkce_loopback" | "device_code")
                )
                || config.authorize_url.is_none() && config.device_code_url.is_none()
                || config.mode.as_deref() == Some("pkce_loopback") && config.authorize_url.is_none()
                || config.mode.as_deref() == Some("device_code") && config.device_code_url.is_none()
            {
                return Err(Failure::invalid("invalid OAuth client configuration"));
            }
            for value in Some(&config.token_url)
                .into_iter()
                .chain(config.authorize_url.as_ref())
                .chain(config.device_code_url.as_ref())
            {
                let endpoint = validate_url(value)?;
                if endpoint.query_pairs().any(|(k, _)| {
                    let key = k.to_ascii_lowercase().replace(['_', '-'], "");
                    matches!(
                        key.as_str(),
                        "apikey"
                            | "key"
                            | "clientsecret"
                            | "accesstoken"
                            | "refreshtoken"
                            | "password"
                            | "token"
                            | "code"
                            | "codeverifier"
                            | "codechallenge"
                            | "codechallengemethod"
                            | "state"
                            | "redirecturi"
                            | "devicecode"
                    )
                }) {
                    return Err(Failure::invalid(
                        "OAuth endpoint contains a credential parameter",
                    ));
                }
            }
        }
        Ok(())
    }
}

// Derive status in SQLite so profile reads never deserialize or return a secret.
pub(super) const SELECT: &str = "SELECT p.id,p.name,p.protocol,p.auth_mode,p.base_url,p.default_model,p.models_json,
    p.reasoning_control,p.timeout_ms,p.max_output_tokens,p.enabled,p.oauth_config_json,
    CASE WHEN c.profile_id IS NOT NULL THEN p.credential_hint END,
    CASE WHEN c.credential_kind='api_key' AND p.auth_mode='api_key' THEN 'configured'
         WHEN c.credential_kind='oauth_tokens' AND p.auth_mode='subscription_oauth' THEN
            CASE WHEN json_extract(c.secret_payload,'$.expiresAt') <= unixepoch() THEN 'expired' ELSE 'signed_in' END
         ELSE 'missing' END
    FROM remote_provider_profiles p LEFT JOIN remote_provider_credentials c ON c.profile_id=p.id";

pub(super) fn decode(row: &Row<'_>) -> rusqlite::Result<Profile> {
    fn json_error(e: serde_json::Error) -> rusqlite::Error {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    }
    let models: String = row.get(6)?;
    let config: Option<String> = row.get(11)?;
    Ok(Profile {
        id: row.get(0)?,
        name: row.get(1)?,
        protocol: row.get(2)?,
        auth_mode: row.get(3)?,
        base_url: row.get(4)?,
        default_model: row.get(5)?,
        models: serde_json::from_str(&models).map_err(json_error)?,
        reasoning_control: row.get(7)?,
        timeout_ms: row.get(8)?,
        max_output_tokens: row.get(9)?,
        enabled: row.get(10)?,
        oauth_config: config
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(json_error)?,
        credential_hint: row.get(12)?,
        credential_status: row.get(13)?,
    })
}

pub(crate) fn profile(db: &Connection, id: &str) -> Result<Profile> {
    db.query_row(&format!("{SELECT} WHERE p.id=?1"), [id], decode)
        .optional()
        .map_err(Failure::storage)?
        .ok_or_else(|| Failure::invalid("unknown remote profile"))
}

pub(crate) fn list(db: &Connection) -> Result<Vec<Profile>> {
    db.prepare(&format!("{SELECT} ORDER BY p.name COLLATE NOCASE,p.id"))
        .map_err(Failure::storage)?
        .query_map([], decode)
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Failure::storage)
}

fn hint(secret: &str) -> String {
    if secret.len() < 10 {
        return "...".into();
    }
    let prefix = if secret.starts_with("sk-") { "sk-" } else { "" };
    format!("{prefix}...{}", &secret[secret.len() - 4..])
}

pub(crate) fn save(db: &mut Connection, request: SaveProfile) -> Result<Profile> {
    let mut p = request.profile;
    if p.id.is_empty() {
        p.id = db
            .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))
            .map_err(Failure::storage)?;
    }
    p.validate()?;
    if request.api_key.as_deref().is_some_and(|v| {
        p.auth_mode != "api_key"
            || v.is_empty()
            || v.len() > 8192
            || !v.bytes().all(|b| b.is_ascii_graphic())
    }) {
        return Err(Failure::invalid("invalid API key"));
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    tx.execute(
        "DELETE FROM remote_provider_auth_attempts WHERE profile_id=?1",
        [&p.id],
    )
    .map_err(Failure::storage)?;
    let config = p
        .oauth_config
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(Failure::storage)?;
    tx.execute("DELETE FROM remote_provider_credentials WHERE profile_id=?1 AND EXISTS (
        SELECT 1 FROM remote_provider_profiles WHERE id=?1 AND
        (auth_mode<>?2 OR (auth_mode='subscription_oauth' AND (oauth_config_json IS NOT ?3 OR base_url<>?4 OR protocol<>?5))))",
        params![p.id,p.auth_mode,config,p.base_url,p.protocol]).map_err(Failure::storage)?;
    tx.execute("INSERT INTO remote_provider_profiles (id,name,protocol,auth_mode,base_url,default_model,
        models_json,reasoning_control,timeout_ms,max_output_tokens,enabled,oauth_config_json,created_at,updated_at)
        VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,unixepoch(),unixepoch())
        ON CONFLICT(id) DO UPDATE SET name=excluded.name,protocol=excluded.protocol,
        auth_mode=excluded.auth_mode,base_url=excluded.base_url,default_model=excluded.default_model,
        models_json=excluded.models_json,reasoning_control=excluded.reasoning_control,timeout_ms=excluded.timeout_ms,
        max_output_tokens=excluded.max_output_tokens,enabled=excluded.enabled,oauth_config_json=excluded.oauth_config_json,
        updated_at=unixepoch()", params![p.id,p.name,p.protocol,p.auth_mode,p.base_url,p.default_model,
        serde_json::to_string(&p.models).map_err(Failure::storage)?,p.reasoning_control,p.timeout_ms,p.max_output_tokens,p.enabled,config])
        .map_err(Failure::storage)?;
    if let Some(key) = request.api_key {
        tx.execute("INSERT INTO remote_provider_credentials VALUES (?1,'api_key',?2,unixepoch())
            ON CONFLICT(profile_id) DO UPDATE SET credential_kind='api_key',secret_payload=excluded.secret_payload,updated_at=excluded.updated_at",
            params![p.id,key]).map_err(Failure::storage)?;
        tx.execute(
            "UPDATE remote_provider_profiles SET credential_hint=?2 WHERE id=?1",
            params![p.id, hint(&key)],
        )
        .map_err(Failure::storage)?;
    }
    let saved = profile(&tx, &p.id)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(saved)
}

pub(crate) fn delete(db: &mut Connection, id: &str) -> Result<Value> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    // Absent rows resolve to the same local defaults as a newly created study profile.
    let cleared = tx
        .prepare("SELECT task_key FROM task_model_routes WHERE profile_id=?1 ORDER BY task_key")
        .map_err(Failure::storage)?
        .query_map([id], |r| r.get::<_, String>(0))
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Failure::storage)?;
    tx.execute("DELETE FROM task_model_routes WHERE profile_id=?1", [id])
        .map_err(Failure::storage)?;
    let deleted = tx
        .execute("DELETE FROM remote_provider_profiles WHERE id=?1", [id])
        .map_err(Failure::storage)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(json!({"deleted": deleted == 1, "clearedRoutes": cleared}))
}
