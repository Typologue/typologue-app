use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

use crate::{
    Failure, Result,
    pack::LessonView,
    practice::{Checkpoint, Selection, sessions},
};

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS study_activity (
            language TEXT NOT NULL, day TEXT NOT NULL, pack TEXT NOT NULL,
            lesson TEXT NOT NULL, revision INTEGER NOT NULL, completed INTEGER NOT NULL,
            PRIMARY KEY (language, day, pack, lesson, revision)
        );
        CREATE INDEX IF NOT EXISTS study_activity_completions
            ON study_activity (pack, lesson, revision, day DESC) WHERE completed = 1;
        CREATE TABLE IF NOT EXISTS practice_attempts (
            pack TEXT NOT NULL, track TEXT NOT NULL, lesson TEXT NOT NULL, revision INTEGER NOT NULL,
            sequence INTEGER NOT NULL, archived_at INTEGER NOT NULL, value TEXT NOT NULL,
            PRIMARY KEY (pack, track, lesson, revision, sequence)
        );",
    )
    .map_err(Failure::storage)
}

pub fn archive_attempt(
    db: &Connection,
    pack: &str,
    lesson: &LessonView<'_>,
    checkpoint: &Checkpoint,
    mut session: Option<sessions::Metadata>,
) -> Result<()> {
    if checkpoint.accepted == 0
        && checkpoint.errors == 0
        && checkpoint.skipped.is_empty()
        && !session
            .as_ref()
            .is_some_and(|session| session.begin_digest.is_some() || session.paused)
    {
        return Ok(());
    }
    if let Some(session) = &mut session {
        session.close()?;
    }
    let value = checkpoint.storage_json(None, session.as_ref())?;
    db.execute(
        "INSERT INTO practice_attempts (pack, track, lesson, revision, sequence, archived_at, value)
         VALUES (?1, ?2, ?3, ?4, ?5, unixepoch(), ?6)",
        params![pack, lesson.target, lesson.id, lesson.revision, checkpoint.sequence, value],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttemptsRequest {
    pub selection: Selection,
    pub before: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    sequence: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    archived_at: u64,
    accepted: usize,
    errors: usize,
    elapsed_ms: u64,
    complete: bool,
}

pub fn attempts(
    db: &Connection,
    pack: &str,
    lesson: &LessonView<'_>,
    before: Option<u64>,
) -> Result<Vec<Attempt>> {
    db.prepare(
        "SELECT sequence, archived_at, value FROM practice_attempts
         WHERE pack = ?1 AND track = ?2 AND lesson = ?3 AND revision = ?4
            AND (?5 IS NULL OR sequence < ?5)
            AND (json_extract(value, '$.accepted') > 0 OR json_extract(value, '$.errors') > 0
                 OR json_array_length(value, '$.skipped') > 0)
         ORDER BY sequence DESC LIMIT 20",
    )
    .map_err(Failure::storage)?
    .query_map(
        params![pack, lesson.target, lesson.id, lesson.revision, before],
        |row| {
            Ok((
                row.get::<_, u64>(0)?,
                row.get::<_, u64>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )
    .map_err(Failure::storage)?
    .map(|row| {
        let (sequence, archived_at, value) = row.map_err(Failure::storage)?;
        let checkpoint: Checkpoint = serde_json::from_str(&value).map_err(Failure::storage)?;
        Ok(Attempt {
            sequence,
            session_id: checkpoint.session_id,
            archived_at,
            accepted: checkpoint.accepted,
            errors: checkpoint.errors,
            elapsed_ms: checkpoint.elapsed_ms,
            complete: checkpoint.complete,
        })
    })
    .collect()
}

pub fn record(db: &Connection, pack: &str, lesson: &LessonView<'_>, completed: bool) -> Result<()> {
    db.execute(
        "INSERT INTO study_activity (language, day, pack, lesson, revision, completed)
         VALUES (?1, date('now'), ?2, ?3, ?4, ?5)
         ON CONFLICT DO UPDATE SET completed = max(completed, excluded.completed)
         WHERE excluded.completed > completed",
        params![lesson.target, pack, lesson.id, lesson.revision, completed],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Day {
    language: String,
    day: String,
    passages: usize,
    completed: usize,
}

pub fn week(db: &Connection) -> Result<Vec<Day>> {
    db.prepare(
        "SELECT language, day, count(*), sum(completed) FROM study_activity
         WHERE day BETWEEN date('now', '-6 days') AND date('now')
         GROUP BY language, day ORDER BY day DESC, language",
    )
    .map_err(Failure::storage)?
    .query_map([], |row| {
        Ok(Day {
            language: row.get(0)?,
            day: row.get(1)?,
            passages: row.get(2)?,
            completed: row.get(3)?,
        })
    })
    .map_err(Failure::storage)?
    .collect::<rusqlite::Result<_>>()
    .map_err(Failure::storage)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Completion {
    lesson_id: String,
    revision: u32,
    day: String,
}

pub fn completions(db: &Connection, pack: &str) -> Result<Vec<Completion>> {
    db.prepare(
        "SELECT lesson, revision, max(day) FROM study_activity
         WHERE completed = 1 AND pack IN (?1, '@local-articles')
         GROUP BY lesson, revision ORDER BY max(day) DESC, lesson",
    )
    .map_err(Failure::storage)?
    .query_map([pack], |row| {
        Ok(Completion {
            lesson_id: row.get(0)?,
            revision: row.get(1)?,
            day: row.get(2)?,
        })
    })
    .map_err(Failure::storage)?
    .collect::<rusqlite::Result<_>>()
    .map_err(Failure::storage)
}

pub fn validate_transfer(db: &Connection) -> Result<()> {
    let invalid: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM study_activity
             WHERE typeof(language) <> 'text' OR length(language) NOT BETWEEN 1 AND 32
                OR typeof(day) <> 'text' OR day IS NOT date(day, '+0 days')
                OR day NOT GLOB '[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]'
                OR typeof(pack) <> 'text' OR length(pack) NOT BETWEEN 1 AND 128
                OR typeof(lesson) <> 'text' OR length(lesson) NOT BETWEEN 1 AND 256
                OR typeof(revision) <> 'integer' OR revision NOT BETWEEN 1 AND 4294967295
                OR typeof(completed) <> 'integer' OR completed NOT IN (0, 1))",
            [],
            |row| row.get(0),
        )
        .map_err(Failure::invalid)?;
    if invalid {
        return Err(Failure::invalid("invalid practice activity in backup"));
    }
    Ok(())
}
