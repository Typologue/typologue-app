use std::{
    collections::HashSet,
    sync::{Arc, LazyLock, Weak},
};

use serde::{Deserialize, Serialize};

use crate::{
    Failure, Result,
    articles::Article,
    levels,
    pack::{Grammar, LessonView, Localized, Pack, Sentence, Source, Unit},
};

pub(crate) mod published;

pub(crate) const SOURCE_ID: &str = "@typologue-grammar";
pub(crate) const CATALOG_ID: &str = "typologue-grammar";
const SCHEMA_VERSION: u32 = 1;
const MAX_ENTRIES: usize = 64;
const MAX_FINAL_UNITS: usize = 6;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Evidence {
    catalog_id: String,
    revision: u32,
    entry_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) edition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Catalog {
    schema_version: u32,
    id: String,
    revision: u32,
    source: Source,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    language: String,
    form: String,
    rule: Rule,
    explanation: Localized,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    deny_unknown_fields,
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Rule {
    ContextualParticle {
        surface: String,
        pronunciation: String,
    },
    FinalJapaneseSequence {
        surface: String,
        requires_stem: bool,
    },
    FinalHangulWord {
        variants: Vec<Ending>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Ending {
    surface: String,
    preceding_coda: Option<u32>,
    #[serde(default)]
    allow_whole_word: bool,
}

fn catalog() -> Result<&'static Catalog> {
    static CATALOG: LazyLock<std::result::Result<Catalog, String>> = LazyLock::new(|| {
        let catalog: Catalog =
            serde_json::from_str(include_str!("../../shared/rules/grammar.json"))
                .map_err(|error| error.to_string())?;
        let mut ids = HashSet::new();
        let mut labels = HashSet::new();
        if catalog.schema_version != SCHEMA_VERSION
            || catalog.id != CATALOG_ID
            || catalog.revision == 0
            || !(1..=MAX_ENTRIES).contains(&catalog.entries.len())
            || catalog.source.name.trim().is_empty()
            || catalog.source.terms.trim().is_empty()
        {
            return Err("invalid built-in grammar catalog identity or provenance".into());
        }
        for entry in &catalog.entries {
            let references: &[&str] = match entry.language.as_str() {
                "ja" => &["en", "zh-CN"],
                "ko" => &["en", "zh-CN", "ja"],
                _ => return Err(format!("unsupported grammar language in {}", entry.id)),
            };
            let rule_id = entry
                .id
                .strip_prefix(&entry.language)
                .and_then(|id| id.strip_prefix('.'));
            if !rule_id.is_some_and(|id| {
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_lowercase() || byte == b'-')
            }) || !ids.insert(&entry.id)
                || !labels.insert((&entry.language, &entry.form))
                || entry.form.trim().is_empty()
                || entry.form.chars().any(char::is_control)
                || !entry.rule.valid_for(&entry.language)
                || references.iter().any(|reference| {
                    !entry.explanation.get(*reference).is_some_and(|text| {
                        !text.trim().is_empty() && !text.chars().any(char::is_control)
                    })
                })
            {
                return Err(format!("invalid grammar catalog entry {}", entry.id));
            }
        }
        Ok(catalog)
    });
    CATALOG.as_ref().map_err(Failure::pack)
}

pub(crate) fn source() -> Result<Source> {
    Ok(catalog()?.source.clone())
}

pub(crate) struct Construction<'a> {
    pub catalog_id: &'a str,
    pub source_id: &'a str,
    pub revision: u32,
    pub entry_id: &'a str,
    pub language: &'a str,
    pub form: &'a str,
    pub explanation: &'a Localized,
    pub locator: Option<&'a str>,
    pub url: Option<&'a str>,
}

impl Construction<'_> {
    pub(crate) fn identity(&self) -> String {
        format!("{}:{}", self.catalog_id, self.entry_id)
    }
}

pub(crate) fn construction(entry_id: &str) -> Result<Option<Construction<'static>>> {
    let catalog = catalog()?;
    Ok(catalog
        .entries
        .iter()
        .find(|entry| entry.id == entry_id)
        .map(|entry| Construction {
            catalog_id: &catalog.id,
            source_id: SOURCE_ID,
            revision: catalog.revision,
            entry_id: &entry.id,
            language: &entry.language,
            form: &entry.form,
            explanation: &entry.explanation,
            locator: None,
            url: None,
        }))
}

pub(crate) struct Scope {
    lesson_id: String,
    revision: u32,
    article: Option<Weak<Article>>,
    annotated: Option<Arc<[Sentence]>>,
}

pub(crate) fn for_scope(
    cache: &mut Option<Scope>,
    lesson: &LessonView<'_>,
    article: Option<&Arc<Article>>,
    pack: &Pack,
) -> Result<Option<Arc<[Sentence]>>> {
    if !matches!(lesson.target, "ja" | "ko") && !pack.levels().has_constructions(lesson.target) {
        return Ok(None);
    }
    if let Some(view) = cache.as_ref()
        && view.lesson_id == lesson.id
        && view.revision == lesson.revision
        && view.article.as_ref().map(Weak::as_ptr) == article.map(Arc::as_ptr)
    {
        return Ok(view.annotated.clone());
    }
    let catalog = catalog()?;
    let entries: Vec<_> = catalog
        .entries
        .iter()
        .filter(|entry| entry.language == lesson.target)
        .collect();
    let published: Vec<_> = pack
        .grammar_catalogs()
        .iter()
        .filter(|catalog| catalog.language() == lesson.target)
        .collect();
    let needs_analysis = lesson.target == "ja"
        && published
            .iter()
            .any(|catalog| catalog.needs_japanese_analysis());
    let mut annotated = None;
    let assignments = |point: &Grammar| {
        let (source, entry) = point.identity();
        pack.levels()
            .get(lesson.target, levels::Kind::Construction, source, entry)
    };
    for (index, sentence) in lesson.sentences.iter().enumerate() {
        let last = sentence
            .units
            .iter()
            .rposition(|unit| !closes_sentence(&unit.text));
        let mut additions = Vec::new();
        for entry in &entries {
            for anchor in entry.rule.matches(&sentence.units, last) {
                if sentence
                    .grammar
                    .iter()
                    .any(|authored| authored.form == entry.form && authored.anchor == anchor)
                {
                    continue;
                }
                additions.push(Grammar {
                    form: entry.form.clone(),
                    source: SOURCE_ID.into(),
                    anchor,
                    explanation: entry.explanation.clone(),
                    construction_id: Some(format!("{}:{}", catalog.id, entry.id)),
                    evidence: Some(Evidence {
                        catalog_id: catalog.id.clone(),
                        revision: catalog.revision,
                        entry_id: entry.id.clone(),
                        edition: None,
                        locator: None,
                        url: None,
                    }),
                    level_assignments: Vec::new(),
                    fixed_expression: false,
                });
            }
        }
        let analysis = if needs_analysis
            && sentence
                .units
                .iter()
                .all(|unit| unit.japanese_lexical.is_none())
            && let Some(segmenter) = pack.japanese_morphology()
        {
            match published::JapaneseAnalysis::new(sentence, segmenter) {
                Ok(analysis) => analysis,
                Err(error) => {
                    eprintln!("prepare Japanese grammar evidence: {error}");
                    None
                }
            }
        } else {
            None
        };
        for catalog in &published {
            additions.extend(catalog.cards(sentence, last, analysis.as_ref()));
        }
        for point in &mut additions {
            point.level_assignments = assignments(point).to_vec();
        }
        let mut classified = sentence
            .grammar
            .iter()
            .enumerate()
            .map(|(index, point)| (index, assignments(point)))
            .filter(|(_, levels)| !levels.is_empty())
            .peekable();
        if !additions.is_empty() || classified.peek().is_some() {
            let sentences = annotated.get_or_insert_with(|| lesson.sentences.to_vec());
            for (position, levels) in classified {
                sentences[index].grammar[position].level_assignments = levels.to_vec();
            }
            sentences[index].grammar.extend(additions);
        }
    }
    let annotated: Option<Arc<[Sentence]>> = annotated.map(Arc::from);
    *cache = Some(Scope {
        lesson_id: lesson.id.to_string(),
        revision: lesson.revision,
        article: article.map(Arc::downgrade),
        annotated: annotated.clone(),
    });
    Ok(annotated)
}

impl Rule {
    fn valid_for(&self, language: &str) -> bool {
        let japanese = |text: &str| {
            !text.is_empty()
                && text.chars().count() <= MAX_FINAL_UNITS
                && text
                    .chars()
                    .all(|character| ('\u{3041}'..='\u{3096}').contains(&character))
        };
        match self {
            Self::ContextualParticle {
                surface,
                pronunciation,
            } => {
                language == "ja"
                    && japanese(surface)
                    && !pronunciation.is_empty()
                    && pronunciation.bytes().all(|byte| byte.is_ascii_lowercase())
            }
            Self::FinalJapaneseSequence { surface, .. } => language == "ja" && japanese(surface),
            Self::FinalHangulWord { variants } => {
                language == "ko"
                    && !variants.is_empty()
                    && variants.iter().all(|ending| {
                        !ending.surface.is_empty()
                            && ending.surface.chars().all(hangul)
                            && ending
                                .preceding_coda
                                .is_none_or(|coda| coda < 28 && !ending.allow_whole_word)
                    })
            }
        }
    }

    fn matches(&self, units: &[Unit], last: Option<usize>) -> Vec<[usize; 2]> {
        match self {
            Self::ContextualParticle {
                surface,
                pronunciation,
            } => units
                .iter()
                .enumerate()
                .filter(|(_, token)| {
                    token.text == *surface && token.pronunciation.as_ref() == Some(pronunciation)
                })
                .map(|(index, _)| [index, index + 1])
                .collect(),
            Self::FinalJapaneseSequence {
                surface,
                requires_stem,
            } => last
                .and_then(|index| japanese_end(units, index, surface, *requires_stem))
                .into_iter()
                .collect(),
            Self::FinalHangulWord { variants } => last
                .filter(|&index| {
                    let token = &units[index].text;
                    token.chars().all(hangul) && variants.iter().any(|ending| ending.matches(token))
                })
                .map(|index| [index, index + 1])
                .into_iter()
                .collect(),
        }
    }
}

impl Ending {
    fn matches(&self, word: &str) -> bool {
        let Some(prefix) = word.strip_suffix(&self.surface) else {
            return false;
        };
        if prefix.is_empty() {
            return self.allow_whole_word;
        }
        self.preceding_coda.is_none_or(|expected| {
            prefix
                .chars()
                .next_back()
                .is_some_and(|character| (u32::from(character) - 0xac00) % 28 == expected)
        })
    }
}

fn japanese_end(
    units: &[Unit],
    last: usize,
    mut ending: &str,
    requires_stem: bool,
) -> Option<[usize; 2]> {
    for (index, token) in units[..=last]
        .iter()
        .enumerate()
        .rev()
        .take(MAX_FINAL_UNITS)
    {
        if let Some(prefix) = token.text.strip_suffix(ending) {
            let previous = if prefix.is_empty() {
                index
                    .checked_sub(1)
                    .and_then(|previous| units[previous].text.chars().next_back())
            } else {
                prefix.chars().next_back()
            };
            return (!requires_stem || previous.is_some_and(char::is_alphabetic))
                .then_some([index, last + 1]);
        }
        ending = ending.strip_suffix(&token.text)?;
    }
    None
}

fn closes_sentence(text: &str) -> bool {
    text.chars().all(|character| {
        character.is_whitespace()
            || matches!(
                character,
                '.' | '!'
                    | '?'
                    | '\''
                    | '"'
                    | ')'
                    | ']'
                    | '\u{2019}'
                    | '\u{201d}'
                    | '\u{2026}'
                    | '\u{3002}'
                    | '\u{3009}'
                    | '\u{300b}'
                    | '\u{300d}'
                    | '\u{300f}'
                    | '\u{3011}'
                    | '\u{ff01}'
                    | '\u{ff09}'
                    | '\u{ff1f}'
            )
    })
}

fn hangul(character: char) -> bool {
    ('\u{ac00}'..='\u{d7a3}').contains(&character)
}
