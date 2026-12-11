use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use unicode_segmentation::UnicodeSegmentation;

use super::{Checkpoint, InputMode, InputProfile, Selection};
use crate::{Failure, Result, pack::LessonView};

const MATCHER_VERSION: &[u8] = b"typologue-practice-input-plan-v1";
const MAX_EVENTS: usize = 32;
const MAX_PARTIAL_BYTES: usize = 16_384;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub selection: Selection,
    pub session_id: String,
    pub expected_version: u64,
    pub mutation_id: String,
    #[serde(flatten)]
    pub(crate) progress: Progress,
    pub elapsed_ms: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Progress {
    plan_id: String,
    checkpoint: Cursor,
    completed: Vec<CompletedUnit>,
    tail_mistakes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tail_ime_offsets: Option<Vec<usize>>,
    accepted_delta: usize,
    error_delta: usize,
    last_rejected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    requested_status: Option<RequestedStatus>,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum RequestedStatus {
    InProgress,
    Paused,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Cursor {
    sentence: usize,
    unit: usize,
    typed: String,
    complete: bool,
}

impl Cursor {
    fn matches(&self, checkpoint: &Checkpoint) -> bool {
        self.sentence == checkpoint.sentence
            && self.unit == checkpoint.unit
            && self.typed == checkpoint.typed
            && self.complete == checkpoint.complete
    }
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct CompletedUnit {
    unit: usize,
    #[serde(default)]
    variant: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spelling: Option<String>,
    mistakes: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ime_offsets: Option<Vec<usize>>,
}

fn hash_text(hash: &mut Sha256, text: &str) {
    hash.update((text.len() as u64).to_le_bytes());
    hash.update(text.as_bytes());
}

pub(crate) fn plan_id(pack: &str, lesson: &LessonView<'_>, profile: InputProfile) -> String {
    plan_id_with_romaji(pack, lesson, profile, None)
}

pub(crate) fn plan_id_with_romaji(
    pack: &str,
    lesson: &LessonView<'_>,
    profile: InputProfile,
    romaji: Option<&crate::romaji::Table>,
) -> String {
    let mut hash = Sha256::new();
    hash.update(MATCHER_VERSION);
    for text in [
        pack,
        lesson.id.as_ref(),
        lesson.target,
        lesson.source,
        lesson.source_url.unwrap_or_default(),
        lesson.work_id.unwrap_or_default(),
    ] {
        hash_text(&mut hash, text);
    }
    hash.update(lesson.revision.to_le_bytes());
    hash.update((lesson.sentence_offset as u64).to_le_bytes());
    hash.update([
        u8::from(profile.mode == InputMode::JapaneseIme),
        u8::from(profile.lenient),
        u8::from(profile.auto_skip_punctuation),
    ]);
    hash.update((lesson.sentences.len() as u64).to_le_bytes());
    for sentence in lesson.sentences {
        hash_text(&mut hash, &sentence.text);
        hash.update((sentence.units.len() as u64).to_le_bytes());
        for unit in &sentence.units {
            hash_text(&mut hash, &unit.text);
            let keys = profile.keys(unit);
            hash.update((keys.len() as u64).to_le_bytes());
            for key in keys.iter() {
                hash_text(&mut hash, key);
            }
        }
    }
    if let Some(table) = profile.active_romaji(lesson.target, romaji) {
        hash.update(b"romaji:");
        hash_text(&mut hash, table.digest());
    }
    format!("{:x}", hash.finalize())
}

fn invalid_batch() -> Failure {
    Failure::invalid("invalid practice progress batch")
}

impl Progress {
    pub(crate) fn plan_id(&self) -> &str {
        &self.plan_id
    }

    pub(crate) fn pauses(&self) -> bool {
        self.requested_status == Some(RequestedStatus::Paused)
    }

    pub(crate) fn apply(
        &self,
        checkpoint: &mut Checkpoint,
        lesson: &LessonView<'_>,
        pack: &str,
        currently_paused: bool,
        elapsed_ms: u64,
        romaji: Option<&crate::romaji::Table>,
    ) -> Result<bool> {
        let total = self.validate_bounds()?;
        if self.plan_id != plan_id_with_romaji(pack, lesson, checkpoint.profile(), romaji) {
            return Err(Failure::new(
                "version_conflict",
                true,
                "reopen study to load its current input plan",
            ));
        }
        if checkpoint.complete {
            return Err(invalid_batch());
        }
        let sequence = checkpoint
            .sequence
            .checked_add(1)
            .ok_or_else(invalid_batch)?;
        if total == 0 {
            let transition = match self.requested_status {
                Some(RequestedStatus::InProgress) => currently_paused && elapsed_ms == 0,
                Some(RequestedStatus::Paused) => !currently_paused,
                None => false,
            };
            if !transition
                || !self.checkpoint.matches(checkpoint)
                || self.last_rejected
                || self
                    .tail_ime_offsets
                    .as_ref()
                    .is_some_and(|offsets| !offsets.is_empty())
            {
                return Err(invalid_batch());
            }
            checkpoint.sequence = sequence;
            return Ok(false);
        }
        let start_sentence = checkpoint.sentence;
        let mut remaining = self.accepted_delta;
        for (index, completion) in self.completed.iter().enumerate() {
            if checkpoint.sentence != start_sentence || checkpoint.unit != completion.unit {
                return Err(invalid_batch());
            }
            let unit = &lesson.sentences[start_sentence].units[checkpoint.unit];
            let profile = checkpoint.profile();
            let keys = profile.keys(unit);
            let mut single_n_boundary = false;
            let spelling = if let Some(spelling) = completion.spelling.as_deref() {
                let table = profile
                    .active_romaji(lesson.target, romaji)
                    .ok_or_else(invalid_batch)?;
                if spelling.len() > MAX_PARTIAL_BYTES {
                    return Err(invalid_batch());
                }
                if !table.accepts_exact(unit, spelling) {
                    let next_unit = lesson.sentences[start_sentence]
                        .units
                        .get(checkpoint.unit + 1);
                    let next_first_char =
                        if let Some(next_completion) = self.completed.get(index + 1) {
                            next_completion
                                .spelling
                                .as_deref()
                                .and_then(|s| s.chars().next())
                                .or_else(|| {
                                    next_unit.and_then(|next| {
                                        profile
                                            .keys(next)
                                            .get(next_completion.variant)
                                            .and_then(|s| s.chars().next())
                                    })
                                })
                        } else {
                            self.checkpoint.typed.chars().next()
                        };
                    let valid_elision = table.is_single_n_elision(unit, spelling)
                        && next_unit.is_some_and(|next| !profile.keys(next).is_empty())
                        && next_first_char.is_some_and(|ch| {
                            let mut buf = [0_u8; 4];
                            table.allows_single_n_before_key(ch.encode_utf8(&mut buf))
                        });
                    if !valid_elision {
                        return Err(invalid_batch());
                    }
                    single_n_boundary = true;
                }
                spelling
            } else {
                keys.get(completion.variant)
                    .map(String::as_str)
                    .ok_or_else(invalid_batch)?
            };
            checkpoint.record_mistakes(completion.mistakes)?;
            let advanced = apply_suffix(
                checkpoint,
                lesson,
                spelling,
                completion.ime_offsets.as_deref(),
                &mut remaining,
                romaji,
            )?;
            if single_n_boundary {
                if advanced || checkpoint.typed != spelling {
                    return Err(invalid_batch());
                }
                checkpoint
                    .skipped
                    .remove(&(checkpoint.sentence, checkpoint.unit));
                checkpoint.finish_unit(lesson);
            } else if !advanced {
                return Err(invalid_batch());
            }
        }
        let tail_start = remaining;
        if checkpoint.sentence == start_sentence {
            if apply_suffix(
                checkpoint,
                lesson,
                &self.checkpoint.typed,
                self.tail_ime_offsets.as_deref(),
                &mut remaining,
                romaji,
            )? {
                return Err(invalid_batch());
            }
            checkpoint.record_mistakes(self.tail_mistakes)?;
        } else if self.tail_mistakes != 0
            || self
                .tail_ime_offsets
                .as_ref()
                .is_some_and(|offsets| !offsets.is_empty())
        {
            return Err(invalid_batch());
        }
        let tail_accepted = remaining < tail_start;
        if remaining != 0
            || !self.checkpoint.matches(checkpoint)
            || self.pauses() && checkpoint.complete
            || (self.tail_mistakes == 0 && self.last_rejected)
            || (self.tail_mistakes > 0 && !tail_accepted && !self.last_rejected)
        {
            return Err(invalid_batch());
        }
        checkpoint.sequence = sequence;
        Ok(self.last_rejected)
    }

    fn validate_bounds(&self) -> Result<usize> {
        let total = self
            .accepted_delta
            .checked_add(self.error_delta)
            .ok_or_else(invalid_batch)?;
        if total > MAX_EVENTS
            || self.completed.len() > self.accepted_delta
            || self.checkpoint.typed.len() > MAX_PARTIAL_BYTES
            || self.plan_id.len() != 64
            || !self
                .plan_id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid_batch());
        }
        let errors = self
            .completed
            .iter()
            .try_fold(self.tail_mistakes, |total, unit| {
                total.checked_add(unit.mistakes)
            });
        if errors != Some(self.error_delta) {
            return Err(invalid_batch());
        }
        Ok(total)
    }
}

fn apply_suffix(
    checkpoint: &mut Checkpoint,
    lesson: &LessonView<'_>,
    spelling: &str,
    offsets: Option<&[usize]>,
    remaining: &mut usize,
    romaji: Option<&crate::romaji::Table>,
) -> Result<bool> {
    let suffix = spelling
        .strip_prefix(&checkpoint.typed)
        .ok_or_else(invalid_batch)?;
    let prefix_bytes = checkpoint.typed.len();
    let mode = checkpoint.profile().mode;
    let origin = (checkpoint.sentence, checkpoint.unit);
    let mut advanced = false;
    let mut apply = |key: &str| -> Result<()> {
        if advanced || *remaining == 0 || checkpoint.apply_plan_key(lesson, key, romaji)? {
            return Err(invalid_batch());
        }
        *remaining -= 1;
        advanced = (checkpoint.sentence, checkpoint.unit) != origin;
        Ok(())
    };
    if mode == InputMode::JapaneseIme
        && let Some(offsets) = offsets
    {
        let mut start = prefix_bytes;
        for &end in offsets {
            let key = spelling
                .get(start..end)
                .filter(|fragment| !fragment.is_empty())
                .ok_or_else(invalid_batch)?;
            apply(key)?;
            start = end;
        }
        if start != spelling.len() {
            return Err(invalid_batch());
        }
    } else {
        if offsets.is_some_and(|offsets| !offsets.is_empty()) {
            return Err(invalid_batch());
        }
        for key in suffix.graphemes(true) {
            apply(key)?;
        }
    }
    Ok(advanced)
}
