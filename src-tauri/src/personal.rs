mod element_order;
pub(crate) mod occurrence_index;
pub(crate) mod relations;
pub(crate) mod studied;

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    time::{SystemTime, UNIX_EPOCH},
};

use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use self::element_order::{ElementOrder, PageBuilder, grammar_in_source_order};

use crate::{
    Address, Application, Failure, FoundLesson, Result, Sense, levels,
    pack::{LessonView, Unit, bounded_dataset_text, valid_dataset_url},
    passage_context,
    practice::{InputProfile, Selection},
    review,
};

const PAGE_SIZE: usize = 40;
const NOTE_LIMIT: usize = 4000;
const NOTE_DRAFT_LIMIT: usize = 32;
const MUTATION_WINDOW: usize = 256;
const OBSERVED_PER_SELECTION: usize = 16;
const WORD_HINT_LIMIT: usize = 6;
const WORD_TEXT_LIMIT: usize = 160;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Word,
    Grammar,
    Sentence,
}

impl Kind {
    fn key(self) -> &'static str {
        match self {
            Self::Word => "word",
            Self::Grammar => "grammar",
            Self::Sentence => "sentence",
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct SenseRef {
    source: String,
    entry: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Target {
    Word {
        selection: Selection,
        sentence: usize,
        unit: usize,
        sense: Option<SenseRef>,
        #[serde(rename = "sessionId", skip_serializing_if = "Option::is_none")]
        session_id: Option<String>,
    },
    Grammar {
        selection: Selection,
        sentence: usize,
        point: usize,
    },
    Sentence {
        selection: Selection,
        sentence: usize,
    },
    Dictionary(DictionaryTarget),
    Saved {
        id: String,
        #[serde(rename = "noteDraftId", skip_serializing_if = "Option::is_none")]
        note_draft_id: Option<String>,
    },
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DictionaryTarget {
    track_id: String,
    sense: SenseRef,
    surface: String,
    origin: Option<Selection>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct LexicalSeed {
    track_id: String,
    sense: SenseRef,
    surface: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    kind: Kind,
    language: String,
    label: String,
    reading: Option<String>,
    keys: Vec<String>,
    gloss: Option<String>,
    reference_language: Option<String>,
    evidence: Option<Evidence>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dictionary: Option<LexicalSeed>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    level_assignments: Vec<crate::levels::Assignment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    word_form: Option<AnchoredWordForm>,
    #[serde(skip_serializing_if = "Option::is_none")]
    classifications: Option<WordClassifications>,
    portable_gloss: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct WordClassifications {
    source: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source_name: Option<String>,
    #[serde(flatten)]
    values: review::Classifications,
}

impl WordClassifications {
    fn valid(&self) -> bool {
        valid_word_text(&self.source)
            && self.source != "editorial"
            && self.source_name.as_deref().is_none_or(valid_word_text)
            && self.values.valid_snapshot()
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct TypingHint {
    profile: InputProfile,
    keys: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct AnchoredWordForm {
    anchor_id: String,
    form: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reading: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    typing_hint: Option<TypingHint>,
}

impl AnchoredWordForm {
    fn new(anchor_id: String, token: &Unit, profile: InputProfile) -> Option<Self> {
        if !valid_word_text(&token.text) {
            return None;
        }
        let keys: Vec<_> = profile
            .keys(token)
            .iter()
            .filter(|key| valid_word_text(key))
            .take(WORD_HINT_LIMIT)
            .cloned()
            .collect();
        Some(Self {
            anchor_id,
            form: token.text.clone(),
            reading: token.reading.clone().filter(|text| valid_word_text(text)),
            typing_hint: (!keys.is_empty()).then_some(TypingHint { profile, keys }),
        })
    }

    fn valid(&self, language: &str) -> bool {
        valid_word_text(&self.form)
            && self.reading.as_deref().is_none_or(valid_word_text)
            && self.typing_hint.as_ref().is_none_or(|hint| {
                hint.profile == hint.profile.for_language(language)
                    && (1..=WORD_HINT_LIMIT).contains(&hint.keys.len())
                    && hint.keys.iter().all(|key| valid_word_text(key))
            })
    }
}

fn valid_word_text(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= WORD_TEXT_LIMIT
        && !text.chars().any(char::is_control)
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct WordOccurrence {
    plan_id: String,
    #[serde(flatten)]
    word: AnchoredWordForm,
}

#[derive(Clone, Deserialize, Serialize)]
struct Evidence {
    name: String,
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    edition: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    locator: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct SourceAttribution {
    source: String,
    author: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

impl SourceAttribution {
    fn valid(&self) -> bool {
        bounded_dataset_text(&self.source, 256)
            && (self.author.is_empty() || bounded_dataset_text(&self.author, 512))
            && self
                .name
                .as_ref()
                .is_none_or(|name| bounded_dataset_text(name, 256))
            && self.url.as_deref().is_none_or(valid_dataset_url)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Anchor {
    id: String,
    scope: String,
    selection: Selection,
    sentence: usize,
    units: [usize; 2],
    title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    attribution: Option<SourceAttribution>,
    excerpt: Option<String>,
    digest: String,
    has_audio: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    available: Option<bool>,
    portable_excerpt: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Note {
    id: String,
    anchor_id: Option<String>,
    text: String,
}

#[derive(Clone, Deserialize, Serialize)]
struct Record {
    snapshot: Snapshot,
    anchors: Vec<Anchor>,
    notes: Vec<Note>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    id: String,
    version: u64,
    favorite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    lexical_seed: Option<LexicalSeed>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_speak_word: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    word_occurrence: Option<WordOccurrence>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    playable_word_forms: BTreeMap<String, String>,
    #[serde(flatten)]
    record: Option<Record>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    filter: Option<String>,
    after: Option<Cursor>,
    part_of_speech: Option<String>,
    level: Option<crate::levels::Filter>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Cursor {
    updated_at: u64,
    id: String,
}

#[derive(Serialize)]
pub struct Page {
    items: Vec<Item>,
    next: Option<Cursor>,
    #[serde(rename = "partsOfSpeech", skip_serializing_if = "Option::is_none")]
    parts_of_speech: Option<Vec<String>>,
    #[serde(rename = "levelOptions", skip_serializing_if = "Vec::is_empty")]
    level_options: Vec<crate::levels::Assignment>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    target: Target,
    mutation_id: String,
    expected_version: u64,
    #[serde(flatten)]
    edit: Edit,
}

#[derive(Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Edit {
    SetFavorite {
        favorite: bool,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        keep_for_note: bool,
    },
    SaveNote {
        anchor_id: Option<String>,
        text: String,
    },
    DeleteNote {
        note_id: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceRequest {
    target: Target,
    anchor_id: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceView {
    title: String,
    author: String,
    language: String,
    excerpt: Option<String>,
    context: Vec<passage_context::Line>,
    has_audio: bool,
    available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    attribution: Option<SourceAttribution>,
    #[serde(skip_serializing_if = "Option::is_none")]
    selection: Option<Selection>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioRequest {
    #[serde(flatten)]
    source: SourceRequest,
    word: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ElementsRequest {
    selection: Selection,
    kind: Kind,
    offset: Option<usize>,
    page_version: Option<String>,
    restore: Option<bool>,
    scope: Option<studied::Scope>,
    #[serde(default)]
    order: ElementOrder,
    #[serde(flatten)]
    filters: ElementFilters,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct ElementFilters {
    word_group: Option<review::WordGroup>,
    #[serde(default)]
    expressions_only: bool,
    level: Option<crate::levels::Filter>,
}

impl ElementsRequest {
    fn query_identity(&self) -> Result<String> {
        hash((
            "elements",
            &self.selection,
            self.kind,
            self.scope == Some(studied::Scope::Studied),
            self.order,
            &self.filters,
        ))
    }
}

impl ElementFilters {
    fn word_projection<'a>(&'a self, scope: &'a str) -> review::WordProjection<'a> {
        review::WordProjection {
            group: self.word_group,
            level: self.level.as_ref(),
            unresolved_scope: Some(scope),
        }
    }

    fn matches_grammar(&self, grammar: &crate::pack::Grammar) -> bool {
        (!self.expressions_only || grammar.fixed_expression)
            && self
                .level
                .as_ref()
                .is_none_or(|filter| filter.matches(&grammar.level_assignments))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Elements {
    choices: Vec<Element>,
    next: Option<usize>,
    #[serde(flatten)]
    page: studied::PageState,
    #[serde(skip_serializing_if = "Option::is_none")]
    word_group_options: Option<Vec<review::WordGroup>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    level_options: Vec<crate::levels::Assignment>,
}

#[derive(Serialize)]
struct Element {
    target: Target,
    label: String,
    reading: Option<String>,
    gloss: Option<String>,
    #[serde(rename = "articleTitle", skip_serializing_if = "Option::is_none")]
    article_title: Option<String>,
}

impl Element {
    fn word(
        selection: &Selection,
        [sentence, unit]: [usize; 2],
        sense: Sense,
        article: Option<&str>,
    ) -> Self {
        let unresolved = sense.source.is_empty();
        Self {
            target: Target::Word {
                selection: selection.clone(),
                sentence,
                unit,
                session_id: None,
                sense: (!unresolved).then_some(SenseRef {
                    source: sense.source,
                    entry: sense.entry,
                }),
            },
            label: sense.headword,
            reading: not_empty(sense.reading),
            gloss: not_empty(sense.gloss),
            article_title: article
                .filter(|_| unresolved)
                .map(|title| bounded(title, 160)),
        }
    }
}

struct Resolved {
    id: String,
    record: Option<Record>,
    lexical_seed: Option<LexicalSeed>,
    word_occurrence: Option<WordOccurrence>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EditResult {
    item_id: String,
    version: u64,
    favorite: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    note_draft_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscardNoteDraft {
    note_draft_id: String,
}

struct NoteDraft {
    token: String,
    item_id: String,
    version: u64,
    record: Record,
}

#[derive(Default)]
pub(crate) struct NoteDrafts(VecDeque<NoteDraft>);

impl NoteDrafts {
    fn fill(&self, target: &Target, item: &mut Item) {
        if item.record.is_none()
            && let Target::Saved {
                note_draft_id: Some(token),
                ..
            } = target
        {
            item.record = self
                .0
                .iter()
                .find(|draft| {
                    draft.token == *token
                        && draft.item_id == item.id
                        && draft.version == item.version
                })
                .map(|draft| draft.record.clone());
        }
    }

    fn replace(&mut self, item_id: &str, draft: Option<NoteDraft>) {
        self.0.retain(|current| current.item_id != item_id);
        if let Some(draft) = draft {
            if self.0.len() >= NOTE_DRAFT_LIMIT {
                self.0.pop_front();
            }
            self.0.push_back(draft);
        }
    }
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS personal_items (
            id TEXT PRIMARY KEY,
            kind TEXT NOT NULL,
            version INTEGER NOT NULL,
            favorite INTEGER NOT NULL CHECK (favorite IN (0,1)),
            updated_at INTEGER NOT NULL,
            value TEXT
         );
         CREATE INDEX IF NOT EXISTS personal_items_recent
           ON personal_items(updated_at DESC, id DESC);
         CREATE TABLE IF NOT EXISTS personal_mutations (
            id TEXT PRIMARY KEY,
            fingerprint TEXT NOT NULL,
            outcome TEXT NOT NULL
         );",
    )
    .map_err(Failure::storage)?;
    occurrence_index::initialize(db)
}

fn hash<T: Serialize>(value: T) -> Result<String> {
    let encoded = serde_json::to_vec(&value).map_err(Failure::storage)?;
    Ok(format!("{:x}", Sha256::digest(encoded)))
}

fn valid_hash(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn dictionary_word_id(language: &str, sense: &SenseRef) -> Result<String> {
    hash((
        Kind::Word.key(),
        language,
        hash((&sense.source, &sense.entry))?,
    ))
}

fn valid_dictionary_address(sense: &SenseRef, surface: &str) -> bool {
    let valid = |value: &str, limit| {
        !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
    };
    sense.source != "editorial"
        && valid(&sense.source, 128)
        && valid(&sense.entry, 128)
        && valid(surface, 512)
}

fn bounded(value: &str, length: usize) -> String {
    value.chars().take(length).collect()
}

fn not_empty(text: String) -> Option<String> {
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn missing() -> Failure {
    Failure::missing("saved item or original sentence")
}

impl Application {
    fn resolve_personal(&self, target: &Target) -> Result<Resolved> {
        let (selection, sentence) = match target {
            Target::Saved { id, note_draft_id } => {
                if !valid_hash(id)
                    || note_draft_id
                        .as_deref()
                        .is_some_and(|token| !valid_hash(token))
                {
                    return Err(Failure::invalid("invalid saved item or note draft ID"));
                }
                return Ok(Resolved {
                    id: id.clone(),
                    record: None,
                    lexical_seed: None,
                    word_occurrence: None,
                });
            }
            Target::Dictionary(target) => return self.resolve_dictionary_target(target),
            Target::Word {
                selection,
                sentence,
                ..
            }
            | Target::Grammar {
                selection,
                sentence,
                ..
            }
            | Target::Sentence {
                selection,
                sentence,
            } => (selection, *sentence),
        };
        let (track, found) = if matches!(target, Target::Grammar { .. }) {
            self.find_with_grammar(selection)?
        } else {
            self.find(selection)?
        };
        let lesson = found.view();
        let source_article = lesson.work_id.unwrap_or(lesson.id.as_ref());
        let scope = found.checkpoint_scope(self.pack.identity().0);
        let current = lesson
            .sentences
            .get(sentence)
            .ok_or_else(|| Failure::invalid("invalid saved sentence anchor"))?;
        let mut spans = Vec::new();
        let mut lexical_seed = None;
        let (id, mut snapshot) = match target {
            Target::Word { unit, sense, .. } => {
                let token = current
                    .units
                    .get(*unit)
                    .ok_or_else(|| Failure::invalid("invalid saved word anchor"))?;
                if token.text.trim().is_empty() || !token.text.chars().any(char::is_alphabetic) {
                    return Err(Failure::invalid("word anchor has no lexical text"));
                }
                let address = Address {
                    selection: selection.clone(),
                    sentence,
                    unit: Some(*unit),
                };
                let selected = if let Some(expected) = sense {
                    let mut selected = self.lookup(&address)?.into_iter().find(|item| {
                        item.source == expected.source && item.entry == expected.entry
                    });
                    if selected.is_none() && track.target == "ja" && expected.source == "jmdict" {
                        let db = self.pack.dictionary()?;
                        selected = review::sense_at_unit(
                            &db,
                            track,
                            token,
                            &expected.source,
                            &expected.entry,
                        )?;
                        if let Some(selected) = &mut selected {
                            selected
                                .level_assignments
                                .extend_from_slice(self.pack.levels().get(
                                    &track.target,
                                    levels::Kind::Sense,
                                    &expected.source,
                                    &expected.entry,
                                ));
                        }
                    } else if selected.is_none()
                        && track.target == "ko"
                        && expected.source == "krdict"
                    {
                        // A saved source link can still name a previously shown surface sense.
                        let db = self.pack.dictionary()?;
                        selected = review::WordLookup::new(
                            &db,
                            track,
                            self.pack.levels(),
                            self.pack.grammar_catalogs(),
                        )?
                        .senses(token, None, &[])?
                        .into_iter()
                        .find(|item| {
                            item.source == expected.source && item.entry == expected.entry
                        });
                    }
                    Some(selected.ok_or_else(|| {
                        Failure::invalid("dictionary sense is unavailable for this word")
                    })?)
                } else {
                    None
                };
                lexical_seed = selected.as_ref().and_then(|selected| {
                    let sense = if selected.source == "editorial" {
                        let linked = token.gloss_senses.get(&track.reference)?;
                        SenseRef {
                            source: linked.source.clone(),
                            entry: linked.entry.clone(),
                        }
                    } else if !selected.entry.is_empty() {
                        SenseRef {
                            source: selected.source.clone(),
                            entry: selected.entry.clone(),
                        }
                    } else {
                        return None;
                    };
                    Some(LexicalSeed {
                        track_id: track.id.clone(),
                        sense,
                        surface: if token.japanese_lexical.is_some()
                            || (track.target == "ko" && selected.source == "krdict")
                        {
                            selected.headword.clone()
                        } else {
                            token.text.clone()
                        },
                    })
                });
                if lexical_seed.is_none()
                    && track.target == "en"
                    && self.pack.sources().contains_key("wordnet")
                {
                    lexical_seed = Some(LexicalSeed {
                        track_id: track.id.clone(),
                        sense: SenseRef {
                            source: "unresolved".into(),
                            entry: String::new(),
                        },
                        surface: token.text.clone(),
                    });
                }
                let id = if let Some(sense) = &selected {
                    review::sense_id(self.pack.identity().0, &lesson, token, sense)?
                } else {
                    review::word_observation_id(scope, &lesson, token)?
                };
                spans.push((sentence, [*unit, unit + 1]));
                if let Some(found) = self
                    .review_vocabulary(selection)?
                    .into_iter()
                    .find(|word| word.id == id)
                {
                    spans.extend(
                        found
                            .occurrences
                            .into_iter()
                            .take(OBSERVED_PER_SELECTION)
                            .map(|[line, unit]| (line, [unit, unit + 1])),
                    );
                }
                let source = selected.as_ref().map(|value| value.source.as_str());
                let dictionary_reading = selected
                    .as_ref()
                    .filter(|sense| {
                        token.japanese_lexical.is_some() && sense.headword != token.text
                    })
                    .and_then(|sense| not_empty(sense.reading.clone()));
                let dictionary_keys = dictionary_reading
                    .as_deref()
                    .map(crate::articles::text::japanese_keys);
                let classifications = match selected.as_ref() {
                    Some(sense)
                        if sense.source == "editorial"
                            && token.gloss_senses.contains_key(&track.reference) =>
                    {
                        let db = self.pack.dictionary()?;
                        review::linked_sense(&db, track, token)?
                            .as_ref()
                            .and_then(|sense| self.word_classifications(sense))
                    }
                    Some(sense) => self.word_classifications(sense),
                    None => None,
                };
                let snapshot = Snapshot {
                    kind: Kind::Word,
                    language: track.target.clone(),
                    label: bounded(
                        selected.as_ref().map_or(&token.text, |item| &item.headword),
                        160,
                    ),
                    reading: dictionary_reading
                        .or_else(|| token.reading.clone())
                        .or_else(|| {
                            selected
                                .as_ref()
                                .and_then(|item| not_empty(item.reading.clone()))
                        }),
                    keys: dictionary_keys
                        .as_deref()
                        .unwrap_or(&token.keys)
                        .iter()
                        .take(6)
                        .map(|key| bounded(key, 160))
                        .collect(),
                    gloss: selected
                        .as_ref()
                        .and_then(|item| not_empty(bounded(&item.gloss, 1000))),
                    reference_language: source.map(|_| track.reference.clone()),
                    evidence: source.and_then(|id| self.personal_evidence(id, None)),
                    dictionary: lexical_seed.as_ref().and_then(|seed| {
                        let sense = selected.as_ref()?;
                        (sense.source != "editorial"
                            && valid_dictionary_address(&seed.sense, &sense.headword))
                        .then(|| LexicalSeed {
                            surface: sense.headword.clone(),
                            ..seed.clone()
                        })
                    }),
                    level_assignments: selected
                        .as_ref()
                        .map_or_else(Vec::new, |sense| sense.level_assignments.clone()),
                    word_form: None,
                    classifications,
                    portable_gloss: source.is_none_or(|id| self.portable_source(id)),
                };
                (hash((Kind::Word.key(), &track.target, id))?, snapshot)
            }
            Target::Grammar { point, .. } => {
                let grammar = current
                    .grammar
                    .get(*point)
                    .ok_or_else(|| Failure::invalid("invalid saved grammar anchor"))?;
                let (source, construction) = grammar.identity();
                spans.push((sentence, grammar.anchor));
                spans.extend(
                    lesson
                        .sentences
                        .iter()
                        .enumerate()
                        .flat_map(|(index, line)| {
                            line.grammar
                                .iter()
                                .filter(|other| other.identity() == (source, construction))
                                .map(move |other| (index, other.anchor))
                        })
                        .take(OBSERVED_PER_SELECTION),
                );
                let id = hash((Kind::Grammar.key(), &track.target, source, construction))?;
                let snapshot = Snapshot {
                    kind: Kind::Grammar,
                    language: track.target.clone(),
                    label: bounded(&grammar.form, 160),
                    reading: None,
                    keys: Vec::new(),
                    gloss: grammar
                        .explanation
                        .get(&track.reference)
                        .map(|value| bounded(value, 1000)),
                    reference_language: Some(track.reference.clone()),
                    evidence: self
                        .personal_evidence(
                            &grammar.source,
                            grammar
                                .evidence
                                .as_ref()
                                .and_then(|evidence| evidence.url.as_deref()),
                        )
                        .map(|mut source| {
                            if let Some(evidence) = &grammar.evidence {
                                source.edition.clone_from(&evidence.edition);
                                source.locator.clone_from(&evidence.locator);
                            }
                            source
                        }),
                    level_assignments: grammar.level_assignments.clone(),
                    dictionary: None,
                    word_form: None,
                    classifications: None,
                    portable_gloss: self.portable_source(&grammar.source),
                };
                (id, snapshot)
            }
            Target::Sentence { .. } => {
                spans.push((sentence, [0, current.units.len()]));
                let id = hash((
                    Kind::Sentence.key(),
                    scope,
                    &track.target,
                    source_article,
                    lesson.revision,
                    lesson.sentence_offset + sentence,
                    &current.text,
                ))?;
                let snapshot = Snapshot {
                    kind: Kind::Sentence,
                    language: track.target.clone(),
                    label: bounded(&current.text, 160),
                    reading: None,
                    keys: Vec::new(),
                    gloss: current
                        .translations
                        .get(&track.reference)
                        .map(|value| bounded(value, 1000)),
                    reference_language: Some(track.reference.clone()),
                    evidence: self.personal_evidence(lesson.source, lesson.source_url),
                    level_assignments: Vec::new(),
                    dictionary: None,
                    word_form: None,
                    classifications: None,
                    portable_gloss: self.portable_source(lesson.source),
                };
                (id, snapshot)
            }
            Target::Dictionary(_) | Target::Saved { .. } => {
                unreachable!("non-occurrence targets resolve separately")
            }
        };
        let has_audio = self.has_pack_recording(&found);
        let mut anchors = Vec::new();
        let mut known = HashSet::new();
        for (line, units) in spans {
            if !known.insert((line, units)) {
                continue;
            }
            anchors.push(self.make_anchor(&lesson, scope, selection, line, units, has_audio)?);
        }
        let word_occurrence = if let Target::Word {
            unit, session_id, ..
        } = target
        {
            let (profile, plan_id) = self.word_input_plan(&found, session_id.as_deref())?;
            AnchoredWordForm::new(anchors[0].id.clone(), &current.units[*unit], profile)
                .map(|word| WordOccurrence { plan_id, word })
        } else {
            None
        };
        snapshot.word_form = word_occurrence
            .as_ref()
            .map(|occurrence| occurrence.word.clone());
        Ok(Resolved {
            id,
            lexical_seed,
            word_occurrence,
            record: Some(Record {
                snapshot,
                anchors,
                notes: Vec::new(),
            }),
        })
    }

    fn word_classifications(&self, sense: &Sense) -> Option<WordClassifications> {
        let values = sense.classifications.as_ref()?.clone();
        let source_name = self
            .pack
            .sources()
            .get(&sense.source)
            .map(|source| source.name.clone());
        Some(WordClassifications {
            source: sense.source.clone(),
            source_name,
            values,
        })
        .filter(WordClassifications::valid)
    }

    fn make_anchor(
        &self,
        lesson: &LessonView<'_>,
        scope: &str,
        selection: &Selection,
        sentence: usize,
        units: [usize; 2],
        has_audio: bool,
    ) -> Result<Anchor> {
        let line = &lesson.sentences[sentence];
        Ok(Anchor {
            id: hash((
                scope,
                lesson.work_id.unwrap_or(lesson.id.as_ref()),
                lesson.revision,
                lesson.sentence_offset + sentence,
                units,
            ))?,
            scope: scope.to_owned(),
            selection: selection.clone(),
            sentence,
            units,
            title: bounded(lesson.title, 160),
            attribution: self.source_attribution(lesson),
            excerpt: Some(bounded(&line.text, 600)),
            digest: hash(&line.text)?,
            has_audio,
            available: None,
            portable_excerpt: self.portable_source(lesson.source),
        })
    }

    fn dictionary_sense(
        &self,
        target: &DictionaryTarget,
        track: &crate::pack::Track,
    ) -> Result<crate::Sense> {
        if !valid_dictionary_address(&target.sense, &target.surface) {
            return Err(Failure::invalid("invalid dictionary word address"));
        }
        let db = self.pack.dictionary()?;
        let mut sense = review::dictionary_entry(
            &db,
            track,
            &target.sense.source,
            &target.sense.entry,
            &target.surface,
        )?
        .ok_or_else(|| Failure::missing("dictionary sense"))?;
        sense
            .level_assignments
            .extend_from_slice(self.pack.levels().get(
                &track.target,
                crate::levels::Kind::Sense,
                &sense.source,
                &sense.entry,
            ));
        Ok(sense)
    }

    fn resolve_dictionary_target(&self, target: &DictionaryTarget) -> Result<Resolved> {
        let track = self.track(&target.track_id)?;
        let sense = self.dictionary_sense(target, track)?;
        // Use the same dictionary identity as an observed word with this exact sense.
        let id = dictionary_word_id(&track.target, &target.sense)?;
        let mut anchors = Vec::new();
        if let Some(origin) = &target.origin {
            if origin.track_id != track.id {
                return Err(Failure::invalid(
                    "dictionary word and origin must share a track",
                ));
            }
            let (_, found) = self.find(origin)?;
            let lesson = found.view();
            let scope = found.checkpoint_scope(self.pack.identity().0);
            let has_audio = self.has_pack_recording(&found);
            let observed = self.project_words(
                track,
                &lesson,
                0,
                lesson.sentences.len(),
                review::WordProjection::default(),
            )?;
            if let Some(word) = observed
                .into_iter()
                .find(|word| word.sense.source == sense.source && word.sense.entry == sense.entry)
            {
                for [line, unit] in word.occurrences.into_iter().take(OBSERVED_PER_SELECTION) {
                    anchors.push(self.make_anchor(
                        &lesson,
                        scope,
                        origin,
                        line,
                        [unit, unit + 1],
                        has_audio,
                    )?);
                }
            }
        }
        let keys = if track.target == "ja" {
            crate::articles::text::japanese_keys(&sense.reading)
        } else {
            Vec::new()
        };
        let lexical_seed = LexicalSeed {
            track_id: track.id.clone(),
            sense: target.sense.clone(),
            surface: target.surface.clone(),
        };
        let classifications = self.word_classifications(&sense);
        let snapshot = Snapshot {
            kind: Kind::Word,
            language: track.target.clone(),
            label: bounded(&sense.headword, 160),
            reading: not_empty(bounded(&sense.reading, 160)),
            keys: keys
                .into_iter()
                .take(6)
                .map(|key| bounded(&key, 160))
                .collect(),
            gloss: not_empty(bounded(&sense.gloss, 1000)),
            reference_language: Some(review::dictionary_reference(track, &sense.source).into()),
            evidence: self
                .personal_evidence(&sense.source, None)
                .map(|mut evidence| {
                    evidence.locator = sense.locator.or_else(|| {
                        Some(if sense.source == "wordnet" {
                            format!("index.sense {}", sense.entry)
                        } else {
                            sense.entry.clone()
                        })
                    });
                    evidence
                }),
            level_assignments: sense.level_assignments,
            dictionary: Some(lexical_seed.clone()),
            word_form: None,
            classifications,
            portable_gloss: self.portable_source(&sense.source),
        };
        Ok(Resolved {
            id,
            lexical_seed: Some(lexical_seed),
            word_occurrence: None,
            record: Some(Record {
                snapshot,
                anchors,
                notes: Vec::new(),
            }),
        })
    }

    fn portable_source(&self, id: &str) -> bool {
        matches!(id, "local-text" | "local-file")
            || self.pack.sources().get(id).is_some_and(|source| {
                source.license.starts_with("Public-domain")
                    || source.license.starts_with("Public domain")
                    || source.license.starts_with("Project-authored")
                    || source.license.starts_with("CC-BY")
                    || source.license == "MIT"
            })
    }

    fn personal_evidence(&self, id: &str, url: Option<&str>) -> Option<Evidence> {
        let source = self.pack.sources().get(id);
        let url = url
            .or_else(|| source.map(|source| source.url.as_str()))
            .filter(|url| url.starts_with("https://") || url.starts_with("http://"));
        (source.is_some() || url.is_some()).then(|| Evidence {
            name: source.map_or_else(
                || url.unwrap_or_default().to_owned(),
                |source| source.name.clone(),
            ),
            url: url.map(str::to_owned),
            edition: None,
            locator: None,
        })
    }

    fn source_attribution(&self, lesson: &LessonView<'_>) -> Option<SourceAttribution> {
        if !bounded_dataset_text(lesson.source, 256) {
            return None;
        }
        let registered = self.pack.sources().get(lesson.source);
        let name = lesson
            .feed
            .and_then(|feed| feed.source_name.as_deref())
            .filter(|name| bounded_dataset_text(name, 256))
            .or_else(|| registered.map(|entry| entry.name.as_str()));
        let url = lesson
            .source_url
            .filter(|url| valid_dataset_url(url))
            .or_else(|| {
                registered
                    .map(|entry| entry.url.as_str())
                    .filter(|url| valid_dataset_url(url))
            });
        Some(SourceAttribution {
            source: lesson.source.to_owned(),
            author: if bounded_dataset_text(lesson.author, 512) {
                lesson.author.to_owned()
            } else {
                String::new()
            },
            name: name.map(str::to_owned),
            url: url.map(str::to_owned),
        })
    }

    pub(crate) fn personal_item(&self, target: &Target) -> Result<Item> {
        let resolved = self.resolve_personal(target)?;
        let dictionary_snapshot = match target {
            Target::Dictionary(_) => resolved
                .record
                .as_ref()
                .map(|record| record.snapshot.clone()),
            _ => None,
        };
        let db = self.storage()?;
        let mut item = item_for(&db, resolved)?;
        if matches!(
            target,
            Target::Saved {
                note_draft_id: Some(_),
                ..
            }
        ) {
            self.note_drafts
                .lock()
                .map_err(Failure::storage)?
                .fill(target, &mut item);
        }
        drop(db);
        if let Some(record) = &mut item.record {
            if let Some(snapshot) = dictionary_snapshot {
                record.snapshot = snapshot;
            }
            if matches!(target, Target::Saved { .. } | Target::Dictionary(_))
                && let Some(seed) = &record.snapshot.dictionary
            {
                let snapshot = &record.snapshot;
                item.can_speak_word = Some(
                    self.can_synthesize(&snapshot.language)
                        && dictionary_pronunciation(
                            &snapshot.language,
                            &snapshot.label,
                            snapshot.reading.as_deref(),
                        )
                        .is_some(),
                );
                if item.lexical_seed.is_none() && self.track(&seed.track_id).is_ok() {
                    item.lexical_seed = Some(seed.clone());
                }
            }
            let word = record.snapshot.kind == Kind::Word;
            for anchor in &mut record.anchors {
                let active = self.locate_personal(anchor, &record.snapshot.language)?;
                anchor.available = Some(active.is_some());
                anchor.has_audio = active.as_ref().is_some_and(|(_, found)| {
                    (!word || anchor.units[0] + 1 == anchor.units[1])
                        && self.can_speak_address(
                            found,
                            anchor.sentence,
                            word.then_some(anchor.units[0]),
                        )
                });
                if word
                    && anchor.has_audio
                    && let Some((_, found)) = active
                {
                    let lesson = found.view();
                    let form = &lesson.sentences[anchor.sentence].units[anchor.units[0]].text;
                    if !form.is_empty() {
                        item.playable_word_forms
                            .insert(anchor.id.clone(), form.clone());
                    }
                }
            }
        }
        Ok(item)
    }

    pub(crate) fn personal_list(&self, request: ListRequest) -> Result<Page> {
        if request
            .filter
            .as_deref()
            .is_some_and(|value| !matches!(value, "word" | "grammar" | "sentence" | "notes"))
        {
            return Err(Failure::invalid("unknown Favorites filter"));
        }
        let word_favorites = request.filter.as_deref() == Some("word");
        if request.part_of_speech.as_deref().is_some_and(|value| {
            !word_favorites
                || value.is_empty()
                || value.len() > 64
                || !value.bytes().all(|byte| byte.is_ascii_alphabetic())
        }) {
            return Err(Failure::invalid("invalid Favorites part-of-speech filter"));
        }
        if request
            .level
            .as_ref()
            .is_some_and(|level| !word_favorites || !level.valid())
        {
            return Err(Failure::invalid("invalid Favorites level filter"));
        }
        let mut db = self.storage()?;
        let read = db.transaction().map_err(Failure::storage)?;
        let parts_of_speech = if word_favorites {
            let mut statement = read.prepare(
                "SELECT DISTINCT json_extract(tag.value, '$.value') AS part
                 FROM personal_items, json_each(personal_items.value, '$.snapshot.classifications.tags') AS tag
                 WHERE favorite = 1 AND kind = 'word' AND json_extract(tag.value, '$.axis') = 'partOfSpeech'
                 ORDER BY part"
            ).map_err(Failure::storage)?;
            Some(
                statement
                    .query_map([], |row| row.get(0))
                    .map_err(Failure::storage)?
                    .collect::<std::result::Result<Vec<String>, _>>()
                    .map_err(Failure::storage)?,
            )
        } else {
            None
        };
        let mut level_options = Vec::new();
        if word_favorites {
            let mut statement = read.prepare(
                "SELECT min(level.value) AS assignment
                 FROM personal_items, json_each(personal_items.value, '$.snapshot.levelAssignments') AS level
                 WHERE favorite = 1 AND kind = 'word'
                 GROUP BY json_extract(level.value, '$.source'), json_extract(level.value, '$.revision'),
                          json_extract(level.value, '$.levelId'), json_extract(level.value, '$.status')
                 ORDER BY json_extract(assignment, '$.label.en'), assignment",
            ).map_err(Failure::storage)?;
            let rows = statement
                .query_map([], |row| row.get::<_, String>(0))
                .map_err(Failure::storage)?;
            for row in rows {
                let payload = row.map_err(Failure::storage)?;
                level_options.push(serde_json::from_str(&payload).map_err(Failure::storage)?);
            }
        }
        let level = request.level.as_ref().map(crate::levels::Filter::bindings);
        let mut statement = read.prepare(
            "SELECT id, version, favorite, value, updated_at FROM personal_items WHERE value IS NOT NULL
             AND (?1 IS NULL OR (?1 = 'notes' AND json_array_length(value, '$.notes') > 0)
                  OR (favorite = 1 AND kind = ?1))
             AND (?2 IS NULL OR updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
             AND (?5 IS NULL OR EXISTS (
                 SELECT 1 FROM json_each(personal_items.value, '$.snapshot.classifications.tags') AS tag
                 WHERE json_extract(tag.value, '$.axis') = 'partOfSpeech'
                 AND json_extract(tag.value, '$.value') = ?5
             ))
             AND (?6 IS NULL OR EXISTS (
                 SELECT 1 FROM json_each(personal_items.value, '$.snapshot.levelAssignments') AS level
                 WHERE json_extract(level.value, '$.source') = ?6
                   AND json_extract(level.value, '$.revision') = ?7
                   AND json_extract(level.value, '$.levelId') = ?8
                   AND json_extract(level.value, '$.status') = ?9
             ))
             ORDER BY updated_at DESC, id DESC LIMIT ?4"
        ).map_err(Failure::storage)?;
        let mut rows = statement
            .query(params![
                request.filter,
                request.after.as_ref().map(|cursor| cursor.updated_at),
                request.after.as_ref().map(|cursor| cursor.id.as_str()),
                PAGE_SIZE + 1,
                request.part_of_speech,
                level.map(|value| value.0),
                level.map(|value| value.1),
                level.map(|value| value.2),
                level.map(|value| value.3),
            ])
            .map_err(Failure::storage)?;
        let mut next = None;
        let mut items = Vec::new();
        while let Some(row) = rows.next().map_err(Failure::storage)? {
            if items.len() == PAGE_SIZE {
                return Ok(Page {
                    items,
                    next,
                    parts_of_speech,
                    level_options,
                });
            }
            let id: String = row.get(0).map_err(Failure::storage)?;
            let json: String = row.get(3).map_err(Failure::storage)?;
            let record = serde_json::from_str(&json).map_err(Failure::storage)?;
            next = Some(Cursor {
                updated_at: row.get(4).map_err(Failure::storage)?,
                id: id.clone(),
            });
            items.push(Item {
                id,
                version: row.get(1).map_err(Failure::storage)?,
                favorite: row.get(2).map_err(Failure::storage)?,
                lexical_seed: None,
                can_speak_word: None,
                word_occurrence: None,
                playable_word_forms: BTreeMap::new(),
                record: Some(record),
            });
        }
        Ok(Page {
            items,
            next: None,
            parts_of_speech,
            level_options,
        })
    }

    pub(crate) fn personal_change(&self, request: Change) -> Result<serde_json::Value> {
        let fingerprint = hash(&request)?;
        if request.mutation_id.is_empty()
            || request.mutation_id.len() > 128
            || !request
                .mutation_id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        {
            return Err(Failure::invalid("invalid personal study mutation ID"));
        }
        {
            let db = self.storage()?;
            if let Some(value) = replay(&db, &request.mutation_id, &fingerprint)? {
                return Ok(value);
            }
        }
        let resolved = self.resolve_personal(&request.target)?;
        let mut db = self.storage()?;
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(Failure::storage)?;
        if let Some(value) = replay(&tx, &request.mutation_id, &fingerprint)? {
            return Ok(value);
        }
        if let Some(record) = &resolved.record {
            for anchor in &record.anchors {
                if anchor.scope == crate::articles::CHECKPOINT_SCOPE {
                    crate::articles::offline::ensure_available(
                        &tx,
                        crate::backup::imported_parent(&anchor.selection.lesson_id),
                        anchor.selection.revision,
                    )?;
                }
            }
        }
        let mut item = item_for(&tx, resolved)?;
        if item.version != request.expected_version {
            return Err(Failure::new(
                "version_conflict",
                true,
                "saved item changed; reopen its details",
            ));
        }
        let mut note_drafts = self.note_drafts.lock().map_err(Failure::storage)?;
        note_drafts.fill(&request.target, &mut item);
        let mut record = item.record.take().ok_or_else(missing)?;
        if record.anchors.is_empty() && record.snapshot.dictionary.is_none() {
            return Err(missing());
        }
        let keep_for_note = item.favorite
            && matches!(request.target, Target::Saved { .. })
            && matches!(
                request.edit,
                Edit::SetFavorite {
                    favorite: false,
                    keep_for_note: true
                }
            );
        match request.edit {
            Edit::SetFavorite { favorite, .. } => item.favorite = favorite,
            Edit::SaveNote { anchor_id, text } => {
                if text.trim().is_empty()
                    || text.chars().count() > NOTE_LIMIT
                    || text.contains('\0')
                {
                    return Err(Failure::invalid(
                        "study note must contain 1 to 4000 characters",
                    ));
                }
                if anchor_id
                    .as_ref()
                    .is_some_and(|id| !record.anchors.iter().any(|anchor| anchor.id == *id))
                {
                    return Err(Failure::invalid("note has no matching occurrence"));
                }
                let id = hash((&item.id, &anchor_id))?;
                if let Some(note) = record.notes.iter_mut().find(|note| note.id == id) {
                    note.text = text;
                } else {
                    record.notes.push(Note {
                        id,
                        anchor_id,
                        text,
                    });
                }
            }
            Edit::DeleteNote { note_id } => {
                let position = record
                    .notes
                    .iter()
                    .position(|note| note.id == note_id)
                    .ok_or_else(missing)?;
                record.notes.remove(position);
            }
        }
        let kind = record.snapshot.kind;
        let updated_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Failure::storage)?
            .as_millis() as u64;
        item.version = item
            .version
            .checked_add(1)
            .ok_or_else(|| Failure::storage("saved item version exhausted"))?;
        let mut draft = None;
        if item.favorite || !record.notes.is_empty() {
            item.record = Some(record);
        } else if keep_for_note {
            draft = Some(NoteDraft {
                token: hash((&request.mutation_id, &item.id, item.version))?,
                item_id: item.id.clone(),
                version: item.version,
                record,
            });
        }
        let value = item
            .record
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(Failure::storage)?;
        tx.execute(
            "INSERT INTO personal_items(id, kind, version, favorite, updated_at, value) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET version = excluded.version, favorite = excluded.favorite,
                 updated_at = excluded.updated_at, value = excluded.value",
            params![item.id, kind.key(), item.version, item.favorite, updated_at, value],
        ).map_err(Failure::storage)?;
        let outcome = serde_json::to_value(EditResult {
            item_id: item.id.clone(),
            version: item.version,
            favorite: item.favorite,
            note_draft_id: draft.as_ref().map(|context| context.token.clone()),
        })
        .map_err(Failure::storage)?;
        tx.execute(
            "INSERT INTO personal_mutations(id, fingerprint, outcome) VALUES (?1, ?2, ?3)",
            params![request.mutation_id, fingerprint, outcome.to_string()],
        )
        .map_err(Failure::storage)?;
        tx.execute(
            "DELETE FROM personal_mutations WHERE rowid IN
               (SELECT rowid FROM personal_mutations ORDER BY rowid DESC LIMIT -1 OFFSET ?1)",
            [MUTATION_WINDOW],
        )
        .map_err(Failure::storage)?;
        tx.commit().map_err(Failure::storage)?;
        note_drafts.replace(&item.id, draft);
        Ok(outcome)
    }

    pub(crate) fn discard_personal_note_draft(&self, request: DiscardNoteDraft) -> Result<()> {
        if !valid_hash(&request.note_draft_id) {
            return Err(Failure::invalid("invalid note draft ID"));
        }
        self.note_drafts
            .lock()
            .map_err(Failure::storage)?
            .0
            .retain(|draft| draft.token != request.note_draft_id);
        Ok(())
    }

    pub(crate) fn personal_source(&self, request: SourceRequest) -> Result<SourceView> {
        let item = self.personal_item(&request.target)?;
        let record = item.record.as_ref().ok_or_else(missing)?;
        let anchor = record
            .anchors
            .iter()
            .find(|anchor| anchor.id == request.anchor_id)
            .ok_or_else(missing)?;
        let active = self.locate_personal(anchor, &record.snapshot.language)?;
        let mut view = SourceView {
            title: anchor.title.clone(),
            author: anchor
                .attribution
                .as_ref()
                .map_or_else(String::new, |credit| credit.author.clone()),
            language: record.snapshot.language.clone(),
            excerpt: anchor.excerpt.clone(),
            context: Vec::new(),
            has_audio: false,
            available: false,
            attribution: anchor.attribution.clone(),
            selection: None,
        };
        if let Some((selection, found)) = active {
            let lesson = found.view();
            view.context = match self.source_context(&found, anchor.sentence, Some(anchor.units), 4)
            {
                Ok(context) => context,
                Err(error) if error.code == "resource_unavailable" => return Ok(view),
                Err(error) => return Err(error),
            };
            if view.attribution.is_none() {
                view.author = lesson.author.to_owned();
                view.attribution = self.source_attribution(&lesson);
            }
            view.has_audio = self.can_speak_address(&found, anchor.sentence, None);
            view.available = true;
            view.selection = Some(selection);
        }
        Ok(view)
    }

    fn locate_personal(
        &self,
        anchor: &Anchor,
        language: &str,
    ) -> Result<Option<(Selection, FoundLesson<'_>)>> {
        let mut selection = anchor.selection.clone();
        if !self
            .pack
            .tracks()
            .iter()
            .any(|track| track.id == selection.track_id && track.target == language)
        {
            let Some(track) = self
                .pack
                .tracks()
                .iter()
                .find(|track| track.target == language)
            else {
                return Ok(None);
            };
            selection.track_id = track.id.clone();
        }
        let found = match self.find(&selection) {
            Ok((_, found)) => found,
            Err(error)
                if matches!(
                    error.code,
                    "invalid_request"
                        | "revision_changed"
                        | "resource_unavailable"
                        | "article_offline_copy_removed"
                ) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        let lesson = found.view();
        let Some(line) = lesson.sentences.get(anchor.sentence) else {
            return Ok(None);
        };
        if found.checkpoint_scope(self.pack.identity().0) != anchor.scope
            || hash(&line.text)? != anchor.digest
            || anchor.units[0] >= anchor.units[1]
            || anchor.units[1] > line.units.len()
        {
            return Ok(None);
        }
        Ok(Some((selection, found)))
    }

    pub(crate) fn personal_speak(&self, request: AudioRequest) -> Result<String> {
        let item = self.personal_item(&request.source.target)?;
        let record = item.record.as_ref().ok_or_else(missing)?;
        let anchor = record
            .anchors
            .iter()
            .find(|anchor| anchor.id == request.source.anchor_id)
            .ok_or_else(missing)?;
        let (_, found) = self
            .locate_personal(anchor, &record.snapshot.language)?
            .ok_or_else(missing)?;
        let word = request.word && record.snapshot.kind == Kind::Word;
        if word && anchor.units[0] + 1 != anchor.units[1] {
            return Err(missing());
        }
        self.speak_found(&found, anchor.sentence, word.then_some(anchor.units[0]))
    }

    pub(crate) fn speak_personal_word(&self, target: &Target) -> Result<String> {
        let (language, label, reading) = match target {
            Target::Dictionary(target) => {
                let track = self.track(&target.track_id)?;
                let sense = self.dictionary_sense(target, track)?;
                (
                    track.target.clone(),
                    sense.headword,
                    not_empty(sense.reading),
                )
            }
            Target::Saved { .. } => {
                let snapshot = self
                    .personal_item(target)?
                    .record
                    .map(|record| record.snapshot)
                    .filter(|snapshot| snapshot.dictionary.is_some())
                    .ok_or_else(|| Failure::missing("saved dictionary word"))?;
                (snapshot.language, snapshot.label, snapshot.reading)
            }
            _ => return Err(Failure::invalid("expected a dictionary word")),
        };
        if !self.can_synthesize(&language) {
            return Err(Failure::missing("dictionary word voice"));
        }
        let text = dictionary_pronunciation(&language, &label, reading.as_deref())
            .ok_or_else(|| Failure::missing("speakable dictionary form"))?;
        self.audio(self.synthesize(&language, text)?)
    }

    pub(crate) fn personal_elements(&self, request: ElementsRequest) -> Result<Elements> {
        if request.kind != Kind::Word && request.filters.word_group.is_some() {
            return Err(Failure::invalid(
                "word group requires the word element kind",
            ));
        }
        if request.kind != Kind::Grammar && request.filters.expressions_only {
            return Err(Failure::invalid(
                "expression filter requires the grammar element kind",
            ));
        }
        if request.kind == Kind::Sentence && request.order != ElementOrder::Appearance {
            return Err(Failure::invalid(
                "form order requires word or grammar elements",
            ));
        }
        if request
            .filters
            .level
            .as_ref()
            .is_some_and(|level| request.kind == Kind::Sentence || !level.valid())
        {
            return Err(Failure::invalid(
                "invalid level filter for language elements",
            ));
        }
        if request.scope == Some(studied::Scope::Studied) {
            return self.studied_elements(request);
        }
        let (track, found) = if request.kind == Kind::Grammar {
            self.find_with_grammar(&request.selection)?
        } else {
            self.find(&request.selection)?
        };
        let lesson = found.view();
        let offset = request.offset.unwrap_or(0);
        if offset == 0 && request.restore != Some(false) {
            self.reopen_article_elements(track, &request.selection, request.kind)?;
        }
        let query = request.query_identity()?;
        let state = self.article_page_state(track, &request.selection, request.kind, &query)?;
        if state.stale(offset, request.page_version.as_deref()) {
            return self.element_page(track, request.kind, Vec::new(), offset, state.reset());
        }
        if !state.available() {
            return self.element_page(track, request.kind, Vec::new(), offset, state);
        }
        let mut page = PageBuilder::new(request.order, offset);
        match request.kind {
            Kind::Word => {
                let words = self.project_words(
                    track,
                    &lesson,
                    0,
                    lesson.sentences.len(),
                    request
                        .filters
                        .word_projection(found.checkpoint_scope(self.pack.identity().0)),
                )?;
                let choices = words.into_iter().map(|word| {
                    Element::word(&request.selection, word.occurrences[0], word.sense, None)
                });
                page.extend(choices, &track.target);
            }
            Kind::Grammar => {
                let mut seen = HashSet::new();
                let choices = lesson
                    .sentences
                    .iter()
                    .enumerate()
                    .flat_map(|(sentence, line)| {
                        grammar_in_source_order(&line.grammar)
                            .into_iter()
                            .map(move |(point, grammar)| (sentence, point, grammar))
                    })
                    .filter(|(_, _, grammar)| {
                        request.filters.matches_grammar(grammar) && seen.insert(grammar.identity())
                    })
                    .map(|(sentence, point, grammar)| Element {
                        target: Target::Grammar {
                            selection: request.selection.clone(),
                            sentence,
                            point,
                        },
                        label: grammar.form.clone(),
                        reading: None,
                        gloss: grammar.explanation.get(&track.reference).cloned(),
                        article_title: None,
                    });
                page.extend(choices, &track.target);
            }
            Kind::Sentence => {
                let choices = lesson
                    .sentences
                    .iter()
                    .enumerate()
                    .map(|(sentence, line)| Element {
                        target: Target::Sentence {
                            selection: request.selection.clone(),
                            sentence,
                        },
                        label: bounded(&line.text, 160),
                        reading: None,
                        gloss: None,
                        article_title: None,
                    });
                page.extend(choices, &track.target);
            }
        }
        let current = self.article_page_state(track, &request.selection, request.kind, &query)?;
        if state.changed(&current) {
            return self.element_page(track, request.kind, Vec::new(), offset, current.reset());
        }
        self.element_page(track, request.kind, page.finish(), offset, state)
    }

    fn element_page(
        &self,
        track: &crate::pack::Track,
        kind: Kind,
        mut choices: Vec<Element>,
        offset: usize,
        page: studied::PageState,
    ) -> Result<Elements> {
        let next = (choices.len() > PAGE_SIZE).then(|| offset.saturating_add(PAGE_SIZE));
        choices.truncate(PAGE_SIZE);
        let level_options = match kind {
            Kind::Word => self
                .pack
                .levels()
                .options(&track.target, crate::levels::Kind::Sense),
            Kind::Grammar => self
                .pack
                .levels()
                .options(&track.target, crate::levels::Kind::Construction),
            Kind::Sentence => Vec::new(),
        };
        let word_group_options = (kind == Kind::Word)
            .then(|| self.pack.word_groups(track))
            .transpose()?;
        Ok(Elements {
            choices,
            next,
            page,
            word_group_options,
            level_options,
        })
    }
}

fn dictionary_pronunciation<'a>(
    language: &str,
    label: &'a str,
    reading: Option<&'a str>,
) -> Option<&'a str> {
    let text = if language == "ja" {
        reading.unwrap_or(label)
    } else {
        label
    };
    (!text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control))
        .then_some(text)
}

fn item_for(db: &Connection, resolved: Resolved) -> Result<Item> {
    let row = db
        .query_row(
            "SELECT version, favorite, value FROM personal_items WHERE id = ?1",
            [&resolved.id],
            |row| {
                Ok((
                    row.get::<_, u64>(0)?,
                    row.get::<_, bool>(1)?,
                    row.get::<_, Option<String>>(2)?,
                ))
            },
        )
        .optional()
        .map_err(Failure::storage)?;
    let (version, favorite, value) = row.unwrap_or((0, false, None));
    let saved: Option<Record> = value
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(Failure::storage)?;
    let record = match (saved, resolved.record) {
        (Some(mut existing), Some(new)) => {
            if existing.snapshot.reference_language == new.snapshot.reference_language {
                if existing.snapshot.dictionary.is_none() {
                    existing.snapshot.dictionary = new.snapshot.dictionary;
                }
                if existing.snapshot.classifications.is_none() {
                    existing.snapshot.classifications = new.snapshot.classifications;
                }
            }
            if existing.snapshot.word_form.is_none() {
                existing.snapshot.word_form = new.snapshot.word_form;
            }
            let mut anchors = new.anchors;
            let mut known = anchors
                .iter()
                .enumerate()
                .map(|(index, anchor)| (anchor.id.clone(), index))
                .collect::<HashMap<_, _>>();
            for anchor in existing.anchors {
                if let Some(&index) = known.get(&anchor.id) {
                    if anchor.attribution.is_some() {
                        anchors[index].attribution = anchor.attribution;
                    }
                } else {
                    known.insert(anchor.id.clone(), anchors.len());
                    anchors.push(anchor);
                }
            }
            existing.anchors = anchors;
            Some(existing)
        }
        (existing, new) => existing.or(new),
    };
    Ok(Item {
        id: resolved.id,
        version,
        favorite,
        lexical_seed: resolved.lexical_seed,
        can_speak_word: None,
        word_occurrence: resolved.word_occurrence,
        playable_word_forms: BTreeMap::new(),
        record,
    })
}

fn replay(db: &Connection, id: &str, fingerprint: &str) -> Result<Option<serde_json::Value>> {
    let stored = db
        .query_row(
            "SELECT fingerprint, outcome FROM personal_mutations WHERE id = ?1",
            [id],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()
        .map_err(Failure::storage)?;
    stored
        .map(|(existing, outcome)| {
            if existing != fingerprint {
                return Err(Failure::invalid(
                    "personal study mutation ID reused with different data",
                ));
            }
            serde_json::from_str(&outcome).map_err(Failure::storage)
        })
        .transpose()
}

pub(crate) fn prune_transfer(db: &Connection) -> Result<()> {
    let mut query = db
        .prepare("SELECT id, value FROM personal_items WHERE value IS NOT NULL")
        .map_err(Failure::storage)?;
    let rows = query
        .query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })
        .map_err(Failure::storage)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(Failure::storage)?;
    for (id, value) in rows {
        let mut record: Record = serde_json::from_str(&value).map_err(Failure::storage)?;
        if !record.snapshot.portable_gloss {
            record.snapshot.gloss = None;
            if record.snapshot.kind == Kind::Sentence {
                record.snapshot.label.clear();
            }
        }
        if record.snapshot.word_form.as_ref().is_some_and(|word| {
            !record
                .anchors
                .iter()
                .any(|anchor| anchor.id == word.anchor_id && anchor.portable_excerpt)
        }) {
            record.snapshot.word_form = None;
        }
        for anchor in &mut record.anchors {
            if !anchor.portable_excerpt {
                anchor.excerpt = None;
            }
        }
        db.execute(
            "UPDATE personal_items SET value = ?1 WHERE id = ?2",
            params![
                serde_json::to_string(&record).map_err(Failure::storage)?,
                id
            ],
        )
        .map_err(Failure::storage)?;
    }
    Ok(())
}

pub(crate) fn validate_transfer(db: &Connection) -> Result<()> {
    let mut query = db
        .prepare("SELECT id, kind, version, favorite, updated_at, value FROM personal_items")
        .map_err(Failure::invalid)?;
    let mut rows = query.query([]).map_err(Failure::invalid)?;
    while let Some(row) = rows.next().map_err(Failure::invalid)? {
        let id: String = row.get(0).map_err(Failure::invalid)?;
        let kind: String = row.get(1).map_err(Failure::invalid)?;
        let version: u64 = row.get(2).map_err(Failure::invalid)?;
        let favorite: bool = row.get(3).map_err(Failure::invalid)?;
        let updated: u64 = row.get(4).map_err(Failure::invalid)?;
        let value: Option<String> = row.get(5).map_err(Failure::invalid)?;
        if !valid_hash(&id)
            || !matches!(kind.as_str(), "word" | "grammar" | "sentence")
            || version == 0
            || updated == 0
            || (favorite && value.is_none())
        {
            return Err(Failure::invalid(
                "invalid personal study identity in backup",
            ));
        }
        let Some(value) = value else { continue };
        let record: Record = serde_json::from_str(&value).map_err(Failure::invalid)?;
        let snapshot = &record.snapshot;
        if let Some(seed) = &snapshot.dictionary {
            let valid_track = snapshot
                .reference_language
                .as_deref()
                .is_some_and(|reference| {
                    matches!(reference, "en" | "ja" | "ko" | "zh-CN")
                        && reference != snapshot.language
                        && seed.track_id == format!("{}-{reference}", snapshot.language)
                });
            if snapshot.kind != Kind::Word
                || !valid_track
                || !valid_dictionary_address(&seed.sense, &seed.surface)
                || dictionary_word_id(&snapshot.language, &seed.sense)? != id
            {
                return Err(Failure::invalid(
                    "invalid saved dictionary identity in backup",
                ));
            }
        }
        let mut anchor_ids = HashSet::new();
        let invalid_word_metadata = snapshot
            .classifications
            .as_ref()
            .is_some_and(|classification| snapshot.kind != Kind::Word || !classification.valid())
            || snapshot.word_form.as_ref().is_some_and(|word| {
                snapshot.kind != Kind::Word
                    || !word.valid(&snapshot.language)
                    || !record.anchors.iter().any(|anchor| {
                        anchor.id == word.anchor_id
                            && anchor.units[0].checked_add(1) == Some(anchor.units[1])
                    })
            });
        if record.snapshot.kind.key() != kind
            || (record.snapshot.label.trim().is_empty()
                && (record.snapshot.kind != Kind::Sentence || record.snapshot.portable_gloss))
            || !matches!(record.snapshot.language.as_str(), "ja" | "en" | "ko")
            || record.snapshot.level_assignments.len() > crate::levels::MAX_ASSIGNMENTS
            || record
                .snapshot
                .level_assignments
                .iter()
                .any(|assignment| !assignment.valid())
            || (record.anchors.is_empty() && snapshot.dictionary.is_none())
            || invalid_word_metadata
            || !(favorite || !record.notes.is_empty())
            || record.anchors.iter().any(|anchor| {
                !valid_hash(&anchor.id)
                    || !valid_hash(&anchor.digest)
                    || !anchor_ids.insert(anchor.id.as_str())
                    || anchor.units[0] >= anchor.units[1]
                    || anchor.selection.revision == 0
                    || anchor
                        .attribution
                        .as_ref()
                        .is_some_and(|credit| !credit.valid())
            })
        {
            return Err(Failure::invalid(
                "invalid personal study snapshot in backup",
            ));
        }
        let mut note_ids = HashSet::new();
        for note in &record.notes {
            if note.id != hash((&id, &note.anchor_id))?
                || !note_ids.insert(&note.id)
                || note.text.trim().is_empty()
                || note.text.chars().count() > NOTE_LIMIT
                || note.text.contains('\0')
                || note
                    .anchor_id
                    .as_ref()
                    .is_some_and(|anchor| !anchor_ids.contains(anchor.as_str()))
            {
                return Err(Failure::invalid("invalid personal study note in backup"));
            }
        }
    }
    Ok(())
}
