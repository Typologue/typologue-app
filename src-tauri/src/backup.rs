mod zip;

#[cfg(feature = "desktop-shell")]
pub mod dialog;

use std::{
    collections::{BTreeMap, HashSet},
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::{
    Application, Failure, Result, articles, history, initialize_user_tables, pace,
    pack::LessonView,
    personal,
    practice::{Checkpoint, Selection, StoredCheckpoint},
    works,
};

const BACKUP_VERSION: u32 = 1;
const MAX_BYTES: usize = 64 * 1024 * 1024;
const MAX_MANIFEST_BYTES: usize = 64 * 1024;
const DATABASE_NAME: &str = "study.sqlite3";
const BACKUP_FILENAME: &str = "Typologue-backup.zip";
const MISTAKES_FILENAME: &str = "Typologue-mistakes.csv";
const TABLES: &[(&str, &str)] = &[
    (
        "remote_provider_profiles",
        "id, name, protocol, auth_mode, base_url, default_model, models_json, reasoning_control, timeout_ms, max_output_tokens, enabled, oauth_config_json, credential_hint, created_at, updated_at",
    ),
    (
        "task_model_routes",
        "task_key, route_kind, local_mode, profile_id, model, reasoning_override, updated_at",
    ),
    (
        "task_model_preferences",
        "singleton, fallback_to_local, local_agent_web_lookup",
    ),
    (
        "imported_articles",
        "id, request_id, request_hash, current_revision",
    ),
    (
        "imported_article_revisions",
        "article, revision, target, title, source, sentence_count, record",
    ),
    (
        "article_import_requests",
        "id, fingerprint, article, revision",
    ),
    ("checkpoints", "pack, track, lesson, revision, value"),
    (
        "work_portions",
        "pack, work, revision, portion, start, end, covered_end, complete, opened",
    ),
    ("unfamiliar_words", "target, id"),
    ("feed_source_preferences", "id, value"),
    ("knowledge_review_preferences", "singleton, enabled"),
    (
        "pace_observations",
        "id, language, profile, typed_characters, typed_words, characters, words, elapsed_ms",
    ),
    (
        "article_analysis",
        "fingerprint, lesson, kind, language, value",
    ),
    ("analysis_cache_policy", "article, retention"),
    (
        "personal_items",
        "id, kind, version, favorite, updated_at, value",
    ),
    (
        "study_activity",
        "language, day, pack, lesson, revision, completed",
    ),
    (
        "practice_attempts",
        "pack, track, lesson, revision, sequence, archived_at, value",
    ),
];
const OPTIONAL_TABLES: &[&str] = &[
    "remote_provider_profiles",
    "task_model_routes",
    "task_model_preferences",
    "personal_items",
    "study_activity",
    "practice_attempts",
    "knowledge_review_preferences",
];
const PORTABLE_LESSONS: &str =
    "SELECT article FROM imported_article_revisions WHERE source IN ('local-text', 'local-file')
     UNION
     SELECT w.portion FROM work_portions w JOIN imported_article_revisions r
     ON w.work = r.article AND w.revision = r.revision
     WHERE w.pack = '@local-articles' AND r.source IN ('local-text', 'local-file')";

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Preferences {
    locale: String,
    study: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StudyPreferences {
    target: String,
    #[serde(default, rename = "appearance")]
    _appearance: Option<Appearance>,
    order: Vec<String>,
    profiles: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    daily_targets: pace::Targets,
    #[serde(rename = "stats")]
    _stats: bool,
    pace: String,
    #[serde(rename = "kana")]
    _kana: bool,
    #[serde(rename = "romaji")]
    _romaji: bool,
    #[serde(rename = "ipa")]
    _ipa: bool,
    #[serde(rename = "summary")]
    _summary: bool,
    shortcuts: BTreeMap<String, String>,
    #[serde(rename = "hideSoftKeyboard")]
    _hide_soft_keyboard: bool,
    #[serde(default, rename = "japaneseInputMode")]
    _japanese_input_mode: crate::practice::InputMode,
    #[serde(default, rename = "lenientRomaji")]
    _lenient_romaji: Option<bool>,
    #[serde(default, rename = "autoSkipPunctuation")]
    _auto_skip_punctuation: Option<bool>,
    #[serde(default, rename = "hapticFeedback")]
    _haptic_feedback: Option<bool>,
    #[serde(default, rename = "showStudyGrammar")]
    _show_study_grammar: Option<bool>,
    #[serde(default, rename = "showStudyWords")]
    _show_study_words: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Appearance {
    System,
    Light,
    Dark,
}

impl Preferences {
    fn daily_targets(&self) -> Result<pace::Targets> {
        self.study
            .get("dailyTargets")
            .cloned()
            .map(|targets| serde_json::from_value(targets).map_err(Failure::invalid))
            .unwrap_or_else(|| Ok(pace::Targets::new()))
    }

    fn validate(&self) -> Result<()> {
        let saved: StudyPreferences =
            serde_json::from_value(self.study.clone()).map_err(Failure::invalid)?;
        let language = |tag: &str| matches!(tag, "ja" | "en" | "ko" | "zh-CN");
        let learning = |tag: &str| matches!(tag, "ja" | "en" | "ko");
        let unique = |tags: &[String]| {
            let mut seen = HashSet::new();
            tags.iter()
                .filter(|tag| !tag.is_empty())
                .all(|tag| seen.insert(tag))
        };
        let required_actions = [
            "retrySentence",
            "speakSentence",
            "speakWord",
            "toggleTranslation",
            "skipWord",
        ];
        if !matches!(self.locale.as_str(), "en" | "zh-CN")
            || !learning(&saved.target)
            || !matches!(saved.pace.as_str(), "cpm" | "wpm")
            || saved.order.len() > 4
            || !saved.order.iter().all(|tag| language(tag))
            || !unique(&saved.order)
            || saved.profiles.iter().any(|(target, tags)| {
                !learning(target)
                    || tags.len() > 2
                    || !unique(tags)
                    || tags
                        .iter()
                        .any(|tag| !tag.is_empty() && (tag == target || !saved.order.contains(tag)))
            })
            || saved.daily_targets.iter().any(|(tag, target)| {
                !learning(tag) || !(1..=pace::MAX_TARGET).contains(&target.quantity)
            })
            || saved.shortcuts.len() != required_actions.len()
            || required_actions
                .iter()
                .any(|key| !saved.shortcuts.contains_key(*key))
            || saved
                .shortcuts
                .values()
                .any(|binding| !valid_shortcut(binding))
            || !unique(&saved.shortcuts.into_values().collect::<Vec<_>>())
        {
            return Err(Failure::invalid("invalid backup preferences"));
        }
        validate_language_profiles(&self.study)
    }
}

fn validate_language_profiles(study: &Value) -> Result<()> {
    for (path, valid) in [
        ("/languageProfiles", Value::is_object as fn(&Value) -> bool),
        ("/languageProfiles/ja", Value::is_object),
        ("/languageProfiles/ja/display", Value::is_object),
        (
            "/languageProfiles/ja/display/showFurigana",
            Value::is_boolean,
        ),
        (
            "/languageProfiles/ja/display/showRomajiOnKana",
            Value::is_boolean,
        ),
        ("/languageProfiles/ja/typing", Value::is_object),
        ("/languageProfiles/ja/typing/inputMode", |value| {
            value.is_string() && crate::practice::InputMode::deserialize(value).is_ok()
        }),
        (
            "/languageProfiles/ja/typing/lenientRomajiMatching",
            Value::is_boolean,
        ),
        ("/languageProfiles/en", Value::is_object),
        ("/languageProfiles/en/display", Value::is_object),
        ("/languageProfiles/en/display/showIPA", Value::is_boolean),
    ] {
        if study.pointer(path).is_some_and(|value| !valid(value)) {
            return Err(Failure::invalid(format!(
                "invalid backup preference {path}"
            )));
        }
    }
    Ok(())
}

pub(crate) fn valid_shortcut(value: &str) -> bool {
    if value == "Tab" {
        return true;
    }
    let Some((modifier, remainder)) = value.split_once('+') else {
        return false;
    };
    let shifted = remainder.starts_with("Shift+");
    let key = remainder.strip_prefix("Shift+").unwrap_or(remainder);
    if !matches!(modifier, "Alt" | "Control" | "Meta") {
        return false;
    }
    if let Some(value) = key
        .strip_prefix("Key")
        .filter(|value| value.len() == 1 && value.as_bytes()[0].is_ascii_uppercase())
    {
        return match (modifier, shifted) {
            ("Alt", shifted) => shifted || value != "D",
            (_, true) => !"BDEIJKNPQSTWZ".contains(value),
            (_, false) => !"ABCEFHJKLMNOPQRSTUVWXYZ".contains(value),
        };
    }
    modifier == "Alt"
        && key
            .strip_prefix("Digit")
            .is_some_and(|value| value.len() == 1 && value.as_bytes()[0].is_ascii_digit())
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct PackReference {
    id: String,
    revision: u32,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    version: u32,
    database_sha256: String,
    pack: PackReference,
    preferences: Preferences,
}

#[derive(Deserialize)]
pub struct StageRequest {
    filename: String,
    base64: String,
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    token: String,
    filename: String,
    pack_id: String,
    pack_revision: u32,
}

#[derive(Serialize)]
pub struct Restored {
    generation: u64,
    preferences: Preferences,
}

#[derive(Deserialize)]
pub struct Acknowledge {
    generation: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Export {
    Backup { preferences: Preferences },
    Mistakes,
}

impl Export {
    pub fn extension(&self) -> &'static str {
        match self {
            Self::Backup { .. } => "zip",
            Self::Mistakes => "csv",
        }
    }

    pub fn filename(&self) -> &'static str {
        match self {
            Self::Backup { .. } => BACKUP_FILENAME,
            Self::Mistakes => MISTAKES_FILENAME,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EncodedExport {
    filename: &'static str,
    extension: &'static str,
    base64: String,
}

struct Staged {
    manifest: Manifest,
    preview: Preview,
    directory: Scratch,
}

#[derive(Default)]
pub struct Transfers {
    staged: Mutex<Option<Staged>>,
}

static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(0);
const SCRATCH_PREFIX: &str = "typologue-backup-";

pub(crate) fn is_scratch_directory(name: &str) -> bool {
    name.strip_prefix(SCRATCH_PREFIX)
        .and_then(|name| name.split_once('-'))
        .is_some_and(|(pid, id)| pid.parse::<u32>().is_ok() && id.parse::<u64>().is_ok())
}

struct Scratch(PathBuf);

impl Scratch {
    fn create(root: &Path) -> Result<Self> {
        for _ in 0..64 {
            let id = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
            let path = root.join(format!("{SCRATCH_PREFIX}{}-{id}", std::process::id()));
            let mut builder = fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(Failure::storage(error)),
            }
        }
        Err(Failure::storage(
            "could not allocate a backup staging directory",
        ))
    }

    fn file(&self) -> PathBuf {
        self.0.join(DATABASE_NAME)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for file in [
            DATABASE_NAME,
            "study.sqlite3-wal",
            "study.sqlite3-shm",
            "study.sqlite3-journal",
            BACKUP_FILENAME,
            MISTAKES_FILENAME,
        ] {
            match fs::remove_file(self.0.join(file)) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!("backup staging cleanup: {error}"),
            }
        }
        if let Err(error) = fs::remove_dir(&self.0) {
            eprintln!("backup staging cleanup: {error}");
        }
    }
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS backup_state (
             singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
             generation INTEGER NOT NULL,
             preferences TEXT
         );
         INSERT OR IGNORE INTO backup_state(singleton, generation) VALUES (1, 0);",
    )
    .map_err(Failure::storage)
}

pub fn generation(db: &Connection) -> Result<u64> {
    db.query_row(
        "SELECT generation FROM backup_state WHERE singleton = 1",
        [],
        |row| row.get(0),
    )
    .map_err(Failure::storage)
}

pub(crate) fn require_generation(db: &Connection, expected: u64) -> Result<()> {
    if generation(db)? != expected {
        return Err(Failure::new(
            "revision_changed",
            false,
            "the study profile was restored during this request",
        ));
    }
    Ok(())
}

pub fn restored_preferences(db: &Connection) -> Result<Option<Restored>> {
    let row = db.query_row(
        "SELECT generation, preferences FROM backup_state WHERE singleton = 1 AND preferences IS NOT NULL",
        [],
        |row| Ok((row.get(0)?, row.get::<_, String>(1)?)),
    ).optional().map_err(Failure::storage)?;
    row.map(|(generation, preferences)| {
        let preferences = serde_json::from_str(&preferences).map_err(Failure::storage)?;
        Ok(Restored {
            generation,
            preferences,
        })
    })
    .transpose()
}

impl Application {
    pub fn export_study(&self, request: &Export) -> Result<Vec<u8>> {
        let _activity = self.compaction.enter();
        let _guard = self.profile_access.read().map_err(Failure::storage)?;
        match request {
            Export::Backup { preferences } => self.save_backup(preferences),
            Export::Mistakes => self.mistake_csv(),
        }
    }

    pub(crate) fn encoded_export(&self, request: &Export) -> Result<EncodedExport> {
        Ok(EncodedExport {
            filename: request.filename(),
            extension: request.extension(),
            base64: STANDARD.encode(self.export_study(request)?),
        })
    }

    fn save_backup(&self, preferences: &Preferences) -> Result<Vec<u8>> {
        let mut preferences = preferences.clone();
        let scratch = Scratch::create(&self.data_root)?;
        let destination = scratch.file();
        let mut snapshot = Connection::open(&destination).map_err(Failure::storage)?;
        initialize_user_tables(&snapshot)?;
        crate::analysis_cache::retention::prepare_backup(&snapshot)?;
        let discard = {
            let mut statement = snapshot.prepare(
                "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT GLOB 'sqlite_*'"
            ).map_err(Failure::storage)?;
            let names = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(Failure::storage)?;
            names
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Failure::storage)?
        };
        for table in discard {
            if !TABLES.iter().any(|(known, _)| *known == table) {
                snapshot
                    .execute(
                        &format!("DROP TABLE \"{}\"", table.replace('"', "\"\"")),
                        [],
                    )
                    .map_err(Failure::storage)?;
            }
        }
        let page_size: usize = snapshot
            .pragma_query_value(None, "page_size", |row| row.get(0))
            .map_err(Failure::storage)?;
        snapshot
            .pragma_update(None, "max_page_count", MAX_BYTES / page_size)
            .map_err(Failure::storage)?;
        {
            let db = self.storage()?;
            let read = db.unchecked_transaction().map_err(Failure::storage)?;
            if let Some(study) = crate::study_preferences::saved(&read)? {
                let values = preferences
                    .study
                    .as_object_mut()
                    .ok_or_else(|| Failure::invalid("invalid backup preferences"))?;
                study.values().project_legacy(values);
            }
            if let Some(targets) = pace::saved_targets(&read)? {
                let study = preferences
                    .study
                    .as_object_mut()
                    .ok_or_else(|| Failure::invalid("invalid backup preferences"))?;
                study.insert(
                    "dailyTargets".into(),
                    serde_json::to_value(targets).map_err(Failure::storage)?,
                );
            }
            preferences.validate()?;
            let target = snapshot.transaction().map_err(Failure::storage)?;
            copy_tables(&target, &read, true)?;
            personal::prune_transfer(&target)?;
            target.commit().map_err(Failure::storage)?;
        }
        // Pack the remaining pages after pruning the portable snapshots.
        snapshot.execute_batch("VACUUM").map_err(Failure::storage)?;
        drop(snapshot);
        let database = read_limited(&destination)?;
        let (id, revision) = self.pack.identity();
        let manifest = Manifest {
            version: BACKUP_VERSION,
            database_sha256: digest(&database),
            pack: PackReference {
                id: id.to_owned(),
                revision,
            },
            preferences,
        };
        let manifest = serde_json::to_vec(&manifest).map_err(Failure::storage)?;
        if manifest.len() > MAX_MANIFEST_BYTES || manifest.len() + database.len() + 256 > MAX_BYTES
        {
            return Err(Failure::storage("study snapshot exceeds backup size limit"));
        }
        Ok(zip::encode(&manifest, &database))
    }

    pub(crate) fn stage_backup(&self, request: StageRequest) -> Result<Preview> {
        if request.base64.len() > MAX_BYTES.div_ceil(3) * 4 {
            return Err(Failure::invalid("backup exceeds size limit"));
        }
        let bytes = STANDARD.decode(request.base64).map_err(Failure::invalid)?;
        self.stage_backup_bytes(request.filename, &bytes)
    }

    fn stage_backup_bytes(&self, filename: String, bytes: &[u8]) -> Result<Preview> {
        let _guard = self.profile_access.read().map_err(Failure::storage)?;
        if bytes.len() > MAX_BYTES
            || filename.len() > 1024
            || !filename.to_ascii_lowercase().ends_with(".zip")
            || filename
                .chars()
                .any(|c| c.is_control() || matches!(c, '/' | '\\'))
        {
            return Err(Failure::invalid("invalid backup file"));
        }
        let (manifest, database) = zip::decode(bytes)?;
        if manifest.len() > MAX_MANIFEST_BYTES {
            return Err(Failure::invalid("backup manifest exceeds size limit"));
        }
        let manifest: Manifest = serde_json::from_slice(manifest).map_err(Failure::invalid)?;
        if manifest.version != BACKUP_VERSION {
            return Err(Failure::new(
                "unsupported_version",
                false,
                "unsupported backup version",
            ));
        }
        manifest.preferences.validate()?;
        if !valid_pack_id(&manifest.pack.id)
            || manifest.pack.revision == 0
            || manifest.database_sha256 != digest(database)
            || !database.starts_with(b"SQLite format 3\0")
        {
            return Err(Failure::invalid("backup database integrity check failed"));
        }
        let scratch = Scratch::create(&self.data_root)?;
        let file = scratch.file();
        fs::write(&file, database).map_err(Failure::storage)?;
        let db = open_snapshot(&file)?;
        self.validate_snapshot(&db)?;
        let copy = Connection::open_in_memory().map_err(Failure::storage)?;
        initialize_user_tables(&copy)?;
        replace_tables(&copy, &db)?;
        crate::remote_llm::validate_transfer(&copy)?;
        let preview = Preview {
            token: digest(scratch.0.as_os_str().as_encoded_bytes()),
            filename,
            pack_id: manifest.pack.id.clone(),
            pack_revision: manifest.pack.revision,
        };
        *self.transfers.staged.lock().map_err(Failure::storage)? = Some(Staged {
            manifest,
            preview: preview.clone(),
            directory: scratch,
        });
        Ok(preview)
    }

    pub(crate) fn cancel_backup(&self, request: Token) -> Result<()> {
        let mut stage = self.transfers.staged.lock().map_err(Failure::storage)?;
        if stage
            .as_ref()
            .is_some_and(|item| item.preview.token == request.token)
        {
            *stage = None;
        }
        Ok(())
    }

    pub(crate) fn restore_backup(&self, request: Token) -> Result<Restored> {
        let _guard = self.profile_access.write().map_err(Failure::storage)?;
        let mut staged = self.transfers.staged.lock().map_err(Failure::storage)?;
        let stage = staged
            .as_ref()
            .filter(|stage| stage.preview.token == request.token)
            .ok_or_else(|| Failure::invalid("validated backup is unavailable"))?;
        let file = stage.directory.file();
        if digest(&read_limited(&file)?) != stage.manifest.database_sha256 {
            return Err(Failure::invalid("staged backup integrity check failed"));
        }
        let db = open_snapshot(&file)?;
        self.validate_snapshot(&db)?;
        let preferences =
            serde_json::to_string(&stage.manifest.preferences).map_err(Failure::storage)?;
        let mut cached = self
            .last_imported_article
            .lock()
            .map_err(Failure::storage)?;
        let mut live = self.storage()?;
        let mut note_drafts = self.note_drafts.lock().map_err(Failure::storage)?;
        let tx = live
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        let next = generation(&tx)?
            .checked_add(1)
            .ok_or_else(|| Failure::storage("backup generation exhausted"))?;
        personal::occurrence_index::clear(&tx, None)?;
        tx.execute("DELETE FROM analysis_cache_usage", [])
            .map_err(Failure::storage)?;
        replace_tables(&tx, &db)?;
        pace::restore_targets(&tx, &stage.manifest.preferences.daily_targets()?)?;
        crate::study_preferences::restore(&tx, &stage.manifest.preferences.study)?;
        tx.execute_batch(
            "DELETE FROM word_spelling_cache;
             DELETE FROM feed_previews;
             DELETE FROM personal_mutations;
             DELETE FROM analysis_cache_epoch;
             DELETE FROM analysis_cleanup_mutations;
             UPDATE analysis_cleanup_state SET generation = 0 WHERE singleton = 1;",
        )
        .map_err(Failure::storage)?;
        tx.execute(
            "UPDATE backup_state SET generation = ?1, preferences = ?2 WHERE singleton = 1",
            params![next, preferences],
        )
        .map_err(Failure::storage)?;
        crate::analysis_cache::retention::enforce(&tx, None, None)?;
        tx.commit().map_err(Failure::storage)?;
        self.oauth_sessions.clear()?;
        *note_drafts = personal::NoteDrafts::default();
        drop(live);
        drop(db);
        *cached = None;
        let preferences = stage.manifest.preferences.clone();
        *staged = None;
        Ok(Restored {
            generation: next,
            preferences,
        })
    }

    pub(crate) fn acknowledge_restore(&self, value: Acknowledge) -> Result<()> {
        self.storage()?.execute(
            "UPDATE backup_state SET preferences = NULL WHERE singleton = 1 AND generation = ?1",
            [value.generation],
        ).map_err(Failure::storage)?;
        Ok(())
    }

    fn validate_snapshot(&self, db: &Connection) -> Result<()> {
        let integrity: String = db
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(Failure::invalid)?;
        if integrity != "ok" {
            return Err(Failure::invalid("backup SQLite integrity check failed"));
        }
        let mut query = db
            .prepare(
                "SELECT type, name, tbl_name FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
            )
            .map_err(Failure::invalid)?;
        let mut schema = query.query([]).map_err(Failure::invalid)?;
        let mut seen = HashSet::new();
        while let Some(row) = schema.next().map_err(Failure::invalid)? {
            let kind: String = row.get(0).map_err(Failure::invalid)?;
            let name: String = row.get(1).map_err(Failure::invalid)?;
            let table: String = row.get(2).map_err(Failure::invalid)?;
            if !TABLES.iter().any(|(known, _)| *known == table)
                || !matches!(kind.as_str(), "table" | "index")
                || (kind == "table" && name != table)
            {
                return Err(Failure::invalid("unexpected object in backup database"));
            }
            if kind == "table" {
                seen.insert(name);
            }
        }
        if TABLES
            .iter()
            .any(|(table, _)| !OPTIONAL_TABLES.contains(table) && !seen.contains(*table))
        {
            return Err(Failure::invalid("backup database is missing required data"));
        }
        for &(table, columns) in TABLES {
            if !seen.contains(table) {
                continue;
            }
            let columns: Vec<&str> = columns.split(", ").collect();
            let mut query = db
                .prepare(&format!(
                    "SELECT name, hidden FROM pragma_table_xinfo('{table}') ORDER BY cid"
                ))
                .map_err(Failure::invalid)?;
            let found = query
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, u32>(1)?))
                })
                .map_err(Failure::invalid)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Failure::invalid)?;
            let legacy_task_prefs = table == "task_model_preferences"
                && found.len() == 2
                && found[0] == ("singleton".to_owned(), 0)
                && found[1] == ("fallback_to_local".to_owned(), 0);
            if !legacy_task_prefs
                && (found.len() != columns.len()
                    || found
                        .iter()
                        .zip(columns)
                        .any(|((name, hidden), expected)| name != expected || *hidden != 0))
            {
                return Err(Failure::invalid("unsupported backup table layout"));
            }
        }
        validate_imported(db)?;
        articles::feeds::validate_transfer(db)?;
        self.validate_checkpoints(db, seen.contains("practice_attempts"))?;
        self.validate_work_ranges(db)?;
        validate_auxiliary(db)?;
        if seen.contains("knowledge_review_preferences") {
            let valid: bool = db
                .query_row(
                    "SELECT count(*) <= 1 AND count(*) = count(CASE
                        WHEN singleton = 1 AND typeof(enabled) = 'integer' AND enabled IN (0, 1)
                        THEN 1 END) FROM knowledge_review_preferences",
                    [],
                    |row| row.get(0),
                )
                .map_err(Failure::invalid)?;
            if !valid {
                return Err(Failure::invalid("invalid cross-article review preference"));
            }
        }
        if seen.contains("personal_items") {
            personal::validate_transfer(db)?;
        }
        if seen.contains("study_activity") {
            history::validate_transfer(db)?;
        }
        Ok(())
    }

    fn validate_checkpoints(&self, db: &Connection, include_attempts: bool) -> Result<()> {
        let query = if include_attempts {
            "SELECT pack, track, lesson, revision, value, NULL, NULL FROM checkpoints
             UNION ALL
             SELECT pack, track, lesson, revision, value, sequence, archived_at FROM practice_attempts"
        } else {
            "SELECT pack, track, lesson, revision, value, NULL, NULL FROM checkpoints"
        };
        let mut query = db.prepare(query).map_err(Failure::invalid)?;
        let mut rows = query.query([]).map_err(Failure::invalid)?;
        let mut session_ids = HashSet::new();
        while let Some(row) = rows.next().map_err(Failure::invalid)? {
            let pack: String = row.get(0).map_err(Failure::invalid)?;
            let track: String = row.get(1).map_err(Failure::invalid)?;
            let id: String = row.get(2).map_err(Failure::invalid)?;
            let revision: u32 = row.get(3).map_err(Failure::invalid)?;
            let stored = decode_stored_checkpoint(row.get(4).map_err(Failure::invalid)?)?;
            let checkpoint = &stored.checkpoint;
            let archived_sequence: Option<u64> = row.get(5).map_err(Failure::invalid)?;
            let archived_at: Option<u64> = row.get(6).map_err(Failure::invalid)?;
            let practice_session = stored.practice_session.as_ref();
            if revision == 0
                || archived_sequence.is_some_and(|sequence| {
                    sequence != checkpoint.sequence
                        || sequence == 0
                            && !practice_session
                                .is_some_and(|session| session.begin_digest.is_some())
                })
                || archived_at == Some(0)
                || archived_sequence.is_some() != archived_at.is_some()
                || archived_sequence.is_some() && stored.latest_mutation.is_some()
                || practice_session.is_some_and(|session| {
                    !session.valid_scope(
                        &track,
                        &id,
                        archived_sequence.is_some(),
                        checkpoint.complete,
                    )
                })
                || checkpoint
                    .session_id
                    .as_ref()
                    .is_some_and(|id| !session_ids.insert(id.clone()))
                || !stored.valid_scope(&pack, &track, &id, revision)
                || !valid_pack_id(&id)
                || !valid_pack_id(&track)
                || (pack != articles::CHECKPOINT_SCOPE && !valid_pack_id(&pack))
            {
                return Err(Failure::invalid("invalid checkpoint identity in backup"));
            }
            if pack == articles::CHECKPOINT_SCOPE {
                let article = articles::load(db, imported_parent(&id), Some(revision))?
                    .ok_or_else(|| {
                        Failure::invalid("backup checkpoint requires an imported revision")
                    })?;
                let view = imported_view(db, &article, &track, &id, revision)?;
                if article.lesson.target != track || !checkpoint.valid_for(&view) {
                    return Err(Failure::invalid("invalid imported checkpoint in backup"));
                }
            } else if pack == self.pack.identity().0 {
                let Some(view) = self.find_pack_view(db, &pack, &track, &id, revision)? else {
                    continue;
                };
                if !checkpoint.valid_for(&view) {
                    return Err(Failure::invalid("invalid bundled checkpoint in backup"));
                }
            }
        }
        Ok(())
    }

    pub(crate) fn find_pack_view<'a>(
        &'a self,
        db: &Connection,
        pack: &str,
        track: &str,
        id: &str,
        revision: u32,
    ) -> Result<Option<LessonView<'a>>> {
        let target = self
            .pack
            .tracks()
            .iter()
            .find(|item| item.id == track)
            .map_or(track, |item| item.target.as_str());
        if let Some(lesson) = self
            .pack
            .lessons()
            .iter()
            .find(|item| item.id == id && item.revision == revision && item.target == target)
        {
            return Ok(Some(LessonView::from(lesson)));
        }
        let Some((work_id, _)) = id.split_once("--") else {
            return Ok(None);
        };
        let Some(work) = self.pack.works().iter().find(|work| {
            work.lesson.id == work_id
                && work.lesson.revision == revision
                && work.lesson.target == target
        }) else {
            return Ok(None);
        };
        let selected = Selection {
            track_id: track.to_owned(),
            lesson_id: id.to_owned(),
            revision,
        };
        let (stored_work, range) = works::started(db, pack, &selected)?
            .ok_or_else(|| Failure::invalid("backup work checkpoint lacks its saved range"))?;
        let view = work.portion(range)?;
        if stored_work != work_id || view.id != id {
            return Err(Failure::invalid("invalid backup work range identity"));
        }
        Ok(Some(view))
    }

    fn validate_work_ranges(&self, db: &Connection) -> Result<()> {
        let mut query = db
            .prepare("SELECT pack, work, revision, start, end FROM work_portions")
            .map_err(Failure::invalid)?;
        let mut rows = query.query([]).map_err(Failure::invalid)?;
        while let Some(row) = rows.next().map_err(Failure::invalid)? {
            let pack: String = row.get(0).map_err(Failure::invalid)?;
            let id: String = row.get(1).map_err(Failure::invalid)?;
            let revision = row.get(2).map_err(Failure::invalid)?;
            let range = works::Range {
                start: row.get(3).map_err(Failure::invalid)?,
                end: row.get(4).map_err(Failure::invalid)?,
            };
            if !valid_pack_id(&id) || (pack != articles::CHECKPOINT_SCOPE && !valid_pack_id(&pack))
            {
                return Err(Failure::invalid("invalid saved work identity in backup"));
            }
            if pack == articles::CHECKPOINT_SCOPE {
                let article = articles::load(db, &id, Some(revision))?.ok_or_else(|| {
                    Failure::invalid("backup range requires an imported revision")
                })?;
                works::WorkView::unchaptered(&article.lesson).portion(range)?;
            } else if pack == self.pack.identity().0
                && let Some(work) = self
                    .pack
                    .works()
                    .iter()
                    .find(|work| work.lesson.id == id && work.lesson.revision == revision)
            {
                work.portion(range)?;
            }
        }
        Ok(())
    }

    fn mistake_csv(&self) -> Result<Vec<u8>> {
        let mut csv = String::from(
            "learning_language,article_id,revision,title,sentence,unit,word,reading\r\n",
        );
        self.visit_mistakes(None, None, false, |entry| {
            csv_row(
                &mut csv,
                &[
                    entry.language,
                    entry.article_id,
                    &entry.revision.to_string(),
                    entry.title,
                    &(entry.sentence + 1).to_string(),
                    &(entry.unit + 1).to_string(),
                    &entry.word.text,
                    entry.word.reading.as_deref().unwrap_or(""),
                ],
            );
            if csv.len() >= MAX_BYTES {
                return Err(Failure::storage("mistake CSV exceeds size limit"));
            }
            Ok(())
        })?;
        Ok(csv.into_bytes())
    }
}

pub(crate) fn imported_parent(id: &str) -> &str {
    id.split_once("--").map_or(id, |(parent, _)| parent)
}

pub(crate) fn imported_view<'a>(
    db: &Connection,
    article: &'a articles::Article,
    track: &str,
    id: &str,
    revision: u32,
) -> Result<LessonView<'a>> {
    if id == article.article_id {
        return Ok(LessonView::from(&article.lesson));
    }
    let selection = Selection {
        track_id: track.to_owned(),
        lesson_id: id.to_owned(),
        revision,
    };
    let (source, range) = works::started(db, articles::CHECKPOINT_SCOPE, &selection)?
        .ok_or_else(|| Failure::invalid("backup checkpoint lacks its imported work range"))?;
    let view = works::WorkView::unchaptered(&article.lesson).portion(range)?;
    if source != article.article_id || view.id != id {
        return Err(Failure::invalid("invalid imported work range in backup"));
    }
    Ok(view)
}

fn valid_pack_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 256
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn read_limited(path: &Path) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(Failure::storage)?
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(Failure::storage)?;
    if bytes.len() > MAX_BYTES {
        return Err(Failure::invalid("backup exceeds size limit"));
    }
    Ok(bytes)
}

#[cfg(all(feature = "desktop-shell", not(target_os = "android")))]
pub(crate) fn read_selected_file(path: &Path) -> Result<(String, Vec<u8>)> {
    if !fs::metadata(path).map_err(Failure::storage)?.is_file() {
        return Err(Failure::invalid("select a regular ZIP file"));
    }
    let filename = path
        .file_name()
        .ok_or_else(|| Failure::invalid("missing backup filename"))?;
    Ok((filename.to_string_lossy().into_owned(), read_limited(path)?))
}

fn open_snapshot(path: &Path) -> Result<Connection> {
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(Failure::invalid)?;
    db.execute_batch("PRAGMA trusted_schema = OFF; PRAGMA query_only = ON;")
        .map_err(Failure::invalid)?;
    Ok(db)
}

pub(crate) fn decode_checkpoint(value: String) -> Result<Checkpoint> {
    Ok(decode_stored_checkpoint(value)?.checkpoint)
}

fn decode_stored_checkpoint(value: String) -> Result<StoredCheckpoint> {
    let stored: StoredCheckpoint = serde_json::from_str(&value).map_err(Failure::invalid)?;
    let state = &stored.checkpoint;
    let invalid_input = match state.profile().mode {
        crate::practice::InputMode::Direct => state
            .typed
            .bytes()
            .any(|byte| !byte.is_ascii_graphic() && byte != b' '),
        crate::practice::InputMode::JapaneseIme => {
            state.typed.len() > 16_384 || state.typed.chars().any(char::is_control)
        }
    };
    if invalid_input
        || state.sequence >= i64::MAX as u64
        || state.elapsed_ms > i64::MAX as u64
        || (state.complete && (!state.typed.is_empty() || state.unit != 0))
        || !state.valid_mistake_counts()
        || !stored.valid_metadata()
    {
        return Err(Failure::invalid("invalid checkpoint state in backup"));
    }
    Ok(stored)
}

fn validate_imported(db: &Connection) -> Result<()> {
    let invalid_revisions: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM imported_articles a WHERE
            a.current_revision <> (SELECT count(*) FROM imported_article_revisions r WHERE r.article = a.id)
            OR a.current_revision IS NOT (SELECT max(revision) FROM imported_article_revisions r WHERE r.article = a.id))
         OR EXISTS(SELECT 1 FROM imported_article_revisions r WHERE NOT EXISTS
            (SELECT 1 FROM imported_articles a WHERE r.article = a.id))
         OR EXISTS(SELECT 1 FROM imported_article_revisions r
            JOIN imported_article_revisions first ON first.article = r.article AND first.revision = 1
            WHERE r.revision > 1 AND (r.target <> first.target
                OR (first.source = 'local-text' AND r.source <> first.source)
                OR (first.source = 'local-file' AND r.source NOT IN ('local-text', 'local-file'))
                OR (r.source = 'local-file' AND (
                    json_extract(r.record, '$.origin.filename') IS NOT json_extract(first.record, '$.origin.filename')
                    OR json_extract(r.record, '$.origin.chapter') IS NOT json_extract(first.record, '$.origin.chapter')
                    OR json_extract(r.record, '$.lesson.author') IS NOT json_extract(first.record, '$.lesson.author')))
                OR (first.source IN ('local-feed', 'local-url') AND r.source <> first.source)))",
        [],
        |row| row.get(0),
    ).map_err(Failure::invalid)?;
    if invalid_revisions {
        return Err(Failure::invalid(
            "backup has a missing imported article revision",
        ));
    }
    let mut query = db.prepare(
        "SELECT r.article, a.request_id, a.request_hash, r.revision, r.target, r.title, r.source, r.sentence_count, r.record
         FROM imported_article_revisions r JOIN imported_articles a ON a.id = r.article",
    ).map_err(Failure::invalid)?;
    let mut rows = query.query([]).map_err(Failure::invalid)?;
    while let Some(row) = rows.next().map_err(Failure::invalid)? {
        let id: String = row.get(0).map_err(Failure::invalid)?;
        let request: String = row.get(1).map_err(Failure::invalid)?;
        let hash: String = row.get(2).map_err(Failure::invalid)?;
        let revision: u32 = row.get(3).map_err(Failure::invalid)?;
        let target: String = row.get(4).map_err(Failure::invalid)?;
        let title: String = row.get(5).map_err(Failure::invalid)?;
        let source: String = row.get(6).map_err(Failure::invalid)?;
        let count: usize = row.get(7).map_err(Failure::invalid)?;
        let record: String = row.get(8).map_err(Failure::invalid)?;
        let article: articles::Article = serde_json::from_str(&record).map_err(Failure::invalid)?;
        article.validate_transfer(&request)?;
        if article.article_id != id
            || article.revision != revision
            || !is_digest(&hash)
            || article.lesson.target != target
            || article.lesson.title != title
            || article.lesson.source != source
            || article.lesson.sentences.len() != count
        {
            return Err(Failure::invalid(
                "inconsistent imported article metadata in backup",
            ));
        }
    }
    let mut query = db
        .prepare("SELECT id, fingerprint FROM article_import_requests")
        .map_err(Failure::invalid)?;
    let mut rows = query.query([]).map_err(Failure::invalid)?;
    while let Some(row) = rows.next().map_err(Failure::invalid)? {
        let id: String = row.get(0).map_err(Failure::invalid)?;
        let hash: String = row.get(1).map_err(Failure::invalid)?;
        if id.is_empty()
            || id.len() > 128
            || !is_digest(&hash)
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Failure::invalid("invalid import replay identity in backup"));
        }
    }
    Ok(())
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn validate_auxiliary(db: &Connection) -> Result<()> {
    let invalid_work: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_portions
         WHERE start < 0 OR end <= start OR covered_end < start OR covered_end > end
         OR complete NOT IN (0, 1) OR (complete = 1 AND covered_end <> end) OR revision <= 0 OR opened <= 0
         OR portion <> (work || '--' || start || '-' || end))",
        [],
        |row| row.get(0),
    ).map_err(Failure::invalid)?;
    let invalid_pace: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM pace_observations
         WHERE id <= 0 OR typed_characters < 0 OR typed_words < 0 OR characters < typed_characters
         OR words < typed_words OR elapsed_ms <= 0)",
            [],
            |row| row.get(0),
        )
        .map_err(Failure::invalid)?;
    let invalid_analysis: bool = db
        .query_row(
            &format!(
                "SELECT EXISTS(SELECT 1 FROM article_analysis
         WHERE kind NOT IN ('summary', 'summary_translation') OR NOT json_valid(value)
            OR json_type(value, '$.text') IS NOT 'text'
            OR lesson NOT IN ({PORTABLE_LESSONS}))"
            ),
            [],
            |row| row.get(0),
        )
        .map_err(Failure::invalid)?;
    if invalid_work || invalid_pace || invalid_analysis {
        return Err(Failure::invalid("invalid saved study metadata in backup"));
    }
    Ok(())
}

fn replace_tables(target: &Connection, source: &Connection) -> Result<()> {
    for (table, _) in TABLES.iter().rev() {
        target
            .execute(&format!("DELETE FROM {table}"), [])
            .map_err(Failure::storage)?;
    }
    copy_tables(target, source, false)
}

fn copy_tables(target: &Connection, source: &Connection, portable_only: bool) -> Result<()> {
    for &(table, columns) in TABLES {
        if OPTIONAL_TABLES.contains(&table)
            && !source
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = ?1 AND type = 'table')",
                    [table],
                    |row| row.get::<_, bool>(0),
                )
                .map_err(Failure::invalid)?
        {
            continue;
        }
        let effective_columns = if table == "task_model_preferences" {
            let has_web: bool = source
                .prepare("PRAGMA table_info(task_model_preferences)")
                .map_err(Failure::invalid)?
                .query_map([], |row| row.get::<_, String>(1))
                .map_err(Failure::invalid)?
                .filter_map(std::result::Result::ok)
                .any(|c| c == "local_agent_web_lookup");
            if has_web {
                columns
            } else {
                "singleton, fallback_to_local"
            }
        } else {
            columns
        };
        let arguments = ("?,".repeat(effective_columns.split(", ").count()))
            .trim_end_matches(',')
            .to_owned();
        let mut insert = target
            .prepare(&format!(
                "INSERT INTO {table} ({effective_columns}) VALUES ({arguments})"
            ))
            .map_err(Failure::storage)?;
        // A portable profile has no corresponding local credential, including display hints.
        let transfer_columns = if table == "remote_provider_profiles" {
            effective_columns.replace("credential_hint", "NULL")
        } else {
            effective_columns.to_owned()
        };
        let mut select = format!("SELECT {transfer_columns} FROM {table}");
        if portable_only && table == "article_analysis" {
            select.push_str(&format!(
                " WHERE kind IN ('summary', 'summary_translation') AND lesson IN ({PORTABLE_LESSONS})"
            ));
        }
        let mut query = source.prepare(&select).map_err(Failure::invalid)?;
        let column_count = query.column_count();
        let mut rows = query.query([]).map_err(Failure::invalid)?;
        while let Some(row) = rows.next().map_err(Failure::invalid)? {
            let values = (0..column_count)
                .map(|index| row.get::<_, rusqlite::types::Value>(index))
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(Failure::invalid)?;
            insert
                .execute(rusqlite::params_from_iter(values))
                .map_err(Failure::storage)?;
        }
    }
    Ok(())
}

fn csv_row(csv: &mut String, fields: &[&str]) {
    for (index, field) in fields.iter().enumerate() {
        if index > 0 {
            csv.push(',');
        }
        csv.push('"');
        // Quoting alone leaves formulas active when a report opens in a spreadsheet.
        if field.trim_start().starts_with(['=', '+', '-', '@'])
            || field.starts_with(['\t', '\r', '\n'])
        {
            csv.push('\'');
        }
        csv.push_str(&field.replace('"', "\"\""));
        csv.push('"');
    }
    csv.push_str("\r\n");
}

#[cfg(feature = "desktop-shell")]
pub fn write_export(destination: &Path, bytes: &[u8]) -> Result<()> {
    use std::{fs::OpenOptions, io::Write};
    let parent = destination
        .parent()
        .ok_or_else(|| Failure::invalid("invalid export destination"))?;
    let nonce = NEXT_SCRATCH.fetch_add(1, Ordering::Relaxed);
    let temporary = parent.join(format!(
        ".typologue-export-{}-{nonce}.tmp",
        std::process::id()
    ));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&temporary).map_err(Failure::storage)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, destination));
    if let Err(error) = result {
        if let Err(cleanup) = fs::remove_file(temporary) {
            eprintln!("failed backup export cleanup: {cleanup}");
        }
        return Err(Failure::storage(error));
    }
    Ok(())
}
