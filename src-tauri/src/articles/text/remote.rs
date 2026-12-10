use std::ops::Range;

use serde::Deserialize;
use serde_json::json;

use super::{LineSentence, Reader, grapheme_boundaries, make_kana_unit, sentence_ranges, unit};
use crate::{Failure, Result, pack::Unit, remote_llm::RemoteRoute};

const MAX_PASSAGE_BYTES: usize = 2048;
const MAX_REQUESTS: usize = 32;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Segmentation {
    sentences: Vec<Segment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Segment {
    text: String,
    speaker: Option<String>,
    units: Vec<Token>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Token {
    text: String,
    reading: Option<String>,
    romaji: Option<String>,
    pronunciation: Option<String>,
}

fn invalid() -> Failure {
    Failure::inference("provider segmentation does not match the source passage")
}

// Match words in order, retaining the original bytes for every source span.
fn align(source: &str, cursor: usize, proposed: &str) -> Result<Range<usize>> {
    let mut tail = source[cursor..].trim_start();
    let start = source.len() - tail.len();
    let mut words = proposed.split_whitespace();
    let first = words.next().ok_or_else(invalid)?;
    tail = tail.strip_prefix(first).ok_or_else(invalid)?;
    for word in words {
        let trimmed = tail.trim_start();
        if trimmed.len() == tail.len() {
            return Err(invalid());
        }
        tail = trimmed.strip_prefix(word).ok_or_else(invalid)?;
    }
    Ok(start..source.len() - tail.len())
}

fn bounded(value: &Option<String>, max: usize) -> bool {
    value
        .as_ref()
        .is_none_or(|v| !v.trim().is_empty() && v.len() <= max && !v.chars().any(char::is_control))
}

fn make_token(surface: &str, token: Token, language: &str, reader: &mut Reader) -> Result<Unit> {
    if !bounded(&token.reading, 512)
        || !bounded(&token.romaji, 512)
        || !bounded(&token.pronunciation, 512)
    {
        return Err(invalid());
    }
    let mut result = if language == "ja"
        && let Some(reading) = &token.reading
    {
        if !super::supported_kana_reading(reading) {
            return Err(invalid());
        }
        make_kana_unit(surface, reading, true, true)
            .or_else(|| make_kana_unit(surface, reading, false, true))
            .ok_or_else(invalid)?
    } else {
        let local = reader.units(surface, language)?;
        let mut key = String::new();
        for part in &local {
            if let Some(primary) = part.keys.first() {
                key.push_str(primary);
            } else if part.text.chars().any(char::is_alphanumeric) {
                // An unknown component must never become a partially typable word.
                key.clear();
                break;
            }
        }
        if key.is_empty() && surface.chars().any(char::is_alphanumeric) {
            key = token
                .romaji
                .as_deref()
                .filter(|s| {
                    language == "ja"
                        && s.len() <= 256
                        && s.bytes()
                            .all(|b| b.is_ascii_alphabetic() || matches!(b, b'\'' | b'-'))
                })
                .map(str::to_ascii_lowercase)
                .ok_or_else(invalid)?;
        }
        if local.len() == 1 && !local[0].keys.is_empty() {
            local.into_iter().next().expect("single local unit")
        } else {
            unit(surface, (!key.is_empty()).then_some(key))
        }
    };
    result.reading = token.reading.or(result.reading);
    result.romaji = token.romaji.or(result.romaji);
    result.pronunciation = token.pronunciation.or(result.pronunciation);
    Ok(result)
}

fn align_sentences(
    source: &str,
    result: Segmentation,
    language: &str,
    reader: &mut Reader,
) -> Result<Vec<LineSentence>> {
    let boundaries = grapheme_boundaries(source);
    let mut sentences = Vec::new();
    let mut cursor = 0;
    for sentence in result.sentences {
        let range = align(source, cursor, &sentence.text)?;
        if !bounded(&sentence.speaker, 160)
            || sentence.units.is_empty()
            || boundaries.binary_search(&range.start).is_err()
            || boundaries.binary_search(&range.end).is_err()
        {
            return Err(invalid());
        }
        let span = &source[range.clone()];
        let mut units = Vec::new();
        let mut offset = 0;
        for token in sentence.units {
            if token.text.is_empty() {
                return Err(invalid());
            }
            if token.text.trim().is_empty() {
                let end = span.len() - span[offset..].trim_start().len();
                if offset == end {
                    return Err(invalid());
                }
                units.extend(reader.units(&span[offset..end], language)?);
                offset = end;
                continue;
            }
            let part = align(span, offset, &token.text)?;
            if boundaries
                .binary_search(&(range.start + part.start))
                .is_err()
                || boundaries.binary_search(&(range.start + part.end)).is_err()
            {
                return Err(invalid());
            }
            units.extend(reader.units(&span[offset..part.start], language)?);
            units.push(make_token(&span[part.clone()], token, language, reader)?);
            offset = part.end;
        }
        if offset != span.len() {
            return Err(invalid());
        }
        cursor = range.end;
        sentences.push(LineSentence {
            range,
            speaker: sentence.speaker,
            units,
        });
    }
    if sentences.is_empty() || !source[cursor..].trim().is_empty() {
        return Err(invalid());
    }
    Ok(sentences)
}

pub(super) fn segment(
    line: &str,
    language: &str,
    route: &RemoteRoute,
    reader: &mut Reader,
    requests: &mut usize,
) -> Result<Vec<LineSentence>> {
    let passages = if line.len() <= MAX_PASSAGE_BYTES {
        vec![(0, line.len())]
    } else {
        sentence_ranges(line, language)
    };
    let mut sentences = Vec::new();
    for (begin, end) in passages {
        if *requests >= MAX_REQUESTS || end - begin > MAX_PASSAGE_BYTES {
            return Err(Failure::inference(
                "article exceeds remote segmentation limits",
            ));
        }
        *requests += 1;
        let source = &line[begin..end];
        let result = route.call(&json!({"language":language,"text":source}))?;
        let result = serde_json::from_value(result).map_err(|_| invalid())?;
        for mut sentence in align_sentences(source, result, language, reader)? {
            sentence.range = (begin + sentence.range.start)..(begin + sentence.range.end);
            sentences.push(sentence);
        }
    }
    Ok(sentences)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aligns_with_original_whitespace_and_checks_both_levels() {
        let make = |sentence: &str, words: &[&str]| {
            serde_json::from_value(json!({"sentences":[{
                "text": sentence,"speaker":null,"units": words.iter().map(|word| json!({
                    "text":word, "romaji":null,"pronunciation":null,"reading":null
                })).collect::<Vec<_>>()
            }]}))
            .unwrap()
        };
        let mut reader = Reader::new(None).unwrap();
        let original = "  We  study!";
        let result = align_sentences(
            original,
            make("We study!", &["We", "study", "!"]),
            "en",
            &mut reader,
        )
        .unwrap();
        assert_eq!(&original[result[0].range.clone()], "We  study!");
        assert_eq!(result[0].units[1].text, "  ");
        assert_eq!(result[0].units[1].keys, [" "]);
        for invalid in [
            make("We study", &["We", "study"]),
            make("We study!", &["We", "work", "!"]),
            make("We study!", &[]),
            make("We study!", &["", "We", "study", "!"]),
            make("We study!", &["We", "study"]),
        ] {
            assert!(align_sentences(original, invalid, "en", &mut reader).is_err());
        }
    }
}
