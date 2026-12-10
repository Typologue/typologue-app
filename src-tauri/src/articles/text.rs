mod remote;

use std::{borrow::Cow, collections::HashMap};

use icu_normalizer::ComposingNormalizer;
use lindera::{segmenter::Segmenter, token::Token};
use rusqlite::{Connection, Statement};
use serde::{Deserialize, Serialize};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Failure, Result,
    pack::{JapaneseLexical, Localized, Sentence, Unit},
};

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Block {
    kind: BlockKind,
    span: [usize; 2],
    sentence_spans: Vec<[usize; 2]>,
}

impl Block {
    pub fn revision_shape(&self) -> impl Serialize + use<> {
        (self.kind, self.span)
    }

    pub(super) fn validate_sequence(blocks: &[Self], body: &str, sentences: &[Sentence]) -> bool {
        let mut last_block_end = 0;
        let mut lines = sentences.iter();
        for block in blocks {
            let [start, end] = block.span;
            if start < last_block_end || start >= end || body.get(start..end).is_none() {
                return false;
            }
            let mut cursor = start;
            for &[begin, finish] in &block.sentence_spans {
                let body_text = body.get(begin..finish);
                if begin < cursor
                    || begin >= finish
                    || finish > end
                    || !lines
                        .next()
                        .is_some_and(|line| Some(line.text.as_str()) == body_text)
                {
                    return false;
                }
                cursor = finish;
            }
            last_block_end = end;
        }
        lines.next().is_none()
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum BlockKind {
    Paragraph,
    Heading,
    Quote,
    ListItem,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub(super) struct RubyReading {
    pub(super) span: [usize; 2],
    pub(super) reading: String,
}

pub(crate) fn supported_kana_reading(reading: &str) -> bool {
    !reading.is_empty() && reading.len() <= 512 && reading.chars().all(is_kana)
}

fn valid_ruby_anchor(body: &str, boundaries: &[usize], span: [usize; 2], previous: usize) -> bool {
    let [start, end] = span;
    start >= previous
        && start < end
        && end - start <= 512
        && boundaries.binary_search(&start).is_ok()
        && boundaries.binary_search(&end).is_ok()
        && body[start..end].graphemes(true).all(|cluster| {
            cluster
                .chars()
                .next()
                .is_some_and(|head| is_han(head) || is_kana(head) || head.is_alphanumeric())
        })
}

fn grapheme_boundaries(text: &str) -> Vec<usize> {
    text.grapheme_indices(true)
        .map(|(index, _)| index)
        .chain([text.len()])
        .collect()
}

pub(super) fn valid_ruby_readings(body: &str, ruby: &[RubyReading]) -> bool {
    if ruby.is_empty() {
        return true;
    }
    let boundaries = grapheme_boundaries(body);
    let mut previous = 0;
    ruby.iter().all(|entry| {
        let valid = valid_ruby_anchor(body, &boundaries, entry.span, previous)
            && supported_kana_reading(&entry.reading);
        previous = entry.span[1];
        valid
    })
}

pub(super) fn retain_valid_ruby_readings(body: &str, ruby: &mut Vec<RubyReading>) {
    if ruby.is_empty() {
        return;
    }
    let nfc = ComposingNormalizer::new_nfc();
    let boundaries = grapheme_boundaries(body);
    let mut previous = 0;
    ruby.retain_mut(|entry| {
        if !valid_ruby_anchor(body, &boundaries, entry.span, previous) {
            return false;
        }
        let reading = nfc.normalize(entry.reading.trim());
        if !supported_kana_reading(&reading) {
            return false;
        }
        entry.reading = reading.into_owned();
        previous = entry.span[1];
        true
    });
}

fn source_lines(body: &str) -> impl Iterator<Item = (usize, &str)> {
    body.split_inclusive('\n').scan(0, |offset, line| {
        let start = *offset;
        *offset += line.len();
        Some((start, line.strip_suffix('\n').unwrap_or(line)))
    })
}

fn unique_line_offsets(body: &str) -> HashMap<&str, Option<usize>> {
    let mut offsets = HashMap::new();
    for (start, line) in source_lines(body) {
        offsets
            .entry(line)
            .and_modify(|offset| *offset = None)
            .or_insert(Some(start));
    }
    offsets
}

pub(super) fn rebase_ruby_on_unchanged_lines(
    previous: &str,
    edited: &str,
    mut ruby: &[RubyReading],
) -> Vec<RubyReading> {
    let mut rebased = Vec::new();
    if ruby.is_empty() {
        return rebased;
    }
    let previous_offsets = unique_line_offsets(previous);
    let edited_offsets = unique_line_offsets(edited);
    for (start, line) in source_lines(previous) {
        let end = start + line.len();
        let count = ruby.partition_point(|entry| entry.span[0] < end);
        if count > 0
            && matches!(previous_offsets.get(line), Some(Some(_)))
            && let Some(Some(destination)) = edited_offsets.get(line)
        {
            rebased.extend(
                ruby[..count]
                    .iter()
                    .filter(|entry| entry.span[0] >= start && entry.span[1] <= end)
                    .map(|entry| RubyReading {
                        span: entry.span.map(|offset| destination + (offset - start)),
                        reading: entry.reading.clone(),
                    }),
            );
        }
        ruby = &ruby[count..];
        if ruby.is_empty() {
            break;
        }
    }
    rebased.sort_unstable_by_key(|entry| entry.span[0]);
    rebased
}

pub fn parse(
    raw: &str,
    language: &str,
    markdown: bool,
    dictionary: Option<&Connection>,
    morphology: Option<&Segmenter>,
) -> Result<(String, Vec<Block>, Vec<Sentence>)> {
    parse_with_ruby(raw, language, markdown, dictionary, morphology, &[])
}

pub(super) fn parse_with_ruby(
    raw: &str,
    language: &str,
    markdown: bool,
    dictionary: Option<&Connection>,
    morphology: Option<&Segmenter>,
    ruby: &[RubyReading],
) -> Result<(String, Vec<Block>, Vec<Sentence>)> {
    parse_import(raw, language, markdown, dictionary, morphology, ruby, None)
}

struct LineSentence {
    range: std::ops::Range<usize>,
    speaker: Option<String>,
    units: Vec<Unit>,
}

pub(super) fn parse_import(
    raw: &str,
    language: &str,
    markdown: bool,
    dictionary: Option<&Connection>,
    morphology: Option<&Segmenter>,
    ruby: &[RubyReading],
    route: Option<&crate::remote_llm::RemoteRoute>,
) -> Result<(String, Vec<Block>, Vec<Sentence>)> {
    let mut requests = 0;
    let mut body = String::new();
    let mut blocks = Vec::new();
    let mut sentences = Vec::new();
    let mut reader = Reader::new(dictionary)?;
    let mut fence = None;
    let mut ruby = if !markdown && language == "ja" {
        ruby
    } else {
        &[]
    };
    for (index, line) in raw.split('\n').enumerate() {
        if index > 0 {
            body.push('\n');
        }
        let (line, kind) = if markdown {
            markdown_block(line, &mut fence)
        } else {
            (line, BlockKind::Paragraph)
        };
        let start = body.len();
        body.push_str(line);
        if line.trim().is_empty() {
            continue;
        }
        let mut sentence_spans = Vec::new();
        let lines = match route {
            Some(route) => remote::segment(line, language, route, &mut reader, &mut requests)?,
            None => sentence_ranges(line, language)
                .into_iter()
                .map(|(begin, end)| {
                    let span = &line[begin..end];
                    let units = match morphology.filter(|_| language == "ja") {
                        Some(segmenter) => reader.japanese_units(span, segmenter)?,
                        None => reader.units(span, language)?,
                    };
                    Ok(LineSentence {
                        range: begin..end,
                        units,
                        speaker: None,
                    })
                })
                .collect::<Result<Vec<_>>>()?,
        };
        for LineSentence {
            range,
            speaker,
            units,
        } in lines
        {
            let sentence_start = start + range.start;
            let sentence_end = start + range.end;
            let span = &line[range];
            ruby = &ruby[ruby.partition_point(|entry| entry.span[0] < sentence_start)..];
            let next = ruby.partition_point(|entry| entry.span[0] < sentence_end);
            let visible = &ruby[..next];
            let units = if visible.is_empty() {
                units
            } else {
                reader.apply_ruby(span, sentence_start, units, visible, morphology.is_some())?
            };
            ruby = &ruby[next..];
            sentence_spans.push([sentence_start, sentence_end]);
            sentences.push(Sentence {
                text: span.into(),
                speaker,
                units,
                translations: Localized::new(),
                grammar: Vec::new(),
                paragraph_end: false,
            });
        }
        if let Some(last) = sentences.last_mut() {
            last.paragraph_end = true;
        }
        blocks.push(Block {
            kind,
            span: [start, body.len()],
            sentence_spans,
        });
    }
    if !sentences
        .iter()
        .any(|sentence| sentence.units.iter().any(|unit| !unit.keys.is_empty()))
    {
        return Err(Failure::invalid(
            "article has no supported typing units in the selected language",
        ));
    }
    Ok((body, blocks, sentences))
}

fn markdown_block<'a>(line: &'a str, fence: &mut Option<(u8, usize)>) -> (&'a str, BlockKind) {
    let trimmed = line.trim_start_matches(' ');
    if let Some((marker, open_width)) = *fence {
        let closing = trimmed.bytes().take_while(|byte| *byte == marker).count();
        if closing >= open_width && trimmed[closing..].trim().is_empty() {
            *fence = None;
            return ("", BlockKind::Paragraph);
        }
        return (line, BlockKind::Paragraph);
    }
    if let Some(marker @ (b'`' | b'~')) = trimmed.bytes().next() {
        let width = trimmed.bytes().take_while(|byte| *byte == marker).count();
        if width >= 3 {
            *fence = Some((marker, width));
            return ("", BlockKind::Paragraph);
        }
    }
    if let Some((marker, content)) = trimmed.split_once(' ') {
        if (1..=6).contains(&marker.len()) && marker.bytes().all(|byte| byte == b'#') {
            return (content, BlockKind::Heading);
        }
        if matches!(marker, "-" | "+" | "*")
            || marker.strip_suffix('.').is_some_and(|digits| {
                !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return (content, BlockKind::ListItem);
        }
    }
    if let Some(quote) = trimmed.strip_prefix('>') {
        return (quote.strip_prefix(' ').unwrap_or(quote), BlockKind::Quote);
    }
    (line, BlockKind::Paragraph)
}

fn sentence_ranges(line: &str, language: &str) -> Vec<(usize, usize)> {
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut graphemes = line.grapheme_indices(true).peekable();
    let decimal_digit = |value: char| matches!(value, '0'..='9' | '\u{ff10}'..='\u{ff19}');
    while let Some((index, cluster)) = graphemes.next() {
        let character = cluster.chars().next().expect("nonempty grapheme");
        if !matches!(
            character,
            '.' | '?' | '!' | '\u{3002}' | '\u{ff01}' | '\u{ff0e}' | '\u{ff1f}'
        ) {
            continue;
        }
        if character == '.' && abbreviates(&line[..index]) {
            continue;
        }
        let mut end = index + cluster.len();
        if matches!(character, '.' | '\u{ff0e}')
            && line[end..].chars().next().is_some_and(decimal_digit)
        {
            let mut preceding = line[..index].chars().rev();
            let mut previous = preceding.next();
            if matches!(
                previous,
                Some('-' | '+' | '\u{2212}' | '\u{ff0b}' | '\u{ff0d}')
            ) {
                previous = preceding.next();
            }
            if previous.is_none_or(|previous| {
                decimal_digit(previous)
                    || previous.is_whitespace()
                    || matches!(previous, '(' | '[' | '\u{ff08}' | '\u{300c}')
            }) {
                continue;
            }
        }
        while let Some(&(offset, next_cluster)) = graphemes.peek() {
            let next = next_cluster.chars().next().expect("nonempty grapheme");
            if !matches!(
                next,
                '.' | '!'
                    | '?'
                    | '\u{ff01}'
                    | '\u{ff0e}'
                    | '\u{ff1f}'
                    | '\u{300d}'
                    | '\u{300f}'
                    | '\u{2019}'
                    | '\u{201d}'
                    | '"'
                    | '\''
                    | ')'
                    | ']'
            ) {
                break;
            }
            graphemes.next();
            end = offset + next_cluster.len();
        }
        if language == "en"
            && graphemes
                .peek()
                .is_some_and(|(_, next)| !next.chars().all(char::is_whitespace))
        {
            continue;
        }
        push_range(&mut ranges, line, start, end);
        start = end;
    }
    push_range(&mut ranges, line, start, line.len());
    ranges
}

fn abbreviates(before_period: &str) -> bool {
    let word = before_period
        .rsplit(|character: char| !character.is_ascii_alphabetic())
        .next()
        .unwrap_or_default();
    (word.len() == 1 && word.as_bytes()[0].is_ascii_uppercase())
        || matches!(word, "Mr" | "Mrs" | "Ms" | "Dr" | "Prof" | "Sr" | "Jr")
        || before_period.ends_with("e.g")
        || before_period.ends_with("i.e")
}

fn push_range(ranges: &mut Vec<(usize, usize)>, line: &str, start: usize, end: usize) {
    let part = &line[start..end];
    let next = start + part.len() - part.trim_start().len();
    let end = start + part.trim_end().len();
    if next < end {
        ranges.push((next, end));
    }
}

struct Reader<'a> {
    readings: Option<Statement<'a>>,
    known: HashMap<String, Option<String>>,
}

impl<'a> Reader<'a> {
    fn new(dictionary: Option<&'a Connection>) -> Result<Self> {
        let readings = dictionary
            .map(|db| {
                db.prepare(
                    "SELECT DISTINCT reading FROM senses
             WHERE target = 'ja' AND reference IN ('en', 'zh-CN') AND search = ?1 AND reading <> ''
             ORDER BY rank, reference, entry LIMIT 6",
                )
            })
            .transpose()
            .map_err(Failure::pack)?;
        Ok(Self {
            readings,
            known: HashMap::new(),
        })
    }

    fn units(&mut self, mut text: &str, language: &str) -> Result<Vec<Unit>> {
        let mut units = Vec::new();
        while let Some(first) = text.graphemes(true).next() {
            let head = single_char(first);
            let mut used = first.len();
            let unit = if language == "ko"
                && let Some((word, keys)) = super::korean::leading_word(text)
            {
                used = word.len();
                unit(word, Some(keys))
            } else if head.is_some_and(|character| character.is_ascii_alphanumeric()) {
                let word = ascii_word(text);
                used = word.len();
                unit(word, Some(word.to_ascii_lowercase()))
            } else if language == "en" && first.chars().all(char::is_whitespace) {
                used = text
                    .grapheme_indices(true)
                    .find(|(_, cluster)| !cluster.chars().all(char::is_whitespace))
                    .map_or(text.len(), |(offset, _)| offset);
                unit(&text[..used], Some(" ".into()))
            } else if language == "ja" {
                if head.is_some_and(is_han)
                    && let Some((word, reading)) = self.lookup(text)?
                {
                    used = word.len();
                    let mut unit =
                        kana_unit(word, &reading, false).expect("validated dictionary reading");
                    unit.reading = Some(reading);
                    unit
                } else if let Some(piece) = kana_piece(text, 0) {
                    used = piece.end;
                    kana_unit(&text[..used], &text[..used], false)
                        .expect("validated source reading")
                } else {
                    unit(&text[..used], None)
                }
            } else {
                unit(&text[..used], None)
            };
            units.push(unit);
            text = &text[used..];
        }
        Ok(units)
    }

    fn japanese_units(&mut self, text: &str, segmenter: &Segmenter) -> Result<Vec<Unit>> {
        let tokens = segmenter
            .segment(Cow::Borrowed(text))
            .map_err(Failure::pack)?;
        let boundaries = grapheme_boundaries(text);
        let mut units = Vec::new();
        let mut cursor = 0;
        for mut token in tokens {
            let (start, end) = (token.byte_start, token.byte_end);
            let Some(surface) = text.get(start..end).filter(|surface| {
                start >= cursor
                    && !surface.is_empty()
                    && surface
                        .chars()
                        .all(|character| is_han(character) || is_kana(character))
                    && boundaries.binary_search(&start).is_ok()
                    && boundaries.binary_search(&end).is_ok()
                    && !splits_loanword_mora(text, start)
                    && !splits_loanword_mora(text, end)
            }) else {
                continue;
            };
            let Some(lexical_reading) = token.get("reading") else {
                continue;
            };
            let lexical_reading = lexical_reading.chars().map(hiragana).collect::<String>();
            let has_kanji = surface.chars().any(is_han);
            let reading = if has_kanji {
                lexical_reading.clone()
            } else {
                surface.chars().map(hiragana).collect::<String>()
            };
            let Some(mut unit) = kana_unit(surface, &reading, true) else {
                continue;
            };
            unit.pronunciation = match (surface, token.get("pronunciation")) {
                ("\u{306f}", Some("\u{30ef}" | "\u{308f}")) => Some("wa"),
                ("\u{3078}", Some("\u{30a8}" | "\u{3048}")) => Some("e"),
                ("\u{3092}", Some("\u{30aa}" | "\u{304a}")) => Some("o"),
                _ => None,
            }
            .map(str::to_owned);
            if unit.pronunciation.is_some() && unit.romaji.is_none() {
                unit.romaji = unit.keys.first().cloned();
            }
            if unit.pronunciation.is_none() && token.word_id.is_system() {
                unit.speech_reading = token
                    .get("pronunciation")
                    .filter(|value| supported_kana_reading(value))
                    .map(|value| value.chars().map(hiragana).collect::<String>())
                    .filter(|value| value != &reading);
            }
            if has_kanji {
                unit.reading = Some(reading);
            }
            unit.japanese_lexical = lexical_analysis(&mut token, surface, lexical_reading);
            units.extend(self.units(&text[cursor..start], "ja")?);
            units.push(unit);
            cursor = end;
        }
        units.extend(self.units(&text[cursor..], "ja")?);
        Ok(units)
    }

    fn lookup<'b>(&mut self, text: &'b str) -> Result<Option<(&'b str, String)>> {
        let Some(readings) = &mut self.readings else {
            return Ok(None);
        };
        let ends: Vec<_> = text
            .grapheme_indices(true)
            .take_while(|(_, cluster)| {
                single_char(cluster)
                    .is_some_and(|character| is_han(character) || is_kana(character))
            })
            .take(12)
            .map(|(index, cluster)| index + cluster.len())
            .collect();
        for end in ends.into_iter().rev() {
            let word = &text[..end];
            let reading = match self.known.get(word) {
                Some(value) => value.clone(),
                None => {
                    let mut rows = readings.query([word]).map_err(Failure::pack)?;
                    let mut found = None;
                    while let Some(row) = rows.next().map_err(Failure::pack)? {
                        let value: String = row.get(0).map_err(Failure::pack)?;
                        if kana_unit(word, &value, false).is_some() {
                            found = Some(value);
                            break;
                        }
                    }
                    self.known.insert(word.into(), found.clone());
                    found
                }
            };
            if let Some(reading) = reading {
                return Ok(Some((word, reading)));
            }
        }
        Ok(None)
    }

    fn apply_ruby(
        &mut self,
        sentence: &str,
        offset: usize,
        units: Vec<Unit>,
        ruby: &[RubyReading],
        independent_variants: bool,
    ) -> Result<Vec<Unit>> {
        let original: Vec<_> = units
            .into_iter()
            .scan(0, |end, unit| {
                let start = *end;
                *end += unit.text.len();
                Some((start..*end, unit))
            })
            .collect();
        let mut replacements = Vec::with_capacity(ruby.len());
        let mut cursor = 0;
        for (index, annotation) in ruby.iter().enumerate() {
            let [first, last] = annotation.span;
            let mut span = first - offset..last - offset;
            let Some(surface) = sentence.get(span.clone()) else {
                continue;
            };
            let unit_index = original.partition_point(|(range, _)| range.end <= span.start);
            let mut reading = annotation.reading.clone();
            let mut lexical = None;
            if let Some((range, base)) = original.get(unit_index)
                && range.start >= cursor
                && span.end <= range.end
                && ruby
                    .get(index + 1)
                    .is_none_or(|next| next.span[0] >= offset + range.end)
            {
                let prefix = &sentence[range.start..span.start];
                let suffix = &sentence[span.end..range.end];
                if prefix.chars().all(is_kana) && suffix.chars().all(is_kana) {
                    reading = format!("{prefix}{reading}{suffix}");
                    span = range.clone();
                    if let Some(base_reading) = base
                        .japanese_lexical
                        .as_ref()
                        .map(|lexical| lexical.surface_reading.as_str())
                        .or(base.reading.as_deref())
                        .or_else(|| base.text.chars().all(is_kana).then_some(base.text.as_str()))
                        && reading
                            .chars()
                            .map(hiragana)
                            .eq(base_reading.chars().map(hiragana))
                    {
                        lexical = base.japanese_lexical.clone();
                    }
                }
            }
            let base = &sentence[span.clone()];
            let annotation_unit = |base: &str, reading: &str| {
                make_kana_unit(base, reading, independent_variants, true)
                    .or_else(|| make_kana_unit(base, reading, false, true))
            };
            let mut unit = if let Some(unit) = annotation_unit(base, &reading) {
                unit
            } else {
                span = first - offset..last - offset;
                reading = annotation.reading.clone();
                lexical = None;
                let Some(unit) = annotation_unit(surface, &reading) else {
                    continue;
                };
                unit
            };
            unit.reading = Some(reading);
            unit.japanese_lexical = lexical;
            cursor = span.end;
            replacements.push((span, unit));
        }

        cursor = 0;
        let mut original = original.into_iter().peekable();
        let mut result = Vec::new();
        for (span, unit) in replacements {
            self.emit_plain_japanese(&mut result, &mut original, sentence, cursor..span.start)?;
            result.push(unit);
            cursor = span.end;
        }
        self.emit_plain_japanese(&mut result, &mut original, sentence, cursor..sentence.len())?;
        Ok(result)
    }

    fn emit_plain_japanese(
        &mut self,
        result: &mut Vec<Unit>,
        original: &mut std::iter::Peekable<impl Iterator<Item = (std::ops::Range<usize>, Unit)>>,
        sentence: &str,
        span: std::ops::Range<usize>,
    ) -> Result<()> {
        while let Some((range, _)) = original.peek().filter(|(range, _)| range.start < span.end) {
            let start = range.start.max(span.start);
            let end = range.end.min(span.end);
            if start == range.start && end == range.end {
                result.push(original.next().expect("peeked unit").1);
            } else {
                if start < end {
                    result.extend(self.units(&sentence[start..end], "ja")?);
                }
                if range.end > span.end {
                    break;
                }
                original.next();
            }
        }
        Ok(())
    }
}

pub(crate) fn japanese_grammar_units(text: &str, segmenter: &Segmenter) -> Result<Vec<Unit>> {
    Reader::new(None)?.japanese_units(text, segmenter)
}

pub(super) fn enrich_pinned_japanese(sentence: &mut Sentence, segmenter: &Segmenter) -> Result<()> {
    let tokens = segmenter
        .segment(Cow::Borrowed(&sentence.text))
        .map_err(Failure::pack)?;
    let mut tokens = tokens.into_iter().peekable();
    let mut end = 0;
    for unit in &mut sentence.units {
        let start = end;
        end += unit.text.len();
        while tokens.next_if(|token| token.byte_start < start).is_some() {}
        let Some(mut token) =
            tokens.next_if(|token| token.byte_start == start && token.byte_end == end)
        else {
            continue;
        };
        let Some(reading) = token
            .get("reading")
            .map(|value| value.chars().map(hiragana).collect::<String>())
        else {
            continue;
        };
        if sentence.text.get(start..end) == Some(unit.text.as_str())
            && unit.reading.as_ref().map_or_else(
                || unit.text.chars().map(hiragana).eq(reading.chars()),
                |stored| stored == &reading,
            )
        {
            unit.japanese_lexical = lexical_analysis(&mut token, &unit.text, reading);
        }
    }
    Ok(())
}

// The pinned Lindera IPADIC metadata names these two native columns in reverse.
const IPADIC_CONJUGATION_TYPE: &str = "conjugation_form";
const IPADIC_CONJUGATION_FORM: &str = "conjugation_type";

fn lexical_analysis(
    token: &mut Token<'_>,
    surface: &str,
    reading: String,
) -> Option<JapaneseLexical> {
    if !token.word_id.is_system() || reading.is_empty() || !reading.chars().all(is_kana) {
        return None;
    }
    let part_of_speech = token.get("part_of_speech")?.to_owned();
    let lemma = token
        .get("base_form")
        .filter(|value| !value.is_empty() && *value != "*")
        .unwrap_or(surface)
        .to_owned();
    let conjugation_type = token
        .get(IPADIC_CONJUGATION_TYPE)
        .filter(|value| !value.is_empty() && *value != "*")
        .map(str::to_owned);
    let conjugation_form = token
        .get(IPADIC_CONJUGATION_FORM)
        .filter(|value| !value.is_empty() && *value != "*")
        .map(str::to_owned);
    let lemma_readings = if lemma == surface {
        vec![reading.clone()]
    } else {
        lemma_readings(
            token,
            &lemma,
            &part_of_speech,
            conjugation_type.as_deref(),
            &reading,
        )
    };
    Some(JapaneseLexical {
        lemma,
        surface_reading: reading,
        lemma_readings,
        part_of_speech,
        conjugation_type,
        conjugation_form,
    })
}

fn lemma_readings(
    token: &Token<'_>,
    lemma: &str,
    part_of_speech: &str,
    conjugation: Option<&str>,
    surface_reading: &str,
) -> Vec<String> {
    let mut readings = Vec::new();
    let mut best = 0;
    let dictionary = token.dictionary;
    for (_, entry) in dictionary
        .prefix_dictionary
        .prefix(lemma)
        .filter(|(length, _)| *length == lemma.len())
    {
        let mut candidate = Token::new(
            Cow::Borrowed(lemma),
            0,
            lemma.len(),
            0,
            entry.word_id(),
            dictionary,
            None,
        );
        if candidate.get("base_form") != Some(lemma)
            || candidate.get("part_of_speech") != Some(part_of_speech)
            || conjugation.is_some_and(|kind| candidate.get(IPADIC_CONJUGATION_TYPE) != Some(kind))
        {
            continue;
        }
        let Some(reading) = candidate
            .get("reading")
            .filter(|reading| !reading.is_empty() && reading.chars().all(is_kana))
        else {
            continue;
        };
        let reading = reading.chars().map(hiragana).collect::<String>();
        let score = surface_reading
            .chars()
            .zip(reading.chars())
            .take_while(|(left, right)| left == right)
            .count();
        if score > best {
            readings.clear();
            best = score;
        }
        if score == best && !readings.contains(&reading) {
            readings.push(reading);
        }
    }
    if readings.len() > 8 {
        readings.clear();
    }
    readings
}

pub(crate) fn kana_spelling(surface: &str, reading: &str) -> Result<Unit> {
    make_kana_unit(surface, reading, true, true)
        .or_else(|| make_kana_unit(surface, reading, false, true))
        .ok_or_else(|| Failure::missing("unsupported kana spelling"))
}

pub(crate) fn japanese_keys(reading: &str) -> Vec<String> {
    let reading = reading.chars().map(hiragana).collect::<String>();
    kana_unit(&reading, &reading, true).map_or_else(Vec::new, |unit| unit.keys)
}

fn single_char(grapheme: &str) -> Option<char> {
    grapheme
        .chars()
        .next()
        .filter(|character| character.len_utf8() == grapheme.len())
}

fn ascii_word(text: &str) -> &str {
    let mut end = 0;
    let mut clusters = text.grapheme_indices(true).peekable();
    while let Some((index, cluster)) = clusters.next() {
        let Some(character) = single_char(cluster) else {
            break;
        };
        let lexical_joiner = matches!(character, '\'' | '-')
            && clusters
                .peek()
                .and_then(|(_, following)| single_char(following))
                .is_some_and(|next| next.is_ascii_alphanumeric());
        if !character.is_ascii_alphanumeric() && !lexical_joiner {
            break;
        }
        end = index + cluster.len();
    }
    &text[..end]
}

pub(crate) fn unit(text: &str, key: Option<String>) -> Unit {
    Unit {
        text: text.into(),
        reading: None,
        romaji: None,
        pronunciation: None,
        speech_reading: None,
        japanese_lexical: None,
        gloss_senses: Default::default(),
        keys: key.into_iter().collect(),
        gloss: Localized::new(),
    }
}

fn is_han(character: char) -> bool {
    matches!(character, '\u{3400}'..='\u{9fff}' | '\u{20000}'..='\u{323af}' | '\u{3005}' | '\u{3006}' | '\u{3007}')
}

fn is_kana(character: char) -> bool {
    matches!(character, '\u{3041}'..='\u{3096}' | '\u{30a1}'..='\u{30f6}' | '\u{30fc}')
}

fn kana_unit(text: &str, reading: &str, independent_variants: bool) -> Option<Unit> {
    make_kana_unit(text, reading, independent_variants, false)
}

fn make_kana_unit(
    text: &str,
    reading: &str,
    independent_variants: bool,
    show_romanization: bool,
) -> Option<Unit> {
    const MAX_VARIANTS: usize = 64;
    let mut cursor = 0;
    let mut shown = String::new();
    let mut primary = String::new();
    let mut alternative = String::new();
    let mut variants = Vec::<String>::new();
    while cursor < reading.len() {
        let piece = kana_piece(reading, cursor)?;
        let key = if piece.spelling == "n" {
            "nn"
        } else {
            &piece.spelling
        };
        let lenient = piece.alternative.as_deref().unwrap_or(key);
        if independent_variants && lenient != key {
            if variants.len() * 2 + 2 > MAX_VARIANTS {
                return None;
            }
            let other = variants
                .iter()
                .map(|prefix| format!("{prefix}{lenient}"))
                .chain([format!("{primary}{lenient}")])
                .collect::<Vec<_>>();
            for variant in &mut variants {
                variant.push_str(key);
            }
            variants.extend(other);
        } else {
            for variant in &mut variants {
                variant.push_str(key);
            }
        }
        primary.push_str(key);
        if !independent_variants {
            alternative.push_str(lenient);
        }
        shown.push_str(&piece.spelling);
        cursor = piece.end;
    }
    if primary.is_empty() {
        return None;
    }
    let mut unit = unit(text, Some(primary.clone()));
    if independent_variants {
        unit.keys.extend(variants);
    } else if alternative != primary
        && !alternative.starts_with(&primary)
        && !primary.starts_with(&alternative)
    {
        unit.keys.push(alternative);
    }
    if show_romanization || text != reading {
        unit.romaji = Some(shown);
    }
    Some(unit)
}

fn loanword_mora(head: char, tail: char) -> Option<(&'static str, Option<&'static str>)> {
    Some(match (head, tail) {
        ('\u{3044}', '\u{3047}') => ("ye", None),
        ('\u{3046}', '\u{3043}') => ("wi", None),
        ('\u{3046}', '\u{3047}') => ("we", None),
        ('\u{3046}', '\u{3049}') => ("wo", None),
        ('\u{304f}', '\u{3041}') => ("kwa", None),
        ('\u{304f}', '\u{3043}') => ("kwi", None),
        ('\u{304f}', '\u{3047}') => ("kwe", None),
        ('\u{304f}', '\u{3049}') => ("kwo", None),
        ('\u{3050}', '\u{3041}') => ("gwa", None),
        ('\u{3057}', '\u{3047}') => ("she", Some("sye")),
        ('\u{3058}', '\u{3047}') => ("je", Some("jye")),
        ('\u{3061}', '\u{3047}') => ("che", Some("tye")),
        ('\u{3064}', '\u{3041}') => ("tsa", None),
        ('\u{3064}', '\u{3043}') => ("tsi", None),
        ('\u{3064}', '\u{3047}') => ("tse", None),
        ('\u{3064}', '\u{3049}') => ("tso", None),
        ('\u{3066}', '\u{3043}') => ("ti", Some("thi")),
        ('\u{3066}', '\u{3085}') => ("tyu", Some("thu")),
        ('\u{3067}', '\u{3043}') => ("di", Some("dhi")),
        ('\u{3067}', '\u{3085}') => ("dyu", Some("dhu")),
        ('\u{3068}', '\u{3045}') => ("tu", Some("twu")),
        ('\u{3069}', '\u{3045}') => ("du", Some("dwu")),
        ('\u{3075}', '\u{3041}') => ("fa", None),
        ('\u{3075}', '\u{3043}') => ("fi", None),
        ('\u{3075}', '\u{3047}') => ("fe", None),
        ('\u{3075}', '\u{3049}') => ("fo", None),
        ('\u{3075}', '\u{3085}') => ("fyu", None),
        ('\u{3094}', '\u{3041}') => ("va", None),
        ('\u{3094}', '\u{3043}') => ("vi", None),
        ('\u{3094}', '\u{3047}') => ("ve", None),
        ('\u{3094}', '\u{3049}') => ("vo", None),
        ('\u{3094}', '\u{3085}') => ("vyu", None),
        _ => return None,
    })
}

fn splits_loanword_mora(text: &str, at: usize) -> bool {
    let Some(left) = text[..at].chars().next_back().map(hiragana) else {
        return false;
    };
    let mut right = text[at..].chars().map(hiragana);
    let Some(head) = right.next() else {
        return false;
    };
    loanword_mora(left, head).is_some()
        || (left == '\u{3063}'
            && right
                .next()
                .is_some_and(|tail| loanword_mora(head, tail).is_some()))
}

struct KanaPiece {
    spelling: String,
    alternative: Option<String>,
    end: usize,
}

fn geminate_initial(key: &str) -> Option<char> {
    if key.starts_with("ch") {
        Some('t')
    } else {
        key.chars()
            .next()
            .filter(|head| !"aiueonx-".contains(*head))
    }
}

fn kana_piece(text: &str, start: usize) -> Option<KanaPiece> {
    let head = single_char(text[start..].graphemes(true).next()?)?;
    let next = start + head.len_utf8();
    if hiragana(head) == '\u{3063}'
        && let Some(mut piece) = mora(text, next)
        && let Some(initial) = geminate_initial(&piece.spelling)
    {
        piece.spelling.insert(0, initial);
        if let Some(alternative) = &mut piece.alternative
            && let Some(initial) = geminate_initial(alternative)
        {
            alternative.insert(0, initial);
        }
        return Some(piece);
    }
    mora(text, start)
}

fn mora(text: &str, start: usize) -> Option<KanaPiece> {
    let mut clusters = text[start..].graphemes(true);
    let head = single_char(clusters.next()?)?;
    let key = kana_key(hiragana(head))?;
    let next = start + head.len_utf8();
    if let Some(tail) = clusters.next().and_then(single_char) {
        if let Some((spelling, alternative)) = loanword_mora(hiragana(head), hiragana(tail)) {
            return Some(KanaPiece {
                spelling: spelling.into(),
                alternative: alternative.map(str::to_owned),
                end: next + tail.len_utf8(),
            });
        }
        let vowel = match hiragana(tail) {
            '\u{3083}' => Some('a'),
            '\u{3085}' => Some('u'),
            '\u{3087}' => Some('o'),
            _ => None,
        };
        if let Some(vowel) = vowel {
            let stems = match key {
                "shi" => Some(("sh", Some("sy"))),
                "chi" => Some(("ch", Some("ty"))),
                "ji" => Some(("j", Some("zy"))),
                "ki" => Some(("ky", None)),
                "gi" => Some(("gy", None)),
                "ni" => Some(("ny", None)),
                "hi" => Some(("hy", None)),
                "bi" => Some(("by", None)),
                "pi" => Some(("py", None)),
                "mi" => Some(("my", None)),
                "ri" => Some(("ry", None)),
                _ => None,
            };
            if let Some((stem, alt_stem)) = stems {
                return Some(KanaPiece {
                    spelling: format!("{stem}{vowel}"),
                    alternative: alt_stem.map(|alt| format!("{alt}{vowel}")),
                    end: next + tail.len_utf8(),
                });
            }
        }
    }
    let alternative = match key {
        "shi" => Some("si"),
        "ji" => Some("zi"),
        "chi" => Some("ti"),
        "tsu" => Some("tu"),
        "fu" => Some("hu"),
        _ => None,
    };
    Some(KanaPiece {
        spelling: key.into(),
        alternative: alternative.map(str::to_owned),
        end: next,
    })
}

pub(crate) fn hiragana(character: char) -> char {
    if ('\u{30a1}'..='\u{30f6}').contains(&character) {
        return char::from_u32(u32::from(character) - 0x60).unwrap_or(character);
    }
    character
}

fn kana_key(character: char) -> Option<&'static str> {
    const KEYS: [&str; 86] = [
        "xa", "a", "xi", "i", "xu", "u", "xe", "e", "xo", "o", "ka", "ga", "ki", "gi", "ku", "gu",
        "ke", "ge", "ko", "go", "sa", "za", "shi", "ji", "su", "zu", "se", "ze", "so", "zo", "ta",
        "da", "chi", "di", "xtsu", "tsu", "du", "te", "de", "to", "do", "na", "ni", "nu", "ne",
        "no", "ha", "ba", "pa", "hi", "bi", "pi", "fu", "bu", "pu", "he", "be", "pe", "ho", "bo",
        "po", "ma", "mi", "mu", "me", "mo", "xya", "ya", "xyu", "yu", "xyo", "yo", "ra", "ri",
        "ru", "re", "ro", "xwa", "wa", "wi", "we", "wo", "n", "vu", "xka", "xke",
    ];
    if character == '\u{30fc}' {
        return Some("-");
    }
    let index = u32::from(character).checked_sub(0x3041)? as usize;
    KEYS.get(index).copied()
}

#[cfg(test)]
mod ruby_tests {
    use super::*;

    #[test]
    fn imported_decimal_points_stay_inside_the_original_sentences() {
        for (language, first, second) in [
            ("en", "The route is 2.5 kilometers.", "It is popular."),
            (
                "ja",
                "2.5\u{30ad}\u{30ed}\u{3067}\u{3059}\u{3002}",
                "\u{5b89}\u{5168}\u{3067}\u{3059}\u{3002}",
            ),
            (
                "ja",
                "\u{ff12}\u{ff0e}\u{ff15}\u{30ad}\u{30ed}\u{3067}\u{3059}\u{ff0e}",
                "\u{5b89}\u{5168}\u{3067}\u{3059}\u{3002}",
            ),
            (
                "ko",
                "-.5\u{b3c4}\u{c785}\u{b2c8}\u{b2e4}.",
                "\u{cd94}\u{c6cc}\u{c694}.",
            ),
        ] {
            let source = format!("{first} {second}");
            let (body, blocks, sentences) =
                parse_with_ruby(&source, language, false, None, None, &[]).unwrap();
            assert_eq!(sentences.len(), 2, "{source}");
            assert_eq!(sentences[0].text, first);
            assert_eq!(sentences[1].text, second);
            assert!(Block::validate_sequence(&blocks, &body, &sentences));
        }
    }

    #[test]
    fn loanword_morae_keep_their_source_spans_and_direct_keys() {
        let mut reader = Reader::new(None).unwrap();
        for (surface, expected) in [
            ("\u{30d5}\u{30a1}", &["fa"][..]),
            ("\u{30d5}\u{30a3}", &["fi"]),
            ("\u{30c6}\u{30a3}", &["ti", "thi"]),
            ("\u{30c7}\u{30a3}", &["di", "dhi"]),
            ("\u{30c8}\u{30a5}", &["tu", "twu"]),
            ("\u{30c9}\u{30a5}", &["du", "dwu"]),
            ("\u{30d5}\u{30e5}", &["fyu"]),
            ("\u{30f4}\u{30a7}", &["ve"]),
            ("\u{30c3}\u{30d5}\u{30a1}", &["ffa"]),
            ("\u{30c3}\u{30c1}\u{30a7}", &["tche", "ttye"]),
            ("\u{30c3}\u{30c6}\u{30a3}", &["tti", "tthi"]),
            ("\u{3062}", &["di"]),
            ("\u{3065}", &["du"]),
            ("\u{3063}\u{3061}", &["tchi", "tti"]),
            ("\u{3063}\u{3075}", &["ffu", "hhu"]),
        ] {
            let units = reader.units(surface, "ja").unwrap();
            assert_eq!(units.len(), 1, "{surface}");
            assert_eq!(units[0].text, surface);
            assert_eq!(units[0].keys, expected, "{surface}");
        }
        let loanword = "\u{30c3}\u{30c1}\u{30a7}";
        assert!(!splits_loanword_mora(loanword, 0));
        assert!(splits_loanword_mora(loanword, 3));
        assert!(splits_loanword_mora(loanword, 6));
        assert!(!splits_loanword_mora(loanword, loanword.len()));

        let reading = "\u{30c6}\u{30a3}\u{30fc}";
        let ruby = [RubyReading {
            span: [0, 3],
            reading: reading.into(),
        }];
        let (body, blocks, sentences) =
            parse_with_ruby("Tea\u{3002}", "ja", false, None, None, &ruby).unwrap();
        assert!(Block::validate_sequence(&blocks, &body, &sentences));
        let unit = &sentences[0].units[0];
        assert_eq!(unit.text, "Tea");
        assert_eq!(unit.reading.as_deref(), Some(reading));
        assert_eq!(unit.romaji.as_deref(), Some("ti-"));
        assert_eq!(unit.keys, ["ti-", "thi-"]);
    }

    #[test]
    fn authored_kana_keep_exact_sentence_and_typing_positions() {
        let line = "\u{540d}\u{524d}\u{306f}\u{307e}\u{3060}\u{7121}\u{3044}\u{3002}\u{96a3}\u{5bb6}\u{306f}\u{9759}\u{304b}\u{3060}\u{3002}";
        let base = "\u{96a3}\u{5bb6}";
        let start = line.find(base).unwrap();
        let mut ruby = vec![
            RubyReading {
                span: [1, 2],
                reading: " \u{30c8}\u{30ca}\u{30ea} ".into(),
            },
            RubyReading {
                span: [start, start + base.len()],
                reading: " \u{30c8}\u{30ca}\u{30ea} ".into(),
            },
        ];
        assert!(!valid_ruby_readings(line, &ruby));
        retain_valid_ruby_readings(line, &mut ruby);
        assert!(valid_ruby_readings(line, &ruby));
        assert_eq!(ruby.len(), 1);
        let (body, blocks, sentences) =
            parse_with_ruby(line, "ja", false, None, None, &ruby).unwrap();
        assert_eq!(body, line);
        assert!(Block::validate_sequence(&blocks, &body, &sentences));
        let unit = &sentences[1].units[0];
        assert_eq!(unit.text, base);
        assert_eq!(unit.reading.as_deref(), Some("\u{30c8}\u{30ca}\u{30ea}"));
        assert_eq!(unit.romaji.as_deref(), Some("tonari"));
        assert_eq!(unit.keys, ["tonari"]);
    }

    #[test]
    fn compatible_ruby_and_okurigana_keep_the_original_lemma() {
        let surface = "\u{751f}\u{308c}";
        let base_reading = "\u{3046}\u{307e}\u{308c}";
        let kana = "\u{305f}";
        let mut base = kana_unit(surface, base_reading, true).unwrap();
        let lexeme = JapaneseLexical {
            lemma: format!("{surface}\u{308b}"),
            surface_reading: base_reading.into(),
            lemma_readings: vec![format!("{base_reading}\u{308b}")],
            part_of_speech: "\u{52d5}\u{8a5e}".into(),
            conjugation_form: None,
            conjugation_type: None,
        };
        base.japanese_lexical = Some(lexeme.clone());
        let sentence = format!("{surface}{kana}");
        let mut reader = Reader::new(None).unwrap();
        let morphology = vec![base, kana_unit(kana, kana, true).unwrap()];
        let ruby = |reading: &str| RubyReading {
            span: [0, 3],
            reading: reading.into(),
        };
        let units = reader
            .apply_ruby(
                &sentence,
                0,
                morphology.clone(),
                &[ruby("\u{3046}\u{307e}")],
                true,
            )
            .unwrap();
        assert_eq!(units[0].text, surface);
        assert_eq!(units[0].keys, ["umare"]);
        assert_eq!(
            units[0].japanese_lexical.as_ref().unwrap().lemma,
            lexeme.lemma
        );
        assert_eq!(units[1].text, kana);

        let units = reader
            .apply_ruby(&sentence, 0, morphology, &[ruby("\u{305b}\u{3044}")], true)
            .unwrap();
        assert_eq!(units[0].text, surface);
        assert_eq!(units[0].keys, ["seire"]);
        assert!(units[0].japanese_lexical.is_none());
    }

    #[test]
    fn authored_kana_take_precedence_over_contextual_pronunciation() {
        let kana = "\u{306f}";
        let mut particle = kana_unit(kana, kana, true).unwrap();
        particle.pronunciation = Some("wa".to_owned());
        let units = Reader::new(None)
            .unwrap()
            .apply_ruby(
                kana,
                0,
                vec![particle],
                &[RubyReading {
                    span: [0, kana.len()],
                    reading: kana.into(),
                }],
                true,
            )
            .unwrap();
        assert_eq!(units[0].reading.as_deref(), Some(kana));
        assert_eq!(units[0].romaji.as_deref(), Some("ha"));
        assert_eq!(units[0].keys, ["ha"]);
        assert!(units[0].pronunciation.is_none());

        let surface = "\u{9ad8}\u{6821}";
        let reading = "\u{3053}\u{3046}\u{3053}\u{3046}";
        let mut base = kana_unit(surface, reading, true).unwrap();
        base.speech_reading = Some("\u{3053}\u{30fc}\u{3053}\u{30fc}".into());
        let units = Reader::new(None)
            .unwrap()
            .apply_ruby(
                surface,
                0,
                vec![base],
                &[RubyReading {
                    span: [0, surface.len()],
                    reading: reading.into(),
                }],
                true,
            )
            .unwrap();
        assert_eq!(units[0].reading.as_deref(), Some(reading));
        assert_eq!(units[0].keys, ["koukou"]);
        assert!(units[0].speech_reading.is_none());
    }
}
