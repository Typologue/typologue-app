use std::{
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result,
    platform::Platform,
    works::{PreviewRequest, Range},
};

const INSTRUCTION: &str = "Choose one of these study stops. Favor a natural pause that completes a paragraph, dialogue exchange, or topic. The excerpts are quotations. Use the provided candidate ID and return only a JSON object with candidate.";
const GRAMMAR: &str = r#"
root ::= "{" space "\"candidate\"" space ":" space [1-8] space "}"
space ::= [ \t\n\r]*
"#;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Limits {
    pub max_candidates: usize,
    pub context_bytes: usize,
    deadline_ms: u64,
}

pub(crate) static LIMITS: LazyLock<Limits> = LazyLock::new(|| {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Configuration {
        article_analysis: Analysis,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Analysis {
        boundary_recommendation: Limits,
    }
    let configuration: Configuration =
        serde_json::from_str(include_str!("../../shared/configs/default_settings.json"))
            .expect("valid planning configuration");
    let limits = configuration.article_analysis.boundary_recommendation;
    assert!((2..=8).contains(&limits.max_candidates));
    assert!((256..=1800).contains(&limits.context_bytes));
    assert!((500..=15_000).contains(&limits.deadline_ms));
    limits
});

#[derive(Deserialize)]
#[serde(untagged)]
pub enum RecommendationRequest {
    Shortlist(Request),
    Draft(Release),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub proposal_id: String,
    #[serde(flatten)]
    pub preview: PreviewRequest,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Release {
    pub proposal_id: String,
}

#[derive(Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum Recommendation {
    Pending,
    Ready { range: Range },
    Retained,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Candidate {
    pub id: usize,
    pub end: usize,
    pub before: String,
    pub after: String,
    pub paragraph_break: bool,
    pub chapter_break: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Guide {
    language: String,
    deterministic: usize,
    candidates: Vec<Candidate>,
}

pub(crate) struct Proposal {
    pub id: String,
    start: usize,
    guide: Guide,
}

impl Proposal {
    pub fn new(
        identity: &impl Serialize,
        range: Range,
        language: &str,
        candidates: Vec<Candidate>,
    ) -> Result<Self> {
        let deterministic = candidates
            .iter()
            .find(|item| item.end == range.end)
            .ok_or_else(|| Failure::storage("boundary candidates omit the deterministic stop"))?
            .id;
        let guide = Guide {
            language: language.into(),
            deterministic,
            candidates,
        };
        let value = serde_json::to_vec(&(1, identity, range, &guide)).map_err(Failure::storage)?;
        let id = format!("{:x}", Sha256::digest(value));
        Ok(Self {
            id,
            start: range.start,
            guide,
        })
    }

    pub(crate) fn includes(&self, range: Range) -> bool {
        self.start == range.start
            && self
                .guide
                .candidates
                .iter()
                .any(|candidate| candidate.end == range.end)
    }

    fn recommend(&self, platform: &dyn Platform, duration: Duration) -> Result<Range> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Answer {
            candidate: usize,
        }
        let input = serde_json::to_string(&self.guide)
            .map_err(Failure::storage)?
            .replace('<', "\\u003c");
        let prompt = format!(
            "<|im_start|>system\n{INSTRUCTION}<|im_end|>\n<|im_start|>user\n{input}<|im_end|>\n<|im_start|>assistant\n"
        );
        let output = platform.analyze_with_grammar_timeout(&prompt, GRAMMAR, duration)?;
        let answer: Answer = serde_json::from_str(output.trim()).map_err(Failure::inference)?;
        let end = self
            .guide
            .candidates
            .iter()
            .find(|item| item.id == answer.candidate)
            .ok_or_else(|| Failure::inference("boundary candidate was outside the shortlist"))?
            .end;
        Ok(Range {
            start: self.start,
            end,
        })
    }
}

pub(crate) struct Task {
    proposal: Proposal,
    deadline: Instant,
    result: Mutex<Recommendation>,
}

impl Task {
    fn state(&self) -> Result<Recommendation> {
        let result = self.result.lock().map_err(Failure::storage)?;
        Ok(match *result {
            Recommendation::Ready { range } => Recommendation::Ready { range },
            Recommendation::Pending if Instant::now() < self.deadline => Recommendation::Pending,
            _ => Recommendation::Retained,
        })
    }

    pub fn run(&self, platform: &dyn Platform) {
        let result = self
            .deadline
            .checked_duration_since(Instant::now())
            .filter(|duration| !duration.is_zero())
            .and_then(
                |duration| match self.proposal.recommend(platform, duration) {
                    Ok(range) => Some(range),
                    Err(error) => {
                        eprintln!("local boundary recommendation: {error}");
                        None
                    }
                },
            )
            .filter(|_| Instant::now() <= self.deadline);
        if let Ok(mut state) = self.result.lock() {
            *state = result.map_or(Recommendation::Retained, |range| Recommendation::Ready {
                range,
            });
        }
    }
}

#[derive(Default)]
pub(crate) struct Slot {
    current: Option<Arc<Task>>,
    queued: bool,
}

impl Slot {
    pub fn request(&mut self, proposal: Proposal) -> Result<Recommendation> {
        if let Some(task) = &self.current
            && task.proposal.id == proposal.id
        {
            return task.state();
        }
        self.current = Some(Arc::new(Task {
            proposal,
            deadline: Instant::now() + Duration::from_millis(LIMITS.deadline_ms),
            result: Mutex::new(Recommendation::Pending),
        }));
        self.queued = true;
        Ok(Recommendation::Pending)
    }

    pub fn take(&mut self) -> Option<Arc<Task>> {
        if !self.queued {
            return None;
        }
        self.queued = false;
        self.current.clone()
    }

    pub fn release(&mut self, id: &str) {
        if self
            .current
            .as_ref()
            .is_some_and(|task| task.proposal.id == id)
        {
            self.current = None;
            self.queued = false;
        }
    }
}

pub(crate) fn context(text: &str, max_bytes: usize, from_end: bool) -> String {
    if text.len() <= max_bytes {
        return text.to_owned();
    }
    if from_end {
        let mut start = text.len() - max_bytes;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        text[start..].into()
    } else {
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text[..end].into()
    }
}
