use std::sync::{Arc, Mutex};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use super::{
    AnalysisCursor, Epoch, Lane, Overview, OverviewAnalysis, OverviewRequest, State, cache,
};
use crate::{Application, Failure, Result};

const UNITS_PER_POLL: usize = 8;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildRequest {
    #[serde(flatten)]
    overview: OverviewRequest,
    #[serde(default)]
    include_sentences: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildToken {
    pub task_id: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Pending,
    Ready,
    Partial,
    Failed,
    Unavailable,
}

impl From<State> for Outcome {
    fn from(state: State) -> Self {
        match state {
            State::Pending => Self::Pending,
            State::Ready => Self::Ready,
            State::Failed => Self::Failed,
            State::Unavailable => Self::Unavailable,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
struct SentenceProgress {
    prepared: usize,
    processed: usize,
    total: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RebuildStatus {
    task_id: Option<u64>,
    state: Outcome,
    summary: Option<Overview>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<AnalysisCursor>,
    #[serde(skip_serializing_if = "Option::is_none")]
    overview_state: Option<State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sentence_progress: Option<SentenceProgress>,
}

struct SentenceWork {
    progress: SentenceProgress,
    unit: usize,
    missing: bool,
    any_output: bool,
    any_failure: bool,
}

impl SentenceWork {
    fn new(total: usize) -> Self {
        Self {
            progress: SentenceProgress {
                prepared: 0,
                processed: 0,
                total,
            },
            unit: 0,
            missing: false,
            any_output: false,
            any_failure: false,
        }
    }

    fn outcome(&self, overview: &OverviewAnalysis) -> Outcome {
        if self.progress.total == 0 {
            return overview.state.into();
        }
        if matches!(overview.state, State::Pending) || self.progress.processed < self.progress.total
        {
            Outcome::Pending
        } else if matches!(overview.state, State::Ready)
            && self.progress.prepared == self.progress.total
        {
            Outcome::Ready
        } else if overview.summary.is_some() || self.any_output {
            Outcome::Partial
        } else if matches!(overview.state, State::Failed) || self.any_failure {
            Outcome::Failed
        } else {
            Outcome::Unavailable
        }
    }

    fn finish_unit(&mut self, result: Option<State>, units_per_sentence: usize) {
        self.missing |= matches!(result, Some(State::Failed | State::Unavailable));
        self.any_output |= matches!(result, Some(State::Ready));
        self.any_failure |= matches!(result, Some(State::Failed));
        self.unit += 1;
        if self.unit == units_per_sentence {
            self.progress.processed += 1;
            self.progress.prepared += usize::from(!self.missing);
            self.missing = false;
            self.unit = 0;
        }
    }
}

pub struct Rebuild {
    pub(super) id: u64,
    request: OverviewRequest,
    article: String,
    pub(super) epoch: Epoch,
    pub(super) canceled: Mutex<bool>,
    sentences: Option<Mutex<SentenceWork>>,
}

impl Rebuild {
    pub(super) fn new(
        id: u64,
        request: RebuildRequest,
        article: String,
        epoch: Epoch,
        sentence_count: usize,
    ) -> Self {
        let total = if request.overview.references.is_empty() {
            0
        } else {
            sentence_count
        };
        Self {
            id,
            request: request.overview,
            article,
            epoch,
            canceled: Mutex::new(false),
            sentences: request
                .include_sentences
                .then(|| Mutex::new(SentenceWork::new(total))),
        }
    }

    fn current(&self, db: &Connection) -> Result<bool> {
        let same_epoch = cache::epoch(db, &self.article)? == self.epoch;
        Ok(same_epoch && !*self.canceled.lock().map_err(Failure::storage)?)
    }
}

impl RebuildStatus {
    fn new(task_id: Option<u64>, overview: OverviewAnalysis, work: Option<&SentenceWork>) -> Self {
        let state = work.map_or_else(|| overview.state.into(), |work| work.outcome(&overview));
        Self {
            task_id,
            state,
            summary: overview.summary,
            cursor: overview.cursor,
            overview_state: work.map(|_| overview.state),
            sentence_progress: work.map(|work| work.progress),
        }
    }

    fn unavailable() -> Self {
        Self::new(None, OverviewAnalysis::unavailable(), None)
    }
}

impl Application {
    pub(crate) fn start_analysis_rebuild(&self, request: RebuildRequest) -> Result<RebuildStatus> {
        let Some(service) = &self.analysis else {
            return Ok(RebuildStatus::unavailable());
        };
        let (_, found) = self.find(&request.overview.selection)?;
        let lesson = found.view();
        self.validate_overview_references(lesson.target, &request.overview.references)?;
        self.validate_saved_references(
            &*self.storage()?,
            lesson.target,
            &request.overview.references,
        )?;
        let article = lesson.work_id.unwrap_or(lesson.id.as_ref()).to_owned();
        let epoch = {
            let db = self.storage()?;
            cache::epoch(&db, &article)?
        };
        if request.include_sentences {
            self.rebuild_occurrence_index(
                &request.overview.selection,
                &request.overview.references,
                epoch,
            )?;
        }
        let task = service.start_rebuild(request, article, epoch, lesson.sentences.len())?;
        self.poll_analysis_rebuild(task.id)
    }

    pub(crate) fn poll_analysis_rebuild(&self, id: u64) -> Result<RebuildStatus> {
        let Some(service) = &self.analysis else {
            return Ok(RebuildStatus::unavailable());
        };
        let Some(task) = service.rebuild(id)? else {
            return Ok(RebuildStatus::unavailable());
        };
        let result = self.advance_analysis_rebuild(&task);
        if result.is_err() {
            service.cancel_rebuild(id)?;
        }
        result
    }

    fn advance_analysis_rebuild(&self, task: &Arc<Rebuild>) -> Result<RebuildStatus> {
        if !task.current(&*self.storage()?)? {
            return Ok(RebuildStatus::unavailable());
        }
        let overview = self.overview_analysis(&task.request, Some(Arc::clone(task)))?;
        let Some(sentences) = &task.sentences else {
            return Ok(RebuildStatus::new(Some(task.id), overview, None));
        };
        let mut work = sentences.lock().map_err(Failure::storage)?;
        if !matches!(overview.state, State::Pending)
            && work.progress.processed < work.progress.total
        {
            self.advance_sentence_rebuild(task, &mut work)?;
        }
        if !task.current(&*self.storage()?)? {
            return Ok(RebuildStatus::unavailable());
        }
        Ok(RebuildStatus::new(Some(task.id), overview, Some(&work)))
    }

    fn advance_sentence_rebuild(&self, task: &Arc<Rebuild>, work: &mut SentenceWork) -> Result<()> {
        let (_, found) = self.find_with_grammar(&task.request.selection)?;
        let lesson = found.view();
        let pack_scope = found.checkpoint_scope(self.pack.identity().0);
        let references = &task.request.references;
        let units_per_sentence = references.len() * 2;
        for _ in 0..UNITS_PER_POLL {
            let index = work.progress.processed;
            if index == work.progress.total {
                break;
            }
            let reference = &references[work.unit / 2];
            let state = if work.unit.is_multiple_of(2) {
                Some(
                    self.prepare_translation(
                        &lesson,
                        pack_scope,
                        index,
                        reference,
                        Lane::Study,
                        Some(task),
                    )?
                    .state,
                )
            } else {
                self.prepare_contextual(
                    &lesson,
                    pack_scope,
                    index,
                    reference,
                    Lane::Study,
                    Some(task),
                )?
                .map(|watched| watched.state)
            };
            if matches!(state, Some(State::Pending)) {
                break;
            }
            work.finish_unit(state, units_per_sentence);
        }
        Ok(())
    }
}
