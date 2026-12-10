use rusqlite::{Connection, OptionalExtension, Transaction, TransactionBehavior, params};

use super::generation;
use crate::{Failure, Result, personal::occurrence_index};

const PER_ARTICLE: i64 = 8 * 1024 * 1024;
const PER_LIBRARY: i64 = 128 * 1024 * 1024;
const DETAIL_AGE: i64 = 180 * 24 * 60 * 60;
const DAY: i64 = 24 * 60 * 60;
const ACCESS_INTERVAL: i64 = 60 * 60;
const INDEX_ITEM_ALLOWANCE: i64 = 48;

const NEW_ARTICLE: &str = "CASE instr(new.lesson, '--') WHEN 0 THEN new.lesson
    ELSE substr(new.lesson, 1, instr(new.lesson, '--') - 1) END";
const OLD_ARTICLE: &str = "CASE instr(old.lesson, '--') WHEN 0 THEN old.lesson
    ELSE substr(old.lesson, 1, instr(old.lesson, '--') - 1) END";
const ARTICLE: &str = "CASE instr(a.lesson, '--') WHEN 0 THEN a.lesson
    ELSE substr(a.lesson, 1, instr(a.lesson, '--') - 1) END";

fn record_cost(row: &str) -> String {
    format!(
        "length(CAST({row}.value AS BLOB)) + length({row}.fingerprint) + length({row}.lesson)
         + length({row}.kind) + length({row}.language) + 32"
    )
}

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    let tx =
        Transaction::new_unchecked(db, TransactionBehavior::Immediate).map_err(Failure::storage)?;
    let initialized = tx
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name = 'analysis_cache_usage')",
            [],
            |row| row.get::<_, bool>(0),
        )
        .map_err(Failure::storage)?;
    if !initialized {
        let index = occurrence_index::ESTIMATED_BYTES;
        let new_source = occurrence_index::NEW_SOURCE_BYTES;
        let old_source = occurrence_index::OLD_SOURCE_BYTES;
        let observation = occurrence_index::OBSERVATION_BYTES + INDEX_ITEM_ALLOWANCE;
        let existing_record = record_cost("a");
        let new_record = record_cost("new");
        let old_record = record_cost("old");
        tx.execute_batch(&format!(
            "CREATE TABLE analysis_cache_usage (
                article TEXT PRIMARY KEY,
                generated INTEGER NOT NULL DEFAULT 0,
                indexed INTEGER NOT NULL DEFAULT 0,
                last_used INTEGER NOT NULL DEFAULT 0,
                index_reclaimed INTEGER NOT NULL DEFAULT 0
             );
             INSERT INTO analysis_cache_usage (article, generated, indexed, last_used)
              SELECT article, SUM(generated), SUM(indexed), unixepoch() FROM (
                SELECT ({ARTICLE}) AS article, ({existing_record}) AS generated, 0 AS indexed
                    FROM article_analysis a
                UNION ALL SELECT article, 0, bytes FROM ({index})
                UNION ALL SELECT s.article, 0, COUNT(*) * {INDEX_ITEM_ALLOWANCE} FROM occurrences o
                    JOIN occurrence_sources s ON s.source_id = o.source_id GROUP BY s.article
              ) GROUP BY article;
             CREATE TABLE analysis_cache_aging (singleton INTEGER PRIMARY KEY, last_sweep INTEGER NOT NULL);
             INSERT INTO analysis_cache_aging VALUES (1, 0);

             CREATE TRIGGER cache_insert_analysis AFTER INSERT ON article_analysis BEGIN
                INSERT INTO analysis_cache_usage(article, generated, last_used)
                 VALUES ({NEW_ARTICLE}, ({new_record}), unixepoch())
                 ON CONFLICT(article) DO UPDATE SET generated = generated + excluded.generated,
                    last_used = max(last_used, excluded.last_used);
             END;
             CREATE TRIGGER cache_update_analysis AFTER UPDATE OF value ON article_analysis BEGIN
                UPDATE analysis_cache_usage SET generated = generated
                    + length(CAST(new.value AS BLOB)) - length(CAST(old.value AS BLOB)),
                    last_used = max(last_used, unixepoch()) WHERE article = ({NEW_ARTICLE});
             END;
             CREATE TRIGGER cache_delete_analysis AFTER DELETE ON article_analysis BEGIN
                UPDATE analysis_cache_usage SET generated = generated - ({old_record})
                    WHERE article = ({OLD_ARTICLE});
             END;
             CREATE TRIGGER cache_insert_source AFTER INSERT ON occurrence_sources BEGIN
                INSERT INTO analysis_cache_usage(article, indexed, last_used)
                 VALUES (new.article, {new_source}, unixepoch())
                 ON CONFLICT(article) DO UPDATE SET indexed = indexed + excluded.indexed,
                    last_used = max(last_used, excluded.last_used);
             END;
             CREATE TRIGGER cache_delete_source BEFORE DELETE ON occurrence_sources BEGIN
                UPDATE analysis_cache_usage SET indexed = indexed - ({old_source}) -
                    (SELECT COUNT(*) * {observation} FROM occurrences WHERE source_id = old.source_id)
                    WHERE article = old.article;
             END;
             CREATE TRIGGER cache_insert_observation AFTER INSERT ON occurrences BEGIN
                UPDATE analysis_cache_usage SET indexed = indexed + {observation}
                    WHERE article = (SELECT article FROM occurrence_sources WHERE source_id = new.source_id);
             END;"
        )).map_err(Failure::storage)?;
    }
    tx.commit().map_err(Failure::storage)
}

pub(crate) fn prepare_backup(db: &Connection) -> Result<()> {
    db.execute_batch(
        "DROP TRIGGER IF EXISTS cache_insert_analysis;
         DROP TRIGGER IF EXISTS cache_update_analysis;
         DROP TRIGGER IF EXISTS cache_delete_analysis;
         DROP TRIGGER IF EXISTS cache_insert_source;
         DROP TRIGGER IF EXISTS cache_delete_source;
         DROP TRIGGER IF EXISTS cache_insert_observation;",
    )
    .map_err(Failure::storage)
}

pub(crate) fn touch(db: &Connection, article: &str) -> Result<()> {
    let stale: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM analysis_cache_usage
          WHERE article = ?1 AND last_used <= unixepoch() - ?2)",
            params![article, ACCESS_INTERVAL],
            |row| row.get(0),
        )
        .map_err(Failure::storage)?;
    if stale {
        db.execute(
            "UPDATE analysis_cache_usage SET last_used = max(last_used, unixepoch()) WHERE article = ?1",
            [article],
        ).map_err(Failure::storage)?;
    }
    Ok(())
}

pub(crate) fn open(db: &mut Connection) -> Result<()> {
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    enforce(&tx, None, None)?;
    tx.commit().map_err(Failure::storage)
}

pub(crate) fn enforce(
    tx: &Transaction<'_>,
    article: Option<&str>,
    keep_key: Option<&str>,
) -> Result<()> {
    let now = tx
        .query_row("SELECT unixepoch()", [], |row| row.get(0))
        .map_err(Failure::storage)?;
    apply_limits(tx, article, keep_key, now, PER_ARTICLE, PER_LIBRARY)
}

fn apply_limits(
    db: &Connection,
    article: Option<&str>,
    keep_key: Option<&str>,
    now: i64,
    per_article: i64,
    per_library: i64,
) -> Result<()> {
    let mut changed = expire_detail(db, now, keep_key)?;
    let mut evicted = Vec::new();
    let over_budget = {
        let mut stmt = db
            .prepare(
                "SELECT article, generated + indexed - ?2 FROM analysis_cache_usage
             WHERE (?1 IS NULL OR article = ?1) AND generated + indexed > ?2",
            )
            .map_err(Failure::storage)?;
        stmt.query_map(params![article, per_article], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
        })
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Failure::storage)?
    };
    for (scope, excess) in over_budget {
        changed |= reclaim(db, Some(&scope), keep_key, excess, &mut evicted)?;
    }
    let excess: i64 = db
        .query_row(
            "SELECT coalesce(SUM(generated + indexed), 0) - ?1 FROM analysis_cache_usage",
            [per_library],
            |row| row.get(0),
        )
        .map_err(Failure::storage)?;
    if excess > 0 {
        changed |= reclaim(db, None, keep_key, excess, &mut evicted)?;
    }
    if !changed {
        return Ok(());
    }
    let (_, current) = generation(db)?;
    let next = current
        .checked_add(1)
        .ok_or_else(|| Failure::storage("cache generation exhausted"))?;
    if !evicted.is_empty() {
        occurrence_index::remove_unused_items(db)?;
        for article in evicted {
            db.execute(
                "INSERT INTO analysis_cache_epoch VALUES (?1, ?2)
                 ON CONFLICT(article) DO UPDATE SET generation = excluded.generation",
                params![article, next],
            )
            .map_err(Failure::storage)?;
        }
    }
    db.execute(
        "DELETE FROM analysis_cache_usage WHERE generated = 0 AND indexed = 0 AND index_reclaimed = 0",
        [],
    ).map_err(Failure::storage)?;
    db.execute(
        "UPDATE analysis_cleanup_state SET generation = ?1 WHERE singleton = 1",
        [next],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

fn expire_detail(db: &Connection, now: i64, keep_key: Option<&str>) -> Result<bool> {
    let last: i64 = db
        .query_row(
            "SELECT last_sweep FROM analysis_cache_aging WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .map_err(Failure::storage)?;
    if last > now - DAY && last <= now {
        return Ok(false);
    }
    db.execute(
        "UPDATE analysis_cache_aging SET last_sweep = ?1 WHERE singleton = 1",
        [now],
    )
    .map_err(Failure::storage)?;
    let deleted = db
        .execute(
            &format!(
            "DELETE FROM article_analysis AS a WHERE a.kind <> 'summary' AND a.fingerprint IS NOT ?1
             AND ({ARTICLE}) IN (SELECT article FROM analysis_cache_usage WHERE last_used <= ?2)"
        ),
            params![keep_key, now - DETAIL_AGE],
        )
        .map_err(Failure::storage)?;
    Ok(deleted > 0)
}

fn total(db: &Connection, article: Option<&str>) -> Result<i64> {
    match article {
        Some(article) => db
            .query_row(
                "SELECT generated + indexed FROM analysis_cache_usage WHERE article = ?1",
                [article],
                |row| row.get(0),
            )
            .optional()
            .map(|size| size.unwrap_or(0)),
        None => db.query_row(
            "SELECT coalesce(SUM(generated + indexed), 0) FROM analysis_cache_usage",
            [],
            |row| row.get(0),
        ),
    }
    .map_err(Failure::storage)
}

fn discard_generated(
    db: &Connection,
    article: Option<&str>,
    keep_key: Option<&str>,
    excess: i64,
    summaries: bool,
) -> Result<usize> {
    let bytes = record_cost("a");
    db.execute(
        &format!(
            "DELETE FROM article_analysis WHERE rowid IN (
                SELECT record FROM (
                    SELECT a.rowid AS record, ({bytes}) AS bytes,
                        SUM(({bytes})) OVER (ORDER BY
                            CASE a.kind
                                WHEN 'grammar_suggestions' THEN 0 WHEN 'summary_chunk' THEN 0
                                ELSE 1 END, usage.last_used, a.rowid) AS running
                    FROM article_analysis a JOIN analysis_cache_usage usage ON usage.article = ({ARTICLE})
                    WHERE (?1 IS NULL OR usage.article = ?1) AND a.fingerprint IS NOT ?2
                    AND (a.kind = 'summary') = ?4
                ) WHERE running - bytes < ?3
             )"
        ),
        params![article, keep_key, excess, summaries],
    ).map_err(Failure::storage)
}

fn reclaim(
    db: &Connection,
    article: Option<&str>,
    keep_key: Option<&str>,
    excess: i64,
    evicted: &mut Vec<String>,
) -> Result<bool> {
    let target = total(db, article)? - excess;
    let deleted = discard_generated(db, article, keep_key, excess, false)?;
    let left = total(db, article)? - target;
    if left <= 0 {
        return Ok(deleted > 0);
    }
    let old_sources = {
        let mut stmt = db
            .prepare(
                "SELECT article FROM (
                SELECT article, indexed,
                    SUM(indexed) OVER (ORDER BY last_used, article) AS running
                FROM analysis_cache_usage WHERE indexed > 0 AND (?1 IS NULL OR article = ?1)
             ) WHERE running - indexed < ?2",
            )
            .map_err(Failure::storage)?;
        stmt.query_map(params![article, left], |row| row.get::<_, String>(0))
            .map_err(Failure::storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Failure::storage)?
    };
    let changed = deleted > 0 || !old_sources.is_empty();
    for scope in old_sources {
        db.execute(
            "DELETE FROM occurrence_sources WHERE article = ?1",
            [&scope],
        )
        .map_err(Failure::storage)?;
        db.execute(
            "UPDATE analysis_cache_usage SET index_reclaimed = 1 WHERE article = ?1",
            [&scope],
        )
        .map_err(Failure::storage)?;
        evicted.push(scope);
    }
    let left = total(db, article)? - target;
    let summaries = if left > 0 {
        discard_generated(db, article, keep_key, left, true)?
    } else {
        0
    };
    Ok(changed || summaries > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn profile() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        crate::initialize_user_tables(&db).unwrap();
        db.execute("UPDATE analysis_cache_aging SET last_sweep = ?1", [NOW])
            .unwrap();
        db
    }

    fn output(db: &Connection, key: &str, lesson: &str, kind: &str, value: &str) {
        db.execute(
            "INSERT INTO article_analysis VALUES (?1, ?2, ?3, 'en', ?4)",
            params![key, lesson, kind, value],
        )
        .unwrap();
    }

    fn keys(db: &Connection) -> Vec<String> {
        db.prepare("SELECT fingerprint FROM article_analysis ORDER BY fingerprint")
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<rusqlite::Result<Vec<_>>>()
            .unwrap()
    }

    #[test]
    fn compacts_small_projections_then_old_detail_under_both_limits() {
        let db = profile();
        output(&db, "summary", "old", "summary", "old");
        let old_summary = total(&db, Some("old")).unwrap();
        output(&db, "old-detail", "old--0-2", "contextual_cards", "oooo");
        output(&db, "new-detail", "new", "contextual_cards", "nnnn");
        output(&db, "fresh", "new--0-1", "grammar_suggestions", "\u{00e9}");
        let new_limit = total(&db, Some("new")).unwrap();
        output(&db, "comparison", "new", "grammar_suggestions", "xxxx");
        db.execute(
            "UPDATE analysis_cache_usage SET last_used = CASE article WHEN 'old' THEN 1 ELSE 2 END",
            [],
        )
        .unwrap();

        let tx = db.unchecked_transaction().unwrap();
        apply_limits(
            &tx,
            None,
            Some("fresh"),
            NOW,
            new_limit,
            new_limit + old_summary,
        )
        .unwrap();
        assert_eq!(keys(&tx), ["fresh", "new-detail", "summary"]);
        assert_eq!(total(&tx, Some("new")).unwrap(), new_limit);
        assert_eq!(total(&tx, Some("old")).unwrap(), old_summary);
        assert_eq!(generation(&tx).unwrap().1, 1);
        tx.rollback().unwrap();
        assert_eq!(keys(&db).len(), 5);
        assert_eq!(generation(&db).unwrap().1, 0);
    }

    #[test]
    fn index_reclaim_preserves_recent_index_and_study_data() {
        let db = profile();
        for (id, article, last_used) in [(1, "older", 100), (2, "recent", 200)] {
            db.execute(
                "INSERT INTO occurrence_sources VALUES (?1, 'pack', 1, 1, ?2, ?2, 1, 'track', 'word', 'parse')",
                params![id, article],
            ).unwrap();
            db.execute(
                "INSERT INTO occurrence_items(item_id, stable_id) VALUES (?1, ?2)",
                params![id, article],
            )
            .unwrap();
            db.execute(
                "INSERT INTO occurrences VALUES (?1, ?1, 0, 0, 1, -1, 1)",
                [id],
            )
            .unwrap();
            db.execute(
                "INSERT INTO checkpoints VALUES ('pack', 'en', ?1, 1, '{}')",
                [article],
            )
            .unwrap();
            db.execute(
                "UPDATE analysis_cache_usage SET last_used = ?1 WHERE article = ?2",
                params![last_used, article],
            )
            .unwrap();
        }
        let older = total(&db, Some("older")).unwrap();
        let recent = total(&db, Some("recent")).unwrap();
        let tx = db.unchecked_transaction().unwrap();
        apply_limits(&tx, None, None, NOW, older + recent, recent).unwrap();
        assert_eq!(total(&tx, Some("older")).unwrap(), 0);
        assert_eq!(total(&tx, Some("recent")).unwrap(), recent);
        let retained: (i64, i64, i64, i64) = tx
            .query_row(
                "SELECT (SELECT COUNT(*) FROM occurrence_items),
                (SELECT COUNT(*) FROM checkpoints),
                (SELECT COUNT(*) FROM analysis_cache_policy),
                (SELECT index_reclaimed FROM analysis_cache_usage WHERE article = 'older')",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap();
        assert_eq!(retained, (1, 2, 0, 1));
        assert_eq!(super::super::epoch(&tx, "older").unwrap().cleanup, 1);
        assert_eq!(super::super::epoch(&tx, "recent").unwrap().cleanup, 0);
        assert!(super::super::automatic(&tx, "older").unwrap());
        tx.commit().unwrap();
    }

    #[test]
    fn ages_unused_detail_and_keeps_recently_read_outputs() {
        let db = profile();
        output(&db, "summary", "old", "summary", "summary");
        let summary_bytes = total(&db, Some("old")).unwrap();
        output(&db, "translation", "old", "sentence_translation", "detail");
        output(&db, "read", "read", "sentence_translation", "recent");
        let recent_bytes = total(&db, Some("read")).unwrap();
        let now = db
            .query_row("SELECT unixepoch()", [], |row| row.get::<_, i64>(0))
            .unwrap();
        db.execute("UPDATE analysis_cache_usage SET last_used = 1", [])
            .unwrap();
        touch(&db, "read").unwrap();
        db.execute("UPDATE analysis_cache_aging SET last_sweep = 0", [])
            .unwrap();
        let tx = db.unchecked_transaction().unwrap();
        apply_limits(&tx, None, None, now, 1000, 1000).unwrap();
        assert_eq!(keys(&tx), ["read", "summary"]);
        assert_eq!(total(&tx, None).unwrap(), summary_bytes + recent_bytes);
        tx.commit().unwrap();
    }

    #[test]
    fn existing_cache_bytes_are_indexed_then_follow_updates_and_deletes() {
        let db = profile();
        prepare_backup(&db).unwrap();
        db.execute_batch("DROP TABLE analysis_cache_usage; DROP TABLE analysis_cache_aging;")
            .unwrap();
        output(&db, "legacy", "first--1-2", "summary", "\u{00e9}");
        initialize(&db).unwrap();
        initialize(&db).unwrap();
        let metadata =
            ("legacy".len() + "first--1-2".len() + "summary".len() + "en".len()) as i64 + 32;
        assert_eq!(total(&db, Some("first")).unwrap(), metadata + 2);
        db.execute("UPDATE article_analysis SET value = 'longer'", [])
            .unwrap();
        assert_eq!(total(&db, Some("first")).unwrap(), metadata + 6);
        db.execute("DELETE FROM article_analysis", []).unwrap();
        assert_eq!(total(&db, Some("first")).unwrap(), 0);
    }
}
