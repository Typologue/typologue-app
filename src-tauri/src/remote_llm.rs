pub(crate) mod oauth;
mod profiles;
mod routing;
pub(crate) mod spelling;
pub(crate) mod wire;

pub use profiles::{OAuthConfig, SaveProfile};
pub(crate) use profiles::{Profile, profile, validate_url};
pub use routing::RoutingConfig;
pub(crate) use routing::{RemoteRoute, route};

use crate::{Application, Failure, Result};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Empty {}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileId {
    pub profile_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Probe {
    pub profile_id: String,
    pub model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionId {
    pub auth_session_id: String,
}

pub(crate) use profiles::{delete, list, save};
pub(crate) use routing::{get_routes, local_agent_web_lookup, save_routes};

pub(crate) fn connection(app: &Application) -> Result<Connection> {
    open_database(&app.data_root.join("study.sqlite3"))
}

fn open_database(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
        .map_err(Failure::storage)?;
    db.busy_timeout(crate::PROFILE_BUSY_TIMEOUT)
        .map_err(Failure::storage)?;
    db.pragma_update(None, "foreign_keys", true)
        .map_err(Failure::storage)?;
    Ok(db)
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS remote_provider_profiles (
            id TEXT PRIMARY KEY NOT NULL, name TEXT NOT NULL, protocol TEXT NOT NULL,
            auth_mode TEXT NOT NULL, base_url TEXT NOT NULL, default_model TEXT NOT NULL,
            models_json TEXT NOT NULL, reasoning_control TEXT NOT NULL,
            timeout_ms INTEGER NOT NULL CHECK(timeout_ms BETWEEN 5000 AND 120000),
            max_output_tokens INTEGER NOT NULL CHECK(max_output_tokens BETWEEN 64 AND 4096),
            enabled INTEGER NOT NULL CHECK(enabled IN (0,1)), oauth_config_json TEXT,
            credential_hint TEXT, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS remote_provider_credentials (
            profile_id TEXT PRIMARY KEY NOT NULL REFERENCES remote_provider_profiles(id) ON DELETE CASCADE,
            credential_kind TEXT NOT NULL CHECK(credential_kind IN ('api_key','oauth_tokens')),
            secret_payload TEXT NOT NULL, updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS task_model_routes (
            task_key TEXT PRIMARY KEY NOT NULL, route_kind TEXT NOT NULL CHECK(route_kind IN ('local','remote')),
            local_mode TEXT, profile_id TEXT REFERENCES remote_provider_profiles(id),
            model TEXT, reasoning_override TEXT, updated_at INTEGER NOT NULL
        );
        CREATE TABLE IF NOT EXISTS task_model_preferences (
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            fallback_to_local INTEGER NOT NULL CHECK(fallback_to_local IN (0,1)),
            local_agent_web_lookup INTEGER NOT NULL DEFAULT 0 CHECK(local_agent_web_lookup IN (0,1))
        );
        CREATE TABLE IF NOT EXISTS word_spelling_cache (
            language TEXT NOT NULL, surface TEXT NOT NULL, reading_hint TEXT NOT NULL,
            reference_language TEXT NOT NULL, provider_fingerprint TEXT NOT NULL, value TEXT NOT NULL,
            PRIMARY KEY(language, surface, reading_hint, reference_language, provider_fingerprint)
        );"
    ).map_err(Failure::storage)?;
    let has_web_lookup: bool = db
        .prepare("PRAGMA table_info(task_model_preferences)")
        .map_err(Failure::storage)?
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(Failure::storage)?
        .filter_map(std::result::Result::ok)
        .any(|col| col == "local_agent_web_lookup");
    if !has_web_lookup {
        db.execute(
            "ALTER TABLE task_model_preferences
             ADD COLUMN local_agent_web_lookup INTEGER NOT NULL DEFAULT 0
             CHECK(local_agent_web_lookup IN (0,1))",
            [],
        )
        .map_err(Failure::storage)?;
    }
    crate::local_agent::web_dict::initialize(db)?;
    oauth::initialize(db)
}

// Validate portable settings after copying them into the engine-owned schema.
pub(crate) fn validate_transfer(db: &Connection) -> Result<()> {
    for mut item in list(db)? {
        let base = item.base_url.clone();
        item.validate()?;
        if item.base_url != base {
            return Err(Failure::invalid("noncanonical provider URL in backup"));
        }
    }
    get_routes(db)?.validate(db)
}
