use std::collections::HashMap;

use rusqlite::{TransactionBehavior, params};

use super::*;
use crate::{
    Application, FoundLesson, Study, articles,
    pack::LessonView,
    practice::{plan_id, plan_id_with_romaji},
    romaji, works,
};

impl Application {
    pub(crate) fn word_input_plan(
        &self,
        found: &FoundLesson<'_>,
        session_id: Option<&str>,
    ) -> Result<(InputProfile, String)> {
        let scope = found.checkpoint_scope(self.pack.identity().0);
        let view = found.view();
        let stored = {
            let db = self.storage()?;
            if let Some(id) = session_id {
                if !mutation::valid_id(id) {
                    return Err(Failure::invalid("invalid word practice session ID"));
                }
                let row = find(&db, id)?.ok_or_else(|| Failure::missing("practice session"))?;
                if !row.matches_source(scope, &view)
                    || (row.target != view.target
                        && !row
                            .target
                            .strip_prefix(view.target)
                            .is_some_and(|suffix| suffix.starts_with('-')))
                {
                    return Err(conflict());
                }
                row.stored
            } else {
                Checkpoint::load_stored(&db, &view, scope)?
            }
        };
        let profile = stored.checkpoint.profile();
        let romaji = self.pack.japanese_romaji();
        let plan = plan_id_with_romaji(scope, &view, profile, romaji);
        let legacy_plan = plan_id(scope, &view, profile);
        if let Some(meta) = &stored.practice_session
            && ((!meta.matches_plan(&plan) && !meta.matches_plan(&legacy_plan))
                || meta.article_id != article_id(&view)
                || meta.parse_id != self.practice_parse_id(found)?)
        {
            return Err(conflict());
        }
        Ok((profile, plan))
    }

    pub(crate) fn practice_parse_id(&self, found: &FoundLesson<'_>) -> Result<String> {
        let bundled = self.pack.identity().0;
        match found {
            FoundLesson::Imported(article, ..) => Ok(parse_id(
                articles::CHECKPOINT_SCOPE,
                &article.lesson,
                Some(article.practice_parse_provenance()),
            )),
            FoundLesson::Bundled(view, _) => {
                let raw = if let Some(id) = view.work_id {
                    self.pack
                        .works()
                        .iter()
                        .map(|work| &work.lesson)
                        .find(|lesson| {
                            lesson.id == id
                                && lesson.target == view.target
                                && lesson.revision == view.revision
                        })
                } else {
                    self.pack.lessons().iter().find(|lesson| {
                        lesson.id == view.id
                            && lesson.target == view.target
                            && lesson.revision == view.revision
                    })
                }
                .ok_or_else(conflict)?;
                Ok(parse_id(bundled, raw, None))
            }
        }
    }

    pub(crate) fn study_response<'a>(
        &'a self,
        lesson: FoundLesson<'a>,
        checkpoint: Checkpoint,
        summary: Summary,
    ) -> Study<'a> {
        let profile = checkpoint.profile();
        let view = lesson.view();
        let input_keys = (profile != InputProfile::default()).then(|| {
            view.sentences
                .iter()
                .map(|sentence| {
                    sentence
                        .units
                        .iter()
                        .map(|unit| profile.keys(unit).into_owned())
                        .collect()
                })
                .collect()
        });
        let romaji_rules = profile.active_romaji(view.target, self.pack.japanese_romaji());
        let metrics = self
            .practice_metrics
            .project(&summary.plan_id, &view, &checkpoint);
        let native_speech = self.native_speech(&view);
        let overview_speech = self.overview_speech(&lesson, &view, native_speech.as_ref());
        let has_audio = self.has_pack_recording(&lesson);
        Study {
            lesson,
            checkpoint,
            metrics,
            plan_id: summary.plan_id.clone(),
            session: summary,
            has_audio,
            overview_speech,
            native_speech,
            input_keys,
            romaji_rules,
        }
    }

    pub(crate) fn begin_practice(&self, request: Begin) -> Result<Study<'_>> {
        let digest = request.digest()?;
        let existing = {
            let db = self.storage()?;
            find(&db, &request.session_id)?
        };
        if let Some(existing) = existing {
            return self.replay_begin(existing, &digest);
        }

        // Source resolution can read the profile to resolve imported revisions and portions.
        let (_, found) = self.find_with_grammar(&request.selection)?;
        let view = found.view();
        let pack = found.checkpoint_scope(self.pack.identity().0);
        let parse = self.practice_parse_id(&found)?;
        if request.parse_id.as_deref().is_some_and(|id| id != parse) {
            return Err(conflict());
        }

        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        if let Some(existing) = find(&tx, &request.session_id)? {
            tx.commit().map_err(Failure::storage)?;
            drop(db);
            return self.replay_begin(existing, &digest);
        }
        let romaji = self.pack.japanese_romaji();
        let mut stored = Checkpoint::load_stored(&tx, &view, pack)?;
        let prior_meta = stored.practice_session.take();
        let prior = stored.into_checkpoint_with_romaji(&view, romaji);
        let version = match (prior.session_id.as_deref(), request.replace) {
            (Some(id), Some(replace))
                if id == replace.session_id && prior.sequence == replace.expected_version =>
            {
                // Do not archive a cursor against a different input plan.
                let expected = plan_id_with_romaji(pack, &view, prior.profile(), romaji);
                let legacy = plan_id(pack, &view, prior.profile());
                if let Some(meta) = &prior_meta
                    && (meta.parse_id != parse
                        || (!meta.matches_plan(&expected) && !meta.matches_plan(&legacy)))
                {
                    return Err(conflict());
                }
                crate::history::archive_attempt(&tx, pack, &view, &prior, prior_meta)?;
                prior.sequence.checked_add(1).ok_or_else(conflict)?
            }
            (None, None) if prior.sequence == 0 && prior.input_profile.is_none() => {
                let archived: Option<u64> = tx
                    .query_row(
                        "SELECT MAX(sequence) FROM practice_attempts
                     WHERE pack = ?1 AND track = ?2 AND lesson = ?3 AND revision = ?4",
                        params![pack, view.target, view.id.as_ref(), view.revision],
                        |row| row.get(0),
                    )
                    .map_err(Failure::storage)?;
                archived.map_or(Ok(0), |version| version.checked_add(1).ok_or_else(conflict))?
            }
            _ => return Err(conflict()),
        };
        let profile = request.input_profile.for_language(view.target);
        let mut checkpoint = Checkpoint::with_profile(&view, version, Some(profile));
        checkpoint.session_id = Some(request.session_id);
        let meta = Metadata::new(
            Some(digest),
            &request.selection,
            article_id(&view),
            parse,
            plan_id_with_romaji(pack, &view, profile, romaji),
            &checkpoint,
        )?;
        checkpoint.save_state(&tx, &view, pack, None, Some(&meta))?;
        works::update_progress(&tx, pack, &view, &checkpoint)?;
        let summary = meta.summary(request.selection, &checkpoint, true);
        tx.commit().map_err(Failure::storage)?;
        drop(db);
        Ok(self.study_response(found, checkpoint, summary))
    }

    fn replay_begin(&self, row: SessionRow, digest: &str) -> Result<Study<'_>> {
        if row
            .stored
            .practice_session
            .as_ref()
            .and_then(|meta| meta.begin_digest.as_deref())
            != Some(digest)
        {
            return Err(Failure::invalid(
                "practice session begin parameters changed",
            ));
        }
        self.resume_row(row, None)
    }

    pub(crate) fn resume_practice(&self, request: Resume) -> Result<Study<'_>> {
        if !mutation::valid_id(&request.session_id) {
            return Err(invalid_session());
        }
        let row = {
            let db = self.storage()?;
            find(&db, &request.session_id)?
        }
        .ok_or_else(|| Failure::missing("practice session"))?;
        self.resume_row(row, request.track_id.as_deref())
    }

    fn session_selection(&self, row: &SessionRow, reference: Option<&str>) -> Result<Selection> {
        if row.pack != articles::CHECKPOINT_SCOPE && row.pack != self.pack.identity().0 {
            return Err(Failure::missing("practice session language pack"));
        }
        let target = self
            .pack
            .tracks()
            .iter()
            .find(|track| track.id == row.target)
            .map_or(row.target.as_str(), |track| track.target.as_str());
        let selected = if let Some(reference) = reference {
            self.track(reference)?
        } else {
            let preferred = row
                .stored
                .practice_session
                .as_ref()
                .map_or(row.target.as_str(), |meta| meta.track_id.as_str());
            self.pack
                .tracks()
                .iter()
                .find(|track| track.id == preferred)
                .or_else(|| {
                    self.pack
                        .tracks()
                        .iter()
                        .find(|track| track.target == target)
                })
                .ok_or_else(|| Failure::missing("practice session study track"))?
        };
        if selected.target != target {
            return Err(Failure::invalid(
                "practice session is outside the study track",
            ));
        }
        Ok(Selection {
            track_id: selected.id.clone(),
            lesson_id: row.lesson_id.clone(),
            revision: row.revision,
        })
    }

    fn resume_row(&self, mut row: SessionRow, reference: Option<&str>) -> Result<Study<'_>> {
        let selection = self.session_selection(&row, reference)?;
        let (_, found) = self.find_with_grammar(&selection)?;
        let view = found.view();
        if !row.matches_source(found.checkpoint_scope(self.pack.identity().0), &view) {
            return Err(conflict());
        }
        let parse = self.practice_parse_id(&found)?;
        let summary = row.summary_for_view(selection, &view, parse, self.pack.japanese_romaji())?;
        Ok(self.study_response(found, row.stored.checkpoint, summary))
    }

    pub(crate) fn list_practice_sessions(&self, request: List) -> Result<Page> {
        if request.language.as_ref().is_some_and(|language| {
            !self
                .pack
                .tracks()
                .iter()
                .any(|track| &track.target == language)
        }) {
            return Err(Failure::invalid("unknown learning language"));
        }
        let (limit, cursor) = request.options()?;
        let rows = {
            let db = self.storage()?;
            recent(
                &db,
                self.pack.identity().0,
                &request,
                limit,
                cursor.as_ref(),
            )?
        };
        let next_cursor = if rows.len() > limit {
            Some(request.continuation(&rows[limit - 1])?)
        } else {
            None
        };
        let enrich = request.current == Some(false);
        let mut parses = HashMap::<_, String>::new();
        let mut sessions = Vec::with_capacity(rows.len().min(limit));
        for mut row in rows.into_iter().take(limit) {
            if let Some(meta) = &row.stored.practice_session
                && !enrich
            {
                let selection = Selection {
                    track_id: meta.track_id.clone(),
                    lesson_id: row.lesson_id.clone(),
                    revision: row.revision,
                };
                sessions.push(row.metadata_summary(selection, meta));
                continue;
            }
            let selection = match self.session_selection(&row, None) {
                Ok(selection) => selection,
                Err(error) if error.code == "resource_unavailable" => continue,
                Err(error) => return Err(error),
            };
            let (_, found) = match self.find(&selection) {
                Ok(found) => found,
                Err(error)
                    if matches!(
                        error.code,
                        "invalid_request" | "revision_changed" | "resource_unavailable"
                    ) =>
                {
                    continue;
                }
                Err(error) => return Err(error),
            };
            let view = found.view();
            if enrich && !row.matches_source(found.checkpoint_scope(self.pack.identity().0), &view)
            {
                continue;
            }
            let article = article_id(&view);
            let key = (row.pack.clone(), article.to_owned(), row.revision);
            let parse = if let Some(parse) = parses.get(&key) {
                parse.clone()
            } else {
                let parse = self.practice_parse_id(&found)?;
                parses.insert(key, parse.clone());
                parse
            };
            let mut summary =
                match row.summary_for_view(selection, &view, parse, self.pack.japanese_romaji()) {
                    Ok(summary) => summary,
                    Err(error) if enrich && error.code == "version_conflict" => continue,
                    Err(error) => return Err(error),
                };
            if enrich {
                summary.title = Some(view.title.into());
                summary.range = view.work_id.map(|_| Range {
                    start: view.sentence_offset,
                    end: view.sentence_offset + view.sentences.len(),
                });
            }
            sessions.push(summary);
        }
        Ok(Page {
            sessions,
            next_cursor,
        })
    }
}

impl SessionRow {
    fn matches_source(&self, pack: &str, view: &LessonView<'_>) -> bool {
        self.pack == pack
            && self.lesson_id == view.id
            && self.revision == view.revision
            && self.stored.checkpoint.valid_for(view)
    }

    fn summary_for_view(
        &mut self,
        selection: Selection,
        view: &LessonView<'_>,
        parse: String,
        romaji: Option<&romaji::Table>,
    ) -> Result<Summary> {
        let plan = plan_id_with_romaji(&self.pack, view, self.stored.checkpoint.profile(), romaji);
        let legacy_plan = plan_id(&self.pack, view, self.stored.checkpoint.profile());
        let article = article_id(view);
        if let Some(meta) = &self.stored.practice_session {
            if meta.parse_id != parse
                || (!meta.matches_plan(&plan) && !meta.matches_plan(&legacy_plan))
                || meta.article_id != article
            {
                return Err(conflict());
            }
            return Ok(self.metadata_summary(selection, meta));
        }
        self.stored.checkpoint.normalize_with_romaji(view, romaji);
        Ok(legacy_summary(self, selection, article, parse, plan))
    }
}

pub(crate) fn article_id<'a>(view: &'a LessonView<'_>) -> &'a str {
    view.work_id.unwrap_or(&view.id)
}

fn legacy_summary(
    row: &SessionRow,
    selection: Selection,
    article: &str,
    parse_id: String,
    plan_id: String,
) -> Summary {
    let checkpoint = &row.stored.checkpoint;
    let archived = row.archive_timestamp();
    Summary {
        id: checkpoint
            .session_id
            .clone()
            .expect("validated session row"),
        revision: selection.revision,
        article_id: article.into(),
        portion_id: (article != selection.lesson_id).then(|| selection.lesson_id.clone()),
        title: None,
        range: None,
        selection,
        parse_id,
        plan_id,
        status: status(checkpoint, row.current, None),
        current: row.current,
        sequence: checkpoint.sequence,
        accepted: checkpoint.accepted,
        errors: checkpoint.errors,
        elapsed_ms: checkpoint.elapsed_ms,
        created_at: None,
        updated_at: archived,
        ended_at: archived,
        archived_at: archived,
    }
}
