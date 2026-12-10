use std::time::{SystemTime, UNIX_EPOCH};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rusqlite::{Connection, Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{Checkpoint, InputProfile, Selection, StoredCheckpoint, mutation};
use crate::{Failure, Result, pack::Lesson, works::Range};

mod application;

const DEFAULT_LIMIT: usize = 20;
const MAX_LIMIT: usize = 50;
const MAX_CURSOR_BYTES: usize = 1024;
const SESSION_ROWS: &str = "
    SELECT pack, track, lesson, revision, value, 1 AS current, 0 AS archived_at
    FROM checkpoints
    UNION ALL
    SELECT pack, track, lesson, revision, value, 0 AS current, archived_at
    FROM practice_attempts
";

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Begin {
    pub selection: Selection,
    pub session_id: String,
    pub input_profile: InputProfile,
    pub parse_id: Option<String>,
    pub replace: Option<Replace>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Replace {
    pub session_id: String,
    pub expected_version: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Resume {
    pub session_id: String,
    pub track_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct List {
    article_id: Option<String>,
    status: Option<Status>,
    current: Option<bool>,
    language: Option<String>,
    limit: Option<usize>,
    cursor: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Status {
    InProgress,
    Paused,
    Completed,
    Abandoned,
}

impl Status {
    fn as_str(self) -> &'static str {
        match self {
            Self::InProgress => "inProgress",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Abandoned => "abandoned",
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Summary {
    id: String,
    selection: Selection,
    article_id: String,
    revision: u32,
    parse_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    portion_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<Range>,
    plan_id: String,
    status: Status,
    pub(crate) current: bool,
    sequence: u64,
    accepted: usize,
    errors: usize,
    elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    created_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archived_at: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Page {
    sessions: Vec<Summary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Metadata {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) begin_digest: Option<String>,
    track_id: String,
    article_id: String,
    pub(crate) parse_id: String,
    pub(crate) plan_id: String,
    created_at: u64,
    updated_at: u64,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) paused: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    ended_at: Option<u64>,
}

struct SessionRow {
    pack: String,
    target: String,
    lesson_id: String,
    revision: u32,
    stored: StoredCheckpoint,
    current: bool,
    archived_at: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    updated_at: u64,
    id: String,
    article_id: Option<String>,
    status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    current: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    language: Option<String>,
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS checkpoints_session_id
            ON checkpoints(json_extract(value, '$.sessionId'))
            WHERE json_type(value, '$.sessionId') = 'text';
         CREATE INDEX IF NOT EXISTS practice_attempts_session_id
            ON practice_attempts(json_extract(value, '$.sessionId'))
            WHERE json_type(value, '$.sessionId') = 'text';",
    )
    .map_err(Failure::storage)
}

fn timestamp() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Failure::storage)?
        .as_millis()
        .try_into()
        .map_err(Failure::storage)
}

pub(crate) fn conflict() -> Failure {
    Failure::new(
        "version_conflict",
        true,
        "reopen study to load its current practice session",
    )
}

fn invalid_session() -> Failure {
    Failure::invalid("invalid practice session identifier or parameters")
}

impl Begin {
    fn digest(&self) -> Result<String> {
        if !mutation::valid_id(&self.session_id)
            || self
                .parse_id
                .as_ref()
                .is_some_and(|id| !mutation::valid_id(id))
            || self
                .replace
                .as_ref()
                .is_some_and(|replace| !mutation::valid_id(&replace.session_id))
        {
            return Err(invalid_session());
        }
        let payload = serde_json::to_vec(self).map_err(Failure::storage)?;
        Ok(format!("{:x}", Sha256::digest(payload)))
    }
}

impl Metadata {
    pub(crate) fn new(
        begin_digest: Option<String>,
        selection: &Selection,
        article_id: &str,
        parse_id: String,
        plan_id: String,
        checkpoint: &Checkpoint,
    ) -> Result<Self> {
        let now = timestamp()?;
        Ok(Self {
            begin_digest,
            track_id: selection.track_id.clone(),
            article_id: article_id.into(),
            parse_id,
            plan_id,
            created_at: now,
            updated_at: now,
            paused: false,
            ended_at: checkpoint.complete.then_some(now),
        })
    }

    pub(crate) fn progressed(&mut self, complete: bool, paused: bool) -> Result<()> {
        let now = timestamp()?.max(self.updated_at);
        self.updated_at = now;
        self.paused = paused;
        if complete {
            self.ended_at.get_or_insert(now);
        }
        Ok(())
    }

    pub(crate) fn close(&mut self) -> Result<()> {
        if self.ended_at.is_none() {
            self.progressed(true, false)?;
        }
        Ok(())
    }

    pub(crate) fn repin(&mut self, plan_id: String, complete: bool) -> Result<()> {
        self.plan_id = plan_id;
        self.ended_at = None;
        self.progressed(complete, false)
    }

    pub(crate) fn matches_plan(&self, plan_id: &str) -> bool {
        self.plan_id == plan_id
    }

    pub(crate) fn valid_for(&self, checkpoint: &Checkpoint) -> bool {
        fn digest(value: &str) -> bool {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        }
        checkpoint.session_id.is_some()
            && self.begin_digest.as_deref().is_none_or(digest)
            && mutation::valid_id(&self.track_id)
            && mutation::valid_id(&self.article_id)
            && digest(&self.parse_id)
            && digest(&self.plan_id)
            && 0 < self.created_at
            && self.created_at <= self.updated_at
            && self.updated_at <= i64::MAX as u64
            && self
                .ended_at
                .is_none_or(|ended| (self.created_at..=self.updated_at).contains(&ended))
            && (!checkpoint.complete || self.ended_at.is_some())
            && (!self.paused || self.ended_at.is_none() && checkpoint.sequence > 0)
    }

    pub(crate) fn valid_scope(
        &self,
        target: &str,
        lesson_id: &str,
        archived: bool,
        complete: bool,
    ) -> bool {
        self.track_id.starts_with(&format!("{target}-"))
            && (self.article_id == lesson_id
                || lesson_id
                    .strip_prefix(&self.article_id)
                    .is_some_and(|suffix| suffix.starts_with("--")))
            && self.ended_at.is_some() == (archived || complete)
    }

    pub(crate) fn summary(
        &self,
        selection: Selection,
        checkpoint: &Checkpoint,
        current: bool,
    ) -> Summary {
        Summary {
            id: checkpoint
                .session_id
                .clone()
                .expect("session metadata requires an ID"),
            article_id: self.article_id.clone(),
            portion_id: (self.article_id != selection.lesson_id)
                .then(|| selection.lesson_id.clone()),
            title: None,
            range: None,
            revision: selection.revision,
            selection,
            parse_id: self.parse_id.clone(),
            plan_id: self.plan_id.clone(),
            status: status(checkpoint, current, Some(self)),
            current,
            sequence: checkpoint.sequence,
            accepted: checkpoint.accepted,
            errors: checkpoint.errors,
            elapsed_ms: checkpoint.elapsed_ms,
            created_at: Some(self.created_at),
            updated_at: Some(self.updated_at),
            ended_at: self.ended_at,
            archived_at: None,
        }
    }
}

pub(crate) use application::article_id;

pub(crate) fn status(
    checkpoint: &Checkpoint,
    current: bool,
    metadata: Option<&Metadata>,
) -> Status {
    if checkpoint.complete {
        Status::Completed
    } else if !current {
        Status::Abandoned
    } else if metadata.is_some_and(|meta| meta.paused) {
        Status::Paused
    } else {
        Status::InProgress
    }
}

impl SessionRow {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        let value: String = row.get(4)?;
        let stored = serde_json::from_str::<StoredCheckpoint>(&value).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                Box::new(error),
            )
        })?;
        Ok(Self {
            pack: row.get(0)?,
            target: row.get(1)?,
            lesson_id: row.get(2)?,
            revision: row.get(3)?,
            stored,
            current: row.get(5)?,
            archived_at: row.get(6)?,
        })
    }

    fn validate(&self) -> Result<()> {
        if !self.stored.valid_metadata()
            || !self
                .stored
                .valid_scope(&self.pack, &self.target, &self.lesson_id, self.revision)
            || self.stored.checkpoint.session_id.is_none()
            || self.stored.practice_session.as_ref().is_some_and(|meta| {
                !meta.valid_scope(
                    &self.target,
                    &self.lesson_id,
                    !self.current,
                    self.stored.checkpoint.complete,
                )
            })
        {
            return Err(Failure::storage("invalid practice session record"));
        }
        Ok(())
    }

    fn archive_timestamp(&self) -> Option<u64> {
        (!self.current).then(|| self.archived_at.saturating_mul(1000))
    }

    fn sort_time(&self, archives_only: bool) -> u64 {
        if !archives_only && let Some(meta) = &self.stored.practice_session {
            return meta.updated_at;
        }
        self.archive_timestamp().unwrap_or_default()
    }

    fn metadata_summary(&self, selection: Selection, meta: &Metadata) -> Summary {
        let mut summary = meta.summary(selection, &self.stored.checkpoint, self.current);
        summary.archived_at = self.archive_timestamp();
        summary
    }
}

fn find(db: &Connection, id: &str) -> Result<Option<SessionRow>> {
    let mut query = db
        .prepare(&format!(
            "SELECT * FROM ({SESSION_ROWS})
         WHERE json_type(value, '$.sessionId') = 'text' AND json_extract(value, '$.sessionId') = ?1
         LIMIT 2"
        ))
        .map_err(Failure::storage)?;
    let mut rows = query.query([id]).map_err(Failure::storage)?;
    let Some(row) = rows.next().map_err(Failure::storage)? else {
        return Ok(None);
    };
    let result = SessionRow::read(row).map_err(Failure::storage)?;
    if rows.next().map_err(Failure::storage)?.is_some() {
        return Err(Failure::storage("duplicate practice session identity"));
    }
    result.validate()?;
    Ok(Some(result))
}

fn recent(
    db: &Connection,
    bundled: &str,
    request: &List,
    limit: usize,
    cursor: Option<&Cursor>,
) -> Result<Vec<SessionRow>> {
    let mut query = db.prepare(&format!(
        "WITH stored AS ({SESSION_ROWS}), sessions AS (
            SELECT *, json_extract(value, '$.sessionId') AS id,
                CASE WHEN ?5 = 0 THEN archived_at * 1000
                     ELSE coalesce(json_extract(value, '$.practiceSession.updatedAt'), archived_at * 1000)
                     END AS sort_time,
                coalesce(json_extract(value, '$.practiceSession.articleId'),
                    CASE WHEN instr(lesson, '--') > 0 THEN substr(lesson, 1, instr(lesson, '--') - 1)
                         ELSE lesson END) AS article,
                CASE WHEN json_extract(value, '$.complete') = 1 THEN 'completed'
                     WHEN NOT current THEN 'abandoned'
                     WHEN json_extract(value, '$.practiceSession.paused') = 1 THEN 'paused'
                     ELSE 'inProgress' END AS status
            FROM stored
            WHERE pack IN (?1, ?2) AND json_type(value, '$.sessionId') = 'text'
        )
        SELECT pack, track, lesson, revision, value, current, archived_at FROM sessions
        WHERE (?3 IS NULL OR article = ?3) AND (?4 IS NULL OR status = ?4)
          AND (?5 IS NULL OR current = ?5)
          AND (?6 IS NULL OR track = ?6 OR substr(track, 1, length(?6) + 1) = (?6 || '-'))
          AND (?7 IS NULL OR (sort_time, id) < (?7, ?8))
        ORDER BY sort_time DESC, id DESC LIMIT ?9"
    )).map_err(Failure::storage)?;
    let entries = query
        .query_map(
            params![
                bundled,
                crate::articles::CHECKPOINT_SCOPE,
                request.article_id,
                request.status.map(Status::as_str),
                request.current,
                request.language,
                cursor.map(|cursor| cursor.updated_at),
                cursor.map(|cursor| cursor.id.as_str()),
                limit + 1
            ],
            SessionRow::read,
        )
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Failure::storage)?;
    for row in &entries {
        row.validate()?;
    }
    Ok(entries)
}

impl List {
    fn options(&self) -> Result<(usize, Option<Cursor>)> {
        let limit = self.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit)
            || self
                .article_id
                .as_ref()
                .is_some_and(|id| !mutation::valid_id(id))
        {
            return Err(Failure::invalid(
                "invalid practice session list filter or limit",
            ));
        }
        let cursor = self
            .cursor
            .as_ref()
            .map(|value| {
                let invalid = || Failure::invalid("invalid practice session cursor");
                if value.len() > MAX_CURSOR_BYTES {
                    return Err(invalid());
                }
                let bytes = URL_SAFE_NO_PAD.decode(value).map_err(|_| invalid())?;
                let cursor: Cursor = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
                if cursor.updated_at > i64::MAX as u64
                    || !mutation::valid_id(&cursor.id)
                    || cursor.article_id != self.article_id
                    || cursor.status != self.status
                    || cursor.current != self.current
                    || cursor.language != self.language
                {
                    return Err(invalid());
                }
                Ok(cursor)
            })
            .transpose()?;
        Ok((limit, cursor))
    }

    fn continuation(&self, last: &SessionRow) -> Result<String> {
        let bytes = serde_json::to_vec(&Cursor {
            updated_at: last.sort_time(self.current == Some(false)),
            id: last
                .stored
                .checkpoint
                .session_id
                .clone()
                .expect("validated session row"),
            article_id: self.article_id.clone(),
            status: self.status,
            current: self.current,
            language: self.language.clone(),
        })
        .map_err(Failure::storage)?;
        Ok(URL_SAFE_NO_PAD.encode(bytes))
    }
}

pub(crate) fn parse_id(
    pack: &str,
    lesson: &Lesson,
    provenance: Option<(&str, &str, &str)>,
) -> String {
    fn feed(hash: &mut Sha256, value: &str) {
        hash.update((value.len() as u64).to_le_bytes());
        hash.update(value.as_bytes());
    }
    let mut hash = Sha256::new();
    hash.update(b"typologue-practice-parse-v1");
    for text in [pack, &lesson.id, &lesson.target, &lesson.source] {
        feed(&mut hash, text);
    }
    hash.update(lesson.revision.to_le_bytes());
    if let Some((content, canonicalization, parser)) = provenance {
        hash.update([1]);
        for text in [content, canonicalization, parser] {
            feed(&mut hash, text);
        }
    } else {
        hash.update([0]);
    }
    hash.update((lesson.sentences.len() as u64).to_le_bytes());
    for sentence in &lesson.sentences {
        feed(&mut hash, &sentence.text);
        feed(&mut hash, sentence.speaker.as_deref().unwrap_or_default());
        hash.update([u8::from(sentence.paragraph_end)]);
        hash.update((sentence.units.len() as u64).to_le_bytes());
        for unit in &sentence.units {
            for text in [
                &unit.text,
                unit.reading.as_deref().unwrap_or_default(),
                unit.romaji.as_deref().unwrap_or_default(),
                unit.pronunciation.as_deref().unwrap_or_default(),
            ] {
                feed(&mut hash, text);
            }
            hash.update((unit.keys.len() as u64).to_le_bytes());
            for key in &unit.keys {
                feed(&mut hash, key);
            }
        }
    }
    format!("{:x}", hash.finalize())
}
