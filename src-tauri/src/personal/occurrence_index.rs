use rusqlite::{Connection, OptionalExtension, params};

use super::{Kind, Selection, SenseRef};
use crate::{Failure, Result, analysis_cache};

pub(super) const FORMAT: u32 = 1;

pub(crate) const OBSERVATION_BYTES: i64 = 24;
pub(crate) const NEW_SOURCE_BYTES: &str =
    "length(new.pack) + length(new.lesson) + length(new.track) + length(new.parse) + 32";
pub(crate) const OLD_SOURCE_BYTES: &str =
    "length(old.pack) + length(old.lesson) + length(old.track) + length(old.parse) + 32";
pub(crate) const ESTIMATED_BYTES: &str = "SELECT article, SUM(bytes) AS bytes FROM (
    SELECT article, length(pack) + length(lesson) + length(track) + length(parse) + 32 AS bytes
    FROM occurrence_sources
    UNION ALL
    SELECT s.article, count(*) * 24 AS bytes FROM occurrences o
    JOIN occurrence_sources s ON s.source_id = o.source_id GROUP BY s.article
) GROUP BY article";

pub(super) struct Source<'a> {
    pub pack: (&'a str, u32),
    pub format: u32,
    pub selection: &'a Selection,
    pub kind: Kind,
    pub article: &'a str,
}

pub(super) enum State {
    Ready(i64),
    Unbuilt(analysis_cache::Epoch),
    Cleared,
    Disabled,
}

pub(super) struct Observation {
    pub sentence: usize,
    pub start: usize,
    pub end: usize,
    pub point: Option<usize>,
    pub confirmed: bool,
}

pub(super) struct Item {
    pub id: String,
    pub sense: Option<SenseRef>,
    pub observations: Vec<Observation>,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS knowledge_review_preferences (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            enabled INTEGER NOT NULL CHECK (enabled IN (0, 1))
        );
        CREATE TABLE IF NOT EXISTS occurrence_sources (
            source_id INTEGER PRIMARY KEY,
            pack TEXT NOT NULL, pack_revision INTEGER NOT NULL, format INTEGER NOT NULL,
            article TEXT NOT NULL, lesson TEXT NOT NULL, revision INTEGER NOT NULL,
            track TEXT NOT NULL, kind TEXT NOT NULL, parse TEXT NOT NULL,
            UNIQUE (pack, pack_revision, format, lesson, revision, track, kind)
        );
        CREATE INDEX IF NOT EXISTS occurrence_sources_article ON occurrence_sources (article);
        CREATE TABLE IF NOT EXISTS occurrence_items (
            item_id INTEGER PRIMARY KEY, stable_id TEXT NOT NULL UNIQUE,
            dictionary_source TEXT, dictionary_entry TEXT
        );
        CREATE TABLE IF NOT EXISTS occurrences (
            source_id INTEGER NOT NULL REFERENCES occurrence_sources(source_id) ON DELETE CASCADE,
            item_id INTEGER NOT NULL REFERENCES occurrence_items(item_id),
            sentence INTEGER NOT NULL, start_unit INTEGER NOT NULL, end_unit INTEGER NOT NULL,
            point INTEGER NOT NULL, confirmed INTEGER NOT NULL,
            PRIMARY KEY (source_id, item_id, sentence, start_unit, end_unit, point)
        ) WITHOUT ROWID;
        CREATE INDEX IF NOT EXISTS occurrences_item ON occurrences (item_id, source_id);",
    )
    .map_err(Failure::storage)
}

pub(crate) fn enabled(db: &Connection) -> Result<bool> {
    Ok(db
        .query_row(
            "SELECT enabled FROM knowledge_review_preferences WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::storage)?
        .unwrap_or(true))
}

pub(crate) fn set_enabled(db: &Connection, enabled: bool) -> Result<bool> {
    db.execute(
        "INSERT INTO knowledge_review_preferences (singleton, enabled) VALUES (1, ?1)
         ON CONFLICT(singleton) DO UPDATE SET enabled = excluded.enabled",
        [enabled],
    )
    .map_err(Failure::storage)?;
    Ok(enabled)
}

impl Source<'_> {
    pub(super) fn read(&self, db: &Connection, explicit: bool) -> Result<State> {
        if !enabled(db)? {
            return Ok(State::Disabled);
        }
        let key = self.selection;
        let existing: Option<i64> = db
            .query_row(
                "SELECT source_id FROM occurrence_sources
             WHERE pack = ?1 AND pack_revision = ?2 AND format = ?3
             AND lesson = ?4 AND revision = ?5 AND track = ?6 AND kind = ?7",
                params![
                    self.pack.0,
                    self.pack.1,
                    self.format,
                    key.lesson_id,
                    key.revision,
                    key.track_id,
                    self.kind.key()
                ],
                |row| row.get(0),
            )
            .optional()
            .map_err(Failure::storage)?;
        if let Some(source) = existing {
            return Ok(State::Ready(source));
        }
        if !explicit && cleared(db, self.article)? {
            return Ok(State::Cleared);
        }
        Ok(State::Unbuilt(analysis_cache::epoch(db, self.article)?))
    }

    pub(super) fn install(
        &self,
        db: &Connection,
        parse: &str,
        epoch: analysis_cache::Epoch,
        explicit: bool,
        items: Vec<Item>,
    ) -> Result<Option<i64>> {
        match self.read(db, explicit)? {
            State::Ready(source) => return Ok(Some(source)),
            State::Cleared | State::Disabled => return Ok(None),
            State::Unbuilt(current) if current != epoch => return Ok(None),
            State::Unbuilt(_) => {}
        }
        let key = self.selection;
        let source = db.query_row(
            "INSERT INTO occurrence_sources(pack, pack_revision, format, article, lesson, revision, track, kind, parse)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) RETURNING source_id",
            params![self.pack.0, self.pack.1, self.format, self.article, key.lesson_id,
                key.revision, key.track_id, self.kind.key(), parse],
            |row| row.get::<_, i64>(0),
        ).map_err(Failure::storage)?;
        let mut get_item = db
            .prepare_cached("SELECT item_id FROM occurrence_items WHERE stable_id = ?1")
            .map_err(Failure::storage)?;
        let mut insert_item = db.prepare_cached(
            "INSERT INTO occurrence_items(stable_id, dictionary_source, dictionary_entry) VALUES (?1, ?2, ?3) RETURNING item_id",
        ).map_err(Failure::storage)?;
        let mut insert = db
            .prepare_cached("INSERT OR IGNORE INTO occurrences VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
            .map_err(Failure::storage)?;
        for item in items {
            let id = get_item
                .query_row([&item.id], |row| row.get::<_, i64>(0))
                .optional()
                .map_err(Failure::storage)?;
            let id = match id {
                Some(id) => id,
                None => insert_item
                    .query_row(
                        params![
                            item.id,
                            item.sense.as_ref().map(|sense| sense.source.as_str()),
                            item.sense.as_ref().map(|sense| sense.entry.as_str())
                        ],
                        |row| row.get(0),
                    )
                    .map_err(Failure::storage)?,
            };
            for occurrence in item.observations {
                insert
                    .execute(params![
                        source,
                        id,
                        occurrence.sentence,
                        occurrence.start,
                        occurrence.end,
                        occurrence.point.map_or(-1, |point| point as i64),
                        occurrence.confirmed
                    ])
                    .map_err(Failure::storage)?;
            }
        }
        Ok(Some(source))
    }
}

pub(super) fn cleared(db: &Connection, article: &str) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM analysis_cache_policy WHERE article = ?1 AND retention = 'clear')
         OR EXISTS(SELECT 1 FROM analysis_cache_usage WHERE article = ?1 AND index_reclaimed = 1)",
        [article],
        |row| row.get(0),
    ).map_err(Failure::storage)
}

pub(super) fn read_item(
    db: &Connection,
    source: i64,
    stable_id: &str,
) -> Result<(Option<SenseRef>, Vec<Observation>)> {
    let item = db.query_row(
        "SELECT item_id, dictionary_source, dictionary_entry FROM occurrence_items WHERE stable_id = ?1",
        [stable_id], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Option<String>>(1)?, row.get::<_, Option<String>>(2)?)),
    ).optional().map_err(Failure::storage)?;
    let Some((id, dictionary_source, entry)) = item else {
        return Ok((None, Vec::new()));
    };
    let sense = dictionary_source
        .zip(entry)
        .map(|(source, entry)| SenseRef { source, entry });
    let mut statement = db
        .prepare_cached(
            "SELECT sentence, start_unit, end_unit, point, confirmed FROM occurrences
         WHERE source_id = ?1 AND item_id = ?2 ORDER BY sentence, start_unit, end_unit, point",
        )
        .map_err(Failure::storage)?;
    let observations = statement
        .query_map(params![source, id], |row| {
            Ok(Observation {
                sentence: row.get(0)?,
                start: row.get(1)?,
                end: row.get(2)?,
                point: usize::try_from(row.get::<_, i64>(3)?).ok(),
                confirmed: row.get(4)?,
            })
        })
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<_>>()
        .map_err(Failure::storage)?;
    Ok((sense, observations))
}

pub(crate) fn clear(db: &Connection, article: Option<&str>) -> Result<()> {
    if let Some(article) = article {
        db.execute(
            "DELETE FROM occurrence_sources WHERE article = ?1",
            [article],
        )
        .map_err(Failure::storage)?;
    } else {
        db.execute("DELETE FROM occurrence_sources", [])
            .map_err(Failure::storage)?;
    }
    remove_unused_items(db)
}

pub(crate) fn remove_unused_items(db: &Connection) -> Result<()> {
    db.execute("DELETE FROM occurrence_items WHERE NOT EXISTS(SELECT 1 FROM occurrences AS o WHERE o.item_id = occurrence_items.item_id)", [])
        .map_err(Failure::storage)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_generation_rejects_an_explicit_index_in_flight() {
        let db = Connection::open_in_memory().unwrap();
        crate::initialize_user_tables(&db).unwrap();
        let selection = Selection {
            track_id: "ja-en".into(),
            lesson_id: "sample".into(),
            revision: 1,
        };
        let source = Source {
            pack: ("starter", 1),
            format: FORMAT,
            selection: &selection,
            article: "sample",
            kind: Kind::Word,
        };
        let State::Unbuilt(epoch) = source.read(&db, true).unwrap() else {
            panic!("source starts unindexed");
        };
        db.execute(
            "INSERT INTO analysis_cache_policy VALUES ('sample', 'clear')",
            [],
        )
        .unwrap();
        db.execute("INSERT INTO analysis_cache_epoch VALUES ('sample', 1)", [])
            .unwrap();
        assert!(
            source
                .install(&db, "parse", epoch, true, Vec::new())
                .unwrap()
                .is_none()
        );
        assert!(matches!(source.read(&db, false).unwrap(), State::Cleared));
        let fresh = analysis_cache::epoch(&db, "sample").unwrap();
        let index = source
            .install(&db, "parse", fresh, true, Vec::new())
            .unwrap()
            .unwrap();
        assert!(matches!(source.read(&db, false).unwrap(), State::Ready(id) if id == index));
    }
}
