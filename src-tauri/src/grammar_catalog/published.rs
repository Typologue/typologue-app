use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
};

use serde::Deserialize;

use super::{CATALOG_ID, Construction, Ending, Evidence, hangul};
use crate::{
    Failure, Result,
    pack::{
        Grammar, Localized, Sentence, Source, Unit, bounded_dataset_text as bounded_text,
        valid_dataset_source, valid_dataset_url,
    },
};

mod aliases;

pub(crate) const MAX_CATALOGS: usize = 8;
const MAX_PAYLOAD_BYTES: u64 = 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_VARIANTS: usize = 8;
const MAX_TOKENS: usize = 8;
const MAX_SENTENCE_MATCHES: usize = 32;

#[derive(Clone, Copy)]
pub(crate) enum KoreanPredicateClass {
    Verb,
    VerbOrAdjective,
    PreferVerb,
}

pub(crate) struct KoreanPredicate {
    pub(crate) lemma: String,
    pub(crate) alternate_lemma: Option<String>,
    pub(crate) class: KoreanPredicateClass,
    pub(crate) prospective: bool,
}

enum KoreanPredicateEnding {
    Connective(char),
    Prospective,
}

pub(crate) struct Catalog {
    data: CatalogData,
    surfaces: HashMap<String, Vec<IndexedSequence>>,
    lemmas: HashMap<String, Vec<IndexedSequence>>,
    korean_endings: HashMap<char, Vec<(usize, usize)>>,
    aliases: Option<aliases::Index>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct CatalogData {
    schema_version: u32,
    id: String,
    revision: u32,
    language: String,
    edition: String,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    form: String,
    locator: String,
    url: Option<String>,
    explanation: Localized,
    rule: Rule,
}

impl Entry {
    fn korean_predicate(&self) -> Option<(KoreanPredicateEnding, KoreanPredicateClass)> {
        use KoreanPredicateClass::{PreferVerb, Verb, VerbOrAdjective};
        use KoreanPredicateEnding::{Connective, Prospective};
        use aliases::Context::{KoreanGoConnective, KoreanJiConnective, KoreanProspective};

        let Rule::SourceAlias { context, .. } = self.rule else {
            return None;
        };
        match (self.id.as_str(), context) {
            ("ability-su-itda" | "inability-su-eopda", KoreanProspective) => {
                Some((Prospective, Verb))
            }
            ("desire-go-sipda", KoreanGoConnective) => Some((Connective('\u{ace0}'), Verb)),
            ("negation-ji-anta" | "inability-ji-motada", KoreanJiConnective) => {
                Some((Connective('\u{c9c0}'), VerbOrAdjective))
            }
            ("prohibition-ji-malda", KoreanJiConnective) => {
                Some((Connective('\u{c9c0}'), PreferVerb))
            }
            _ => None,
        }
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", deny_unknown_fields, rename_all = "camelCase")]
enum Rule {
    JapaneseSequence {
        variants: Vec<Vec<JapaneseToken>>,
    },
    FinalHangulWord {
        variants: Vec<Ending>,
    },
    SourceAlias {
        variants: Vec<String>,
        #[serde(default)]
        context: aliases::Context,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct JapaneseToken {
    surface: Option<String>,
    lemma: Option<String>,
    part_of_speech: Option<String>,
    conjugation_form: Option<String>,
}

#[derive(Clone, Copy)]
struct IndexedSequence {
    entry: usize,
    variant: usize,
    offset: usize,
}

pub(super) struct JapaneseAnalysis {
    units: Vec<Unit>,
    pinned_boundaries: Vec<Option<usize>>,
}

impl JapaneseAnalysis {
    pub(super) fn new(
        sentence: &Sentence,
        segmenter: &lindera::segmenter::Segmenter,
    ) -> Result<Option<Self>> {
        let pinned = unit_boundaries(&sentence.text, &sentence.units);
        let Some(pinned) = pinned else {
            return Ok(None);
        };
        let units = crate::articles::text::japanese_grammar_units(&sentence.text, segmenter)?;
        Ok(
            unit_boundaries(&sentence.text, &units).map(|positions| Self {
                units,
                pinned_boundaries: positions
                    .iter()
                    .map(|byte| pinned.binary_search(byte).ok())
                    .collect(),
            }),
        )
    }

    fn anchor(&self, start: usize, end: usize) -> Option<[usize; 2]> {
        Some([self.pinned_boundaries[start]?, self.pinned_boundaries[end]?])
    }
}

fn unit_boundaries(text: &str, units: &[Unit]) -> Option<Vec<usize>> {
    let mut boundaries = Vec::with_capacity(units.len() + 1);
    boundaries.push(0);
    let mut end = 0;
    for unit in units {
        let start = end;
        end += unit.text.len();
        if start == end || text.get(start..end) != Some(&unit.text) {
            return None;
        }
        boundaries.push(end);
    }
    (end == text.len()).then_some(boundaries)
}

impl Catalog {
    pub(crate) fn source(&self) -> &str {
        &self.data.id
    }

    pub(crate) fn open(path: &Path, bytes: u64, id: &str, source: &Source) -> Result<Self> {
        if !(1..=MAX_PAYLOAD_BYTES).contains(&bytes) || !valid_dataset_source(source) {
            return Err(Failure::pack(
                "invalid grammar payload size or source terms",
            ));
        }
        let file = BufReader::new(File::open(path).map_err(Failure::pack)?);
        let data: CatalogData = serde_json::from_reader(file).map_err(Failure::pack)?;
        let references: &[&str] = match data.language.as_str() {
            "ja" => &["en", "zh-CN"],
            "ko" => &["en", "zh-CN", "ja"],
            _ => return Err(Failure::pack("invalid grammar catalog language")),
        };
        if data.schema_version != 1
            || data.id != id
            || !slug(id)
            || id == CATALOG_ID
            || data.revision == 0
            || !bounded_text(&data.edition, 160)
            || !(1..=MAX_ENTRIES).contains(&data.entries.len())
        {
            return Err(Failure::pack("invalid grammar catalog identity or edition"));
        }
        let mut catalog = Self {
            data,
            surfaces: HashMap::new(),
            lemmas: HashMap::new(),
            korean_endings: HashMap::new(),
            aliases: None,
        };
        let mut ids = HashSet::new();
        let mut literals = Vec::new();
        for (index, entry) in catalog.data.entries.iter().enumerate() {
            if !slug(&entry.id)
                || !ids.insert(&entry.id)
                || !bounded_text(&entry.form, 160)
                || !bounded_text(&entry.locator, 256)
                || entry
                    .url
                    .as_deref()
                    .is_some_and(|url| !valid_dataset_url(url))
                || entry.explanation.len() != references.len()
                || !references.iter().all(|reference| {
                    entry
                        .explanation
                        .get(*reference)
                        .is_some_and(|text| bounded_text(text, 1024))
                })
            {
                return Err(Failure::pack("invalid grammar entry or explanation"));
            }
            match &entry.rule {
                Rule::JapaneseSequence { variants }
                    if catalog.data.language == "ja"
                        && (1..=MAX_VARIANTS).contains(&variants.len()) =>
                {
                    for (variant, sequence) in variants.iter().enumerate() {
                        if !(1..=MAX_TOKENS).contains(&sequence.len())
                            || !sequence.iter().all(JapaneseToken::valid)
                        {
                            return Err(Failure::pack("invalid Japanese token sequence"));
                        }
                        let (offset, seed) = sequence
                            .iter()
                            .enumerate()
                            .rev()
                            .find(|(_, token)| token.surface.is_some() || token.lemma.is_some())
                            .ok_or_else(|| {
                                Failure::pack("Japanese grammar sequence needs a surface or lemma")
                            })?;
                        let (index_by_key, key) = if let Some(surface) = &seed.surface {
                            (&mut catalog.surfaces, surface)
                        } else {
                            (
                                &mut catalog.lemmas,
                                seed.lemma.as_ref().expect("validated lemma key"),
                            )
                        };
                        index_by_key
                            .entry(key.clone())
                            .or_default()
                            .push(IndexedSequence {
                                entry: index,
                                variant,
                                offset,
                            });
                    }
                }
                Rule::FinalHangulWord { variants }
                    if catalog.data.language == "ko"
                        && (1..=MAX_VARIANTS).contains(&variants.len()) =>
                {
                    for (variant, ending) in variants.iter().enumerate() {
                        if !bounded_text(&ending.surface, 64)
                            || !ending.surface.chars().all(hangul)
                            || ending
                                .preceding_coda
                                .is_some_and(|coda| coda >= 28 || ending.allow_whole_word)
                        {
                            return Err(Failure::pack("invalid Korean ending"));
                        }
                        let key = ending
                            .surface
                            .chars()
                            .next_back()
                            .expect("validated ending");
                        catalog
                            .korean_endings
                            .entry(key)
                            .or_default()
                            .push((index, variant));
                    }
                }
                Rule::SourceAlias { variants, context }
                    if (1..=MAX_VARIANTS).contains(&variants.len()) =>
                {
                    let mut seen = HashSet::new();
                    for (variant, surface) in variants.iter().enumerate() {
                        if !aliases::valid(surface, &catalog.data.language, *context)
                            || !seen.insert(surface)
                        {
                            return Err(Failure::pack("invalid or duplicate grammar alias"));
                        }
                        literals.push((index, variant, surface.as_str()));
                    }
                }
                _ => {
                    return Err(Failure::pack(
                        "invalid grammar rule for the catalog language",
                    ));
                }
            }
        }
        catalog.aliases = aliases::Index::build(&literals)?;
        Ok(catalog)
    }

    pub(crate) fn language(&self) -> &str {
        &self.data.language
    }

    pub(crate) fn id(&self) -> &str {
        &self.data.id
    }

    pub(crate) fn construction(&self, id: &str) -> Option<Construction<'_>> {
        let entry = self.data.entries.iter().find(|entry| entry.id == id)?;
        Some(Construction {
            catalog_id: self.id(),
            source_id: self.id(),
            revision: self.data.revision,
            entry_id: &entry.id,
            language: self.language(),
            form: &entry.form,
            explanation: &entry.explanation,
            locator: Some(&entry.locator),
            url: entry.url.as_deref(),
        })
    }

    pub(super) fn needs_japanese_analysis(&self) -> bool {
        !self.surfaces.is_empty() || !self.lemmas.is_empty()
    }

    pub(super) fn cards(
        &self,
        sentence: &Sentence,
        last: Option<usize>,
        analysis: Option<&JapaneseAnalysis>,
    ) -> Vec<Grammar> {
        let mut matches = BTreeSet::new();
        if self.language() == "ja" {
            let units = analysis.map_or(sentence.units.as_slice(), |analysis| &analysis.units);
            for (index, unit) in units.iter().enumerate() {
                let surfaces = self.surfaces.get(&unit.text);
                let lemmas = unit
                    .japanese_lexical
                    .as_ref()
                    .and_then(|lexical| self.lemmas.get(&lexical.lemma));
                for candidate in surfaces.into_iter().chain(lemmas).flatten() {
                    let entry = &self.data.entries[candidate.entry];
                    let Rule::JapaneseSequence { variants } = &entry.rule else {
                        unreachable!("Japanese sequence index");
                    };
                    let sequence = &variants[candidate.variant];
                    let Some(start) = index.checked_sub(candidate.offset) else {
                        continue;
                    };
                    let end = start + sequence.len();
                    if units.get(start..end).is_some_and(|units| {
                        sequence
                            .iter()
                            .zip(units)
                            .all(|(test, unit)| test.matches(unit))
                    }) && let Some(anchor) =
                        analysis.map_or(Some([start, end]), |analysis| analysis.anchor(start, end))
                        && !has_authored_match(sentence, entry, anchor)
                    {
                        matches.insert((anchor, candidate.entry));
                        if matches.len() == MAX_SENTENCE_MATCHES {
                            return self.grammar(matches);
                        }
                    }
                }
            }
        } else if let Some(index) = last {
            let word = &sentence.units[index].text;
            if word.chars().all(hangul)
                && let Some(candidates) = word
                    .chars()
                    .next_back()
                    .and_then(|key| self.korean_endings.get(&key))
            {
                for &(entry, variant) in candidates {
                    let candidate = &self.data.entries[entry];
                    let Rule::FinalHangulWord { variants } = &candidate.rule else {
                        unreachable!("Korean ending index");
                    };
                    let anchor = [index, index + 1];
                    if variants[variant].matches(word)
                        && !has_authored_match(sentence, candidate, anchor)
                    {
                        matches.insert((anchor, entry));
                        if matches.len() == MAX_SENTENCE_MATCHES {
                            break;
                        }
                    }
                }
            }
        }
        if matches.len() < MAX_SENTENCE_MATCHES && self.aliases.is_some() {
            match self.alias_matches(
                sentence,
                analysis,
                MAX_SENTENCE_MATCHES - matches.len(),
                false,
            ) {
                Ok(aliases) => matches.extend(aliases),
                Err(error) => eprintln!("retrieve grammar aliases: {error}"),
            }
        }
        self.grammar(matches)
    }

    fn alias_matches(
        &self,
        sentence: &Sentence,
        analysis: Option<&JapaneseAnalysis>,
        limit: usize,
        predicates_only: bool,
    ) -> Result<BTreeSet<([usize; 2], usize)>> {
        let (Some(index), Some(evidence)) = (
            &self.aliases,
            aliases::Evidence::new(sentence, self.language()),
        ) else {
            return Ok(BTreeSet::new());
        };
        let mut candidates: Vec<_> = index
            .candidates(&evidence)?
            .into_iter()
            .filter(|&(entry, _)| {
                !predicates_only || self.data.entries[entry].korean_predicate().is_some()
            })
            .map(|(entry, variant)| {
                let Rule::SourceAlias { variants, context } = &self.data.entries[entry].rule else {
                    unreachable!("grammar alias index");
                };
                (entry, variants[variant].as_str(), *context)
            })
            .collect();
        candidates.sort_by_key(|&(entry, surface, _)| (entry, Reverse(surface.len())));
        let mut starts = BTreeSet::new();
        let mut matches = BTreeSet::new();
        for (entry, surface, context) in candidates {
            for [start, end] in evidence.matches(surface, context) {
                if analysis.is_some_and(|analysis| {
                    !analysis.pinned_boundaries.contains(&Some(start))
                        || !analysis.pinned_boundaries.contains(&Some(end))
                }) {
                    continue;
                }
                let anchor = [start, end];
                if starts.insert((entry, start))
                    && (predicates_only
                        || !has_authored_match(sentence, &self.data.entries[entry], anchor))
                {
                    matches.insert((anchor, entry));
                    if matches.len() == limit {
                        return Ok(matches);
                    }
                }
            }
        }
        Ok(matches)
    }

    pub(crate) fn korean_predicates(
        &self,
        sentence: &Sentence,
    ) -> Result<HashMap<usize, KoreanPredicate>> {
        Ok(self
            .alias_matches(sentence, None, MAX_SENTENCE_MATCHES, true)?
            .into_iter()
            .filter_map(|([start, _], entry)| {
                let (ending, class) = self.data.entries[entry].korean_predicate()?;
                let surface = &sentence.units[start].text;
                let (stem, alternate) = match ending {
                    KoreanPredicateEnding::Connective(ending) => {
                        (surface.strip_suffix(ending)?.to_owned(), None)
                    }
                    KoreanPredicateEnding::Prospective => {
                        crate::articles::korean::prospective_stems(surface)?
                    }
                };
                Some((
                    start,
                    KoreanPredicate {
                        lemma: format!("{stem}\u{b2e4}"),
                        alternate_lemma: alternate.map(|stem| format!("{stem}\u{b2e4}")),
                        class,
                        prospective: matches!(ending, KoreanPredicateEnding::Prospective),
                    },
                ))
            })
            .collect())
    }

    fn grammar(&self, matches: BTreeSet<([usize; 2], usize)>) -> Vec<Grammar> {
        matches
            .into_iter()
            .map(|(anchor, entry)| {
                let entry = &self.data.entries[entry];
                Grammar {
                    form: entry.form.clone(),
                    source: self.data.id.clone(),
                    anchor,
                    explanation: entry.explanation.clone(),
                    construction_id: Some(format!("{}:{}", self.data.id, entry.id)),
                    evidence: Some(Evidence {
                        catalog_id: self.data.id.clone(),
                        revision: self.data.revision,
                        entry_id: entry.id.clone(),
                        edition: Some(self.data.edition.clone()),
                        locator: Some(entry.locator.clone()),
                        url: entry.url.clone(),
                    }),
                    level_assignments: Vec::new(),
                    fixed_expression: matches!(
                        entry.rule,
                        Rule::SourceAlias { context, .. } if context.is_fixed_expression()
                    ),
                }
            })
            .collect()
    }
}

impl JapaneseToken {
    fn valid(&self) -> bool {
        let fields = [
            &self.surface,
            &self.lemma,
            &self.part_of_speech,
            &self.conjugation_form,
        ];
        fields.iter().any(|field| field.is_some())
            && fields
                .into_iter()
                .flatten()
                .all(|text| bounded_text(text, 128) && !text.chars().any(char::is_whitespace))
    }

    fn matches(&self, unit: &Unit) -> bool {
        let lexical = unit.japanese_lexical.as_ref();
        self.surface
            .as_ref()
            .is_none_or(|surface| *surface == unit.text)
            && self
                .lemma
                .as_ref()
                .is_none_or(|lemma| lexical.is_some_and(|fields| fields.lemma == *lemma))
            && self
                .part_of_speech
                .as_ref()
                .is_none_or(|part| lexical.is_some_and(|fields| fields.part_of_speech == *part))
            && self.conjugation_form.as_ref().is_none_or(|form| {
                lexical.and_then(|fields| fields.conjugation_form.as_ref()) == Some(form)
            })
    }
}

fn has_authored_match(sentence: &Sentence, entry: &Entry, anchor: [usize; 2]) -> bool {
    sentence
        .grammar
        .iter()
        .any(|authored| authored.form == entry.form && authored.anchor == anchor)
}

fn slug(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}
