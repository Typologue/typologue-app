use std::{
    ops::Range,
    sync::{Arc, Mutex},
};

use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;

use super::{Checkpoint, InputProfile};
use crate::{pace, pack::LessonView};

#[derive(Clone, Copy, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Metrics {
    characters: usize,
    words: usize,
    typed_characters: usize,
    typed_words: usize,
}

#[derive(Default)]
pub(crate) struct Cache(Mutex<Option<Arc<Plan>>>);

impl Cache {
    pub(crate) fn project(
        &self,
        id: &str,
        lesson: &LessonView<'_>,
        checkpoint: &Checkpoint,
    ) -> Metrics {
        let retained = self
            .0
            .lock()
            .ok()
            .and_then(|cache| cache.as_ref().filter(|plan| plan.id == id).cloned());
        let plan = retained.unwrap_or_else(|| {
            let plan = Arc::new(Plan::new(id, lesson, checkpoint.profile()));
            if let Ok(mut cache) = self.0.lock() {
                *cache = Some(Arc::clone(&plan));
            }
            plan
        });
        plan.project(lesson, checkpoint)
    }
}

struct Plan {
    id: String,
    totals: Metrics,
    sentences: Vec<SentenceTargets>,
}

// A display target may cross matcher-unit boundaries. This range runs from its
// first required unit up to and excluding the unit after its last required one.
type Target = Range<usize>;

struct SentenceTargets {
    prior_characters: usize,
    prior_words: usize,
    characters: Vec<Target>,
    words: Vec<Target>,
}

struct RequiredUnit {
    index: usize,
    bytes: Range<usize>,
}

impl Plan {
    fn new(id: &str, lesson: &LessonView<'_>, profile: InputProfile) -> Self {
        let mut totals = Metrics::default();
        let sentences = lesson
            .sentences
            .iter()
            .map(|sentence| {
                let required: Vec<_> = sentence
                    .units
                    .iter()
                    .enumerate()
                    .scan(0, |offset, (index, unit)| {
                        let bytes = *offset..*offset + unit.text.len();
                        *offset = bytes.end;
                        Some((index, unit, bytes))
                    })
                    .filter_map(|(index, unit, bytes)| {
                        (!profile.keys(unit).is_empty()).then_some(RequiredUnit { index, bytes })
                    })
                    .collect();
                let characters = align(&required, pace::character_spans(&sentence.text));
                let words = if lesson.target == "ja" {
                    required
                        .iter()
                        .filter_map(|unit| {
                            pace::lexical_unit(&sentence.units[unit.index].text)
                                .then_some(unit.index..unit.index + 1)
                        })
                        .collect()
                } else {
                    align(&required, sentence.text.unicode_word_indices())
                };
                let targets = SentenceTargets {
                    prior_characters: totals.typed_characters,
                    prior_words: totals.typed_words,
                    characters,
                    words,
                };
                totals.characters += pace::character_count(&sentence.text);
                totals.words += pace::word_count(sentence, lesson.target);
                totals.typed_characters += targets.characters.len();
                totals.typed_words += targets.words.len();
                targets
            })
            .collect();
        Self {
            id: id.into(),
            totals,
            sentences,
        }
    }

    fn project(&self, lesson: &LessonView<'_>, checkpoint: &Checkpoint) -> Metrics {
        let mut result = self.totals;
        let reached = checkpoint.unit.max(checkpoint.reached_unit);
        if let Some(sentence) = self.sentences.get(checkpoint.sentence) {
            result.typed_characters =
                sentence.prior_characters + completed(&sentence.characters, reached).len();
            result.typed_words = sentence.prior_words + completed(&sentence.words, reached).len();
        }

        let profile = checkpoint.profile();
        let mut prior_sentence = None;
        let mut excluded_characters = 0;
        let mut excluded_words = 0;
        for &(sentence, unit) in checkpoint
            .skipped
            .range(..=(checkpoint.sentence, usize::MAX))
        {
            let Some(targets) = self.sentences.get(sentence) else {
                continue;
            };
            let limit = if sentence == checkpoint.sentence {
                reached
            } else {
                usize::MAX
            };
            if unit >= limit
                || lesson.sentences[sentence]
                    .units
                    .get(unit)
                    .is_none_or(|target| profile.keys(target).is_empty())
            {
                continue;
            }
            if prior_sentence != Some(sentence) {
                prior_sentence = Some(sentence);
                excluded_characters = 0;
                excluded_words = 0;
            }
            result.typed_characters -= exclude(
                completed(&targets.characters, limit),
                unit,
                &mut excluded_characters,
            );
            result.typed_words -=
                exclude(completed(&targets.words, limit), unit, &mut excluded_words);
        }
        result
    }
}

fn align<'a>(
    required: &[RequiredUnit],
    spans: impl Iterator<Item = (usize, &'a str)>,
) -> Vec<Target> {
    let mut first = 0;
    spans
        .filter_map(|(start, text)| {
            while first < required.len() && required[first].bytes.end <= start {
                first += 1;
            }
            let end = start + text.len();
            let overlap = required[first..]
                .iter()
                .take_while(|unit| unit.bytes.start < end);
            let last = overlap.last()?;
            Some(required[first].index..last.index + 1)
        })
        .collect()
}

fn completed(targets: &[Target], reached: usize) -> &[Target] {
    &targets[..targets.partition_point(|target| target.end <= reached)]
}

fn exclude(targets: &[Target], unit: usize, excluded_through: &mut usize) -> usize {
    let first = targets.partition_point(|target| target.end <= unit);
    let end = targets.partition_point(|target| target.start <= unit);
    let count = end.saturating_sub(first.max(*excluded_through));
    *excluded_through = end;
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pack::{Lesson, Sentence, Unit};

    fn lesson(target: &str, parts: &[(&str, Option<&str>)]) -> Lesson {
        Lesson {
            id: "metrics".into(),
            revision: 1,
            target: target.into(),
            title: String::new(),
            author: String::new(),
            source: String::new(),
            level: String::new(),
            summary: None,
            sentences: vec![Sentence {
                text: parts.iter().map(|(text, _)| *text).collect(),
                units: parts
                    .iter()
                    .map(|(text, keys)| Unit {
                        text: (*text).into(),
                        keys: keys.iter().map(|key| (*key).into()).collect(),
                        reading: None,
                        romaji: None,
                        pronunciation: None,
                        speech_reading: None,
                        japanese_lexical: None,
                        gloss_senses: Default::default(),
                        gloss: Default::default(),
                    })
                    .collect(),
                speaker: None,
                translations: Default::default(),
                grammar: Vec::new(),
                paragraph_end: false,
            }],
        }
    }

    #[test]
    fn unicode_words_cover_required_units_and_multiple_skips_only_exclude_once() {
        let text = lesson(
            "ko",
            &[
                ("\u{d55c}", Some("gks")),
                ("\u{ae00}", Some("rmf")),
                (" ", Some(" ")),
                ("caf", Some("caf")),
                ("\u{00e9}", None),
                (" ", None),
                ("\u{03a9}", None),
            ],
        );
        let view = LessonView::from(&text);
        let plan = Plan::new("", &view, InputProfile::default());
        let mut checkpoint = Checkpoint {
            reached_unit: 1,
            ..Checkpoint::default()
        };
        let partial = plan.project(&view, &checkpoint);
        assert_eq!((partial.characters, partial.words), (7, 3));
        assert_eq!((partial.typed_characters, partial.typed_words), (1, 0));

        checkpoint.sentence = 1;
        checkpoint.complete = true;
        let finished = plan.project(&view, &checkpoint);
        assert_eq!((finished.typed_characters, finished.typed_words), (5, 2));

        checkpoint.skipped.extend([(0, 0), (0, 1), (0, 4)]);
        let skipped = plan.project(&view, &checkpoint);
        assert_eq!((skipped.typed_characters, skipped.typed_words), (3, 1));
    }

    #[test]
    fn one_source_grapheme_can_span_two_required_matcher_units() {
        let text = lesson("en", &[("x", Some("x")), ("\u{0303}", Some("~"))]);
        let view = LessonView::from(&text);
        let plan = Plan::new("", &view, InputProfile::default());
        let mut checkpoint = Checkpoint {
            unit: 1,
            ..Checkpoint::default()
        };
        let partial = plan.project(&view, &checkpoint);
        assert_eq!((partial.characters, partial.words), (1, 1));
        assert_eq!((partial.typed_characters, partial.typed_words), (0, 0));

        checkpoint.sentence = 1;
        checkpoint.complete = true;
        let finished = plan.project(&view, &checkpoint);
        assert_eq!((finished.typed_characters, finished.typed_words), (1, 1));
    }
}
