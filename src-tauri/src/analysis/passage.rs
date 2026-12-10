use serde::{Deserialize, Serialize};

use super::{AnalysisCursor, Lane, cache};
use crate::{Application, Failure, Result, practice::Selection};

const UNITS_PER_REQUEST: usize = 8;

#[derive(Deserialize)]
pub struct PassageAnalysisRequest {
    selection: Selection,
    references: Vec<String>,
    #[serde(default)]
    position: usize,
}

#[derive(Serialize)]
pub(crate) struct PassageAnalysisProgress {
    next: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cursor: Option<AnalysisCursor>,
}

impl Application {
    pub(crate) fn prepare_passage_analysis(
        &self,
        request: PassageAnalysisRequest,
    ) -> Result<PassageAnalysisProgress> {
        let done = PassageAnalysisProgress {
            next: None,
            cursor: None,
        };
        if self.analysis.is_none() || request.references.is_empty() {
            return Ok(done);
        }
        let (track, found) = self.find_with_grammar(&request.selection)?;
        self.validate_overview_references(&track.target, &request.references)?;
        self.validate_saved_references(&*self.storage()?, &track.target, &request.references)?;
        let lesson = found.view();
        let units_per_sentence = request.references.len() * 2;
        let total = lesson.sentences.len() * units_per_sentence;
        if request.position > total {
            return Err(Failure::invalid("invalid passage analysis position"));
        }
        let article = lesson.work_id.unwrap_or(lesson.id.as_ref());
        if !cache::automatic(&*self.storage()?, article)? {
            return Ok(done);
        }
        let pack_scope = found.checkpoint_scope(self.pack.identity().0);
        let stop = (request.position + UNITS_PER_REQUEST).min(total);
        let lane = Lane::Background;
        let contextual_available = self.platform.analysis_available()
            || crate::remote_llm::route(&*self.storage()?, "contextualAnalysis")?.is_some();
        for position in request.position..stop {
            let sentence = position / units_per_sentence;
            let reference = &request.references[(position % units_per_sentence) / 2];
            let cursor = if position.is_multiple_of(2) {
                self.prepare_translation(&lesson, pack_scope, sentence, reference, lane, None)?
                    .cursor
            } else if contextual_available {
                self.prepare_contextual(&lesson, pack_scope, sentence, reference, lane, None)?
                    .and_then(|watched| watched.cursor)
            } else {
                None
            };
            if cursor.is_some() {
                return Ok(PassageAnalysisProgress {
                    next: Some(position),
                    cursor,
                });
            }
        }
        Ok(PassageAnalysisProgress {
            next: (stop < total).then_some(stop),
            cursor: None,
        })
    }
}
