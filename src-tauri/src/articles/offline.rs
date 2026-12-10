use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{
    Article, CHECKPOINT_SCOPE, FeedAttribution, ImportRequest, ImportResult, Origin, PublicUrls,
    SourceText, fetch_page, is_local_id, result,
};
use crate::{Application, Failure, Result, analysis_cache, pack::LessonView, practice::Checkpoint};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyRequest {
    article_id: String,
    revision: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CopyStatus {
    available: bool,
    removable: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovedCopy {
    article_id: String,
    revision: u32,
    import_order: i64,
    target: String,
    title: String,
    author: String,
    source: String,
    source_url: String,
    source_urls: PublicUrls,
    feed: Option<FeedAttribution>,
}

pub(crate) fn unavailable() -> Failure {
    Failure::new(
        "article_offline_copy_removed",
        false,
        "article body is no longer stored locally",
    )
}

pub(crate) fn ensure_available(db: &Connection, id: &str, revision: u32) -> Result<()> {
    let available: Option<bool> = db.query_row(
        "SELECT sentence_count > 0 FROM imported_article_revisions WHERE article = ?1 AND revision = ?2",
        params![id, revision],
        |row| row.get(0),
    ).optional().map_err(Failure::storage)?;
    if available == Some(false) {
        return Err(unavailable());
    }
    Ok(())
}

fn current_copy(db: &Connection, request: &CopyRequest) -> Result<Article> {
    if !is_local_id(&request.article_id) || request.revision == 0 {
        return Err(Failure::invalid(
            "expected an imported article and exact revision",
        ));
    }
    let (revision, record): (u32, String) = db
        .query_row(
            "SELECT r.revision, r.record FROM imported_articles a JOIN imported_article_revisions r
         ON r.article = a.id AND r.revision = a.current_revision WHERE a.id = ?1",
            [&request.article_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(Failure::storage)?
        .ok_or_else(|| Failure::invalid("unknown imported article"))?;
    if revision != request.revision {
        return Err(Failure::new(
            "revision_changed",
            false,
            "article has a newer revision",
        ));
    }
    serde_json::from_str(&record).map_err(Failure::storage)
}

fn is_public(article: &Article) -> bool {
    matches!(article.origin, Origin::Url { .. } | Origin::Feed { .. })
}

// Both copy removal and the inventory use the revision row r and checkpoint scope ?1.
pub(crate) const RETAINED_REVISION: &str = "(EXISTS(SELECT 1 FROM checkpoints
            WHERE pack = ?1 AND lesson = r.article AND revision = r.revision AND (
                coalesce(json_extract(value, '$.sequence'), 0) <> 0
                OR json_extract(value, '$.sessionId') IS NOT NULL
                OR json_extract(value, '$.accepted') <> 0
                OR json_extract(value, '$.complete') <> 0
            ))
         OR EXISTS(SELECT 1 FROM practice_attempts WHERE pack = ?1 AND lesson = r.article AND revision = r.revision)
         OR EXISTS(SELECT 1 FROM study_activity WHERE pack = ?1 AND lesson = r.article AND revision = r.revision)
         OR EXISTS(SELECT 1 FROM work_portions WHERE pack = ?1 AND work = r.article AND revision = r.revision)
         OR EXISTS(SELECT 1 FROM personal_items, json_each(personal_items.value, '$.anchors') AS anchor
            WHERE (favorite = 1 OR json_array_length(personal_items.value, '$.notes') > 0)
            AND json_extract(anchor.value, '$.selection.lessonId') = r.article
            AND json_extract(anchor.value, '$.selection.revision') = r.revision))";

fn retained(db: &Connection, request: &CopyRequest) -> Result<bool> {
    db.query_row(
        &format!(
            "SELECT {RETAINED_REVISION}
            FROM imported_article_revisions AS r WHERE r.article = ?2 AND r.revision = ?3"
        ),
        params![CHECKPOINT_SCOPE, request.article_id, request.revision],
        |row| row.get(0),
    )
    .map_err(Failure::storage)
}

pub(crate) fn status(app: &Application, request: CopyRequest) -> Result<CopyStatus> {
    let db = app.storage()?;
    let article = current_copy(&db, &request)?;
    let available = article.removed_sentence_count.is_none();
    Ok(CopyStatus {
        available,
        removable: available && is_public(&article) && !retained(&db, &request)?,
    })
}

pub(crate) fn list(db: &Connection) -> Result<Vec<RemovedCopy>> {
    let mut stmt = db
        .prepare(
            "SELECT r.record, a.rowid FROM imported_articles a JOIN imported_article_revisions r
         ON a.id = r.article AND a.current_revision = r.revision
         WHERE r.sentence_count = 0 ORDER BY a.rowid DESC",
        )
        .map_err(Failure::storage)?;
    let mut rows = stmt.query([]).map_err(Failure::storage)?;
    let mut copies = Vec::new();
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let json: String = row.get(0).map_err(Failure::storage)?;
        let article: Article = serde_json::from_str(&json).map_err(Failure::storage)?;
        let source_urls = article
            .origin
            .public_urls()
            .ok_or_else(|| Failure::storage("removed article lacks public source"))?;
        copies.push(RemovedCopy {
            source_url: source_urls.resolved.clone(),
            source_urls,
            feed: article.feed_attribution().cloned(),
            article_id: article.article_id,
            revision: article.revision,
            import_order: row.get(1).map_err(Failure::storage)?,
            target: article.lesson.target,
            title: article.lesson.title,
            author: article.lesson.author,
            source: article.lesson.source,
        });
    }
    Ok(copies)
}

pub(crate) fn remove(app: &Application, request: CopyRequest) -> Result<bool> {
    let _profile = app.profile_access.write().map_err(Failure::storage)?;
    let mut db = app.storage()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    let mut article = current_copy(&tx, &request)?;
    if article.removed_sentence_count.is_some() {
        return Ok(false);
    }
    if !is_public(&article) || retained(&tx, &request)? {
        return Err(Failure::new(
            "article_copy_retained",
            false,
            "the offline article is required by local study data",
        ));
    }
    if let Origin::Feed { feed, .. } = &article.origin {
        tx.execute(
            "DELETE FROM feed_previews WHERE source = ?1 AND item = ?2",
            params![feed.source_id, feed.item_id],
        )
        .map_err(Failure::storage)?;
    }
    article.removed_sentence_count = Some(article.lesson.sentences.len());
    article.lesson.sentences.clear();
    article.body.clear();
    article.blocks.clear();
    article.source_ruby.clear();
    let record = serde_json::to_string(&article).map_err(Failure::storage)?;
    tx.execute(
        "UPDATE imported_article_revisions SET sentence_count = 0, record = ?3 WHERE article = ?1 AND revision = ?2",
        params![request.article_id, request.revision, record],
    ).map_err(Failure::storage)?;
    tx.execute(
        "DELETE FROM checkpoints WHERE pack = ?1 AND lesson = ?2 AND revision = ?3",
        params![CHECKPOINT_SCOPE, request.article_id, request.revision],
    )
    .map_err(Failure::storage)?;
    analysis_cache::remove_offline_artifacts(&tx, &request.article_id)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(true)
}

pub(crate) fn recover(app: &Application, request: CopyRequest) -> Result<ImportResult> {
    recover_with(app, request, |old| {
        let mut origin = old.origin.clone();
        let (requested_url, final_url) = match &mut origin {
            Origin::Url { url, final_url } | Origin::Feed { url, final_url, .. } => {
                (url, final_url)
            }
            _ => return Err(Failure::invalid("offline article has no public source")),
        };
        let (_, final_address, page, extraction) = fetch_page(app, requested_url)?;
        *final_url = final_address;
        let title = if page.title.is_empty() && matches!(origin, Origin::Feed { .. }) {
            old.lesson.title.clone()
        } else {
            page.title
        };
        Ok(SourceText {
            origin,
            title: Some(title),
            author: page.author,
            body: page.body,
            ruby: page.ruby,
            extraction,
            source: if matches!(old.origin, Origin::Feed { .. }) {
                "local-feed"
            } else {
                "local-url"
            },
        })
    })
}

pub(super) fn recover_with(
    app: &Application,
    request: CopyRequest,
    retrieve: impl FnOnce(&Article) -> Result<SourceText>,
) -> Result<ImportResult> {
    let (old, epoch) = {
        let db = app.storage()?;
        (
            current_copy(&db, &request)?,
            analysis_cache::epoch(&db, &request.article_id)?,
        )
    };
    if !is_public(&old) {
        return Err(Failure::invalid("offline article has no public source"));
    }
    let track = app
        .pack
        .tracks()
        .iter()
        .find(|track| track.target == old.lesson.target)
        .ok_or_else(|| Failure::invalid("unsupported article language"))?;
    if old.removed_sentence_count.is_none() {
        return Ok(result(old.article_id, old.revision, track));
    }
    let content = retrieve(&old)?;
    let mut article = ImportRequest::prepare_content(
        track,
        app,
        old.article_id.clone(),
        content,
        old.imported_title.as_deref(),
    )?;
    let same_content = old.content_digest == article.content_digest;
    article.revision = if same_content {
        article.created_at = old.created_at;
        old.revision
    } else {
        old.revision
            .checked_add(1)
            .ok_or_else(|| Failure::storage("article revision limit reached"))?
    };
    article.lesson.revision = article.revision;
    let record = serde_json::to_string(&article).map_err(Failure::storage)?;
    let mut db = app.storage()?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(Failure::storage)?;
    let current = current_copy(&tx, &request)?;
    if current.removed_sentence_count.is_none() {
        return Ok(result(current.article_id, current.revision, track));
    }
    if analysis_cache::epoch(&tx, &request.article_id)? != epoch {
        return Err(Failure::new(
            "revision_changed",
            true,
            "the offline copy changed while downloading",
        ));
    }
    if same_content {
        tx.execute(
            "UPDATE imported_article_revisions SET sentence_count = ?3, record = ?4 WHERE article = ?1 AND revision = ?2",
            params![article.article_id, article.revision, article.lesson.sentences.len(), record],
        ).map_err(Failure::storage)?;
    } else {
        tx.execute(
            "INSERT INTO imported_article_revisions(article, revision, target, title, source, sentence_count, record)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![article.article_id, article.revision, article.lesson.target, article.lesson.title,
                article.lesson.source, article.lesson.sentences.len(), record],
        ).map_err(Failure::storage)?;
        tx.execute(
            "UPDATE imported_articles SET current_revision = ?1 WHERE id = ?2",
            params![article.revision, article.article_id],
        )
        .map_err(Failure::storage)?;
    }
    let lesson = LessonView::from(&article.lesson);
    Checkpoint::initial(&lesson, 0).save(&tx, &lesson, CHECKPOINT_SCOPE)?;
    tx.commit().map_err(Failure::storage)?;
    Ok(result(article.article_id, article.revision, track))
}
