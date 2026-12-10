use std::{collections::BTreeMap, sync::LazyLock};

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Failure, Result,
    pack::{LessonView, Sentence},
    practice::{Checkpoint, InputMode, InputProfile},
};

pub const MAX_TARGET: usize = 10_000;
const SAMPLE_LIMIT: usize = 32;
const TIMING_PROFILE: &str = "direct-foreground-v1";

fn timing_profile(profile: InputProfile) -> &'static str {
    match (profile.mode, profile.lenient, profile.auto_skip_punctuation) {
        (InputMode::JapaneseIme, _, true) => "ime-foreground-v1",
        (InputMode::JapaneseIme, _, false) => "ime-punctuation-foreground-v1",
        (InputMode::Direct, false, true) => "direct-strict-foreground-v1",
        (InputMode::Direct, false, false) => "direct-strict-punctuation-foreground-v1",
        (InputMode::Direct, true, false) => "direct-punctuation-foreground-v1",
        (InputMode::Direct, true, true) => TIMING_PROFILE,
    }
}

#[derive(Clone, Copy, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Unit {
    #[default]
    Characters,
    Words,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub quantity: usize,
    pub unit: Unit,
    #[serde(default)]
    pub prefer_over_target: bool,
}

pub type Targets = BTreeMap<String, Target>;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetTarget {
    pub language: String,
    pub quantity: usize,
    pub unit: Unit,
    pub prefer_over_target: Option<bool>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Defaults {
    default_target: Target,
    targets_by_language: BTreeMap<String, Target>,
}

impl Defaults {
    pub fn target(&self, language: &str) -> Target {
        self.targets_by_language
            .get(language)
            .copied()
            .unwrap_or(self.default_target)
    }
}

pub static DEFAULTS: LazyLock<Defaults> = LazyLock::new(|| {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Settings {
        daily_study: Defaults,
    }
    serde_json::from_str::<Settings>(include_str!("../../shared/configs/default_settings.json"))
        .expect("invalid bundled daily-study defaults")
        .daily_study
});

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EstimateRequest {
    pub language: String,
    pub quantity: usize,
    pub unit: Unit,
    #[serde(default)]
    pub input_profile: InputProfile,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    min_minutes: usize,
    max_minutes: usize,
    personalized: bool,
}

pub struct Rates {
    low: f64,
    high: f64,
    personalized: bool,
}

impl Rates {
    pub fn estimate(&self, quantity: usize) -> Estimate {
        let minutes = |rate: f64| (rate * quantity as f64 / 60.0).round() as usize;
        let min_minutes = minutes(self.low).max(1);
        Estimate {
            min_minutes,
            max_minutes: minutes(self.high).max(min_minutes),
            personalized: self.personalized,
        }
    }
}

pub fn character_count(text: &str) -> usize {
    character_spans(text).count()
}

pub(crate) fn character_spans(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.grapheme_indices(true)
        .filter(|(_, cluster)| !cluster.chars().all(char::is_whitespace))
}

pub(crate) fn lexical_unit(text: &str) -> bool {
    text.chars().any(char::is_alphanumeric)
}

pub fn word_count(sentence: &Sentence, language: &str) -> usize {
    if language == "ja" {
        return sentence
            .units
            .iter()
            .filter(|unit| lexical_unit(&unit.text))
            .count();
    }
    sentence.text.unicode_words().count()
}

impl Unit {
    pub fn count(self, sentence: &Sentence, language: &str) -> usize {
        match self {
            Self::Characters => character_count(&sentence.text),
            Self::Words => word_count(sentence, language),
        }
    }
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS daily_study_targets (
            singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
            overrides TEXT NOT NULL,
            restored INTEGER NOT NULL CHECK (restored IN (0, 1))
        );
        CREATE TABLE IF NOT EXISTS pace_observations (
            id INTEGER PRIMARY KEY,
            language TEXT NOT NULL,
            profile TEXT NOT NULL,
            typed_characters INTEGER NOT NULL,
            typed_words INTEGER NOT NULL,
            characters INTEGER NOT NULL,
            words INTEGER NOT NULL,
            elapsed_ms INTEGER NOT NULL
        );
        CREATE INDEX IF NOT EXISTS pace_recent
            ON pace_observations (language, profile, id DESC);",
    )
    .map_err(Failure::storage)
}

fn target_record(db: &Connection) -> Result<Option<(Targets, bool)>> {
    let value = db
        .query_row(
            "SELECT overrides, restored FROM daily_study_targets WHERE singleton = 1",
            [],
            |row| Ok((row.get::<_, String>(0)?, row.get(1)?)),
        )
        .optional()
        .map_err(Failure::storage)?;
    value
        .map(|(value, restored)| {
            Ok((
                serde_json::from_str(&value).map_err(Failure::storage)?,
                restored,
            ))
        })
        .transpose()
}

pub fn saved_targets(db: &Connection) -> Result<Option<Targets>> {
    Ok(target_record(db)?.map(|(targets, _)| targets))
}

pub fn saved_target(db: &Connection, language: &str) -> Result<Target> {
    Ok(saved_targets(db)?
        .and_then(|targets| targets.get(language).copied())
        .unwrap_or_else(|| DEFAULTS.target(language)))
}

fn store_targets(db: &Connection, targets: &Targets, restored: bool) -> Result<()> {
    let value = serde_json::to_string(targets).map_err(Failure::storage)?;
    db.execute(
        "INSERT INTO daily_study_targets (singleton, overrides, restored) VALUES (1, ?1, ?2)
         ON CONFLICT (singleton) DO UPDATE SET overrides = excluded.overrides,
           restored = MAX(daily_study_targets.restored, excluded.restored)",
        params![value, restored],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

pub fn migrate_targets(db: &Connection, legacy: Targets) -> Result<Targets> {
    let (mut targets, restored) = target_record(db)?.unwrap_or_default();
    if !restored && !legacy.is_empty() {
        let count = targets.len();
        for (language, target) in legacy {
            targets.entry(language).or_insert(target);
        }
        if targets.len() != count {
            store_targets(db, &targets, false)?;
        }
    }
    Ok(targets)
}

pub fn restore_targets(db: &Connection, targets: &Targets) -> Result<()> {
    store_targets(db, targets, true)
}

pub fn set_target(db: &Connection, request: SetTarget) -> Result<Target> {
    let mut targets = saved_targets(db)?.unwrap_or_default();
    let current = targets
        .get(&request.language)
        .copied()
        .unwrap_or_else(|| DEFAULTS.target(&request.language));
    let target = Target {
        quantity: request.quantity,
        unit: request.unit,
        prefer_over_target: request
            .prefer_over_target
            .unwrap_or(current.prefer_over_target),
    };
    targets.insert(request.language, target);
    store_targets(db, &targets, false)?;
    Ok(target)
}

pub fn finish_sentence(
    db: &Connection,
    lesson: &LessonView<'_>,
    previous: &Checkpoint,
    current: &mut Checkpoint,
) -> Result<()> {
    current.pace_sentence_started_ms = Some(current.elapsed_ms);
    let Some(started) = previous.pace_sentence_started_ms else {
        return Ok(());
    };
    if current.sentence != previous.sentence + 1
        || previous.sentence_retried
        || previous.sentence_skipped()
        || current
            .skipped
            .iter()
            .any(|&(sentence, _)| sentence == previous.sentence)
    {
        return Ok(());
    }

    let sentence = &lesson.sentences[previous.sentence];
    let input_profile = previous.profile();
    let storage_profile = timing_profile(input_profile);
    let characters = character_count(&sentence.text);
    let words = word_count(sentence, lesson.target);
    let typed_characters = sentence
        .units
        .iter()
        .filter(|unit| !input_profile.keys(unit).is_empty())
        .map(|unit| character_count(&unit.text))
        .sum::<usize>();
    let typed_words = sentence
        .units
        .iter()
        .filter(|unit| lexical_unit(&unit.text) && !input_profile.keys(unit).is_empty())
        .count()
        .min(words);
    let elapsed_ms = current.elapsed_ms.saturating_sub(started);
    if typed_characters < 6
        || elapsed_ms < 1_000
        || elapsed_ms > (characters as u64).saturating_mul(30_000)
        || typed_characters < characters.div_ceil(2)
    {
        return Ok(());
    }
    db.execute(
        "INSERT INTO pace_observations
           (language, profile, typed_characters, typed_words, characters, words, elapsed_ms)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            lesson.target,
            storage_profile,
            typed_characters,
            typed_words,
            characters,
            words,
            elapsed_ms
        ],
    )
    .map_err(Failure::storage)?;
    db.execute(
        "DELETE FROM pace_observations WHERE language = ?1 AND profile = ?2 AND id IN (
            SELECT id FROM pace_observations
            WHERE language = ?1 AND profile = ?2 ORDER BY id DESC LIMIT -1 OFFSET ?3
        )",
        params![lesson.target, storage_profile, SAMPLE_LIMIT],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

pub fn estimate(
    db: &Connection,
    language: &str,
    quantity: usize,
    unit: Unit,
    profile: InputProfile,
) -> Result<Estimate> {
    Ok(rates(db, language, unit, profile)?.estimate(quantity))
}

pub fn rates(db: &Connection, language: &str, unit: Unit, profile: InputProfile) -> Result<Rates> {
    let mut statement = db
        .prepare(
            "SELECT characters, words, elapsed_ms FROM pace_observations
             WHERE language = ?1 AND profile = ?2 ORDER BY id DESC LIMIT ?3",
        )
        .map_err(Failure::storage)?;
    let samples = statement
        .query_map(
            params![
                language,
                timing_profile(profile.for_language(language)),
                SAMPLE_LIMIT
            ],
            |row| {
                let count: usize = row.get(match unit {
                    Unit::Characters => 0,
                    Unit::Words => 1,
                })?;
                let time: u64 = row.get(2)?;
                Ok((count, time))
            },
        )
        .map_err(Failure::storage)?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Failure::storage)?;
    let mut seconds = samples
        .into_iter()
        .filter(|&(count, _)| count > 0)
        .map(|(count, time)| time as f64 / (1_000.0 * count as f64))
        .collect::<Vec<_>>();
    seconds.sort_by(f64::total_cmp);
    let (mut low, mut high) = match (language, unit) {
        ("ja", Unit::Characters) => (1.5, 2.0),
        ("ja", Unit::Words) => (3.5, 5.5),
        (_, Unit::Characters) => (0.55, 0.85),
        (_, Unit::Words) => (2.5, 4.0),
    };
    let personalized = seconds.len() >= 3;
    if personalized {
        let last = seconds.len() - 1;
        let center = seconds[last / 2].midpoint(seconds[seconds.len() / 2]);
        let weight = seconds.len() as f64 / (seconds.len() + 4) as f64;
        let observed_low = seconds[last / 4].min(center * 0.85);
        let observed_high = seconds[last * 3 / 4].max(center * 1.15);
        low += weight * (observed_low - low);
        high += weight * (observed_high - high);
    }
    Ok(Rates {
        low,
        high,
        personalized,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_extended_graphemes_and_excludes_whitespace() {
        assert_eq!(
            character_count("a\u{301} \r\n\u{1f469}\u{200d}\u{1f52c}"),
            2
        );
    }

    #[test]
    fn estimate_blends_recent_samples_for_the_same_language_and_unit() {
        let db = Connection::open_in_memory().unwrap();
        initialize(&db).unwrap();
        let profile = InputProfile::default();
        let default = estimate(&db, "ja", 240, Unit::Characters, profile).unwrap();
        assert_eq!((default.min_minutes, default.max_minutes), (6, 8));
        assert!(!default.personalized);

        for duration in [39_000, 40_000, 41_000, 285_000] {
            db.execute(
                "INSERT INTO pace_observations VALUES (NULL, 'ja', ?1, 10, 3, 10, 3, ?2)",
                params![TIMING_PROFILE, duration],
            )
            .unwrap();
        }
        let adapted = estimate(&db, "ja", 240, Unit::Characters, profile).unwrap();
        assert!(adapted.personalized);
        assert!(adapted.min_minutes > default.max_minutes);
        assert!(adapted.max_minutes < 30);
        assert!(
            !estimate(&db, "en", 100, Unit::Words, profile)
                .unwrap()
                .personalized
        );
        let ime = InputProfile {
            mode: InputMode::JapaneseIme,
            ..profile
        };
        assert!(
            !estimate(&db, "ja", 240, Unit::Characters, ime)
                .unwrap()
                .personalized
        );
        assert_ne!(
            adapted.max_minutes,
            estimate(&db, "ja", 240, Unit::Words, profile)
                .unwrap()
                .max_minutes
        );
    }
}
