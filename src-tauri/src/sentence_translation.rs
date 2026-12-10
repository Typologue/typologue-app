use std::{path::Path, sync::Arc};

use rusqlite::{Connection, OptionalExtension, Statement, params};
use serde::{Deserialize, Serialize};

use crate::{
    Application, Failure, FoundWork, Result,
    analysis::{AnalysisCursor, Lane, Rebuild, State},
    pack::{LessonView, Sentence},
    practice::Selection,
};

const MAX_WINDOW: usize = 8;
const LEGACY_VIEW: &str = "@legacy";
pub(crate) const MAX_TEXT_BYTES: usize = 768;

pub trait Translator: Send + Sync {
    fn identity(&self, source: &str, target: &str) -> Option<&str>;
    fn translate(&self, source: &str, target: &str, identity: &str, text: &str) -> Result<String>;
    fn unmanaged_directions(&self) -> Vec<(&str, &str)>;
    fn files(&self) -> Vec<&Path>;
    fn managed_weights(&self) -> Vec<&Path> {
        Vec::new()
    }
}

#[derive(Deserialize)]
pub struct Request {
    source: Source,
    reference: String,
    indexes: Vec<usize>,
    #[serde(default)]
    retry: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewRequest {
    view_id: String,
    track_id: String,
    #[serde(alias = "workId")]
    article_id: String,
    revision: u32,
    parse_id: String,
    reference: String,
    #[serde(default)]
    reference_languages: Vec<String>,
    visible: Vec<VisibleSentence>,
}

#[derive(Deserialize)]
struct VisibleSentence {
    index: usize,
    #[serde(default)]
    selected: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleasePreview {
    view_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreviewWindow {
    view_id: String,
    article_id: String,
    revision: u32,
    parse_id: String,
    reference: String,
    translations: Vec<Translation>,
    #[serde(skip_serializing_if = "Option::is_none")]
    task_id: Option<u64>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "lowercase",
    rename_all_fields = "camelCase"
)]
enum Source {
    Work {
        track_id: String,
        work_id: String,
        revision: u32,
    },
    Study {
        selection: Selection,
    },
}

#[derive(Clone, Copy)]
pub(crate) struct Identity<'a> {
    pub pack: &'a str,
    pub article: &'a str,
    pub revision: u32,
    pub language: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Translation {
    index: usize,
    pub(crate) state: State,
    text: Option<String>,
    provenance: Option<Provenance>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) cursor: Option<AnalysisCursor>,
}

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub(crate) enum Provenance {
    Authored,
    Corpus {
        reference_id: i64,
        contributor: String,
    },
    RemoteModel {
        model: String,
    },
    LocalModel,
    DedicatedModel,
}

impl Application {
    pub(crate) fn translations(&self, request: Request) -> Result<Vec<Translation>> {
        validate_window(&request.indexes)?;
        if request.retry
            && (request.indexes.len() != 1 || !matches!(request.source, Source::Study { .. }))
        {
            return Err(Failure::invalid(
                "retry one translation in a study selection",
            ));
        }
        match &request.source {
            Source::Work {
                track_id,
                work_id,
                revision,
            } => self
                .work_translations(
                    track_id,
                    work_id,
                    *revision,
                    &request.reference,
                    &request.indexes,
                    LEGACY_VIEW,
                    None,
                )
                .map(|(rows, _)| rows),
            Source::Study { selection } => {
                let (_, found) = self.find(selection)?;
                let lesson = found.view();
                let article = lesson.work_id.unwrap_or(lesson.id.as_ref());
                let offset = lesson.work_id.map_or(Ok(0), |work| {
                    lesson
                        .id
                        .strip_prefix(work)
                        .and_then(|suffix| suffix.strip_prefix("--"))
                        .and_then(|range| range.split_once('-'))
                        .and_then(|(start, _)| start.parse::<usize>().ok())
                        .ok_or_else(|| Failure::storage("invalid stored portion identity"))
                })?;
                let scope = Identity {
                    pack: found.checkpoint_scope(self.pack.identity().0),
                    article,
                    revision: lesson.revision,
                    language: lesson.target,
                };
                let db = self.storage()?;
                self.validate_saved_references(
                    &db,
                    lesson.target,
                    std::slice::from_ref(&request.reference),
                )?;
                self.resolve_translations(
                    &db,
                    scope,
                    lesson.sentences,
                    offset,
                    &request.reference,
                    &request.indexes,
                    if request.retry {
                        Lane::Explicit
                    } else {
                        Lane::Study
                    },
                    None,
                )
            }
        }
    }

    pub(crate) fn release_sentence_preview(&self) -> Result<()> {
        self.release_preview_view(LEGACY_VIEW)
    }

    pub(crate) fn release_portion_preview(&self, request: ReleasePreview) -> Result<()> {
        validate_view(&request.view_id)?;
        self.release_preview_view(&request.view_id)
    }

    fn release_preview_view(&self, view: &str) -> Result<()> {
        if let Some(analysis) = &self.analysis {
            let _db = self.storage()?;
            analysis.keep_portion_preview(view, None)?;
            analysis.watch_portion(view, std::iter::empty())?;
        }
        Ok(())
    }

    pub(crate) fn portion_preview_translations(
        &self,
        mut request: PreviewRequest,
    ) -> Result<PreviewWindow> {
        validate_view(&request.view_id)?;
        let track = self.track(&request.track_id)?;
        self.validate_overview_references(&track.target, &request.reference_languages)?;
        if !request.reference_languages.is_empty()
            && !request.reference_languages.contains(&request.reference)
        {
            return Err(Failure::invalid(
                "translation language is outside the preview reference profile",
            ));
        }
        request.visible.sort_by_key(|sentence| !sentence.selected);
        let indexes: Vec<_> = request
            .visible
            .iter()
            .map(|sentence| sentence.index)
            .collect();
        validate_window(&indexes)?;
        let (translations, task_id) = self.work_translations(
            &request.track_id,
            &request.article_id,
            request.revision,
            &request.reference,
            &indexes,
            &request.view_id,
            Some(&request.parse_id),
        )?;
        Ok(PreviewWindow {
            view_id: request.view_id,
            article_id: request.article_id,
            revision: request.revision,
            parse_id: request.parse_id,
            reference: request.reference,
            translations,
            task_id,
        })
    }

    fn work_translations(
        &self,
        track_id: &str,
        article: &str,
        revision: u32,
        reference: &str,
        indexes: &[usize],
        view: &str,
        expected_parse: Option<&str>,
    ) -> Result<(Vec<Translation>, Option<u64>)> {
        let track = self.track(track_id)?;
        let work = self.find_work(article, &track.target, revision)?;
        let pack = work.checkpoint_scope(self.pack.identity().0);
        let parse = work.view().parse_id(pack);
        if expected_parse.is_some_and(|expected| expected != parse) {
            return Err(Failure::new(
                "version_conflict",
                true,
                "article parse changed",
            ));
        }
        let lesson = match &work {
            FoundWork::Bundled(work) => &work.lesson,
            FoundWork::Imported(article) => &article.lesson,
        };
        let scope = Identity {
            pack,
            article: &lesson.id,
            revision: lesson.revision,
            language: &lesson.target,
        };
        let db = self.storage()?;
        self.validate_saved_references(&db, scope.language, &[reference.into()])?;
        let mut rows = self.resolve_translations(
            &db,
            scope,
            &lesson.sentences,
            0,
            reference,
            indexes,
            Lane::Portion {
                view,
                parse: &parse,
            },
            None,
        )?;
        let mut task_id = None;
        if let Some(analysis) = &self.analysis {
            let first_pending = rows.iter().find(|row| matches!(row.state, State::Pending));
            analysis.keep_portion_preview(
                view,
                first_pending.map(|row| {
                    (
                        parse.as_ref(),
                        scope.article,
                        reference,
                        std::slice::from_ref(&row.index),
                    )
                }),
            )?;
            if view != LEGACY_VIEW {
                task_id = analysis
                    .watch_portion(view, rows.iter_mut().filter_map(|row| row.cursor.as_mut()))?;
            }
        }
        Ok((rows, task_id))
    }

    pub(crate) fn prepare_translation(
        &self,
        lesson: &LessonView<'_>,
        pack_scope: &str,
        index: usize,
        reference: &str,
        lane: Lane<'_>,
        owner: Option<&Arc<Rebuild>>,
    ) -> Result<Translation> {
        let scope = Identity {
            pack: pack_scope,
            article: lesson.work_id.unwrap_or(lesson.id.as_ref()),
            revision: lesson.revision,
            language: lesson.target,
        };
        let db = self.storage()?;
        let mut translations = self.resolve_translations(
            &db,
            scope,
            lesson.sentences,
            lesson.sentence_offset,
            reference,
            &[index],
            lane,
            owner,
        )?;
        Ok(translations.remove(0))
    }

    fn resolve_translations(
        &self,
        db: &Connection,
        scope: Identity<'_>,
        sentences: &[Sentence],
        offset: usize,
        reference: &str,
        indexes: &[usize],
        lane: Lane<'_>,
        rebuild: Option<&Arc<Rebuild>>,
    ) -> Result<Vec<Translation>> {
        if !self
            .pack
            .tracks()
            .iter()
            .any(|track| track.target == scope.language && track.reference == reference)
            || indexes.iter().any(|&index| index >= sentences.len())
        {
            return Err(Failure::invalid(
                "invalid translation language or sentence index",
            ));
        }
        let dictionary = self
            .pack
            .has_translations()
            .then(|| self.pack.database("translations"))
            .transpose()?;
        let mut lookup = dictionary.as_ref().map(prepare_exact_match).transpose()?;
        if let Some(analysis) = &self.analysis
            && let Lane::Portion { view, parse } = lane
        {
            analysis
                .keep_portion_preview(view, Some((parse, scope.article, reference, indexes)))?;
        }
        let mut request_lane = lane;
        let mut result = Vec::with_capacity(indexes.len());
        for &index in indexes {
            let sentence = &sentences[index];
            let mut cursor = None;
            let (state, text, provenance) = if let Some(text) = sentence.translations.get(reference)
            {
                (State::Ready, Some(text.clone()), Some(Provenance::Authored))
            } else if let Some(record) = lookup
                .as_mut()
                .map(|stmt| exact_match(stmt, scope.language, reference, &sentence.text))
                .transpose()?
                .flatten()
            {
                (
                    State::Ready,
                    Some(record.0),
                    Some(Provenance::Corpus {
                        reference_id: record.1,
                        contributor: record.2,
                    }),
                )
            } else if let Some(analysis) = &self.analysis {
                let watched = analysis.sentence_translation(
                    db,
                    scope,
                    offset + index,
                    &sentence.text,
                    reference,
                    request_lane,
                    rebuild,
                )?;
                cursor = watched.cursor;
                if matches!(watched.state, State::Pending) && matches!(lane, Lane::Portion { .. }) {
                    request_lane = Lane::ReadOnly;
                }
                let (text, provenance) =
                    watched.output.map_or((None, None), |(text, provenance)| {
                        (Some(text), Some(provenance))
                    });
                (watched.state, text, provenance)
            } else {
                (State::Unavailable, None, None)
            };
            result.push(Translation {
                index,
                state,
                text,
                provenance,
                cursor,
            });
        }
        Ok(result)
    }
}

fn validate_view(view: &str) -> Result<()> {
    if view.is_empty()
        || view.len() > 64
        || !view
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
    {
        return Err(Failure::invalid("invalid portion preview view ID"));
    }
    Ok(())
}

fn validate_window(indexes: &[usize]) -> Result<()> {
    if indexes.is_empty()
        || indexes.len() > MAX_WINDOW
        || indexes
            .iter()
            .enumerate()
            .any(|(position, index)| indexes[..position].contains(index))
    {
        return Err(Failure::invalid(
            "expected one to eight distinct sentence indexes",
        ));
    }
    Ok(())
}

fn prepare_exact_match(db: &Connection) -> Result<Statement<'_>> {
    db.prepare(
        "SELECT b.text, b.id, b.contributor FROM sentences a JOIN links ON links.target_id = a.id
         JOIN sentences b ON b.id = links.reference_id WHERE a.language = ?1 AND a.text = ?2 AND b.language = ?3
         ORDER BY a.id, b.id LIMIT 1",
    ).map_err(Failure::pack)
}

fn exact_match(
    query: &mut Statement<'_>,
    language: &str,
    reference: &str,
    text: &str,
) -> Result<Option<(String, i64, String)>> {
    query
        .query_row(params![language, text, reference], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .optional()
        .map_err(Failure::pack)
}
