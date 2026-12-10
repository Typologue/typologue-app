use std::collections::{HashMap, HashSet};

use icu_normalizer::ComposingNormalizer;
use rusqlite::params;
use serde::{Deserialize, Serialize};

use crate::{
    Address, Application, Failure, Result, articles,
    backup::{decode_checkpoint, imported_parent, imported_view},
    pack::Unit,
    passage_context,
    practice::{InputMode, InputProfile, Selection},
};

const DRILL_LENGTH: usize = 24;
const MAX_SOURCES_PER_WORD: usize = 5;
const CONTEXT_RADIUS: usize = 4;

pub(crate) struct Observation<'a> {
    pub language: &'a str,
    pub article_id: &'a str,
    pub title: &'a str,
    pub revision: u32,
    pub sentence: usize,
    pub unit: usize,
    pub word: &'a Unit,
    article_sentence: usize,
    stable_article_id: &'a str,
    excerpt: &'a str,
    profile: InputProfile,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DrillRequest {
    track_id: String,
    selection: Option<Selection>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DrillWord {
    word: String,
    reading: Option<String>,
    input_profile: InputProfile,
    sources: Vec<Source>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Source {
    selection: Selection,
    sentence: usize,
    unit: usize,
    title: String,
    excerpt: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnswerRequest {
    selection: Selection,
    sentence: usize,
    unit: usize,
    input_profile: InputProfile,
    input: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Answer {
    correct: bool,
    expected: Vec<String>,
}

impl Application {
    pub(crate) fn visit_mistakes(
        &self,
        language: Option<&str>,
        selection: Option<&Selection>,
        separate_profiles: bool,
        mut visit: impl FnMut(Observation<'_>) -> Result<()>,
    ) -> Result<()> {
        let db = self.storage()?;
        let mut query = db
            .prepare(
                "WITH attempts AS (
                    SELECT pack, track, lesson, revision, value, NULL AS sequence FROM checkpoints
                    UNION ALL
                    SELECT pack, track, lesson, revision, value, sequence FROM practice_attempts
                 )
                 SELECT pack, track, lesson, revision, value FROM attempts
                 WHERE json_array_length(json_extract(value, '$.mistyped')) > 0
                 AND (?1 IS NULL OR track = ?1 OR track LIKE ?1 || '-%')
                 AND (?2 IS NULL OR (lesson = ?2 AND revision = ?3))
                 ORDER BY pack, lesson, revision, sequence IS NULL DESC, sequence DESC, track",
            )
            .map_err(Failure::storage)?;
        let mut rows = query
            .query(params![
                language,
                selection.map(|value| value.lesson_id.as_str()),
                selection.map(|value| value.revision)
            ])
            .map_err(Failure::storage)?;
        let mut seen = HashSet::new();
        while let Some(row) = rows.next().map_err(Failure::storage)? {
            let pack: String = row.get(0).map_err(Failure::storage)?;
            let track: String = row.get(1).map_err(Failure::storage)?;
            let id: String = row.get(2).map_err(Failure::storage)?;
            let revision: u32 = row.get(3).map_err(Failure::storage)?;
            let checkpoint = decode_checkpoint(row.get(4).map_err(Failure::storage)?)?;
            let imported;
            let view = if pack == articles::CHECKPOINT_SCOPE {
                imported = articles::load(&db, imported_parent(&id), Some(revision))?;
                imported
                    .as_ref()
                    .map(|item| imported_view(&db, item, &track, &id, revision))
                    .transpose()?
            } else if pack == self.pack.identity().0 {
                self.find_pack_view(&db, &pack, &track, &id, revision)?
            } else {
                None
            };
            let Some(view) = view else { continue };
            let profile = checkpoint.profile();
            for (sentence, unit) in checkpoint.mistyped {
                let Some(line) = view.sentences.get(sentence) else {
                    continue;
                };
                let Some(word) = line.units.get(unit).filter(|word| lexical(word)) else {
                    continue;
                };
                if !seen.insert((
                    view.target.to_owned(),
                    id.clone(),
                    revision,
                    sentence,
                    unit,
                    separate_profiles.then_some(profile),
                )) {
                    continue;
                }
                visit(Observation {
                    language: view.target,
                    article_id: &id,
                    title: view.title,
                    revision,
                    sentence,
                    unit,
                    word,
                    article_sentence: view.sentence_offset + sentence,
                    stable_article_id: view.work_id.unwrap_or(&id),
                    excerpt: &line.text,
                    profile,
                })?;
            }
        }
        Ok(())
    }

    pub(crate) fn mistake_drill(&self, request: DrillRequest) -> Result<Vec<DrillWord>> {
        let track = self.track(&request.track_id)?;
        if let Some(selection) = &request.selection {
            let (_, lesson) = self.find(selection)?;
            if lesson.view().target != track.target {
                return Err(Failure::invalid(
                    "mistake drill is outside the selected language",
                ));
            }
        }
        let mut indices = HashMap::new();
        let mut words: Vec<DrillWord> = Vec::new();
        let mut sources = HashSet::new();
        self.visit_mistakes(
            Some(&track.target),
            request.selection.as_ref(),
            true,
            |entry| {
                let mut keys = entry.profile.keys(entry.word).into_owned();
                if keys.is_empty() {
                    return Ok(());
                }
                keys.sort_unstable();
                keys.dedup();
                let key = (
                    entry.word.text.clone(),
                    entry.word.reading.clone(),
                    keys,
                    entry.profile.mode == InputMode::JapaneseIme,
                );
                let index = match indices.get(&key) {
                    Some(&index) => index,
                    None if words.len() == DRILL_LENGTH => return Ok(()),
                    None => {
                        let index = words.len();
                        words.push(DrillWord {
                            word: key.0.clone(),
                            reading: key.1.clone(),
                            input_profile: entry.profile,
                            sources: Vec::new(),
                        });
                        indices.insert(key, index);
                        index
                    }
                };
                let word = &mut words[index];
                if word.sources.len() < MAX_SOURCES_PER_WORD
                    && sources.insert((
                        index,
                        entry.stable_article_id.to_owned(),
                        entry.revision,
                        entry.article_sentence,
                        entry.unit,
                    ))
                {
                    word.sources.push(Source {
                        selection: Selection {
                            track_id: track.id.clone(),
                            lesson_id: entry.article_id.to_owned(),
                            revision: entry.revision,
                        },
                        sentence: entry.sentence,
                        unit: entry.unit,
                        title: entry.title.to_owned(),
                        excerpt: entry.excerpt.to_owned(),
                    });
                }
                Ok(())
            },
        )?;
        Ok(words)
    }

    pub(crate) fn answer_mistake(&self, request: AnswerRequest) -> Result<Answer> {
        let (_, lesson) = self.find(&request.selection)?;
        let lesson = lesson.view();
        let word = lesson
            .sentences
            .get(request.sentence)
            .and_then(|line| line.units.get(request.unit))
            .filter(|word| lexical(word))
            .ok_or_else(|| Failure::invalid("unknown mistake word anchor"))?;
        let profile = request.input_profile.for_language(lesson.target);
        let expected = profile.keys(word).into_owned();
        if expected.is_empty()
            || request.input.len() > 2048
            || request.input.chars().any(char::is_control)
        {
            return Err(Failure::invalid("invalid mistake word input"));
        }
        let input = match profile.mode {
            InputMode::JapaneseIme => ComposingNormalizer::new_nfc()
                .normalize(request.input.trim())
                .into_owned(),
            InputMode::Direct if lesson.target == "ko" && !word.text.is_ascii() => {
                request.input.trim().to_owned()
            }
            InputMode::Direct => request.input.trim().to_ascii_lowercase(),
        };
        let correct = expected.contains(&input)
            || profile
                .active_romaji(lesson.target, self.pack.japanese_romaji())
                .is_some_and(|table| table.accepts_exact(word, &input));
        Ok(Answer { correct, expected })
    }

    pub(crate) fn mistake_source(
        &self,
        address: Address,
    ) -> Result<Option<Vec<passage_context::Line>>> {
        let unit = address
            .unit
            .ok_or_else(|| Failure::invalid("missing mistake word anchor"))?;
        let found = match self.find(&address.selection) {
            Ok((_, found)) => found,
            Err(error)
                if matches!(
                    error.code,
                    "invalid_request" | "revision_changed" | "resource_unavailable"
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let lesson = found.view();
        if !lesson
            .sentences
            .get(address.sentence)
            .and_then(|line| line.units.get(unit))
            .is_some_and(lexical)
        {
            return Ok(None);
        }
        match self.source_context(&found, address.sentence, None, CONTEXT_RADIUS) {
            Ok(context) => Ok(Some(context)),
            Err(error) if error.code == "resource_unavailable" => Ok(None),
            Err(error) => Err(error),
        }
    }
}

fn lexical(word: &Unit) -> bool {
    word.text.chars().any(char::is_alphabetic)
}
