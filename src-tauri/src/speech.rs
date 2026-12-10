use std::{borrow::Cow, fs::File, path::Path};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Address, Application, Failure, FoundLesson, OverviewAddress, OverviewPart, Result, articles,
    pack::{LessonView, OverviewVoice, Sentence, Unit},
    resource_install::inference::{self, ReleaseRequest},
};

pub(crate) const MAX_TEXT_BYTES: usize = 1_024;
pub(crate) const SAMPLES: [(&str, &str); 3] = [
    ("en", "Hello."),
    ("ja", "\u{3053}\u{3093}\u{306b}\u{3061}\u{306f}\u{3002}"),
    ("ko", "\u{c548}\u{b155}\u{d558}\u{c138}\u{c694}."),
];

pub trait Provider: Send + Sync {
    fn supports(&self, language: &str) -> bool;
    fn weights(&self) -> Vec<&Path>;
    fn synthesize(&self, language: &str, text: &str) -> Result<Vec<u8>>;
    fn render_release(&self, root: &Path, lease: &File, text: &str) -> Result<Vec<u8>>;
}

#[derive(Deserialize)]
pub struct Preview {
    language: String,
}

#[derive(Deserialize)]
pub struct NeuralPreview {
    #[serde(flatten)]
    release: ReleaseRequest,
    language: String,
}

#[derive(Serialize)]
pub(crate) struct Availability {
    sentences: Vec<bool>,
    words: Vec<Vec<bool>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct OverviewAvailability {
    passage_clip: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    sentence_clips: Option<Vec<usize>>,
    summary: bool,
}

impl Application {
    pub(crate) fn preview_system_voice(&self, request: &Preview) -> Result<String> {
        let language = request.language.as_str();
        self.audio(
            self.platform
                .synthesize_speech(language, sample(language)?)?,
        )
    }

    pub(crate) fn preview_neural_voice(&self, request: &NeuralPreview) -> Result<String> {
        let provider = self
            .platform
            .neural_speech()
            .ok_or_else(|| Failure::missing("Sherpa-ONNX speech runtime"))?;
        let sample = neural_sample(&request.language)?;
        let (root, lease) =
            inference::speech_for_preview(&self.data_root, &request.release, &request.language)?;
        self.audio(provider.render_release(&root, &lease, sample)?)
    }

    pub(crate) fn can_synthesize(&self, language: &str) -> bool {
        self.platform
            .neural_speech()
            .is_some_and(|voice| voice.supports(language))
            || self.platform.native_speech_available(language)
    }

    pub(crate) fn synthesize(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        if let Some(voice) = self
            .platform
            .neural_speech()
            .filter(|voice| voice.supports(language))
        {
            match voice.synthesize(language, text) {
                Ok(clip) => return Ok(clip),
                Err(error) if self.platform.native_speech_available(language) => {
                    eprintln!("neural speech failed: {error}");
                }
                Err(error) => return Err(error),
            }
        }
        self.platform.synthesize_speech(language, text)
    }

    pub(crate) fn native_speech(&self, lesson: &LessonView<'_>) -> Option<Availability> {
        self.can_synthesize(lesson.target).then(|| Availability {
            sentences: lesson
                .sentences
                .iter()
                .map(|sentence| text(lesson.target, sentence, None).is_some())
                .collect(),
            words: lesson
                .sentences
                .iter()
                .map(|sentence| {
                    (0..sentence.units.len())
                        .map(|unit| text(lesson.target, sentence, Some(unit)).is_some())
                        .collect()
                })
                .collect(),
        })
    }

    pub(crate) fn overview_speech(
        &self,
        found: &FoundLesson<'_>,
        lesson: &LessonView<'_>,
        native: Option<&Availability>,
    ) -> OverviewAvailability {
        let bundled = matches!(found, FoundLesson::Bundled(view, ..) if view.work_id.is_none());
        let passage_clip = bundled && self.pack.has_overview_voice(&lesson.id, "passage");
        let summary = self.editorial_summary_audio(lesson, bundled, || native.is_some());
        let mut playable = Vec::new();
        for (index, sentence) in lesson.sentences.iter().enumerate() {
            if (bundled && self.pack.has_voice(&lesson.id, index, None))
                || native.is_some_and(|availability| availability.sentences[index])
            {
                playable.push(index);
            } else if sentence.text.chars().any(char::is_alphanumeric) {
                playable.clear();
                break;
            }
        }
        OverviewAvailability {
            passage_clip,
            sentence_clips: (!playable.is_empty()).then_some(playable),
            summary,
        }
    }

    fn editorial_summary_audio(
        &self,
        lesson: &LessonView<'_>,
        bundled: bool,
        voice_available: impl FnOnce() -> bool,
    ) -> bool {
        lesson.summary.is_some_and(|summary| {
            (bundled && self.pack.has_overview_voice(&lesson.id, "summary"))
                || (voice_available() && self.summary_input(lesson.target, &summary.text).is_some())
        })
    }

    pub(crate) fn can_speak_editorial_summary(&self, found: &FoundLesson<'_>) -> bool {
        let lesson = found.view();
        let bundled = matches!(found, FoundLesson::Bundled(view, ..) if view.work_id.is_none());
        self.editorial_summary_audio(&lesson, bundled, || self.can_synthesize(lesson.target))
    }

    fn summary_input<'a>(&self, language: &str, summary: &'a str) -> Option<Cow<'a, str>> {
        if !usable(summary) {
            return None;
        }
        if language != "ja" {
            return Some(Cow::Borrowed(summary.trim()));
        }
        let dictionary = self.pack.dictionary_for("ja").ok()?;
        let (_, _, sentences) = articles::text::parse(
            summary,
            language,
            false,
            Some(&dictionary),
            self.pack.japanese_morphology(),
        )
        .ok()?;
        let mut spoken = String::new();
        for sentence in &sentences {
            if !spoken.is_empty() {
                spoken.push('\n');
            }
            spoken.push_str(&text(language, sentence, None)?);
        }
        usable(&spoken).then_some(Cow::Owned(spoken))
    }

    pub(crate) fn summary_speech_digest(&self, language: &str, text: &str) -> Option<String> {
        (self.can_synthesize(language) && self.summary_input(language, text).is_some())
            .then(|| summary_digest(text))
    }

    pub(crate) fn speak_overview(&self, address: &OverviewAddress) -> Result<String> {
        let (_, found) = self.find(&address.selection)?;
        self.speak_overview_found(&found, &address.part, address.summary_digest.as_deref())
    }

    pub(crate) fn speak_overview_found(
        &self,
        found: &FoundLesson<'_>,
        part: &OverviewPart,
        digest: Option<&str>,
    ) -> Result<String> {
        let lesson = found.view();
        let bundled = matches!(found, FoundLesson::Bundled(view, ..) if view.work_id.is_none());
        let part_name = match part {
            OverviewPart::Passage if digest.is_some() => {
                return Err(Failure::invalid("unexpected summary digest"));
            }
            OverviewPart::Passage => "passage",
            OverviewPart::Summary => "summary",
        };
        let clip_error = if bundled && digest.is_none() {
            match self
                .pack
                .overview_voice(&lesson.id, part_name)
                .and_then(|clip| match clip {
                    OverviewVoice::OriginalMp3(clip) => {
                        Ok(format!("data:audio/mpeg;base64,{}", STANDARD.encode(clip)))
                    }
                    OverviewVoice::PcmWave(clip) => self.audio(clip),
                }) {
                Ok(recorded) => return Ok(recorded),
                Err(error) => error,
            }
        } else {
            Failure::missing("overview voice clip")
        };
        if matches!(part, OverviewPart::Passage) || !self.can_synthesize(lesson.target) {
            return Err(clip_error);
        }
        let generated;
        let summary = if let Some(digest) = digest {
            let analysis = self
                .analysis
                .as_ref()
                .ok_or_else(|| Failure::missing("generated summary"))?;
            {
                let db = self.storage()?;
                generated = analysis.cached_overview(
                    &db,
                    found.checkpoint_scope(self.pack.identity().0),
                    &lesson,
                    digest,
                    self.pack
                        .tracks()
                        .iter()
                        .filter(|track| track.target == lesson.target)
                        .map(|track| track.reference.as_str()),
                )?;
            }
            generated
                .as_deref()
                .filter(|text| digest == summary_digest(text))
                .ok_or_else(|| Failure::missing("selected generated summary"))?
        } else {
            &lesson.summary.ok_or(clip_error)?.text
        };
        let input = self
            .summary_input(lesson.target, summary)
            .ok_or_else(|| Failure::missing("summary pronunciation"))?;
        self.audio(self.synthesize(lesson.target, &input)?)
    }

    pub(crate) fn can_speak_address(
        &self,
        found: &FoundLesson<'_>,
        sentence: usize,
        unit: Option<usize>,
    ) -> bool {
        let lesson = found.view();
        lesson.sentences.get(sentence).is_some_and(|line| {
            if unit.is_some_and(|index| index >= line.units.len()) {
                return false;
            }
            if matches!(found, FoundLesson::Bundled(view, ..) if view.work_id.is_none())
                && self.pack.has_voice(&lesson.id, sentence, unit)
            {
                return true;
            }
            self.can_synthesize(lesson.target) && text(lesson.target, line, unit).is_some()
        })
    }

    pub(crate) fn speak(&self, address: &Address) -> Result<String> {
        let (_, found) = self.find(&address.selection)?;
        self.speak_found(&found, address.sentence, address.unit)
    }

    pub(crate) fn speak_found(
        &self,
        found: &FoundLesson<'_>,
        sentence: usize,
        unit: Option<usize>,
    ) -> Result<String> {
        let lesson = found.view();
        let line = lesson
            .sentences
            .get(sentence)
            .ok_or_else(|| Failure::invalid("invalid sentence address"))?;
        if unit.is_some_and(|index| index >= line.units.len()) {
            return Err(Failure::invalid("invalid word address"));
        }
        let clip_error = if matches!(found, FoundLesson::Bundled(view, ..) if view.work_id.is_none())
        {
            match self
                .pack
                .voice(&lesson.id, sentence, unit)
                .and_then(|clip| self.audio(clip))
            {
                Ok(recorded) => return Ok(recorded),
                Err(error) => error,
            }
        } else {
            Failure::missing("voice clip")
        };
        if self.can_synthesize(lesson.target)
            && let Some(input) = text(lesson.target, line, unit)
        {
            return self.audio(self.synthesize(lesson.target, &input)?);
        }
        Err(clip_error)
    }
}

pub(crate) fn sample(language: &str) -> Result<&'static str> {
    SAMPLES
        .iter()
        .find_map(|&(tag, text)| (tag == language).then_some(text))
        .ok_or_else(|| Failure::invalid("unknown speech preview language"))
}

pub(crate) fn neural_sample(language: &str) -> Result<&'static str> {
    if language == "ja" {
        // Use the pinned reading of the opening of I Am a Cat, including the topic particle.
        return Ok(
            "\u{308f}\u{304c}\u{306f}\u{3044}\u{308f}\u{306d}\u{3053}\u{3067}\u{3042}\u{308b}\u{3002}",
        );
    }
    sample(language)
}

pub(crate) fn summary_digest(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}

fn text<'a>(language: &str, sentence: &'a Sentence, unit: Option<usize>) -> Option<Cow<'a, str>> {
    if let Some(index) = unit {
        let token = sentence.units.get(index)?;
        let text = if language == "ja" {
            japanese_unit(token)?
        } else {
            &token.text
        };
        return usable(text).then(|| Cow::Borrowed(text.trim()));
    }
    if language != "ja" {
        return usable(&sentence.text).then(|| Cow::Borrowed(sentence.text.trim()));
    }
    let mut reading = String::new();
    for unit in &sentence.units {
        let part = japanese_unit(unit)?;
        if part.len() > MAX_TEXT_BYTES - reading.len() {
            return None;
        }
        reading.push_str(part);
    }
    usable(&reading).then(|| Cow::Owned(reading.trim().to_owned()))
}

fn usable(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= MAX_TEXT_BYTES
        && text.chars().any(char::is_alphanumeric)
        && text
            .chars()
            .all(|ch| !ch.is_control() || matches!(ch, '\t' | '\r' | '\n'))
}

fn japanese_unit(unit: &Unit) -> Option<&str> {
    let pinned = match (unit.text.as_str(), unit.pronunciation.as_deref()) {
        ("\u{306f}", Some("wa" | "\u{308f}")) => Some("\u{308f}"),
        ("\u{3078}", Some("e" | "\u{3048}")) => Some("\u{3048}"),
        ("\u{3092}", Some("o" | "\u{304a}")) => Some("\u{304a}"),
        (_, Some(reading)) if kana_reading(reading) => Some(reading),
        _ => None,
    };
    let spoken = pinned
        .or(unit.speech_reading.as_deref())
        .or_else(|| {
            unit.reading
                .as_deref()
                .filter(|reading| kana_reading(reading))
        })
        .unwrap_or(&unit.text);
    (!spoken.chars().any(han)).then_some(spoken)
}

fn kana_reading(text: &str) -> bool {
    fn kana(ch: char) -> bool {
        matches!(ch, '\u{3041}'..='\u{309f}' | '\u{30a1}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}' | '\u{ff66}'..='\u{ff9f}' | '\u{1b000}'..='\u{1b16f}')
    }
    text.chars().any(kana) && text.chars().all(|ch| kana(ch) || ch == ' ')
}

fn han(ch: char) -> bool {
    matches!(ch, '\u{2e80}'..='\u{2fdf}' | '\u{3005}'..='\u{3007}' | '\u{3038}'..='\u{303b}'
        | '\u{3400}'..='\u{9fff}' | '\u{f900}'..='\u{faff}' | '\u{20000}'..='\u{3ffff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sentence(tokens: &[(&str, Option<&str>, Option<&str>)]) -> Sentence {
        Sentence {
            text: tokens.iter().map(|(text, ..)| *text).collect(),
            units: tokens
                .iter()
                .map(|(text, reading, pronunciation)| Unit {
                    text: (*text).into(),
                    reading: reading.map(str::to_owned),
                    romaji: None,
                    pronunciation: pronunciation.map(str::to_owned),
                    speech_reading: None,
                    japanese_lexical: None,
                    gloss_senses: Default::default(),
                    keys: Vec::new(),
                    gloss: Default::default(),
                })
                .collect(),
            speaker: None,
            translations: Default::default(),
            grammar: Vec::new(),
            paragraph_end: false,
        }
    }

    #[test]
    fn native_text_uses_exact_pinned_japanese_readings_and_particle_pronunciation() {
        let line = sentence(&[
            ("\u{732b}", Some("\u{306d}\u{3053}"), None),
            ("\u{306f}", Some("\u{306f}"), Some("wa")),
            ("\u{99c5}", Some("\u{3048}\u{304d}"), None),
            ("\u{3078}", None, Some("e")),
            ("\u{3002}", None, None),
        ]);
        assert_eq!(
            text("ja", &line, None).as_deref(),
            Some("\u{306d}\u{3053}\u{308f}\u{3048}\u{304d}\u{3048}\u{3002}")
        );
        assert_eq!(
            text("ja", &line, Some(0)).as_deref(),
            Some("\u{306d}\u{3053}")
        );
        assert_eq!(text("ja", &line, Some(1)).as_deref(), Some("\u{308f}"));
        assert!(text("ja", &line, Some(4)).is_none());
        assert!(text("ja", &line, Some(5)).is_none());
        let line = sentence(&[("\u{3092}", None, Some("o")), ("\u{306f}", None, None)]);
        assert_eq!(text("ja", &line, None).as_deref(), Some("\u{304a}\u{306f}"));

        let mut line = sentence(&[
            (
                "\u{9ad8}\u{6821}",
                Some("\u{3053}\u{3046}\u{3053}\u{3046}"),
                None,
            ),
            ("\u{3002}", None, None),
        ]);
        line.units[0].speech_reading = Some("\u{3053}\u{30fc}\u{3053}\u{30fc}".into());
        let saved = serde_json::to_vec(&line).unwrap();
        let restored: Sentence = serde_json::from_slice(&saved).unwrap();
        assert_eq!(
            restored.units[0].reading.as_deref(),
            Some("\u{3053}\u{3046}\u{3053}\u{3046}")
        );
        assert_eq!(
            text("ja", &restored, None).as_deref(),
            Some("\u{3053}\u{30fc}\u{3053}\u{30fc}\u{3002}")
        );
        assert_eq!(
            text("ja", &restored, Some(0)).as_deref(),
            Some("\u{3053}\u{30fc}\u{3053}\u{30fc}")
        );
    }

    #[test]
    fn japanese_neural_audition_matches_the_pinned_study_reading() {
        let opening = sentence(&[
            (
                "\u{543e}\u{8f29}",
                Some("\u{308f}\u{304c}\u{306f}\u{3044}"),
                None,
            ),
            ("\u{306f}", Some("\u{306f}"), Some("wa")),
            ("\u{732b}", Some("\u{306d}\u{3053}"), None),
            (
                "\u{3067}\u{3042}\u{308b}",
                Some("\u{3067}\u{3042}\u{308b}"),
                None,
            ),
            ("\u{3002}", None, None),
        ]);
        assert_eq!(
            Some(neural_sample("ja").unwrap()),
            text("ja", &opening, None).as_deref(),
        );
        for language in ["en", "ko"] {
            assert_eq!(neural_sample(language).unwrap(), sample(language).unwrap());
        }
    }

    #[test]
    fn native_text_omits_only_unresolved_or_unusable_addresses() {
        let line = sentence(&[
            ("\u{20bb7}", Some("yoshi"), None),
            ("\u{3067}\u{3059}", None, None),
        ]);
        assert!(text("ja", &line, None).is_none());
        assert!(text("ja", &line, Some(0)).is_none());
        assert_eq!(
            text("ja", &line, Some(1)).as_deref(),
            Some("\u{3067}\u{3059}")
        );
        let oversized = "a".repeat(MAX_TEXT_BYTES + 1);
        let line = sentence(&[(&oversized, None, None), (" cat", None, None)]);
        assert!(text("en", &line, None).is_none());
        assert!(text("en", &line, Some(0)).is_none());
        assert_eq!(text("en", &line, Some(1)).as_deref(), Some("cat"));
        assert!(text("en", &sentence(&[("cat\0", None, None)]), None).is_none());
    }
}
