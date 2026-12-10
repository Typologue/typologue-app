use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::PathBuf};

use super::{Profile, oauth, open_database, profile, profiles, wire};
use crate::{Failure, Result};

const TASKS: &[(&str, &str, &str)] = &[
    ("sentenceTranslation", "auto_local", "sentence_translation"),
    ("articleSummary", "local_llm", "article_summary"),
    ("contextualAnalysis", "local_llm", "contextual_analysis"),
    (
        "segmentationTokenization",
        "local_rules",
        "segmentation_tokenization",
    ),
    ("wordSpelling", "local_dictionary", "word_spelling"),
];

fn task(key: &str) -> Result<(&'static str, &'static str)> {
    TASKS
        .iter()
        .find(|(name, _, _)| *name == key)
        .map(|(_, mode, schema)| (*mode, *schema))
        .ok_or_else(|| Failure::invalid("unknown task model route"))
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Source {
    Local {
        local_mode: String,
    },
    Remote {
        profile_id: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(alias = "reasoningOverride", skip_serializing_if = "Option::is_none")]
        reasoning_control: Option<String>,
    },
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoutingConfig {
    fallback_to_local: bool,
    #[serde(default)]
    local_agent_web_lookup: bool,
    routes: BTreeMap<String, Source>,
}

impl RoutingConfig {
    pub(super) fn validate(&self, db: &Connection) -> Result<()> {
        for (key, source) in &self.routes {
            let (default, _) = task(key)?;
            match source {
                Source::Local { local_mode } if local_mode == default => {}
                Source::Remote {
                    profile_id,
                    model,
                    reasoning_control,
                } => {
                    if model.as_ref().is_some_and(|m| !profiles::valid_model(m))
                        || reasoning_control
                            .as_ref()
                            .is_some_and(|r| !profiles::valid_reasoning(r))
                    {
                        return Err(Failure::invalid("invalid model or reasoning override"));
                    }
                    profile(db, profile_id)?;
                }
                _ => return Err(Failure::invalid("invalid local mode for task")),
            }
        }
        Ok(())
    }
}

fn fallback(db: &Connection) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT fallback_to_local FROM task_model_preferences WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(Failure::storage)?
        .unwrap_or(true))
}

pub(crate) fn local_agent_web_lookup(db: &Connection) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT local_agent_web_lookup FROM task_model_preferences WHERE singleton=1",
            [],
            |r| r.get(0),
        )
        .optional()
        .map_err(Failure::storage)?
        .unwrap_or(false))
}

pub(crate) fn get_routes(db: &Connection) -> Result<RoutingConfig> {
    let mut routes: BTreeMap<_, _> = TASKS
        .iter()
        .map(|(key, default, _)| {
            (
                key.to_string(),
                Source::Local {
                    local_mode: default.to_string(),
                },
            )
        })
        .collect();
    let mut query = db
        .prepare(
            "SELECT task_key, route_kind, local_mode, profile_id, model, reasoning_override
         FROM task_model_routes",
        )
        .map_err(Failure::storage)?;
    let mut rows = query.query([]).map_err(Failure::storage)?;
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let key: String = row.get(0).map_err(Failure::storage)?;
        let kind: String = row.get(1).map_err(Failure::storage)?;
        let source = match kind.as_str() {
            "local" => Source::Local {
                local_mode: row.get(2).map_err(Failure::storage)?,
            },
            "remote" => Source::Remote {
                profile_id: row.get(3).map_err(Failure::storage)?,
                model: row.get(4).map_err(Failure::storage)?,
                reasoning_control: row.get(5).map_err(Failure::storage)?,
            },
            _ => return Err(Failure::invalid("invalid task route kind")),
        };
        routes.insert(key, source);
    }
    Ok(RoutingConfig {
        fallback_to_local: fallback(db)?,
        local_agent_web_lookup: local_agent_web_lookup(db)?,
        routes,
    })
}

pub(crate) fn save_routes(db: &mut Connection, config: RoutingConfig) -> Result<RoutingConfig> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    config.validate(&tx)?;
    for (key, source) in &config.routes {
        match source {
            Source::Local { .. } => {
                tx.execute("DELETE FROM task_model_routes WHERE task_key=?1", [key])
                    .map_err(Failure::storage)?;
            }
            Source::Remote {
                profile_id,
                model,
                reasoning_control,
            } => {
                tx.execute("INSERT INTO task_model_routes(task_key,route_kind,profile_id,model,reasoning_override,updated_at)
                    VALUES (?1,'remote',?2,?3,?4,unixepoch()) ON CONFLICT(task_key) DO UPDATE SET route_kind='remote',
                    local_mode=NULL,profile_id=excluded.profile_id,model=excluded.model,
                    reasoning_override=excluded.reasoning_override,updated_at=excluded.updated_at",
                    params![key,profile_id,model,reasoning_control]).map_err(Failure::storage)?;
            }
        }
    }
    tx.execute(
        "INSERT INTO task_model_preferences(singleton, fallback_to_local, local_agent_web_lookup)
         VALUES (1, ?1, ?2)
         ON CONFLICT(singleton) DO UPDATE SET
         fallback_to_local=excluded.fallback_to_local,
         local_agent_web_lookup=excluded.local_agent_web_lookup",
        params![config.fallback_to_local, config.local_agent_web_lookup],
    )
    .map_err(Failure::storage)?;
    let saved = get_routes(&tx)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(saved)
}

#[derive(Clone, Debug)]
pub(crate) struct RemoteRoute {
    database: PathBuf,
    profile: Profile,
    key: String,
    task: &'static str,
    reasoning: String,
    pub(crate) model: String,
    pub(crate) fingerprint: String,
    pub(crate) fallback_to_local: bool,
}

impl RemoteRoute {
    pub(crate) fn call(&self, input: &Value) -> Result<Value> {
        let db = open_database(&self.database)?;
        let current = route(&db, &self.key)?
            .filter(|live| live.fingerprint == self.fingerprint && live.profile.enabled)
            .ok_or_else(|| Failure::missing("remote route changed or is disabled"))?
            .profile;
        let credential = oauth::credential(&db, &current)?;
        wire::generate(
            &current,
            &self.model,
            &self.reasoning,
            &credential,
            self.task,
            input,
        )
    }
}

pub(crate) fn route(db: &Connection, key: &str) -> Result<Option<RemoteRoute>> {
    let (_, schema) = task(key)?;
    // Read the destination, effective model and fallback preference in one snapshot.
    let query = format!(
        "SELECT p.*, r.model AS route_model, r.reasoning_override,
         COALESCE((SELECT fallback_to_local FROM task_model_preferences WHERE singleton=1),1) AS fallback
         FROM task_model_routes r JOIN ({}) p ON r.profile_id=p.id
         WHERE r.task_key=?1 AND r.route_kind='remote'",
         profiles::SELECT
    );
    let result = db
        .query_row(&query, [key], |row| {
            Ok((
                profiles::decode(row)?,
                row.get::<_, Option<String>>("route_model")?,
                row.get::<_, Option<String>>("reasoning_override")?,
                row.get::<_, bool>("fallback")?,
            ))
        })
        .optional()
        .map_err(Failure::storage)?;
    let Some((profile, model, reasoning, fallback_to_local)) = result else {
        return Ok(None);
    };
    if !profile.enabled || profile.credential_status == "missing" {
        return if fallback_to_local {
            Ok(None)
        } else {
            Err(Failure::missing(
                "remote profile is disabled or missing credentials",
            ))
        };
    }
    let model = model.unwrap_or_else(|| profile.default_model.clone());
    let reasoning = reasoning.unwrap_or_else(|| profile.reasoning_control.clone());
    let identity = serde_json::to_vec(&(
        1,
        schema,
        &profile.protocol,
        &profile.base_url,
        &profile.id,
        &model,
        &reasoning,
    ))
    .map_err(Failure::storage)?;
    let fingerprint = format!("remote:{:x}", Sha256::digest(identity));
    Ok(Some(RemoteRoute {
        database: PathBuf::from(
            db.path()
                .ok_or_else(|| Failure::storage("missing study database path"))?,
        ),
        profile,
        key: key.to_owned(),
        task: schema,
        model,
        reasoning,
        fingerprint,
        fallback_to_local,
    }))
}
