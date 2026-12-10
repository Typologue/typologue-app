use std::collections::BTreeMap;

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use crate::{Application, Failure, Result, articles, backup, pack::Track, practice::Selection};

pub(crate) mod retention;

pub(crate) const CACHE_ROWS: &str = "SELECT CASE instr(lesson, '--') WHEN 0 THEN lesson
    ELSE substr(lesson, 1, instr(lesson, '--') - 1) END AS article,
    kind, length(CAST(value AS BLOB)) AS bytes FROM article_analysis";

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS analysis_cache_policy (
            article TEXT PRIMARY KEY,
            retention TEXT NOT NULL CHECK (retention IN ('slim', 'clear'))
         );
         CREATE TABLE IF NOT EXISTS analysis_cache_epoch (
            article TEXT PRIMARY KEY,
            generation INTEGER NOT NULL
         );
         CREATE TABLE IF NOT EXISTS analysis_cleanup_state (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            generation INTEGER NOT NULL
         );
         INSERT OR IGNORE INTO analysis_cleanup_state VALUES (1, 0);
         CREATE TABLE IF NOT EXISTS analysis_cleanup_mutations (
            id TEXT PRIMARY KEY,
            request TEXT NOT NULL,
            generation INTEGER NOT NULL,
            released INTEGER NOT NULL
         );",
    )
    .map_err(Failure::storage)
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Epoch {
    pub backup: u64,
    pub cleanup: u64,
}

pub fn epoch(db: &Connection, article: &str) -> Result<Epoch> {
    let cleanup = db
        .query_row(
            "SELECT generation FROM analysis_cache_epoch WHERE article = ?1",
            [article],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::storage)?
        .unwrap_or(0);
    Ok(Epoch {
        backup: backup::generation(db)?,
        cleanup,
    })
}

pub fn automatic(db: &Connection, article: &str) -> Result<bool> {
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM analysis_cache_policy WHERE article = ?1)",
        [article],
        |row| row.get(0),
    )
    .map_err(Failure::storage)
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
enum Tier {
    Slim,
    Clear,
}

impl Tier {
    fn key(self) -> &'static str {
        match self {
            Self::Slim => "slim",
            Self::Clear => "clear",
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cleanup {
    article_id: Option<String>,
    tier: Tier,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Trim {
    #[serde(flatten)]
    cleanup: Cleanup,
    expected_generation: String,
    mutation_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CleanupResult {
    generation: String,
    bytes: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Scope {
    article_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    selection: Selection,
    language: String,
    start: Option<usize>,
    end: Option<usize>,
}

pub fn articles(app: &Application, db: &Connection) -> Result<BTreeMap<String, String>> {
    let mut known: BTreeMap<_, _> = app
        .pack
        .lessons()
        .iter()
        .chain(app.pack.current_works().map(|work| &work.lesson))
        .map(|lesson| (lesson.id.clone(), lesson.title.clone()))
        .collect();
    let mut saved = db
        .prepare(
            "SELECT imported.id, revision.title FROM imported_articles AS imported
         JOIN imported_article_revisions AS revision
         ON revision.article = imported.id AND revision.revision = imported.current_revision
         WHERE EXISTS (SELECT 1 FROM imported_article_revisions AS available
             WHERE available.article = imported.id AND available.sentence_count > 0)",
        )
        .map_err(Failure::storage)?;
    let rows = saved
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(Failure::storage)?;
    for row in rows {
        let (id, title) = row.map_err(Failure::storage)?;
        known.insert(id, title);
    }
    let mut legacy = db
        .prepare(&format!(
            "SELECT article FROM ({CACHE_ROWS}) UNION SELECT article FROM occurrence_sources"
        ))
        .map_err(Failure::storage)?;
    for row in legacy
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(Failure::storage)?
    {
        let id = row.map_err(Failure::storage)?;
        known.entry(id.clone()).or_insert(id);
    }
    Ok(known)
}

pub(crate) fn generation(db: &Connection) -> Result<(u64, u64)> {
    let sequence = db
        .query_row(
            "SELECT generation FROM analysis_cleanup_state WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .map_err(Failure::storage)?;
    Ok((backup::generation(db)?, sequence))
}

fn measure(db: &Connection, cleanup: &Cleanup) -> Result<u64> {
    let index = crate::personal::occurrence_index::ESTIMATED_BYTES;
    db.query_row(
        &format!(
            "SELECT COALESCE(SUM(bytes), 0) FROM (
                SELECT article, kind, bytes FROM ({CACHE_ROWS})
                UNION ALL SELECT article, 'occurrence', bytes FROM ({index}) WHERE ?2 = 'clear'
             ) WHERE (?1 IS NULL OR article = ?1) AND (?2 = 'clear' OR kind <> 'summary')"
        ),
        params![cleanup.article_id, cleanup.tier.key()],
        |row| row.get(0),
    )
    .map_err(Failure::storage)
}

fn check_scope(known: &BTreeMap<String, String>, scope: &Cleanup) -> Result<()> {
    if scope
        .article_id
        .as_ref()
        .is_some_and(|article| !known.contains_key(article))
    {
        return Err(Failure::invalid("unknown article cache scope"));
    }
    Ok(())
}

pub fn estimate(app: &Application, cleanup: Cleanup) -> Result<CleanupResult> {
    let db = app.storage()?;
    check_scope(&articles(app, &db)?, &cleanup)?;
    let (backup, sequence) = generation(&db)?;
    Ok(CleanupResult {
        generation: format!("{backup}:{sequence}"),
        bytes: measure(&db, &cleanup)?,
    })
}

pub(crate) fn remove_offline_artifacts(db: &Connection, article: &str) -> Result<()> {
    let (_, sequence) = generation(db)?;
    let next = sequence
        .checked_add(1)
        .ok_or_else(|| Failure::storage("cache generation exhausted"))?;
    db.execute(
        "INSERT INTO analysis_cache_epoch VALUES (?1, ?2)
         ON CONFLICT(article) DO UPDATE SET generation = excluded.generation",
        params![article, next],
    )
    .map_err(Failure::storage)?;
    db.execute(
        "DELETE FROM article_analysis WHERE lesson = ?1 OR substr(lesson, 1, length(?1) + 2) = ?1 || '--'",
        [article],
    ).map_err(Failure::storage)?;
    crate::personal::occurrence_index::clear(db, Some(article))?;
    db.execute(
        "UPDATE analysis_cleanup_state SET generation = ?1 WHERE singleton = 1",
        [next],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

pub fn trim(app: &Application, request: Trim) -> Result<CleanupResult> {
    if request.mutation_id.is_empty() || request.mutation_id.len() > 128 {
        return Err(Failure::invalid("invalid cache cleanup mutation ID"));
    }
    let mut db = app.storage()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    let payload = serde_json::to_string(&request).map_err(Failure::storage)?;
    let (backup, current) = generation(&tx)?;
    let receipt = tx
        .query_row(
            "SELECT request, generation, released FROM analysis_cleanup_mutations WHERE id = ?1",
            [&request.mutation_id],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, u64>(2)?,
                ))
            },
        )
        .optional()
        .map_err(Failure::storage)?;
    if let Some((original, sequence, bytes)) = receipt {
        if original == payload
            && request
                .expected_generation
                .starts_with(&format!("{backup}:"))
        {
            return Ok(CleanupResult {
                generation: format!("{backup}:{sequence}"),
                bytes,
            });
        }
        return Err(Failure::invalid("cache cleanup mutation ID already used"));
    }
    if request.expected_generation != format!("{backup}:{current}") {
        return Err(Failure::new(
            "version_conflict",
            true,
            "refresh the cache cleanup estimate",
        ));
    }
    let known = articles(app, &tx)?;
    check_scope(&known, &request.cleanup)?;
    let bytes = measure(&tx, &request.cleanup)?;
    let sequence = current + 1;
    for article in known.keys().filter(|id| {
        request
            .cleanup
            .article_id
            .as_ref()
            .is_none_or(|scope| scope == *id)
    }) {
        tx.execute(
            "INSERT INTO analysis_cache_policy VALUES (?1, ?2) ON CONFLICT(article) DO UPDATE SET
             retention = CASE WHEN retention = 'clear' THEN retention ELSE excluded.retention END",
            params![article, request.cleanup.tier.key()],
        )
        .map_err(Failure::storage)?;
        tx.execute(
            "INSERT INTO analysis_cache_epoch VALUES (?1, ?2) ON CONFLICT(article) DO UPDATE SET generation = excluded.generation",
            params![article, sequence],
        ).map_err(Failure::storage)?;
    }
    tx.execute(
        "DELETE FROM article_analysis WHERE (?1 IS NULL OR lesson = ?1 OR substr(lesson, 1, length(?1) + 2) = ?1 || '--')
         AND (?2 = 'clear' OR kind <> 'summary')",
        params![request.cleanup.article_id, request.cleanup.tier.key()],
    ).map_err(Failure::storage)?;
    if matches!(request.cleanup.tier, Tier::Clear) {
        crate::personal::occurrence_index::clear(&tx, request.cleanup.article_id.as_deref())?;
    }
    tx.execute(
        "UPDATE analysis_cleanup_state SET generation = ?1 WHERE singleton = 1",
        [sequence],
    )
    .map_err(Failure::storage)?;
    tx.execute(
        "INSERT INTO analysis_cleanup_mutations VALUES (?1, ?2, ?3, ?4)",
        params![request.mutation_id, payload, sequence, bytes],
    )
    .map_err(Failure::storage)?;
    tx.execute(
        "DELETE FROM analysis_cleanup_mutations WHERE generation < ?1",
        [sequence.saturating_sub(32)],
    )
    .map_err(Failure::storage)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(CleanupResult {
        generation: format!("{backup}:{sequence}"),
        bytes,
    })
}

pub fn targets(app: &Application, scope: Scope) -> Result<Vec<Target>> {
    let db = app.storage()?;
    let id = scope.article_id;
    let track = |language: &str| {
        app.pack
            .tracks()
            .iter()
            .find(|track| track.target == language)
    };
    if let Some(work) = app.pack.current_works().find(|work| work.lesson.id == id) {
        let lesson = &work.lesson;
        let Some(track) = track(&lesson.target) else {
            return Ok(vec![]);
        };
        let mut targets = Vec::new();
        for revision in app.pack.works().iter().filter(|work| work.lesson.id == id) {
            targets.extend(portion_targets(
                &db,
                app.pack.identity().0,
                &id,
                revision.lesson.revision,
                track,
            )?);
        }
        return Ok(targets);
    }
    if let Some(lesson) = app.pack.lessons().iter().find(|lesson| lesson.id == id) {
        return Ok(track(&lesson.target)
            .map(|track| whole_target(id, lesson.revision, track))
            .into_iter()
            .collect());
    }
    let imported: Option<(String, u32)> = db
        .query_row(
            "SELECT target, revision FROM imported_article_revisions
             WHERE article = ?1 AND sentence_count > 0 ORDER BY revision DESC LIMIT 1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(Failure::storage)?;
    let Some((language, revision)) = imported else {
        return Ok(vec![]);
    };
    let Some(track) = track(&language) else {
        return Ok(vec![]);
    };
    let mut targets = portion_targets(&db, articles::CHECKPOINT_SCOPE, &id, revision, track)?;
    let whole_studied: bool = db.query_row(
        "SELECT EXISTS (SELECT 1 FROM checkpoints WHERE pack = ?1 AND track = ?2 AND lesson = ?3
         AND revision = ?4 AND json_extract(value, '$.sequence') > 0)",
        params![articles::CHECKPOINT_SCOPE, language, id, revision], |row| row.get(0),
    ).map_err(Failure::storage)?;
    if whole_studied || targets.is_empty() {
        targets.push(whole_target(id, revision, track));
    }
    Ok(targets)
}

fn portion_targets(
    db: &Connection,
    pack: &str,
    article: &str,
    revision: u32,
    track: &Track,
) -> Result<Vec<Target>> {
    let mut query = db.prepare(
        "SELECT portion, start, end FROM work_portions WHERE pack = ?1 AND work = ?2 AND revision = ?3 ORDER BY opened DESC",
    ).map_err(Failure::storage)?;
    query
        .query_map(params![pack, article, revision], |row| {
            Ok(Target {
                selection: Selection {
                    track_id: track.id.clone(),
                    lesson_id: row.get(0)?,
                    revision,
                },
                language: track.target.clone(),
                start: Some(row.get(1)?),
                end: Some(row.get(2)?),
            })
        })
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(Failure::storage)
}

fn whole_target(id: String, revision: u32, track: &Track) -> Target {
    Target {
        selection: Selection {
            track_id: track.id.clone(),
            lesson_id: id,
            revision,
        },
        language: track.target.clone(),
        start: None,
        end: None,
    }
}
