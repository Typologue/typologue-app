use std::collections::{HashMap, HashSet};

use rusqlite::{TransactionBehavior, params};
use serde::{Deserialize, Serialize};

use super::{
    Anchor, Application, Element, ElementFilters, Elements, ElementsRequest, Kind, LessonView,
    PageBuilder, Result, Selection, Target, bounded, grammar_in_source_order, hash, item_for,
    occurrence_index as index,
};
use crate::{Failure, FoundLesson, analysis_cache, articles, pack::Track};

const SENTENCE_BATCH: usize = 96;
const SOURCE_PAGE: usize = 8;
const STUDIED: &str = "SELECT pack, lesson, revision, max(day) AS recent
    FROM study_activity WHERE language = ?1 AND pack IN (?2, ?3)
    GROUP BY pack, lesson, revision
    UNION ALL
    SELECT pack, lesson, revision, '' AS recent FROM checkpoints
    WHERE pack IN (?2, ?3) AND (track = ?1 OR track LIKE ?1 || '-%')
    AND (json_extract(value, '$.accepted') > 0 OR json_extract(value, '$.errors') > 0
        OR json_extract(value, '$.complete') = 1 OR json_array_length(value, '$.skipped') > 0)";

#[derive(Clone, Copy, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub(super) enum Scope {
    Article,
    Studied,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OccurrencesRequest {
    target: Target,
    offset: Option<usize>,
    page_version: Option<String>,
}

#[derive(Serialize)]
pub(crate) struct Occurrences {
    items: Vec<FoundOccurrence>,
    next: Option<usize>,
    #[serde(flatten)]
    page: PageState,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Coverage {
    Full,
    Slim,
    Partial,
    Absent,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PageState {
    coverage: Coverage,
    omitted_sources: usize,
    #[serde(rename = "pageVersion")]
    version: String,
    reset: bool,
}

impl PageState {
    fn absent(reset: bool) -> Self {
        Self {
            coverage: Coverage::Absent,
            omitted_sources: 0,
            version: String::new(),
            reset,
        }
    }

    pub(super) fn stale(&self, offset: usize, previous: Option<&str>) -> bool {
        offset > 0 && previous.is_some_and(|previous| previous != self.version)
    }

    pub(super) fn changed(&self, current: &Self) -> bool {
        self.version != current.version
    }

    pub(super) fn reset(mut self) -> Self {
        self.reset = true;
        self
    }

    pub(super) fn available(&self) -> bool {
        self.omitted_sources == 0
    }
}

impl Occurrences {
    fn empty(page: PageState) -> Self {
        Self {
            items: Vec::new(),
            next: None,
            page,
        }
    }

    fn absent(reset: bool) -> Self {
        Self::empty(PageState::absent(reset))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FoundOccurrence {
    anchor: Anchor,
    target: Target,
    match_kind: MatchKind,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum MatchKind {
    Confirmed,
    Candidate,
}

struct Projected {
    id: String,
    element: Element,
    occurrences: Vec<Span>,
}

struct Span {
    sentence: usize,
    units: [usize; 2],
    point: Option<usize>,
    match_kind: MatchKind,
}

impl Projected {
    fn into_indexed(self) -> index::Item {
        let sense = match self.element.target {
            Target::Word { sense, .. } => sense,
            _ => None,
        };
        index::Item {
            id: self.id,
            sense,
            observations: self
                .occurrences
                .into_iter()
                .map(|span| index::Observation {
                    sentence: span.sentence,
                    start: span.units[0],
                    end: span.units[1],
                    point: span.point,
                    confirmed: matches!(span.match_kind, MatchKind::Confirmed),
                })
                .collect(),
        }
    }
}

impl Application {
    fn occurrence_format(&self, track: &Track, kind: Kind) -> u32 {
        if kind != Kind::Word {
            return index::FORMAT;
        }
        match track.target.as_str() {
            "ko" => 5,
            "ja" => 4,
            _ => index::FORMAT,
        }
    }

    fn occurrence_source<'a>(
        &'a self,
        track: &Track,
        selection: &'a Selection,
        kind: Kind,
    ) -> index::Source<'a> {
        index::Source {
            pack: self.pack.identity(),
            format: self.occurrence_format(track, kind),
            article: article_id(selection),
            selection,
            kind,
        }
    }

    fn indexed_lesson(&self, selection: &Selection, kind: Kind) -> Result<Option<FoundLesson<'_>>> {
        let selected = if kind == Kind::Grammar {
            self.find_with_grammar(selection)
        } else {
            self.find(selection)
        };
        match selected {
            Ok((_, found)) => Ok(Some(found)),
            Err(error)
                if matches!(
                    error.code,
                    "invalid_request"
                        | "revision_changed"
                        | "resource_unavailable"
                        | "article_offline_copy_removed"
                ) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    fn ensure_occurrences(
        &self,
        track: &Track,
        selection: &Selection,
        kind: Kind,
        expected: Option<analysis_cache::Epoch>,
    ) -> Result<()> {
        let source = self.occurrence_source(track, selection, kind);
        let explicit = expected.is_some();
        let state = source.read(&*self.storage()?, explicit)?;
        let index::State::Unbuilt(epoch) = state else {
            return Ok(());
        };
        if expected.is_some_and(|expected| epoch != expected) {
            return Ok(());
        }
        let Some(found) = self.indexed_lesson(selection, kind)? else {
            return Ok(());
        };
        let lesson = found.view();
        let parse = self.practice_parse_id(&found)?;
        let scope = found.checkpoint_scope(self.pack.identity().0);
        let mut observations = Vec::new();
        for start in (0..lesson.sentences.len()).step_by(SENTENCE_BATCH) {
            observations.extend(
                self.project_elements(track, selection, &lesson, scope, kind, None, start)?
                    .into_iter()
                    .map(Projected::into_indexed),
            );
        }
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        if source
            .install(&tx, &parse, epoch, explicit, observations)?
            .is_some()
        {
            analysis_cache::retention::enforce(&tx, Some(source.article), None)?;
        }
        tx.commit().map_err(Failure::storage)
    }

    fn restore_cleared_occurrences(
        &self,
        track: &Track,
        selection: &Selection,
        kind: Kind,
    ) -> Result<()> {
        let article = article_id(selection);
        let epoch = {
            let db = self.storage()?;
            if !index::enabled(&db)? || !index::cleared(&db, article)? {
                return Ok(());
            }
            analysis_cache::epoch(&db, article)?
        };
        self.ensure_occurrences(track, selection, kind, Some(epoch))
    }

    pub(super) fn article_page_state(
        &self,
        track: &Track,
        selection: &Selection,
        kind: Kind,
        query: &str,
    ) -> Result<PageState> {
        let db = self.storage()?;
        analysis_cache::retention::touch(&db, article_id(selection))?;
        let read = db.unchecked_transaction().map_err(Failure::storage)?;
        let source = self.occurrence_source(track, selection, kind);
        let omitted =
            kind != Kind::Sentence && matches!(source.read(&read, false)?, index::State::Cleared);
        let slim: bool = read.query_row(
            "SELECT EXISTS(SELECT 1 FROM analysis_cache_policy WHERE article = ?1 AND retention = 'slim')",
            [article_id(selection)], |row| row.get(0)).map_err(Failure::storage)?;
        Ok(PageState {
            coverage: if omitted {
                Coverage::Absent
            } else if slim {
                Coverage::Slim
            } else {
                Coverage::Full
            },
            omitted_sources: usize::from(omitted),
            version: hash((
                query,
                self.pack.identity(),
                source.format,
                analysis_cache::generation(&read)?,
                omitted,
            ))?,
            reset: false,
        })
    }

    pub(super) fn reopen_article_elements(
        &self,
        track: &Track,
        selection: &Selection,
        kind: Kind,
    ) -> Result<()> {
        if kind != Kind::Sentence {
            self.restore_cleared_occurrences(track, selection, kind)?;
        }
        Ok(())
    }

    pub(crate) fn rebuild_occurrence_index(
        &self,
        selection: &Selection,
        references: &[String],
        epoch: analysis_cache::Epoch,
    ) -> Result<()> {
        {
            let db = self.storage()?;
            if !index::enabled(&db)? || !index::cleared(&db, article_id(selection))? {
                return Ok(());
            }
        }
        let target = &self.track(&selection.track_id)?.target;
        for track in self.pack.tracks().iter().filter(|track| {
            &track.target == target
                && (track.id == selection.track_id || references.contains(&track.reference))
        }) {
            let source = Selection {
                track_id: track.id.clone(),
                ..selection.clone()
            };
            for kind in [Kind::Word, Kind::Grammar] {
                self.ensure_occurrences(track, &source, kind, Some(epoch))?;
            }
        }
        Ok(())
    }

    fn studied_page_state(
        &self,
        track: &Track,
        origin: Option<&Selection>,
        kind: Kind,
        excluded: Option<&str>,
        query: &str,
    ) -> Result<(PageState, Vec<Selection>)> {
        let (pack, revision) = self.pack.identity();
        let db = self.storage()?;
        let read = db.unchecked_transaction().map_err(Failure::storage)?;
        if !index::enabled(&read)? {
            return Ok((PageState::absent(false), Vec::new()));
        }
        let mut statement = read.prepare(&format!(
            "WITH studied AS ({STUDIED}), sources AS (
                SELECT lesson, revision, max(recent) AS recent,
                  CASE instr(lesson, '--') WHEN 0 THEN lesson
                    ELSE substr(lesson, 1, instr(lesson, '--') - 1) END AS article
                FROM studied GROUP BY lesson, revision
             ) SELECT s.lesson, s.revision, coalesce(p.retention = 'slim', 0),
               (coalesce(p.retention = 'clear', 0) OR coalesce(u.index_reclaimed, 0)) AND i.source_id IS NULL
             FROM sources s LEFT JOIN analysis_cache_policy p ON s.article = p.article
             LEFT JOIN analysis_cache_usage u ON s.article = u.article
             LEFT JOIN occurrence_sources i ON i.lesson = s.lesson AND i.revision = s.revision
               AND i.pack = ?2 AND i.track = ?5 AND i.kind = ?6 AND i.pack_revision = ?7 AND i.format = ?8
             WHERE ?4 IS NULL OR s.article <> ?4
             ORDER BY (s.lesson = ?9 AND s.revision = ?10) DESC, s.recent DESC, s.lesson, s.revision DESC"
        )).map_err(Failure::storage)?;
        let sources = statement
            .query_map(
                params![
                    track.target,
                    pack,
                    articles::CHECKPOINT_SCOPE,
                    excluded,
                    track.id,
                    kind.key(),
                    revision,
                    self.occurrence_format(track, kind),
                    origin.map(|selection| selection.lesson_id.as_str()),
                    origin.map(|selection| selection.revision)
                ],
                |row| {
                    Ok((
                        Selection {
                            track_id: track.id.clone(),
                            lesson_id: row.get(0)?,
                            revision: row.get(1)?,
                        },
                        row.get::<_, bool>(2)?,
                        kind != Kind::Sentence && row.get::<_, bool>(3)?,
                    ))
                },
            )
            .map_err(Failure::storage)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(Failure::storage)?;
        let omitted_sources = sources.iter().filter(|(_, _, omitted)| *omitted).count();
        let coverage = if sources.len() == omitted_sources {
            Coverage::Absent
        } else if omitted_sources > 0 {
            Coverage::Partial
        } else if sources.iter().any(|(_, slim, _)| *slim) {
            Coverage::Slim
        } else {
            Coverage::Full
        };
        let version = hash((
            query,
            pack,
            revision,
            self.occurrence_format(track, kind),
            analysis_cache::generation(&read)?,
            &sources,
        ))?;
        let selections = sources
            .into_iter()
            .filter_map(|(selection, _, omitted)| (!omitted).then_some(selection))
            .collect();
        Ok((
            PageState {
                coverage,
                omitted_sources,
                version,
                reset: false,
            },
            selections,
        ))
    }

    fn project_elements(
        &self,
        track: &Track,
        selection: &Selection,
        lesson: &LessonView<'_>,
        scope: &str,
        kind: Kind,
        filters: Option<&ElementFilters>,
        start: usize,
    ) -> Result<Vec<Projected>> {
        if kind == Kind::Word {
            return self
                .project_words(
                    track,
                    lesson,
                    start,
                    SENTENCE_BATCH,
                    filters
                        .map(|filters| filters.word_projection(scope))
                        .unwrap_or_default(),
                )?
                .into_iter()
                .map(|word| {
                    let id = hash((Kind::Word.key(), &track.target, word.id))?;
                    Ok(Projected {
                        id,
                        element: Element::word(
                            selection,
                            word.occurrences[0],
                            word.sense,
                            Some(lesson.title),
                        ),
                        occurrences: word
                            .occurrences
                            .into_iter()
                            .map(|[sentence, unit]| Span {
                                sentence,
                                units: [unit, unit + 1],
                                point: None,
                                match_kind: if word.unambiguous.contains(&[sentence, unit]) {
                                    MatchKind::Confirmed
                                } else {
                                    MatchKind::Candidate
                                },
                            })
                            .collect(),
                    })
                })
                .collect();
        }

        let mut result: Vec<Projected> = Vec::new();
        let mut groups = HashMap::new();
        for (sentence, line) in lesson
            .sentences
            .iter()
            .enumerate()
            .skip(start)
            .take(SENTENCE_BATCH)
        {
            if kind == Kind::Sentence {
                result.push(Projected {
                    id: hash((
                        scope,
                        lesson.work_id.unwrap_or(lesson.id.as_ref()),
                        lesson.revision,
                        lesson.sentence_offset + sentence,
                    ))?,
                    element: Element {
                        target: Target::Sentence {
                            selection: selection.clone(),
                            sentence,
                        },
                        label: bounded(&line.text, 160),
                        reading: None,
                        gloss: None,
                        article_title: None,
                    },
                    occurrences: Vec::new(),
                });
                continue;
            }
            for (point, grammar) in grammar_in_source_order(&line.grammar) {
                if filters.is_some_and(|filters| !filters.matches_grammar(grammar)) {
                    continue;
                }
                let (source, construction) = grammar.identity();
                let index = if let Some(&index) = groups.get(&(source, construction)) {
                    index
                } else {
                    let index = result.len();
                    groups.insert((source, construction), index);
                    result.push(Projected {
                        id: hash((Kind::Grammar.key(), &track.target, source, construction))?,
                        element: Element {
                            target: Target::Grammar {
                                selection: selection.clone(),
                                sentence,
                                point,
                            },
                            label: grammar.form.clone(),
                            reading: None,
                            gloss: grammar.explanation.get(&track.reference).cloned(),
                            article_title: None,
                        },
                        occurrences: Vec::new(),
                    });
                    index
                };
                result[index].occurrences.push(Span {
                    sentence,
                    units: grammar.anchor,
                    point: Some(point),
                    match_kind: MatchKind::Confirmed,
                });
            }
        }
        Ok(result)
    }

    pub(super) fn studied_elements(&self, request: ElementsRequest) -> Result<Elements> {
        let (track, _) = self.find(&request.selection)?;
        let offset = request.offset.unwrap_or(0);
        let query = request.query_identity()?;
        let (state, sources) =
            self.studied_page_state(track, Some(&request.selection), request.kind, None, &query)?;
        if state.stale(offset, request.page_version.as_deref()) {
            return self.element_page(track, request.kind, Vec::new(), offset, state.reset());
        }
        let mut page = PageBuilder::new(request.order, offset);
        let mut seen = HashSet::new();
        'sources: for selection in sources {
            let Some(found) = self.indexed_lesson(&selection, request.kind)? else {
                continue;
            };
            let lesson = found.view();
            let scope = found.checkpoint_scope(self.pack.identity().0);
            for start in (0..lesson.sentences.len()).step_by(SENTENCE_BATCH) {
                for entry in self.project_elements(
                    track,
                    &selection,
                    &lesson,
                    scope,
                    request.kind,
                    Some(&request.filters),
                    start,
                )? {
                    if seen.insert(entry.id) && !page.push(entry.element, &track.target) {
                        break 'sources;
                    }
                }
            }
        }
        let (current, _) =
            self.studied_page_state(track, Some(&request.selection), request.kind, None, &query)?;
        if state.changed(&current) {
            return self.element_page(track, request.kind, Vec::new(), offset, current.reset());
        }
        self.element_page(track, request.kind, page.finish(), offset, state)
    }

    pub(crate) fn studied_occurrences(&self, request: OccurrencesRequest) -> Result<Occurrences> {
        let offset = request.offset.unwrap_or(0);
        let reset_if_absent =
            PageState::absent(false).stale(offset, request.page_version.as_deref());
        if !index::enabled(&*self.storage()?)? {
            return Ok(Occurrences::absent(reset_if_absent));
        }
        let resolved = self.resolve_personal(&request.target)?;
        let db = self.storage()?;
        let item = item_for(&db, resolved)?;
        drop(db);
        let mut items = Vec::new();
        let Some(record) = item.record else {
            return Ok(Occurrences::absent(reset_if_absent));
        };
        let origin_anchor = record.anchors.first();
        let origin = origin_anchor.map(|anchor| &anchor.selection).or_else(|| {
            if let Target::Dictionary(target) = &request.target {
                target.origin.as_ref()
            } else {
                None
            }
        });
        let kind = record.snapshot.kind;
        let can_link = match kind {
            Kind::Sentence => false,
            Kind::Grammar => true,
            Kind::Word => match &request.target {
                Target::Word { sense, .. } => sense
                    .as_ref()
                    .is_some_and(|sense| sense.source != "editorial" && !sense.entry.is_empty()),
                Target::Saved { .. } | Target::Dictionary(_) => true,
                _ => false,
            },
        };
        if !can_link {
            return Ok(Occurrences::absent(reset_if_absent));
        }
        let tracks = self
            .pack
            .tracks()
            .iter()
            .filter(|track| track.target == record.snapshot.language);
        let preferred_track = match &request.target {
            Target::Dictionary(target) => Some(target.track_id.as_str()),
            _ => record
                .snapshot
                .dictionary
                .as_ref()
                .map(|seed| seed.track_id.as_str())
                .or_else(|| origin.map(|selection| selection.track_id.as_str())),
        };
        let Some(track) = tracks
            .clone()
            .find(|track| Some(track.id.as_str()) == preferred_track)
            .or_else(|| tracks.into_iter().next())
        else {
            return Ok(Occurrences::absent(reset_if_absent));
        };
        let origin_article = if let Some(anchor) = origin_anchor {
            Some(
                self.locate_personal(anchor, &record.snapshot.language)?
                    .map_or_else(
                        || article_id(&anchor.selection).to_owned(),
                        |(_, found)| {
                            let lesson = found.view();
                            lesson.work_id.unwrap_or(lesson.id.as_ref()).to_owned()
                        },
                    ),
            )
        } else {
            None
        };
        let query = hash(&("occurrences", &request.target, &item.id, item.version))?;
        let (state, sources) =
            self.studied_page_state(track, origin, kind, origin_article.as_deref(), &query)?;
        if state.stale(offset, request.page_version.as_deref()) {
            return Ok(Occurrences::empty(state.reset()));
        }
        let mut count = 0;
        let mut known = record
            .anchors
            .iter()
            .map(|anchor| anchor.id.clone())
            .collect::<HashSet<_>>();
        'sources: for selection in sources {
            self.ensure_occurrences(track, &selection, kind, None)?;
            let (sense, observations) = {
                let db = self.storage()?;
                let read = db.unchecked_transaction().map_err(Failure::storage)?;
                let index::State::Ready(source) = self
                    .occurrence_source(track, &selection, kind)
                    .read(&read, false)?
                else {
                    continue;
                };
                index::read_item(&read, source, &item.id)?
            };
            if observations.is_empty() {
                continue;
            }
            let Some(found) = self.indexed_lesson(&selection, Kind::Sentence)? else {
                continue;
            };
            let lesson = found.view();
            let scope = found.checkpoint_scope(self.pack.identity().0);
            let audio = matches!(&found, FoundLesson::Bundled(view, ..) if view.work_id.is_none());
            for span in observations {
                let mut anchor = self.make_anchor(
                    &lesson,
                    scope,
                    &selection,
                    span.sentence,
                    [span.start, span.end],
                    audio,
                )?;
                if !known.insert(anchor.id.clone()) {
                    continue;
                }
                count += 1;
                if count > offset {
                    anchor.available = Some(true);
                    items.push(FoundOccurrence {
                        anchor,
                        target: match span.point {
                            Some(point) => Target::Grammar {
                                selection: selection.clone(),
                                sentence: span.sentence,
                                point,
                            },
                            None => Target::Word {
                                selection: selection.clone(),
                                sentence: span.sentence,
                                unit: span.start,
                                sense: sense.clone(),
                                session_id: None,
                            },
                        },
                        match_kind: if span.confirmed {
                            MatchKind::Confirmed
                        } else {
                            MatchKind::Candidate
                        },
                    });
                }
                if items.len() > SOURCE_PAGE {
                    break 'sources;
                }
            }
        }
        let next = (items.len() > SOURCE_PAGE).then(|| offset.saturating_add(SOURCE_PAGE));
        items.truncate(SOURCE_PAGE);
        let (current, _) =
            self.studied_page_state(track, origin, kind, origin_article.as_deref(), &query)?;
        if state.changed(&current) {
            return Ok(Occurrences::empty(current.reset()));
        }
        Ok(Occurrences {
            items,
            next,
            page: state,
        })
    }
}

fn article_id(selection: &Selection) -> &str {
    selection
        .lesson_id
        .split_once("--")
        .map_or(&selection.lesson_id, |(id, _)| id)
}
