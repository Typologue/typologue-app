use std::{borrow::Cow, collections::BTreeSet};

use icu_normalizer::ComposingNormalizer;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Failure, Result,
    pack::{LessonView, Unit},
};

pub(crate) mod metrics;
mod mutation;
mod progress;
pub(crate) mod sessions;
pub(crate) use mutation::{MutationAddress, MutationReceipt};
pub(crate) use progress::{Request as SaveProgress, plan_id, plan_id_with_romaji};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InputMode {
    #[default]
    Direct,
    JapaneseIme,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InputProfile {
    pub mode: InputMode,
    pub lenient: bool,
    pub auto_skip_punctuation: bool,
}

impl Default for InputProfile {
    fn default() -> Self {
        Self {
            mode: InputMode::Direct,
            lenient: true,
            auto_skip_punctuation: true,
        }
    }
}

impl InputProfile {
    pub fn for_language(self, language: &str) -> Self {
        if language == "ja" {
            self
        } else {
            Self {
                auto_skip_punctuation: self.auto_skip_punctuation,
                ..Self::default()
            }
        }
    }

    pub fn active_romaji<'a>(
        self,
        language: &str,
        romaji: Option<&'a crate::romaji::Table>,
    ) -> Option<&'a crate::romaji::Table> {
        (language == "ja" && self.mode == InputMode::Direct && self.lenient)
            .then_some(romaji)
            .flatten()
    }

    pub fn keys(self, unit: &Unit) -> Cow<'_, [String]> {
        if self.mode == InputMode::JapaneseIme {
            return if unit.text.chars().any(char::is_alphanumeric)
                || (!self.auto_skip_punctuation && unit.text.chars().all(is_punctuation))
            {
                let nfc = ComposingNormalizer::new_nfc();
                Cow::Owned(vec![nfc.normalize(&unit.text).into_owned()])
            } else {
                Cow::Borrowed(&[])
            };
        }
        if !unit.keys.is_empty() {
            return Cow::Borrowed(if self.lenient {
                &unit.keys
            } else {
                &unit.keys[..1]
            });
        }
        if !self.auto_skip_punctuation
            && let Some(spelling) = unit
                .text
                .chars()
                .map(punctuation_key)
                .collect::<Option<String>>()
            && !spelling.is_empty()
        {
            return Cow::Owned(vec![spelling]);
        }
        Cow::Borrowed(&[])
    }
}

fn punctuation_key(character: char) -> Option<char> {
    Some(match character {
        '\u{3002}' | '\u{ff0e}' => '.',
        '\u{3001}' | '\u{ff0c}' => ',',
        '\u{ff01}' => '!',
        '\u{ff1f}' => '?',
        '\u{300c}' | '\u{300e}' => '[',
        '\u{300d}' | '\u{300f}' => ']',
        '\u{ff08}' => '(',
        '\u{ff09}' => ')',
        '\u{ff1a}' => ':',
        '\u{ff1b}' => ';',
        '\u{2013}' | '\u{2014}' => '-',
        '\u{2018}' | '\u{2019}' => '\'',
        '\u{201c}' | '\u{201d}' => '"',
        ascii if ascii.is_ascii_punctuation() => ascii,
        _ => return None,
    })
}

fn is_punctuation(character: char) -> bool {
    punctuation_key(character).is_some() || matches!(character, '\u{2026}' | '\u{30fb}')
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub sequence: u64,
    pub sentence: usize,
    pub unit: usize,
    pub typed: String,
    pub accepted: usize,
    pub errors: usize,
    pub complete: bool,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub reached_unit: usize,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub skipped: BTreeSet<(usize, usize)>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub mistyped: BTreeSet<(usize, usize)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mistake_counts: Vec<[usize; 3]>,
    #[serde(default)]
    pub sentence_retried: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pace_sentence_started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_profile: Option<InputProfile>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StoredCheckpoint {
    #[serde(flatten)]
    pub(crate) checkpoint: Checkpoint,
    #[serde(default)]
    pub(crate) latest_mutation: Option<MutationReceipt>,
    #[serde(default)]
    pub(crate) practice_session: Option<sessions::Metadata>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Edit<'a> {
    Key(&'a str),
    Restart,
    RetrySentence,
    SkipWord,
    SavePracticeProgress(&'a progress::Progress),
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub track_id: String,
    pub lesson_id: String,
    pub revision: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Configure {
    pub selection: Selection,
    pub input_profile: InputProfile,
}

impl Checkpoint {
    pub fn profile(&self) -> InputProfile {
        self.input_profile.unwrap_or_default()
    }

    pub fn pin(&mut self, lesson: &LessonView<'_>, profile: InputProfile) -> bool {
        if self.sequence != 0 || self.input_profile.is_some() {
            return false;
        }
        let session_id = self.session_id.take();
        *self = Self::with_profile(lesson, 0, Some(profile.for_language(lesson.target)));
        self.session_id = session_id;
        true
    }

    pub(crate) fn valid_for(&self, lesson: &LessonView<'_>) -> bool {
        let known_anchor = |&(sentence, unit): &(usize, usize)| {
            lesson
                .sentences
                .get(sentence)
                .is_some_and(|line| unit < line.units.len())
        };
        if !self.skipped.iter().all(known_anchor)
            || !self.mistyped.iter().all(known_anchor)
            || !self.valid_mistake_counts()
        {
            return false;
        }
        if self.profile() != self.profile().for_language(lesson.target) {
            return false;
        }
        if self.complete {
            return self.sentence == lesson.sentences.len()
                && self.unit == 0
                && self.typed.is_empty();
        }
        lesson.sentences.get(self.sentence).is_some_and(|line| {
            self.reached_unit <= line.units.len() && self.unit < line.units.len()
        })
    }

    pub(crate) fn valid_mistake_counts(&self) -> bool {
        self.mistake_counts
            .windows(2)
            .all(|pair| pair[0][..2] < pair[1][..2])
            && self
                .mistake_counts
                .iter()
                .try_fold(0usize, |sum, &[sentence, unit, count]| {
                    if count == 0 || !self.mistyped.contains(&(sentence, unit)) {
                        return None;
                    }
                    sum.checked_add(count)
                })
                .is_some_and(|count| count <= self.errors)
    }

    pub fn load(db: &Connection, lesson: &LessonView<'_>, pack: &str) -> Result<Self> {
        Ok(Self::load_stored(db, lesson, pack)?.into_checkpoint(lesson))
    }

    pub(crate) fn load_stored(
        db: &Connection,
        lesson: &LessonView<'_>,
        pack: &str,
    ) -> Result<StoredCheckpoint> {
        let stored: Option<String> = db.query_row(
            "SELECT value FROM checkpoints
             WHERE pack = ?1 AND lesson = ?3 AND revision = ?4
               AND (track = ?2 OR track LIKE ?2 || '-%')
             ORDER BY track = ?2 DESC,
                 json_extract(value, '$.complete') DESC,
                 json_extract(value, '$.sentence') DESC, json_extract(value, '$.unit') DESC,
                 length(json_extract(value, '$.typed')) DESC, json_extract(value, '$.sequence') DESC, track
             LIMIT 1",
            params![pack, lesson.target, lesson.id.as_ref(), lesson.revision],
            |row| row.get(0),
        ).optional().map_err(Failure::storage)?;
        let Some(value) = stored else {
            return Ok(StoredCheckpoint {
                checkpoint: Self::initial(lesson, 0),
                latest_mutation: None,
                practice_session: None,
            });
        };
        let state: StoredCheckpoint = serde_json::from_str(&value).map_err(Failure::storage)?;
        if !state.checkpoint.valid_for(lesson)
            || !state.valid_metadata()
            || !state.valid_scope(pack, lesson.target, &lesson.id, lesson.revision)
            || state.practice_session.as_ref().is_some_and(|session| {
                !session.valid_scope(lesson.target, &lesson.id, false, state.checkpoint.complete)
            })
        {
            return Err(Failure::storage(
                "invalid practice checkpoint or mutation receipt",
            ));
        }
        Ok(state)
    }

    pub(crate) fn ensure_session(&mut self, db: &Connection) -> Result<bool> {
        if self.session_id.is_some() {
            return Ok(false);
        }
        self.session_id = Some(
            db.query_row("SELECT lower(hex(randomblob(16)))", [], |row| row.get(0))
                .map_err(Failure::storage)?,
        );
        Ok(true)
    }

    pub fn save(&self, db: &Connection, lesson: &LessonView<'_>, pack: &str) -> Result<()> {
        self.save_state(db, lesson, pack, None, None)
    }

    pub(crate) fn save_state(
        &self,
        db: &Connection,
        lesson: &LessonView<'_>,
        pack: &str,
        receipt: Option<&MutationReceipt>,
        session: Option<&sessions::Metadata>,
    ) -> Result<()> {
        if pack == crate::articles::CHECKPOINT_SCOPE {
            crate::articles::offline::ensure_available(
                db,
                lesson.work_id.unwrap_or(lesson.id.as_ref()),
                lesson.revision,
            )?;
        }
        let value = self.storage_json(receipt, session)?;
        db.execute(
            "INSERT INTO checkpoints(pack, track, lesson, revision, value) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(pack, track, lesson, revision) DO UPDATE SET value = excluded.value",
            params![pack, lesson.target, lesson.id.as_ref(), lesson.revision, value],
        ).map_err(Failure::storage)?;
        Ok(())
    }

    pub(crate) fn storage_json(
        &self,
        receipt: Option<&MutationReceipt>,
        session: Option<&sessions::Metadata>,
    ) -> Result<String> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Value<'a> {
            #[serde(flatten)]
            checkpoint: &'a Checkpoint,
            #[serde(skip_serializing_if = "Option::is_none")]
            latest_mutation: Option<&'a MutationReceipt>,
            #[serde(skip_serializing_if = "Option::is_none")]
            practice_session: Option<&'a sessions::Metadata>,
        }
        serde_json::to_string(&Value {
            checkpoint: self,
            latest_mutation: receipt,
            practice_session: session,
        })
        .map_err(Failure::storage)
    }

    pub fn initial(lesson: &LessonView<'_>, sequence: u64) -> Self {
        Self::with_profile(lesson, sequence, None)
    }

    pub fn with_profile(
        lesson: &LessonView<'_>,
        sequence: u64,
        input_profile: Option<InputProfile>,
    ) -> Self {
        let mut state = Self {
            sequence,
            input_profile,
            pace_sentence_started_ms: Some(0),
            ..Self::default()
        };
        state.advance(lesson);
        state.reached_unit = state.unit;
        state
    }

    fn advance(&mut self, lesson: &LessonView<'_>) {
        while let Some(sentence) = lesson.sentences.get(self.sentence) {
            while let Some(unit) = sentence.units.get(self.unit) {
                if !self.profile().keys(unit).is_empty() {
                    return;
                }
                self.unit += 1;
            }
            self.sentence += 1;
            self.unit = 0;
        }
        self.complete = true;
    }

    fn finish_unit(&mut self, lesson: &LessonView<'_>) {
        let sentence = self.sentence;
        self.typed.clear();
        self.unit += 1;
        self.advance(lesson);
        if self.sentence == sentence {
            self.reached_unit = self.reached_unit.max(self.unit);
        } else {
            self.reached_unit = self.unit;
            self.sentence_retried = false;
        }
    }

    pub fn sentence_skipped(&self) -> bool {
        self.skipped
            .range((self.sentence, 0)..=(self.sentence, usize::MAX))
            .next()
            .is_some()
    }

    pub fn retry_sentence(&mut self, lesson: &LessonView<'_>) {
        if self.complete {
            return;
        }
        self.sequence += 1;
        self.unit = 0;
        self.typed.clear();
        self.sentence_retried = true;
        self.advance(lesson);
    }

    pub fn skip_word(&mut self, lesson: &LessonView<'_>) {
        if self.complete {
            return;
        }
        self.sequence += 1;
        if self.unit >= self.reached_unit {
            self.skipped.insert((self.sentence, self.unit));
        }
        self.finish_unit(lesson);
    }

    pub(crate) fn apply_with_romaji(
        &mut self,
        lesson: &LessonView<'_>,
        key: &str,
        romaji: Option<&crate::romaji::Table>,
    ) -> Result<bool> {
        let active = !self.complete;
        let rejected = self.match_key(lesson, key, true, romaji)?;
        if active {
            self.sequence += 1;
        }
        Ok(rejected)
    }

    fn apply_plan_key(
        &mut self,
        lesson: &LessonView<'_>,
        key: &str,
        romaji: Option<&crate::romaji::Table>,
    ) -> Result<bool> {
        self.match_key(lesson, key, false, romaji)
    }

    fn match_key(
        &mut self,
        lesson: &LessonView<'_>,
        key: &str,
        raw_input: bool,
        romaji: Option<&crate::romaji::Table>,
    ) -> Result<bool> {
        let profile = self.profile();
        let key = match profile.mode {
            InputMode::Direct
                if key.len() == 1 && (key.as_bytes()[0].is_ascii_graphic() || key == " ") =>
            {
                key
            }
            InputMode::JapaneseIme
                if (!raw_input || key.len() <= 64)
                    && key.graphemes(true).count() == 1
                    && !key.chars().any(char::is_control) =>
            {
                key
            }
            InputMode::Direct => return Err(Failure::invalid("expected one printable ASCII key")),
            InputMode::JapaneseIme => {
                return Err(Failure::invalid("expected a single committed grapheme"));
            }
        };
        if self.complete {
            return Ok(false);
        }

        let unit = &lesson.sentences[self.sentence].units[self.unit];
        let key = if profile.mode == InputMode::Direct
            && (lesson.target != "ko" || unit.text.is_ascii())
        {
            Cow::Owned(key.to_ascii_lowercase())
        } else {
            Cow::Borrowed(key)
        };
        let candidate = format!("{}{key}", self.typed);
        let candidate = if profile.mode == InputMode::JapaneseIme {
            ComposingNormalizer::new_nfc()
                .normalize(&candidate)
                .into_owned()
        } else {
            candidate
        };
        if let Some(table) = profile.active_romaji(lesson.target, romaji) {
            match table.match_unit(unit, &candidate) {
                crate::romaji::MatchOutcome::Complete { .. } => {
                    self.skipped.remove(&(self.sentence, self.unit));
                    self.accepted = self
                        .accepted
                        .checked_add(1)
                        .ok_or_else(|| Failure::storage("practice input total exhausted"))?;
                    self.finish_unit(lesson);
                    return Ok(false);
                }
                crate::romaji::MatchOutcome::Prefix => {
                    self.typed = candidate;
                    self.accepted = self
                        .accepted
                        .checked_add(1)
                        .ok_or_else(|| Failure::storage("practice input total exhausted"))?;
                    return Ok(false);
                }
                crate::romaji::MatchOutcome::Rejected => {
                    if table.is_single_n_elision(unit, &self.typed)
                        && table.allows_single_n_before_key(&key)
                        && let Some(next_unit) =
                            lesson.sentences[self.sentence].units.get(self.unit + 1)
                        && !profile.keys(next_unit).is_empty()
                    {
                        match table.match_unit(next_unit, &key) {
                            crate::romaji::MatchOutcome::Complete { .. } => {
                                self.skipped.remove(&(self.sentence, self.unit));
                                self.finish_unit(lesson);
                                self.skipped.remove(&(self.sentence, self.unit));
                                self.accepted = self.accepted.checked_add(1).ok_or_else(|| {
                                    Failure::storage("practice input total exhausted")
                                })?;
                                self.finish_unit(lesson);
                                return Ok(false);
                            }
                            crate::romaji::MatchOutcome::Prefix => {
                                self.skipped.remove(&(self.sentence, self.unit));
                                self.finish_unit(lesson);
                                self.typed = key.into_owned();
                                self.accepted = self.accepted.checked_add(1).ok_or_else(|| {
                                    Failure::storage("practice input total exhausted")
                                })?;
                                return Ok(false);
                            }
                            crate::romaji::MatchOutcome::Rejected => {}
                        }
                    }
                    self.record_mistakes(1)?;
                    return Ok(true);
                }
            }
        }
        let keys = profile.keys(unit);
        if keys.iter().any(|pattern| pattern == &candidate) {
            self.skipped.remove(&(self.sentence, self.unit));
            self.accepted = self
                .accepted
                .checked_add(1)
                .ok_or_else(|| Failure::storage("practice input total exhausted"))?;
            self.finish_unit(lesson);
            return Ok(false);
        }
        if keys.iter().any(|pattern| pattern.starts_with(&candidate)) {
            self.typed = candidate;
            self.accepted = self
                .accepted
                .checked_add(1)
                .ok_or_else(|| Failure::storage("practice input total exhausted"))?;
            return Ok(false);
        }
        self.record_mistakes(1)?;
        Ok(true)
    }

    fn record_mistakes(&mut self, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        self.errors = self
            .errors
            .checked_add(count)
            .ok_or_else(|| Failure::storage("practice mistake total exhausted"))?;
        let anchor = (self.sentence, self.unit);
        self.mistyped.insert(anchor);
        match self
            .mistake_counts
            .binary_search_by_key(&anchor, |item| (item[0], item[1]))
        {
            Ok(index) => self.mistake_counts[index][2] += count,
            Err(index) => self
                .mistake_counts
                .insert(index, [anchor.0, anchor.1, count]),
        }
        Ok(())
    }
}

impl StoredCheckpoint {
    pub(crate) fn valid_metadata(&self) -> bool {
        self.checkpoint
            .session_id
            .as_deref()
            .is_none_or(mutation::valid_id)
            && self
                .latest_mutation
                .as_ref()
                .is_none_or(|receipt| receipt.valid_for(&self.checkpoint))
            && self
                .practice_session
                .as_ref()
                .is_none_or(|session| session.valid_for(&self.checkpoint))
    }

    pub(crate) fn valid_scope(
        &self,
        pack: &str,
        target: &str,
        lesson: &str,
        revision: u32,
    ) -> bool {
        self.latest_mutation
            .as_ref()
            .is_none_or(|receipt| receipt.matches_scope(pack, target, lesson, revision))
    }

    pub(crate) fn into_checkpoint(self, lesson: &LessonView<'_>) -> Checkpoint {
        self.into_checkpoint_with_romaji(lesson, None)
    }

    pub(crate) fn into_checkpoint_with_romaji(
        mut self,
        lesson: &LessonView<'_>,
        romaji: Option<&crate::romaji::Table>,
    ) -> Checkpoint {
        self.checkpoint.normalize_with_romaji(lesson, romaji);
        self.checkpoint
    }
}

impl Checkpoint {
    pub(crate) fn normalize_with_romaji(
        &mut self,
        lesson: &LessonView<'_>,
        romaji: Option<&crate::romaji::Table>,
    ) {
        self.reached_unit = self.reached_unit.max(self.unit);
        if !self.typed.is_empty()
            && !self.complete
            && lesson
                .sentences
                .get(self.sentence)
                .and_then(|sentence| sentence.units.get(self.unit))
                .is_some_and(|unit| {
                    let profile = self.profile();
                    if let Some(table) = profile.active_romaji(lesson.target, romaji) {
                        !matches!(
                            table.match_unit(unit, &self.typed),
                            crate::romaji::MatchOutcome::Prefix
                        )
                    } else {
                        !profile
                            .keys(unit)
                            .iter()
                            .any(|key| key.starts_with(&self.typed))
                    }
                })
        {
            self.accepted = self
                .accepted
                .saturating_sub(self.typed.graphemes(true).count());
            self.typed.clear();
        }
        if !self.complete {
            let previous_sentence = self.sentence;
            self.advance(lesson);
            if previous_sentence == self.sentence {
                self.reached_unit = self.reached_unit.max(self.unit);
            } else {
                self.reached_unit = self.unit;
                self.sentence_retried = false;
            }
        }
    }
}
