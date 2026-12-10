use serde::{Deserialize, Serialize};
use serde_json::json;

use super::*;
use crate::remote_llm::RemoteRoute;

pub(super) struct Execution {
    pub(super) route: RemoteRoute,
    source_language: String,
    pub(super) fallback_job: Option<Box<Job>>,
    pub(super) references: Vec<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Summary {
    summary: String,
    citations: Vec<usize>,
    translations: Vec<Reference>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Reference {
    language: String,
    text: String,
}

impl Job {
    pub(super) fn via(
        mut self,
        route: RemoteRoute,
        source_language: &str,
        references: &[String],
        fallback_job: Option<Job>,
    ) -> Result<Self> {
        let mut references = references.to_vec();
        references.sort();
        let identity =
            serde_json::to_vec(&(&self.key, &route.fingerprint, source_language, &references))
                .map_err(Failure::storage)?;
        self.key = format!("{:x}", Sha256::digest(identity));
        self.remote = Some(Execution {
            route,
            source_language: source_language.into(),
            fallback_job: fallback_job.map(Box::new),
            references,
        });
        Ok(self)
    }
}

impl Execution {
    pub(super) fn generate(&self, job: &Job) -> Result<Output> {
        match &job.task {
            Task::SentenceTranslation { text, .. } => {
                let response = self.route.call(&json!({
                    "sourceLanguage": self.source_language,
                    "targetLanguage": job.language,
                    "sentence": text
                }))?;
                let translation = response["translation"].as_str().unwrap_or_default().trim();
                if !valid_text(translation, &job.language)
                    || !preserves_sentence_quantities(text, translation)
                    || !preserves_written_weekdays(text, translation)
                {
                    return Err(Failure::inference("invalid remote sentence translation"));
                }
                Ok(Output::Text(TextOutput {
                    text: translation.into(),
                    evidence: Vec::new(),
                }))
            }
            Task::Summary(lines) => {
                let response = self.route.call(&json!({
                    "language": job.language,
                    "lines": lines,
                    "referenceLanguages": self.references
                }))?;
                let summary: Summary =
                    serde_json::from_value(response).map_err(Failure::inference)?;
                summary.validate(lines, &job.language, &self.references)?;
                Ok(Output::RemoteSummary(summary))
            }
            Task::ContextualCards { input, .. } => input
                .remote(&self.route, &self.source_language, &job.language)
                .map(Output::Contextual),
            _ => Err(Failure::invalid("unsupported remote analysis task")),
        }
    }
}

impl Summary {
    pub(super) fn complete(&self, references: &[String]) -> bool {
        self.translations.len() == references.len()
    }

    pub(super) fn write(&self, db: &Connection, job: &Job) -> Result<()> {
        write_output(
            db,
            &job.key,
            &job.lesson,
            "summary",
            &job.language,
            &TextOutput {
                text: self.summary.clone(),
                evidence: self.citations.clone(),
            },
        )?;
        for reference in &self.translations {
            let key = Self::translation_key(job, &reference.language, &self.summary)?;
            write_output(
                db,
                &key,
                &job.lesson,
                "summary_translation",
                &reference.language,
                &TextOutput {
                    text: reference.text.clone(),
                    evidence: Vec::new(),
                },
            )?;
        }
        Ok(())
    }

    fn translation_key(job: &Job, language: &str, summary: &str) -> Result<String> {
        let identity =
            serde_json::to_vec(&(&job.key, language, summary)).map_err(Failure::storage)?;
        Ok(format!("{:x}", Sha256::digest(identity)))
    }

    pub(super) fn read(
        db: &Connection,
        job: &Job,
        lines: &[PassageLine],
        references: &[String],
    ) -> Result<Option<Self>> {
        let Some(Output::Text(text)) = read_output(db, &job.key, true)? else {
            return Ok(None);
        };
        let mut summary = Self {
            summary: text.text,
            citations: text.evidence,
            translations: Vec::new(),
        };
        if summary.validate(lines, &job.language, &[]).is_err() {
            return Ok(None);
        }
        for language in references {
            let key = Self::translation_key(job, language, &summary.summary)?;
            if let Some(Output::Text(translation)) = read_output(db, &key, false)?
                && summary.valid_reference(language, &translation.text)
            {
                summary.translations.push(Reference {
                    language: language.clone(),
                    text: translation.text,
                });
            }
        }
        Ok(Some(summary))
    }

    fn valid_reference(&self, language: &str, text: &str) -> bool {
        valid_text(text, language)
            && preserves_sentence_quantities(&self.summary, text)
            && preserves_written_weekdays(&self.summary, text)
    }

    fn validate(&self, lines: &[PassageLine], language: &str, references: &[String]) -> Result<()> {
        let cited: Vec<_> = lines
            .iter()
            .filter(|line| self.citations.contains(&line.line))
            .collect();
        let output = TextOutput {
            text: self.summary.clone(),
            evidence: self.citations.clone(),
        };
        if cited.is_empty()
            || cited.len() != self.citations.len()
            || !valid_text(&self.summary, language)
            || !SummarySentence::new(lines.iter().flat_map(PassageLine::source_text))
                .valid(&self.summary)
            || echoes_serialized_passage(&self.summary)
            || (lines.len() > 1 && lines.iter().any(|line| line.text.trim() == self.summary))
            || !supports_numerals(
                &self.summary,
                cited.iter().flat_map(|line| line.source_text()),
            )
            || !summary_sentence::supports_weekdays(
                &self.summary,
                cited.iter().flat_map(|line| line.source_text()),
            )
            || (dialogue::has_speakers(language, lines)
                && !dialogue::preserves_subjects(lines, &output))
        {
            return Err(Failure::inference(
                "remote summary contains unsupported text or citations",
            ));
        }
        if references.len() != self.translations.len()
            || !references.iter().all(|reference| {
                self.translations.iter().any(|translation| {
                    translation.language == *reference
                        && self.valid_reference(reference, &translation.text)
                })
            })
        {
            return Err(Failure::inference(
                "invalid remote summary reference translations",
            ));
        }
        Ok(())
    }
}

// Sample complete lines across large passages. A single oversized line is clipped at
// a character boundary. Citation numbers always refer to the displayed passage.
fn excerpt(lesson: &LessonView<'_>) -> Vec<PassageLine> {
    let total = lesson.sentences.len();
    let count = total.min(MAX_SENTENCES);
    let mut lines = Vec::new();
    let mut remaining = MAX_SOURCE_BYTES;
    for slot in 0..count {
        let index = slot * (total - 1) / (count - 1).max(1);
        let sentence = &lesson.sentences[index];
        let speaker = sentence.speaker.as_ref();
        let available = remaining.saturating_sub(speaker.map_or(0, String::len));
        if sentence.text.len() > available && !lines.is_empty() {
            continue;
        }
        let mut end = sentence.text.len().min(available);
        while !sentence.text.is_char_boundary(end) {
            end -= 1;
        }
        if end > 0 {
            remaining = available - end;
            lines.push(PassageLine {
                line: index + 1,
                text: sentence.text[..end].into(),
                speaker: speaker.cloned(),
            });
        }
    }
    lines
}

fn overview_job(
    pack: &str,
    lesson: &LessonView<'_>,
    route: RemoteRoute,
    references: &[String],
) -> Result<Job> {
    let identity = serde_json::to_string(&(pack, &lesson.id, lesson.revision, OVERVIEW_VERSION))
        .map_err(Failure::storage)?;
    Job::new(
        &identity,
        &lesson.id,
        lesson.target,
        Task::Summary(excerpt(lesson)),
    )?
    .via(route, lesson.target, references, None)
}

impl Service {
    pub(super) fn remote_overview(
        &self,
        db: &Connection,
        pack: &str,
        lesson: &LessonView<'_>,
        request: &OverviewRequest,
        rebuild: &Option<Arc<Rebuild>>,
        route: RemoteRoute,
    ) -> Result<Option<OverviewAnalysis>> {
        let fallback = route.fallback_to_local;
        let job = overview_job(pack, lesson, route, &request.references)?;
        let article = lesson.work_id.unwrap_or(lesson.id.as_ref());
        let cursor = self.updates.cursor(article)?;
        let Task::Summary(lines) = &job.task else {
            unreachable!("remote summary job")
        };
        let partial = Summary::read(db, &job, lines, &request.references)?;
        if let Some(retry) = &request.retry_translation
            && partial.as_ref().is_none_or(|summary| {
                crate::speech::summary_digest(&summary.summary) != retry.digest
            })
        {
            return if fallback {
                Ok(None)
            } else {
                Err(Failure::new("revision_changed", false, "summary changed"))
            };
        }
        let lane = if request.retry_translation.is_some() {
            Lane::Explicit
        } else {
            Lane::Study
        };
        let (state, output) = self.request(db, article, job, request.retry, rebuild, lane)?;
        if fallback && matches!(state, State::Failed) {
            return Ok(None);
        }
        let mut translation_states: BTreeMap<_, _> = request
            .references
            .iter()
            .map(|reference| (reference.clone(), state))
            .collect();
        let generated = match output {
            Some(Output::RemoteSummary(summary)) => Some(summary),
            None => partial,
            Some(_) => return Err(Failure::storage("unexpected remote summary result type")),
        };
        let summary = generated.map(|generated| {
            let digest = crate::speech::summary_digest(&generated.summary);
            let translations = generated
                .translations
                .into_iter()
                .map(|translation| {
                    translation_states.insert(translation.language.clone(), State::Ready);
                    (translation.language, translation.text)
                })
                .collect();
            Overview {
                text: generated.summary,
                digest,
                evidence: generated
                    .citations
                    .into_iter()
                    .map(|line| line - 1)
                    .collect(),
                translations,
                speech_digest: None,
            }
        });
        let state = if matches!(state, State::Unavailable) && summary.is_some() {
            State::Ready
        } else {
            state
        };
        Ok(Some(OverviewAnalysis {
            state,
            summary,
            cursor: matches!(state, State::Pending).then_some(cursor),
            translation_states,
        }))
    }
}

// Speech requests pin a summary digest, independent of the reference-language
// selection that was active when the overview was generated.
pub(super) fn cached_summary<'a>(
    db: &Connection,
    pack: &str,
    lesson: &LessonView<'_>,
    route: &RemoteRoute,
    digest: &str,
    languages: impl Iterator<Item = &'a str>,
) -> Result<Option<String>> {
    let mut languages: Vec<_> = languages.collect();
    languages.sort_unstable();
    languages.dedup();
    // Overview requests accept zero, one or two reference languages.
    let mut selections = vec![Vec::new()];
    for (index, first) in languages.iter().enumerate() {
        selections.push(vec![first.to_string()]);
        for second in &languages[index + 1..] {
            selections.push(vec![first.to_string(), second.to_string()]);
        }
    }
    for references in selections {
        let job = overview_job(pack, lesson, route.clone(), &references)?;
        let Task::Summary(lines) = &job.task else {
            unreachable!("remote summary job")
        };
        if let Some(summary) = Summary::read(db, &job, lines, &[])?
            && digest == crate::speech::summary_digest(&summary.summary)
        {
            return Ok(Some(summary.summary));
        }
    }
    Ok(None)
}
