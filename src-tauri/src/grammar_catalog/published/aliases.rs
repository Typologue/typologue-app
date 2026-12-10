use std::{borrow::Cow, collections::BTreeSet, sync::Mutex};

use rusqlite::{Connection, params};
use serde::Deserialize;

use super::{hangul, unit_boundaries};
use crate::{Failure, Result, pack::Sentence};

const FTS_BATCH: usize = 48;
const MAX_ALIAS_CHARS: usize = 40;

const SCHEMA: &str = "
    CREATE TABLE aliases (
        id INTEGER PRIMARY KEY,
        entry INTEGER NOT NULL,
        variant INTEGER NOT NULL,
        surface TEXT NOT NULL
    );
    CREATE INDEX aliases_surface ON aliases(surface);
    CREATE VIRTUAL TABLE alias_text USING fts5(
        surface, content='', detail=none, tokenize='trigram case_sensitive 1'
    );";

const EXACT: &str = "
    SELECT entry, variant FROM aliases
    WHERE surface IN (SELECT value FROM json_each(?1))";
const TEXT: &str = "
    SELECT aliases.entry, aliases.variant
    FROM alias_text JOIN aliases ON aliases.id = alias_text.rowid
    WHERE alias_text MATCH ?1";

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum Context {
    #[default]
    Anywhere,
    SentenceStart,
    KoreanProspective,
    KoreanGoConnective,
    KoreanJiConnective,
}

impl Context {
    pub(super) fn is_fixed_expression(self) -> bool {
        !matches!(self, Self::KoreanGoConnective | Self::KoreanJiConnective)
    }
}

pub(super) struct Index {
    db: Mutex<Connection>,
    short: bool,
    long: bool,
}

pub(super) struct Evidence<'a> {
    sentence: &'a Sentence,
    text: Cow<'a, str>,
    boundaries: Vec<usize>,
}

impl Index {
    pub(super) fn build(aliases: &[(usize, usize, &str)]) -> Result<Option<Self>> {
        if aliases.is_empty() {
            return Ok(None);
        }
        let mut db = Connection::open_in_memory().map_err(Failure::pack)?;
        db.execute_batch(SCHEMA).map_err(Failure::pack)?;
        let mut short = false;
        let mut long = false;
        let transaction = db.transaction().map_err(Failure::pack)?;
        {
            let mut record = transaction
                .prepare("INSERT INTO aliases(entry, variant, surface) VALUES (?1, ?2, ?3)")
                .map_err(Failure::pack)?;
            let mut text = transaction
                .prepare("INSERT INTO alias_text(rowid, surface) VALUES (?1, ?2)")
                .map_err(Failure::pack)?;
            for &(entry, variant, surface) in aliases {
                let row = record
                    .insert(params![entry, variant, surface])
                    .map_err(Failure::pack)?;
                if surface.chars().count() >= 3 {
                    text.execute(params![row, surface]).map_err(Failure::pack)?;
                    long = true;
                } else {
                    short = true;
                }
            }
        }
        transaction.commit().map_err(Failure::pack)?;
        db.pragma_update(None, "query_only", true)
            .map_err(Failure::pack)?;
        Ok(Some(Self {
            db: Mutex::new(db),
            short,
            long,
        }))
    }

    pub(super) fn candidates(&self, evidence: &Evidence<'_>) -> Result<BTreeSet<(usize, usize)>> {
        let mut short = BTreeSet::new();
        let mut trigrams = BTreeSet::new();
        for &byte in &evidence.boundaries[..evidence.boundaries.len() - 1] {
            let remaining = &evidence.text[byte..];
            let valid = remaining
                .chars()
                .take(3)
                .take_while(|character| character.is_alphabetic() || *character == ' ');
            let mut end = 0;
            for (index, character) in valid.enumerate() {
                end += character.len_utf8();
                if index == 2 {
                    if self.long {
                        trigrams.insert(&remaining[..end]);
                    }
                } else if self.short {
                    short.insert(&remaining[..end]);
                }
            }
        }

        let db = self.db.lock().map_err(Failure::pack)?;
        let mut found = BTreeSet::new();
        if !short.is_empty() {
            let keys = serde_json::to_string(&short).map_err(Failure::pack)?;
            let mut statement = db.prepare_cached(EXACT).map_err(Failure::pack)?;
            let rows = statement
                .query_map([keys], |row| Ok((row.get(0)?, row.get(1)?)))
                .map_err(Failure::pack)?;
            for row in rows {
                found.insert(row.map_err(Failure::pack)?);
            }
        }
        if !trigrams.is_empty() {
            let mut statement = db.prepare_cached(TEXT).map_err(Failure::pack)?;
            for batch in trigrams.into_iter().collect::<Vec<_>>().chunks(FTS_BATCH) {
                // Probes contain letters and spaces. Quoting each trigram makes it a literal
                // FTS phrase even when the source includes whitespace between words.
                let query = batch
                    .iter()
                    .map(|gram| format!("\"{gram}\""))
                    .collect::<Vec<_>>()
                    .join(" OR ");
                let rows = statement
                    .query_map([query], |row| Ok((row.get(0)?, row.get(1)?)))
                    .map_err(Failure::pack)?;
                for row in rows {
                    found.insert(row.map_err(Failure::pack)?);
                }
            }
        }
        Ok(found)
    }
}

impl<'a> Evidence<'a> {
    pub(super) fn new(sentence: &'a Sentence, language: &str) -> Option<Self> {
        let mut boundaries = unit_boundaries(&sentence.text, &sentence.units)?;
        let text = if language == "ko" {
            // Match a single logical space between words while preserving the pinned units
            // for cursor positions and the highlighted original excerpt.
            let mut text = String::with_capacity(sentence.text.len());
            for (index, unit) in sentence.units.iter().enumerate() {
                for character in unit.text.chars() {
                    if !character.is_whitespace() {
                        text.push(character);
                    } else if !text.ends_with(' ') {
                        text.push(' ');
                    }
                }
                boundaries[index + 1] = text.len();
            }
            Cow::Owned(text)
        } else {
            Cow::Borrowed(sentence.text.as_str())
        };
        Some(Self {
            sentence,
            text,
            boundaries,
        })
    }

    pub(super) fn matches<'b>(
        &'b self,
        alias: &'b str,
        context: Context,
    ) -> impl Iterator<Item = [usize; 2]> + 'b {
        self.text.match_indices(alias).filter_map(move |(byte, _)| {
            let last_byte = byte + alias.len();
            let start = self.boundaries.partition_point(|&start| start <= byte) - 1;
            let end = self.boundaries.partition_point(|&end| end < last_byte);
            if self.boundaries[start] != byte || self.boundaries.get(end) != Some(&last_byte) {
                return None;
            }
            let start = match context {
                Context::Anywhere => start,
                Context::SentenceStart => self.text[..byte]
                    .chars()
                    .all(|character| {
                        character.is_whitespace()
                            || matches!(
                                character,
                                '"' | '\''
                                    | '\u{201c}'
                                    | '\u{2018}'
                                    | '('
                                    | '\u{ff08}'
                                    | '\u{300c}'
                                    | '\u{300e}'
                            )
                    })
                    .then_some(start)?,
                Context::KoreanProspective => self.korean_prospective(start)?,
                Context::KoreanGoConnective => self.korean_connective(start, '\u{ace0}')?,
                Context::KoreanJiConnective => self.korean_connective(start, '\u{c9c0}')?,
            };
            Some([start, end])
        })
    }

    fn korean_prospective(&self, start: usize) -> Option<usize> {
        let (index, word) = self.word_before_space(start)?;
        let coda = word
            .chars()
            .next_back()
            .filter(|&character| hangul(character))?;
        // The preceding prenominal verb ends in rieul in both the contracted and -eul forms.
        ((u32::from(coda) - 0xac00) % 28 == 8).then_some(index)
    }

    fn korean_connective(&self, start: usize, ending: char) -> Option<usize> {
        let (index, word) = self.word_before_space(start)?;
        let stem = word.strip_suffix(ending)?;
        (!stem.is_empty() && stem.chars().all(hangul)).then_some(index)
    }

    fn word_before_space(&self, start: usize) -> Option<(usize, &str)> {
        let mut before = self.sentence.units[..start].iter().enumerate().rev();
        let (_, space) = before.next()?;
        if !space.text.chars().all(char::is_whitespace) {
            return None;
        }
        before
            .find(|(_, unit)| !unit.text.chars().all(char::is_whitespace))
            .map(|(index, unit)| (index, unit.text.as_str()))
    }
}

pub(super) fn valid(surface: &str, language: &str, context: Context) -> bool {
    (1..=MAX_ALIAS_CHARS).contains(&surface.chars().count())
        && (matches!(context, Context::Anywhere | Context::SentenceStart) || language == "ko")
        && surface.split(' ').all(|word| {
            !word.is_empty()
                && word.chars().all(|character| match language {
                    "ja" => character.is_alphabetic()
                        && matches!(character, '\u{3041}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}' | '\u{3005}'),
                    "ko" => hangul(character),
                    _ => false,
                })
        })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn sentence(units: &[&str]) -> Sentence {
        let text = units.concat();
        let units = units
            .iter()
            .map(|text| json!({"text": text}))
            .collect::<Vec<_>>();
        serde_json::from_value(
            json!({"text": text, "units": units, "translations": {}, "grammar": []}),
        )
        .unwrap()
    }

    #[test]
    fn indexes_short_and_long_forms_and_requires_the_complete_aligned_alias() {
        let index = Index::build(&[
            (0, 0, "\u{3082}\u{3057}"),
            (1, 0, "\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}"),
        ])
        .unwrap()
        .unwrap();
        let line = sentence(&[
            "\u{300c}",
            "\u{3082}\u{3057}",
            "\u{76f8}\u{624b}",
            "\u{304c}",
            "\u{3053}\u{306e}",
            "\u{898f}\u{7d04}",
            "\u{3092}",
            "\u{5b88}\u{3089}",
            "\u{306a}\u{3051}\u{308c}",
            "\u{3070}",
            "\u{300d}",
        ]);
        let evidence = Evidence::new(&line, "ja").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(0, 0)])
        );
        assert_eq!(
            evidence
                .matches("\u{3082}\u{3057}", Context::SentenceStart)
                .collect::<Vec<_>>(),
            [[1, 2]]
        );

        let line = sentence(&[
            "\u{3082}\u{3057}\u{3084}",
            "\u{9055}\u{3044}",
            "\u{306a}",
            "\u{3069}",
        ]);
        let evidence = Evidence::new(&line, "ja").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(0, 0), (1, 0)])
        );
        assert!(
            evidence
                .matches("\u{3082}\u{3057}", Context::SentenceStart)
                .next()
                .is_none()
        );
        assert!(
            evidence
                .matches(
                    "\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}",
                    Context::Anywhere
                )
                .next()
                .is_none()
        );

        let line = sentence(&[
            "\u{5f7c}",
            "\u{306b}",
            "\u{9055}\u{3044}",
            "\u{306a}\u{3044}",
            "\u{3002}",
        ]);
        let evidence = Evidence::new(&line, "ja").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(1, 0)])
        );
        assert_eq!(
            evidence
                .matches(
                    "\u{306b}\u{9055}\u{3044}\u{306a}\u{3044}",
                    Context::Anywhere
                )
                .collect::<Vec<_>>(),
            [[1, 4]]
        );

        let db = index.db.lock().unwrap();
        for (query, value, expected) in [
            (EXACT, "[\"\u{3082}\u{3057}\"]", "aliases_surface"),
            (TEXT, "\"\u{306b}\u{9055}\u{3044}\"", "VIRTUAL TABLE INDEX"),
        ] {
            let mut explain = db.prepare(&format!("EXPLAIN QUERY PLAN {query}")).unwrap();
            let plan = explain
                .query_map([value], |row| row.get::<_, String>(3))
                .unwrap()
                .collect::<rusqlite::Result<Vec<_>>>()
                .unwrap();
            assert!(plan.iter().any(|item| item.contains(expected)), "{plan:?}");
        }
    }

    #[test]
    fn korean_alias_requires_the_stem_ending_and_preserves_original_spacing() {
        let index = Index::build(&[
            (0, 0, "\u{c218} \u{c5c6}\u{b2e4}"),
            (1, 0, "\u{c218} \u{c788}\u{b2e4}"),
        ])
        .unwrap()
        .unwrap();
        let line = sentence(&[
            "\u{d560}",
            " ",
            " ",
            "\u{c218}",
            "\t",
            "\u{c5c6}\u{b2e4}",
            ".",
        ]);
        let evidence = Evidence::new(&line, "ko").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(0, 0)])
        );
        assert_eq!(
            evidence
                .matches("\u{c218} \u{c5c6}\u{b2e4}", Context::KoreanProspective)
                .collect::<Vec<_>>(),
            [[0, 6]]
        );

        let line = sentence(&[
            "\u{d558}\u{b294}",
            " ",
            "\u{c218}",
            " ",
            "\u{c788}\u{b2e4}",
            ".",
        ]);
        let evidence = Evidence::new(&line, "ko").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(1, 0)])
        );
        assert!(
            evidence
                .matches("\u{c218} \u{c788}\u{b2e4}", Context::KoreanProspective)
                .next()
                .is_none()
        );
    }

    #[test]
    fn korean_connectives_keep_overlapping_auxiliary_spans() {
        let variants = [
            (0, 0, "\u{c2f6}\u{c9c0}"),
            (1, 0, "\u{c54a}\u{c558}\u{b2e4}"),
        ];
        let index = Index::build(&variants).unwrap().unwrap();
        let line = sentence(&[
            "\u{c778}\u{c815}\u{d558}\u{ace0}",
            " ",
            " ",
            "\u{c2f6}\u{c9c0}",
            "\t",
            "\u{c54a}\u{c558}\u{b2e4}",
            ".",
        ]);
        let evidence = Evidence::new(&line, "ko").unwrap();
        assert_eq!(
            index.candidates(&evidence).unwrap(),
            BTreeSet::from([(0, 0), (1, 0)])
        );
        assert_eq!(
            evidence
                .matches("\u{c2f6}\u{c9c0}", Context::KoreanGoConnective)
                .collect::<Vec<_>>(),
            [[0, 4]]
        );
        assert_eq!(
            evidence
                .matches("\u{c54a}\u{c558}\u{b2e4}", Context::KoreanJiConnective)
                .collect::<Vec<_>>(),
            [[3, 6]]
        );
        for units in [
            &["\u{ace0}", " ", "\u{c2f6}\u{b2e4}"][..],
            &["\u{ac00}\u{ace0}", ",", " ", "\u{c2f6}\u{b2e4}"],
            &["\u{ac08}\u{ae4c}", " ", "\u{c2f6}\u{b2e4}"],
            &["\u{ac00}\u{ace0}", "\u{c2f6}\u{b2e4}"],
            &["A\u{ace0}", " ", "\u{c2f6}\u{b2e4}"],
            &["\u{ac00}\u{ace0}", " ", "\u{c2f6}\u{b2e4}\u{b294}"],
        ] {
            let line = sentence(units);
            assert!(
                Evidence::new(&line, "ko")
                    .unwrap()
                    .matches("\u{c2f6}\u{b2e4}", Context::KoreanGoConnective)
                    .next()
                    .is_none(),
                "{units:?}",
            );
        }
        assert!(!valid(
            "\u{307e}\u{305b}\u{3093}",
            "ja",
            Context::KoreanJiConnective
        ));
    }
}
