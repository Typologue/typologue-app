use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use serde::{Deserialize, Serialize};

use super::{Anchor, Application, Failure, Kind, Result, Selection, Target, hash, item_for};
use crate::{
    FoundLesson,
    grammar_catalog::{self, Construction},
    pack::{Localized, Track, valid_dataset_url},
};

pub(crate) mod suggestions;

const MAX_RELATIONSHIPS: usize = 32;
const MAX_NEIGHBORS: usize = 8;

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Seed {
    Personal {
        target: Target,
    },
    Construction {
        entry_id: String,
        track_id: String,
        origin: Option<Selection>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Dataset {
    schema_version: u32,
    id: String,
    revision: u32,
    source: String,
    relationships: Vec<Relationship>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Relationship {
    id: String,
    kind: RelationKind,
    language: String,
    endpoints: [String; 2],
    explanation: Localized,
    citation: Option<Citation>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Citation {
    source: String,
    locator: String,
    url: String,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum RelationKind {
    RegisterContrast,
    PredicateContrast,
    SentenceTypeContrast,
    RequestContrast,
    AbilityContrast,
    NegationContrast,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Neighborhood {
    track_id: String,
    origin: Option<Selection>,
    reference_language: String,
    construction: ConstructionView,
    links: Vec<Link>,
    occurrence: Option<Occurrence>,
    can_suggest: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ConstructionView {
    entry_id: String,
    language: String,
    form: String,
    explanation: String,
    evidence: Provenance,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Provenance {
    source: String,
    catalog_id: String,
    revision: u32,
    entry_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    locator: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[derive(Serialize)]
struct Link {
    kind: RelationKind,
    construction: ConstructionView,
    explanation: String,
    evidence: Provenance,
}

#[derive(Serialize)]
struct Occurrence {
    anchor: Anchor,
    target: Target,
}

fn datasets() -> Result<&'static [Dataset]> {
    static DATASETS: LazyLock<std::result::Result<[Dataset; 2], String>> = LazyLock::new(|| {
        let read = |content| serde_json::from_str(content).map_err(|error| error.to_string());
        let datasets = [
            read(include_str!(
                "../../../shared/rules/grammar_relationships.json"
            ))?,
            read(include_str!(
                "../../../shared/rules/published_grammar_relationships.json"
            ))?,
        ];
        validate(&datasets)?;
        Ok(datasets)
    });
    DATASETS
        .as_ref()
        .map(|values| values.as_slice())
        .map_err(Failure::pack)
}

fn validate(datasets: &[Dataset]) -> std::result::Result<(), String> {
    let mut catalog_ids = HashSet::new();
    let mut pairs = HashSet::new();
    let mut degrees = HashMap::new();
    for dataset in datasets {
        if dataset.schema_version != 1
            || !valid_id(&dataset.id)
            || !catalog_ids.insert(&dataset.id)
            || dataset.revision == 0
            || !valid_text(&dataset.source)
            || !(1..=MAX_RELATIONSHIPS).contains(&dataset.relationships.len())
        {
            return Err("invalid grammar relationship catalog metadata".into());
        }
        let mut ids = HashSet::new();
        for edge in &dataset.relationships {
            let mut ids_sorted = edge.endpoints.each_ref().map(String::as_str);
            ids_sorted.sort_unstable();
            let references: &[&str] = match edge.language.as_str() {
                "ja" => &["en", "zh-CN"],
                "ko" => &["en", "zh-CN", "ja"],
                _ => return Err(format!("unsupported language for {}", edge.id)),
            };
            if ids_sorted[0] == ids_sorted[1]
                || !valid_id(&edge.id)
                || !ids.insert(edge.id.as_str())
                || !pairs.insert(ids_sorted)
                || references.iter().any(|locale| {
                    !edge
                        .explanation
                        .get(*locale)
                        .is_some_and(|text| valid_text(text))
                })
                || edge.citation.as_ref().is_some_and(|citation| {
                    !valid_text(&citation.source)
                        || !valid_text(&citation.locator)
                        || !valid_dataset_url(&citation.url)
                })
            {
                return Err(format!("invalid grammar relationship {}", edge.id));
            }
            for id in ids_sorted {
                let (catalog, entry) = id
                    .split_once(':')
                    .filter(|(catalog, entry)| valid_id(catalog) && valid_id(entry))
                    .ok_or_else(|| format!("invalid grammar relationship endpoint {id}"))?;
                if catalog == grammar_catalog::CATALOG_ID
                    && !grammar_catalog::construction(entry)
                        .map_err(|failure| failure.to_string())?
                        .is_some_and(|entry| entry.language == edge.language)
                {
                    return Err(format!("unknown built-in grammar construction {id}"));
                }
                let degree = degrees.entry(id).or_insert(0);
                *degree += 1;
                if *degree > MAX_NEIGHBORS {
                    return Err(format!("too many related expressions for {id}"));
                }
            }
        }
    }
    Ok(())
}

impl Relationship {
    fn other(&self, entry: &str) -> Option<&str> {
        if self.endpoints[0] == entry {
            Some(&self.endpoints[1])
        } else if self.endpoints[1] == entry {
            Some(&self.endpoints[0])
        } else {
            None
        }
    }
}

impl Application {
    fn related_construction(&self, id: &str) -> Result<Option<Construction<'_>>> {
        let (catalog, entry) = id
            .split_once(':')
            .unwrap_or((grammar_catalog::CATALOG_ID, id));
        if catalog == grammar_catalog::CATALOG_ID {
            return grammar_catalog::construction(entry);
        }
        Ok(self
            .pack
            .grammar_catalogs()
            .iter()
            .find(|candidate| candidate.id() == catalog)
            .and_then(|catalog| catalog.construction(entry)))
    }

    pub(crate) fn related_expressions(&self, seed: Seed) -> Result<Option<Neighborhood>> {
        let datasets = datasets()?;
        let (entry, track, origin, selected) = match seed {
            Seed::Construction {
                entry_id,
                track_id,
                origin,
            } => {
                let track = self.track(&track_id)?;
                let entry = self
                    .related_construction(&entry_id)?
                    .filter(|entry| entry.language == track.target)
                    .ok_or_else(|| Failure::invalid("unknown construction for this study track"))?;
                (entry, track, origin, None)
            }
            Seed::Personal {
                target:
                    Target::Grammar {
                        selection,
                        sentence,
                        point,
                    },
            } => {
                let (track, found) = self.find_with_grammar(&selection)?;
                let lesson = found.view();
                let grammar = lesson
                    .sentences
                    .get(sentence)
                    .and_then(|sentence| sentence.grammar.get(point))
                    .ok_or_else(|| Failure::invalid("invalid related grammar anchor"))?;
                let Some(id) = grammar
                    .construction_id
                    .as_deref()
                    .filter(|_| grammar.evidence.is_some())
                else {
                    return Ok(None);
                };
                let Some(entry) = self.related_construction(id)?.filter(|entry| {
                    grammar.source == entry.source_id && entry.language == track.target
                }) else {
                    return Ok(None);
                };
                (
                    entry,
                    track,
                    Some(selection),
                    Some((sentence, grammar.anchor)),
                )
            }
            Seed::Personal {
                target: target @ Target::Saved { .. },
            } => {
                let resolved = self.resolve_personal(&target)?;
                let db = self.storage()?;
                let item = item_for(&db, resolved)?;
                drop(db);
                let Some(record) = item
                    .record
                    .filter(|record| record.snapshot.kind == Kind::Grammar)
                else {
                    return Ok(None);
                };
                let Some(anchor) = record.anchors.first() else {
                    return Ok(None);
                };
                let Some(track) = self
                    .pack
                    .tracks()
                    .iter()
                    .filter(|track| track.target == record.snapshot.language)
                    .max_by_key(|track| {
                        (
                            track.id == anchor.selection.track_id,
                            Some(&track.reference) == record.snapshot.reference_language.as_ref(),
                        )
                    })
                else {
                    return Ok(None);
                };
                let mut candidate = None;
                if let Some((selection, _)) =
                    self.locate_personal(anchor, &record.snapshot.language)?
                {
                    let (_, found) = self.find_with_grammar(&selection)?;
                    let lesson = found.view();
                    if let Some(line) = lesson.sentences.get(anchor.sentence) {
                        for grammar in line.grammar.iter().filter(|grammar| {
                            grammar.evidence.is_some() && grammar.anchor == anchor.units
                        }) {
                            let Some(id) = grammar.construction_id.as_deref() else {
                                continue;
                            };
                            let stable =
                                hash((Kind::Grammar.key(), &track.target, &grammar.source, id))?;
                            if stable == item.id {
                                candidate = self.related_construction(id)?.filter(|entry| {
                                    entry.source_id == grammar.source
                                        && entry.language == track.target
                                });
                                break;
                            }
                        }
                    }
                }
                let mut checked = HashSet::new();
                for id in datasets
                    .iter()
                    .flat_map(|dataset| &dataset.relationships)
                    .filter(|edge| edge.language == track.target)
                    .flat_map(|edge| &edge.endpoints)
                    .filter(|id| checked.insert(id.as_str()))
                {
                    if candidate.is_some() {
                        break;
                    }
                    let Some(entry) = self
                        .related_construction(id)?
                        .filter(|entry| entry.language == track.target)
                    else {
                        continue;
                    };
                    let stable = hash((Kind::Grammar.key(), &track.target, entry.source_id, id))?;
                    if stable == item.id {
                        candidate = Some(entry);
                        break;
                    }
                }
                let Some(entry) = candidate else {
                    return Ok(None);
                };
                (
                    entry,
                    track,
                    Some(anchor.selection.clone()),
                    Some((anchor.sentence, anchor.units)),
                )
            }
            Seed::Personal { .. } => return Ok(None),
        };

        let identity = entry.identity();
        let mut links = Vec::new();
        for (dataset, edge) in datasets.iter().flat_map(|dataset| {
            dataset
                .relationships
                .iter()
                .map(move |edge| (dataset, edge))
        }) {
            let Some(id) = edge
                .other(&identity)
                .filter(|_| edge.language == track.target)
            else {
                continue;
            };
            let Some(related) = self
                .related_construction(id)?
                .filter(|entry| entry.language == track.target)
            else {
                continue;
            };
            let citation = edge.citation.as_ref();
            links.push(Link {
                kind: edge.kind,
                construction: self.construction_view(&related, track),
                explanation: localized(&edge.explanation, track),
                evidence: Provenance {
                    source: citation
                        .map_or_else(|| dataset.source.clone(), |value| value.source.clone()),
                    catalog_id: dataset.id.clone(),
                    revision: dataset.revision,
                    entry_id: edge.id.clone(),
                    locator: citation.map(|value| value.locator.clone()),
                    url: citation.map(|value| value.url.clone()),
                },
            });
        }
        let occurrence = self.related_occurrence(origin.as_ref(), track, &entry, selected)?;
        let can_suggest =
            occurrence.is_some() && self.analysis.is_some() && self.platform.analysis_available();
        Ok(Some(Neighborhood {
            track_id: track.id.clone(),
            origin,
            reference_language: track.reference.clone(),
            construction: self.construction_view(&entry, track),
            links,
            occurrence,
            can_suggest,
        }))
    }

    fn related_occurrence(
        &self,
        origin: Option<&Selection>,
        track: &Track,
        entry: &Construction<'_>,
        selected: Option<(usize, [usize; 2])>,
    ) -> Result<Option<Occurrence>> {
        let Some(origin) = origin else {
            return Ok(None);
        };
        let selection = Selection {
            track_id: track.id.clone(),
            ..origin.clone()
        };
        let (_, found) = match self.find_with_grammar(&selection) {
            Ok(result) => result,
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
        let construction = entry.identity();
        let scope = found.checkpoint_scope(self.pack.identity().0);
        let lines = match selected {
            Some((sentence, _)) => sentence..sentence.saturating_add(1).min(lesson.sentences.len()),
            None => 0..lesson.sentences.len(),
        };
        for sentence in lines {
            let line = &lesson.sentences[sentence];
            if let Some((point, grammar)) = line.grammar.iter().enumerate().find(|(_, grammar)| {
                grammar.evidence.is_some()
                    && grammar.source == entry.source_id
                    && grammar.construction_id.as_deref() == Some(&construction)
                    && selected.is_none_or(|(_, span)| grammar.anchor == span)
            }) {
                let mut anchor = self.make_anchor(
                    &lesson,
                    scope,
                    &selection,
                    sentence,
                    grammar.anchor,
                    matches!(&found, FoundLesson::Bundled(view, ..) if view.work_id.is_none()),
                )?;
                anchor.available = Some(true);
                return Ok(Some(Occurrence {
                    anchor,
                    target: Target::Grammar {
                        selection,
                        sentence,
                        point,
                    },
                }));
            }
        }
        Ok(None)
    }

    fn construction_view(&self, entry: &Construction<'_>, track: &Track) -> ConstructionView {
        let source = &self.pack.sources()[entry.source_id];
        ConstructionView {
            entry_id: if entry.catalog_id == grammar_catalog::CATALOG_ID {
                entry.entry_id.to_owned()
            } else {
                entry.identity()
            },
            language: entry.language.to_owned(),
            form: entry.form.to_owned(),
            explanation: localized(entry.explanation, track),
            evidence: Provenance {
                source: source.name.clone(),
                catalog_id: entry.catalog_id.to_owned(),
                revision: entry.revision,
                entry_id: entry.entry_id.to_owned(),
                locator: entry.locator.map(str::to_owned),
                url: entry
                    .url
                    .or_else(|| (!source.url.is_empty()).then_some(source.url.as_str()))
                    .map(str::to_owned),
            },
        }
    }
}

fn localized(value: &Localized, track: &Track) -> String {
    value
        .get(&track.reference)
        .or_else(|| value.get("en"))
        .cloned()
        .unwrap_or_default()
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 1600 && !text.chars().any(char::is_control)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'.')
        })
}
