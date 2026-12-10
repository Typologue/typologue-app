use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, Params, Statement, params, types::Type};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Application, Failure, Result, Sense,
    grammar_catalog::published::{Catalog, KoreanPredicate, KoreanPredicateClass},
    levels,
    pack::{Sentence, Track, Unit},
    practice::Selection,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Familiarity {
    selection: Selection,
    id: String,
    unfamiliar: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Word {
    pub(crate) id: String,
    pub(crate) sense: Sense,
    pub(crate) occurrences: Vec<[usize; 2]>,
    #[serde(skip)]
    pub(crate) unambiguous: HashSet<[usize; 2]>,
    unfamiliar: bool,
}

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct Classifications {
    edition: String,
    tags: Vec<Classification>,
}

impl Classifications {
    pub(crate) fn has_part_of_speech(&self, value: &str) -> bool {
        self.tags
            .iter()
            .any(|tag| tag.axis == ClassificationAxis::PartOfSpeech && tag.value == value)
    }

    pub(crate) fn valid_snapshot(&self) -> bool {
        fn valid(text: &str) -> bool {
            !text.trim().is_empty() && text.len() <= 512 && !text.chars().any(char::is_control)
        }
        valid(&self.edition)
            && (1..=64).contains(&self.tags.len())
            && self
                .tags
                .iter()
                .all(|tag| valid(&tag.value) && valid(&tag.source_tag))
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct Classification {
    axis: ClassificationAxis,
    value: String,
    source_tag: String,
}

#[derive(Clone, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
enum ClassificationAxis {
    PartOfSpeech,
    Entity,
    Lexical,
    PublisherGrade,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum WordGroup {
    Noun,
    Verb,
    Adjective,
    VerbalNoun,
    Demonstrative,
    LocationExpression,
    PlaceName,
}

#[derive(Default)]
pub(crate) struct WordProjection<'a> {
    pub(crate) group: Option<WordGroup>,
    pub(crate) level: Option<&'a levels::Filter>,
    pub(crate) unresolved_scope: Option<&'a str>,
}

pub fn initialize(db: &Connection) -> Result<()> {
    db.execute(
        "CREATE TABLE IF NOT EXISTS unfamiliar_words (
            target TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (target, id)
        )",
        [],
    )
    .map_err(Failure::storage)?;
    Ok(())
}

pub fn prepare_lookup(db: &Connection) -> Result<Statement<'_>> {
    prepare_lookup_query(db, Lookup::Surface)
}

enum Lookup {
    Surface,
    Reading,
    Exact,
}

const JAPANESE_READING_INDEX_VERSION: u32 = 9;

fn prepare_lookup_query(db: &Connection, lookup: Lookup) -> Result<Statement<'_>> {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(Failure::pack)?;
    let (edition_columns, joins) = if version >= 2 {
        let publisher_tags = if version >= 4 { "tag_set.publisher_tags" } else { "NULL" };
        (
            format!("provenance.edition, tag_set.tags, {publisher_tags}, NULL"),
            "LEFT JOIN sense_classifications AS metadata
               ON metadata.source = sense.source AND metadata.entry = sense.entry
             LEFT JOIN classification_editions AS provenance ON provenance.source = sense.source
             LEFT JOIN classification_groups AS tag_set ON tag_set.id = metadata.group_id",
        )
    } else if version == 1
        && db.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'sense_evidence')",
            [],
            |row| row.get::<_, bool>(0),
        ).map_err(Failure::pack)?
    {
        (
            "NULL, NULL, NULL, evidence.locator".to_owned(),
            "LEFT JOIN sense_evidence AS evidence
               ON evidence.source = sense.source AND evidence.entry = sense.entry",
        )
    } else {
        ("NULL, NULL, NULL, NULL".to_owned(), "")
    };
    let (exam_column, exam_join) = if version >= levels::ECDICT_EXAM_DICTIONARY_VERSION {
        ("exam.tags",
         "LEFT JOIN ecdict_exam_tags AS exam ON sense.source = 'ecdict'
            AND sense.target = 'en' AND sense.reference = 'zh-CN' AND exam.headword = sense.headword")
    } else {
        ("NULL", "")
    };
    let jlpt_columns = if version >= levels::JLPT_EXAM_DICTIONARY_VERSION {
        "CASE WHEN sense.target = 'ja' AND sense.source IN ('jmdict', 'tomoshi') THEN (
             SELECT json_group_array(json_array(term.level, term.source_entry) ORDER BY term.level)
             FROM jlpt_exam_terms AS term
             WHERE term.entry = substr(sense.entry, 1, instr(sense.entry, ':') - 1)
               AND term.headword = sense.headword AND term.reading = sense.reading
         ) END, (SELECT edition FROM classification_editions WHERE source = 'openjlpt')"
    } else {
        "NULL, NULL"
    };
    let (reading_param, filter, limit, entry_order) = match lookup {
        Lookup::Surface => (None, "", 6, "sense.entry"),
        Lookup::Reading => (
            Some("?4"),
            "",
            32,
            "CASE WHEN sense.source = 'jmdict' THEN
               substr(sense.entry, 1, instr(sense.entry, ':')) ||
               printf('%08d', CAST(substr(sense.entry, instr(sense.entry, ':') + 1) AS INTEGER))
             ELSE sense.entry END",
        ),
        Lookup::Exact => (
            Some("?6"),
            "AND sense.source = ?4 AND sense.entry = ?5",
            1,
            "sense.entry",
        ),
    };
    let mut reading_filter = String::new();
    let mut source_rows = "senses".to_owned();
    if let Some(binding) = reading_param {
        reading_filter = format!(
            "AND ({binding} IS NULL OR sense.reading = '' OR sense.reading IN (SELECT value FROM json_each({binding})))"
        );
        if version >= JAPANESE_READING_INDEX_VERSION {
            source_rows = format!(
                "(SELECT original.target, original.reference, original.search, original.headword,
                    CASE WHEN {binding} IS NULL OR original.reading = json_extract({binding}, '$[0]')
                         THEN original.reading
                         ELSE COALESCE((
                             SELECT requested.value FROM json_each({binding}) AS requested
                             WHERE requested.value = original.reading OR EXISTS (
                                 SELECT 1
                                 FROM japanese_sense_readings AS variant, json_each(variant.alternates) AS candidate
                                 WHERE variant.source = original.source AND variant.entry = original.entry
                                   AND variant.headword = original.headword AND candidate.value = requested.value
                             )
                             ORDER BY requested.key LIMIT 1
                         ), original.reading) END AS reading,
                    original.gloss, original.source, original.entry, original.rank
                  FROM senses AS original
                  WHERE original.target = ?1 AND original.reference = ?2 AND original.search = ?3)"
            );
        }
    };
    let query = format!(
        "SELECT sense.headword, sense.reading, sense.gloss, sense.source, sense.entry,
                {edition_columns}, {exam_column}, {jlpt_columns}
         FROM {source_rows} AS sense {joins} {exam_join}
         WHERE sense.target = ?1 AND sense.reference = ?2 AND sense.search = ?3 {filter} {reading_filter}
         ORDER BY sense.rank, {entry_order} LIMIT {limit}"
    );
    db.prepare(&query).map_err(Failure::pack)
}

pub(crate) fn dictionary_entry(
    db: &Connection,
    track: &Track,
    source: &str,
    entry: &str,
    surface: &str,
) -> Result<Option<Sense>> {
    dictionary_entry_with_reading(db, track, source, entry, surface, None)
}

pub(crate) fn dictionary_reference<'a>(track: &'a Track, source: &str) -> &'a str {
    if track.target == "en" && source == "wordnet" {
        "en"
    } else {
        &track.reference
    }
}

fn dictionary_entry_with_reading(
    db: &Connection,
    track: &Track,
    source: &str,
    entry: &str,
    surface: &str,
    readings: Option<String>,
) -> Result<Option<Sense>> {
    let mut statement = prepare_lookup_query(db, Lookup::Exact)?;
    let mut senses = dictionary_candidates(
        &mut statement,
        params![
            track.target,
            dictionary_reference(track, source),
            surface.to_lowercase(),
            source,
            entry,
            readings,
        ],
    )?;
    Ok(senses.pop())
}

#[cfg(test)]
pub fn dictionary(
    statement: &mut Statement<'_>,
    track: &Track,
    search: &str,
) -> Result<Vec<Sense>> {
    dictionary_candidates(statement, params![track.target, track.reference, search])
}

fn dictionary_candidates(
    statement: &mut Statement<'_>,
    bindings: impl Params,
) -> Result<Vec<Sense>> {
    statement
        .query_map(bindings, |row| {
            let headword: String = row.get(0)?;
            let edition = row.get::<_, Option<String>>(5)?;
            let mut level_assignments = match row.get::<_, Option<String>>(9)? {
                Some(exam_tags) => levels::ecdict_assignments(
                    edition.as_deref().unwrap_or_default(),
                    &headword,
                    &exam_tags,
                )
                .map_err(|error| {
                    rusqlite::Error::FromSqlConversionFailure(9, Type::Text, Box::new(error))
                })?,
                None => Vec::new(),
            };
            if let Some(jlpt) = row.get::<_, Option<String>>(10)? {
                let edition: Option<String> = row.get(11)?;
                level_assignments.extend(
                    levels::jlpt_assignments(edition.as_deref().unwrap_or_default(), &jlpt)
                        .map_err(|error| {
                            rusqlite::Error::FromSqlConversionFailure(
                                10,
                                Type::Text,
                                Box::new(error),
                            )
                        })?,
                );
            }
            let mut tags = None;
            if edition.is_some() {
                for index in [6, 7] {
                    if let Some(payload) = row.get::<_, Option<String>>(index)? {
                        let parsed: Vec<Classification> =
                            serde_json::from_str(&payload).map_err(|error| {
                                rusqlite::Error::FromSqlConversionFailure(
                                    index,
                                    Type::Text,
                                    Box::new(error),
                                )
                            })?;
                        tags.get_or_insert_with(Vec::new).extend(parsed);
                    }
                }
            }
            let classifications = edition
                .zip(tags)
                .map(|(edition, tags)| Classifications { edition, tags });
            Ok(Sense {
                headword,
                reading: row.get(1)?,
                gloss: row.get(2)?,
                source: row.get(3)?,
                entry: row.get(4)?,
                locator: row.get(8)?,
                classifications,
                level_assignments,
            })
        })
        .map_err(Failure::pack)?
        .collect::<std::result::Result<_, _>>()
        .map_err(Failure::pack)
}

pub(crate) struct WordLookup<'a> {
    db: &'a Connection,
    query: Statement<'a>,
    lexical_query: Option<Statement<'a>>,
    track: &'a Track,
    levels: &'a levels::Index,
    korean_expressions: Option<&'a Catalog>,
    has_reading_index: bool,
    candidates: HashMap<(String, Option<String>, bool), Vec<Sense>>,
}

pub(crate) fn korean_expressions<'a>(
    track: &Track,
    catalogs: &'a [Catalog],
) -> Option<&'a Catalog> {
    catalogs.iter().find(|catalog| {
        track.target == "ko"
            && catalog.language() == "ko"
            && catalog.id() == "typologue-korean-expressions"
    })
}

impl<'a> WordLookup<'a> {
    pub(crate) fn new(
        db: &'a Connection,
        track: &'a Track,
        levels: &'a levels::Index,
        grammar_catalogs: &'a [Catalog],
    ) -> Result<Self> {
        Ok(Self {
            db,
            query: prepare_lookup(db)?,
            lexical_query: None,
            track,
            levels,
            korean_expressions: korean_expressions(track, grammar_catalogs),
            has_reading_index: has_japanese_reading_index(db, track)?,
            candidates: HashMap::new(),
        })
    }

    pub(crate) fn korean_predicates(
        &self,
        sentence: &Sentence,
    ) -> Result<HashMap<usize, KoreanPredicate>> {
        self.korean_expressions.map_or_else(
            || Ok(HashMap::new()),
            |catalog| catalog.korean_predicates(sentence),
        )
    }

    pub(crate) fn senses(
        &mut self,
        unit: &Unit,
        predicate: Option<&KoreanPredicate>,
        preceding: &[Unit],
    ) -> Result<Vec<Sense>> {
        if let Some(predicate) = predicate {
            let surface =
                korean_predicate_senses(self.candidates(&unit.text, &[], false)?, predicate.class);
            if !surface.is_empty() {
                return Ok(surface);
            }
            let mut lemmas = Vec::new();
            for lemma in std::iter::once(predicate.lemma.as_str())
                .chain(predicate.alternate_lemma.as_deref())
            {
                let senses =
                    korean_predicate_senses(self.candidates(lemma, &[], false)?, predicate.class);
                if !senses.is_empty() && !self.ambiguous_korean_honorific(lemma, predicate.class)? {
                    lemmas.extend(
                        senses
                            .into_iter()
                            .filter(|sense| {
                                predicate.alternate_lemma.is_none() || sense.headword == lemma
                            })
                            .enumerate(),
                    );
                }
            }
            if !lemmas.is_empty() {
                // Preserve publisher order and expose each possible stem before its later senses.
                lemmas.sort_by_key(|(position, sense)| {
                    let beginner = sense.classifications.as_ref().is_some_and(|classes| {
                        classes.tags.iter().any(|tag| {
                            tag.axis == ClassificationAxis::PublisherGrade
                                && tag.value == "beginner"
                        })
                    });
                    (!beginner, *position)
                });
                return Ok(lemmas.into_iter().map(|(_, sense)| sense).collect());
            }
        }
        let Some(lexical) = unit
            .japanese_lexical
            .as_ref()
            .filter(|_| self.track.target == "ja")
        else {
            if self.has_reading_index
                && let Some(reading) = &unit.reading
            {
                return Ok(self
                    .candidates(&unit.text, std::slice::from_ref(reading), true)?
                    .to_vec());
            }
            let korean = self.track.target == "ko";
            let surface = self.candidates(&unit.text, &[], false)?;
            if korean
                && surface.is_empty()
                && let Some(base) = crate::articles::korean::object_particle_base(&unit.text)
            {
                return Ok(self
                    .candidates(base, &[], false)?
                    .iter()
                    .filter(|sense| {
                        sense.source == "krdict"
                            && sense.headword == base
                            && sense.classifications.as_ref().is_some_and(|classes| {
                                classes.tags.iter().any(|tag| {
                                    tag.axis == ClassificationAxis::PartOfSpeech
                                        && matches!(
                                            tag.value.as_str(),
                                            "noun" | "pronoun" | "numeral"
                                        )
                                })
                            })
                    })
                    .cloned()
                    .collect());
            }
            return Ok(surface.to_vec());
        };
        let parts: &[&str] = match lexical.part_of_speech.as_str() {
            "\u{52d5}\u{8a5e}" => &["verb"],
            "\u{5f62}\u{5bb9}\u{8a5e}" => &["adjective"],
            "\u{526f}\u{8a5e}" => &["adverb"],
            "\u{52a9}\u{8a5e}" => &["particle"],
            "\u{52a9}\u{52d5}\u{8a5e}" => &["auxiliary", "copula"],
            "\u{63a5}\u{7d9a}\u{8a5e}" => &["conjunction"],
            "\u{611f}\u{52d5}\u{8a5e}" => &["interjection"],
            _ => &[],
        };
        let preferred_entry = japanese_object_verb_sense(unit, preceding);
        let lemma = self.candidates(&lexical.lemma, &lexical.lemma_readings, true)?;
        let matches = matching_parts(lemma, parts, preferred_entry);
        if !matches.is_empty() || lexical.lemma == unit.text {
            return Ok(matches);
        }
        let surface = self.candidates(
            &unit.text,
            std::slice::from_ref(&lexical.surface_reading),
            true,
        )?;
        Ok(matching_parts(surface, parts, preferred_entry))
    }

    fn ambiguous_korean_honorific(
        &mut self,
        lemma: &str,
        class: KoreanPredicateClass,
    ) -> Result<bool> {
        let Some(stem) = lemma.strip_suffix("\u{c2dc}\u{b2e4}") else {
            return Ok(false);
        };
        // A vowel-final stem plus -si can spell an unrelated lexical stem, as in gasida.
        for bare in std::iter::once(stem)
            .chain(stem.strip_suffix('\u{c73c}'))
            .filter(|bare| !bare.is_empty())
        {
            let lemma = format!("{bare}\u{b2e4}");
            if self
                .candidates(&lemma, &[], false)?
                .iter()
                .any(|sense| korean_predicate_pos(sense, class))
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(crate) fn editorial(&self, unit: &Unit) -> Result<Option<Sense>> {
        let reference = &self.track.reference;
        let Some(gloss) = unit.gloss.get(reference) else {
            return Ok(None);
        };
        let mut level_assignments = Vec::new();
        if let Some(evidence) = unit.gloss_senses.get(reference) {
            if (evidence.source == "ecdict"
                || (self.levels.has_jlpt_exams()
                    && matches!(evidence.source.as_str(), "jmdict" | "tomoshi")))
                && let Some(linked) = linked_sense(self.db, self.track, unit)?
            {
                level_assignments = linked.level_assignments;
            }
            level_assignments.extend_from_slice(self.levels.get(
                &self.track.target,
                levels::Kind::Sense,
                &evidence.source,
                &evidence.entry,
            ));
        }
        Ok(Some(Sense {
            headword: unit.text.clone(),
            reading: unit.reading.clone().unwrap_or_default(),
            gloss: gloss.clone(),
            source: "editorial".into(),
            entry: String::new(),
            locator: None,
            classifications: None,
            level_assignments,
        }))
    }

    fn in_group(&self, group: WordGroup, unit: &Unit, sense: &Sense) -> Result<bool> {
        let linked = unit
            .gloss_senses
            .get(&self.track.reference)
            .filter(|_| sense.source == "editorial");
        match group {
            WordGroup::Demonstrative | WordGroup::LocationExpression => {
                let (source, entry) = linked
                    .map_or((sense.source.as_str(), sense.entry.as_str()), |linked| {
                        (linked.source.as_str(), linked.entry.as_str())
                    });
                Ok(self.track.target == "ja"
                    && match group {
                        WordGroup::Demonstrative => {
                            crate::lexical_relations::is_demonstrative(source, entry)
                        }
                        _ => crate::lexical_relations::is_location_expression(source, entry),
                    })
            }
            _ => {
                if linked.is_some() {
                    return Ok(linked_sense(self.db, self.track, unit)?
                        .as_ref()
                        .is_some_and(|candidate| group.matches_tags(candidate)));
                }
                Ok(group.matches_tags(sense))
            }
        }
    }

    fn candidates(&mut self, form: &str, readings: &[String], lexical: bool) -> Result<&[Sense]> {
        let readings = encode_readings(readings)?;
        let key = (form.to_lowercase(), readings, lexical);
        if !self.candidates.contains_key(&key) {
            let mut result = if lexical {
                if self.lexical_query.is_none() {
                    self.lexical_query = Some(prepare_lookup_query(self.db, Lookup::Reading)?);
                }
                dictionary_candidates(
                    self.lexical_query
                        .as_mut()
                        .expect("prepared lexical lookup"),
                    params![self.track.target, self.track.reference, key.0, key.1],
                )?
            } else {
                dictionary_candidates(
                    &mut self.query,
                    params![self.track.target, self.track.reference, key.0],
                )?
            };
            for sense in &mut result {
                sense.level_assignments.extend_from_slice(self.levels.get(
                    &self.track.target,
                    levels::Kind::Sense,
                    &sense.source,
                    &sense.entry,
                ));
            }
            self.candidates.insert(key.clone(), result);
        }
        Ok(&self.candidates[&key])
    }
}

fn korean_predicate_pos(sense: &Sense, class: KoreanPredicateClass) -> bool {
    sense.source == "krdict"
        && (WordGroup::Verb.matches_tags(sense)
            || (!matches!(class, KoreanPredicateClass::Verb)
                && WordGroup::Adjective.matches_tags(sense)))
}

fn korean_predicate_senses(senses: &[Sense], class: KoreanPredicateClass) -> Vec<Sense> {
    let class = if matches!(class, KoreanPredicateClass::PreferVerb)
        && senses
            .iter()
            .any(|sense| korean_predicate_pos(sense, KoreanPredicateClass::Verb))
    {
        KoreanPredicateClass::Verb
    } else {
        class
    };
    senses
        .iter()
        .filter(|sense| korean_predicate_pos(sense, class))
        .cloned()
        .collect()
}

fn encode_readings(readings: &[String]) -> Result<Option<String>> {
    if readings.is_empty() {
        return Ok(None);
    }
    let mut forms = Vec::with_capacity(readings.len() * 3);
    forms.extend_from_slice(readings);
    for reading in readings {
        let hira: String = reading
            .chars()
            .map(crate::articles::text::hiragana)
            .collect();
        let kata: String = hira
            .chars()
            .map(|character| {
                if ('\u{3041}'..='\u{3096}').contains(&character) {
                    char::from_u32(character as u32 + 0x60).unwrap_or(character)
                } else {
                    character
                }
            })
            .collect();
        if !forms.contains(&kata) {
            forms.push(kata);
        }
        if !forms.contains(&hira) {
            forms.push(hira);
        }
    }
    serde_json::to_string(&forms)
        .map(Some)
        .map_err(Failure::pack)
}

fn has_japanese_reading_index(db: &Connection, track: &Track) -> Result<bool> {
    if track.target != "ja" {
        return Ok(false);
    }
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(Failure::pack)?;
    Ok(version >= JAPANESE_READING_INDEX_VERSION)
}

pub(crate) fn linked_sense(db: &Connection, track: &Track, unit: &Unit) -> Result<Option<Sense>> {
    let Some(linked) = unit.gloss_senses.get(&track.reference) else {
        return Ok(None);
    };
    sense_at_unit(db, track, unit, &linked.source, &linked.entry)
}

pub(crate) fn sense_at_unit(
    db: &Connection,
    track: &Track,
    unit: &Unit,
    source: &str,
    entry: &str,
) -> Result<Option<Sense>> {
    let use_reading = has_japanese_reading_index(db, track)?;
    let surface_readings = if use_reading {
        if let Some(lexical) = &unit.japanese_lexical {
            std::slice::from_ref(&lexical.surface_reading)
        } else {
            unit.reading.as_slice()
        }
    } else {
        &[]
    };
    let mut exact = dictionary_entry_with_reading(
        db,
        track,
        source,
        entry,
        &unit.text,
        encode_readings(surface_readings)?,
    )?;
    if exact.is_none()
        && let Some(lexical) = &unit.japanese_lexical
        && lexical.lemma != unit.text
    {
        let reading = if use_reading {
            encode_readings(&lexical.lemma_readings)?
        } else {
            None
        };
        exact = dictionary_entry_with_reading(db, track, source, entry, &lexical.lemma, reading)?;
    }
    Ok(exact)
}

pub(crate) fn japanese_object_verb_sense(unit: &Unit, preceding: &[Unit]) -> Option<&'static str> {
    let verb = unit.japanese_lexical.as_ref()?;
    if verb.part_of_speech != "\u{52d5}\u{8a5e}" {
        return None;
    }
    let mut prefix = preceding
        .iter()
        .rev()
        .filter(|unit| !unit.text.trim().is_empty());
    let particle = prefix.next()?;
    if particle.text != "\u{3092}"
        || particle.japanese_lexical.as_ref()?.part_of_speech != "\u{52a9}\u{8a5e}"
    {
        return None;
    }
    let object = prefix.next()?.japanese_lexical.as_ref()?;
    if object.part_of_speech != "\u{540d}\u{8a5e}" {
        return None;
    }
    let has_reading = |expected| {
        verb.lemma_readings
            .iter()
            .any(|reading| reading == expected)
    };
    match (
        object.lemma.as_str(),
        object.surface_reading.as_str(),
        verb.lemma.as_str(),
    ) {
        (
            "\u{9375}" | "\u{304b}\u{304e}",
            "\u{304b}\u{304e}",
            "\u{304b}\u{3051}\u{308b}" | "\u{639b}\u{3051}\u{308b}",
        ) if has_reading("\u{304b}\u{3051}\u{308b}") => Some("1207610:10"),
        (
            "\u{9053}" | "\u{307f}\u{3061}",
            "\u{307f}\u{3061}",
            "\u{805e}\u{304f}" | "\u{304d}\u{304f}",
        ) if has_reading("\u{304d}\u{304f}") => Some("1591110:3"),
        _ => None,
    }
}

pub(crate) fn is_attested_object_verb_sense(sense: &Sense, entry: &str) -> bool {
    // These editions bind the cited sense IDs to the verified meanings.
    sense.entry == entry
        && sense.classifications.as_ref().is_some_and(|classes| {
            matches!(
                (sense.source.as_str(), classes.edition.as_str()),
                ("jmdict", "JMdict 2026-11-30") | ("tomoshi", "Export 2026-11-15")
            ) && classes.has_part_of_speech("verb")
        })
}

fn matching_parts(senses: &[Sense], parts: &[&str], preferred_entry: Option<&str>) -> Vec<Sense> {
    let mut matches = Vec::new();
    let mut unclassified = Vec::new();
    for sense in senses {
        if parts.is_empty() {
            matches.push(sense);
            continue;
        }
        let tags = sense
            .classifications
            .iter()
            .flat_map(|group| &group.tags)
            .filter(|tag| matches!(tag.axis, ClassificationAxis::PartOfSpeech));
        if tags.clone().count() == 0 {
            unclassified.push(sense);
        } else if tags
            .into_iter()
            .any(|tag| parts.contains(&tag.value.as_str()))
        {
            matches.push(sense);
        }
    }
    let preferred = preferred_entry.and_then(|entry| {
        matches
            .iter()
            .copied()
            .find(|sense| is_attested_object_verb_sense(sense, entry))
    });
    let regular = matches.into_iter().chain(unclassified).take(6);
    preferred
        .into_iter()
        .chain(regular.filter(|sense| {
            preferred.is_none_or(|preferred| {
                sense.source != preferred.source || sense.entry != preferred.entry
            })
        }))
        .cloned()
        .collect()
}

impl WordGroup {
    const TAG_GROUPS: [Self; 5] = [
        Self::Noun,
        Self::Verb,
        Self::Adjective,
        Self::VerbalNoun,
        Self::PlaceName,
    ];

    pub(crate) fn matches_tags(self, sense: &Sense) -> bool {
        sense
            .classifications
            .as_ref()
            .is_some_and(|classification| self.matches_classifications(&classification.tags))
    }

    fn matches_classifications(self, tags: &[Classification]) -> bool {
        use ClassificationAxis::{Entity, PartOfSpeech};
        let (axis, value) = match self {
            Self::Noun => (PartOfSpeech, "noun"),
            Self::Verb => (PartOfSpeech, "verb"),
            Self::Adjective => (PartOfSpeech, "adjective"),
            Self::VerbalNoun => (PartOfSpeech, "verbalNoun"),
            Self::PlaceName => (Entity, "placeName"),
            Self::Demonstrative | Self::LocationExpression => return false,
        };
        tags.iter()
            .any(|tag| tag.axis == axis && tag.value == value)
    }
}

pub(crate) fn available_word_groups(db: &Connection, track: &Track) -> Result<Vec<WordGroup>> {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(Failure::pack)?;
    let mut groups = Vec::new();
    if version >= 2 {
        let query = if version >= 12 {
            "SELECT tags.tags FROM track_classifications AS t
             JOIN classification_groups AS tags ON tags.id = t.group_id
             WHERE t.target = ?1 AND t.reference = ?2 AND tags.tags IS NOT NULL"
        } else {
            "SELECT tags.tags FROM (
                 SELECT DISTINCT metadata.group_id FROM senses AS s
                 CROSS JOIN sense_classifications AS metadata ON metadata.source = s.source AND metadata.entry = s.entry
                 CROSS JOIN classification_editions AS provenance ON provenance.source = s.source
                 WHERE s.target = ?1 AND s.reference = ?2
             ) AS t JOIN classification_groups AS tags ON tags.id = t.group_id
             WHERE tags.tags IS NOT NULL"
        };
        let mut statement = db.prepare(query).map_err(Failure::pack)?;
        let mut rows = statement
            .query(params![track.target, track.reference])
            .map_err(Failure::pack)?;
        let mut available = [false; WordGroup::TAG_GROUPS.len()];
        while let Some(row) = rows.next().map_err(Failure::pack)? {
            let data: String = row.get(0).map_err(Failure::pack)?;
            let tags: Vec<Classification> = serde_json::from_str(&data).map_err(Failure::pack)?;
            for (present, group) in available.iter_mut().zip(WordGroup::TAG_GROUPS) {
                *present |= group.matches_classifications(&tags);
            }
            if available.iter().all(|&present| present) {
                break;
            }
        }
        groups.extend(
            WordGroup::TAG_GROUPS
                .into_iter()
                .zip(available)
                .filter_map(|(group, present)| present.then_some(group)),
        );
    }
    let (demonstratives, locations) =
        crate::lexical_relations::available_location_groups(db, track)?;
    if demonstratives {
        groups.push(WordGroup::Demonstrative);
    }
    if locations {
        groups.push(WordGroup::LocationExpression);
    }
    Ok(groups)
}

pub(crate) fn reading_matches(unit: &Unit, sense: &Sense, language: &str) -> bool {
    unit.japanese_lexical.is_some()
        || language != "ja"
        || sense.reading.is_empty()
        || unit.reading.as_ref().is_none_or(|reading| {
            reading == &sense.reading
                || reading
                    .chars()
                    .map(crate::articles::text::hiragana)
                    .eq(sense.reading.chars().map(crate::articles::text::hiragana))
        })
}

#[cfg(test)]
mod classification_tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn word_groups_use_the_installed_track_and_identity() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE senses (target TEXT, reference TEXT, entry TEXT, source TEXT);
                 INSERT INTO senses VALUES
                    ('ja', 'en', '1577140:1', 'jmdict'),
                    ('ja', 'zh-CN', '1288810:1', 'tomoshi'),
                    ('en', 'zh-CN', 'book:1', 'ecdict'),
                    ('en', 'en', 'book:1', 'wordnet');
                 PRAGMA user_version = 1;",
        )
        .unwrap();
        let groups = |target: &str, reference: &str| {
            available_word_groups(
                &db,
                &Track {
                    id: format!("{target}-{reference}"),
                    target: target.into(),
                    reference: reference.into(),
                },
            )
            .unwrap()
        };
        assert!(groups("en", "zh-CN").is_empty());
        assert_eq!(groups("ja", "en"), [WordGroup::LocationExpression]);
        assert_eq!(
            groups("ja", "zh-CN"),
            [WordGroup::Demonstrative, WordGroup::LocationExpression]
        );

        db.execute_batch(
                "CREATE TABLE classification_editions (source TEXT PRIMARY KEY, edition TEXT);
                 CREATE TABLE classification_groups (id INTEGER PRIMARY KEY, tags TEXT);
                 CREATE TABLE sense_classifications (source TEXT, entry TEXT, group_id INTEGER);
                 INSERT INTO classification_editions VALUES ('ecdict', 'test edition'), ('wordnet', 'test edition');
                 INSERT INTO classification_groups VALUES
                    (1, '[{\"axis\":\"partOfSpeech\",\"value\":\"noun\",\"sourceTag\":\"n.\"}]'),
                    (2, '[{\"axis\":\"entity\",\"value\":\"placeName\",\"sourceTag\":\"place\"}]');
                 INSERT INTO sense_classifications VALUES ('ecdict', 'book:1', 1), ('wordnet', 'book:1', 2);
                 PRAGMA user_version = 2;",
            )
            .unwrap();
        assert_eq!(groups("en", "zh-CN"), [WordGroup::Noun]);
        assert_eq!(groups("en", "en"), [WordGroup::PlaceName]);

        db.execute_batch(
            "CREATE TABLE track_classifications (target TEXT, reference TEXT, group_id INTEGER);
                 INSERT INTO track_classifications VALUES ('en', 'zh-CN', 1), ('en', 'en', 2);
                 PRAGMA user_version = 12;",
        )
        .unwrap();
        assert_eq!(groups("en", "zh-CN"), [WordGroup::Noun]);
        assert_eq!(groups("en", "en"), [WordGroup::PlaceName]);
    }

    #[test]
    fn ecdict_exam_tags_follow_the_source_headword() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE senses (
                target TEXT, reference TEXT, search TEXT, headword TEXT, reading TEXT,
                gloss TEXT, source TEXT, entry TEXT, rank INTEGER
             );
             INSERT INTO senses VALUES
               ('en', 'zh-CN', 'book', 'book', '', 'Noun', 'ecdict', 'book:1', 0),
               ('en', 'zh-CN', 'book', 'book', '', 'Verb', 'ecdict', 'book:2', 1),
               ('en', 'zh-CN', 'book', 'Book', '', 'Different row', 'ecdict', 'Book:1', 2),
               ('en', 'zh-CN', 'book', 'book', '', 'Other dictionary', 'custom', 'book:1', 3);
             CREATE TABLE classification_editions (source TEXT PRIMARY KEY, edition TEXT);
             INSERT INTO classification_editions VALUES ('ecdict', 'ECDICT test edition');
             CREATE TABLE classification_groups (id INTEGER PRIMARY KEY, tags TEXT, publisher_tags TEXT);
             CREATE TABLE sense_classifications (source TEXT, entry TEXT, group_id INTEGER);
             CREATE TABLE ecdict_exam_tags (headword TEXT PRIMARY KEY, tags TEXT);
             INSERT INTO ecdict_exam_tags VALUES ('book', '[\"gk\",\"ielts\"]');
             PRAGMA user_version = 5;",
        )
        .unwrap();
        let track = Track {
            id: "en-zh-CN".into(),
            target: "en".into(),
            reference: "zh-CN".into(),
        };
        let read = || dictionary(&mut prepare_lookup(&db).unwrap(), &track, "book").unwrap();
        assert!(
            read()
                .iter()
                .all(|sense| sense.level_assignments.is_empty())
        );
        db.pragma_update(None, "user_version", levels::ECDICT_EXAM_DICTIONARY_VERSION)
            .unwrap();
        let senses = read();
        let assignments = serde_json::to_value(&senses[0].level_assignments).unwrap();
        assert_eq!(assignments, json!(senses[1].level_assignments));
        assert_eq!(assignments[0]["levelId"], "gk");
        assert_eq!(assignments[1]["levelId"], "ielts");
        assert_eq!(assignments[1]["status"], "estimated");
        assert_eq!(assignments[1]["locator"], "tag=ielts (book)");
        assert_eq!(assignments[1]["edition"], "ECDICT test edition");
        assert!(
            senses[2..]
                .iter()
                .all(|sense| sense.level_assignments.is_empty())
        );
        let exact = dictionary_entry(&db, &track, "ecdict", "book:2", "Book")
            .unwrap()
            .unwrap();
        assert_eq!(assignments, json!(exact.level_assignments));
        let levels = levels::Index::default();
        let lookup = WordLookup::new(&db, &track, &levels, &[]).unwrap();
        let unit: Unit = serde_json::from_value(json!({
            "text": "Book", "gloss": {"zh-CN": "Editorial meaning"},
            "glossSenses": {"zh-CN": {"source": "ecdict", "entry": "book:1"}}
        }))
        .unwrap();
        assert_eq!(
            assignments,
            json!(lookup.editorial(&unit).unwrap().unwrap().level_assignments)
        );
    }

    #[test]
    fn classifications_belong_to_the_exact_dictionary_sense() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE senses (
                target TEXT, reference TEXT, search TEXT, headword TEXT, reading TEXT,
                gloss TEXT, source TEXT, entry TEXT, rank INTEGER
             );
             CREATE INDEX senses_lookup ON senses(target, reference, search, rank, entry);
             INSERT INTO senses VALUES
               ('ja', 'en', 'term', 'Term', '', 'First meaning', 'jmdict', '101:1', 0),
               ('ja', 'en', 'term', 'Term', '', 'Second meaning', 'jmdict', '101:2', 0),
               ('ja', 'zh-CN', 'term', 'Term', '', 'Localized meaning', 'tomoshi', '101:1', 0);
             PRAGMA user_version = 1;",
        )
        .unwrap();
        let mut track = Track {
            id: "ja-en".into(),
            target: "ja".into(),
            reference: "en".into(),
        };
        let mut query = prepare_lookup(&db).unwrap();
        let legacy = dictionary(&mut query, &track, "term").unwrap();
        assert_eq!(legacy.len(), 2);
        assert!(legacy.iter().all(|sense| sense.classifications.is_none()));
        drop(query);

        db.execute_batch(
            "CREATE TABLE classification_editions (source TEXT PRIMARY KEY, edition TEXT);
             CREATE TABLE classification_groups (id INTEGER PRIMARY KEY, tags TEXT);
             CREATE TABLE sense_classifications (source TEXT, entry TEXT, group_id INTEGER, PRIMARY KEY (source, entry));
             INSERT INTO classification_editions VALUES ('jmdict', 'fixture-1');
             INSERT INTO sense_classifications VALUES ('jmdict', '101:1', 1);
             PRAGMA user_version = 2;",
        ).unwrap();
        let tags = json!([
            {"axis": "partOfSpeech", "value": "noun", "sourceTag": "n"},
            {"axis": "partOfSpeech", "value": "verbalNoun", "sourceTag": "vs"},
            {"axis": "partOfSpeech", "value": "verb", "sourceTag": "vt"},
            {"axis": "entity", "value": "placeName", "sourceTag": "place"},
            {"axis": "lexical", "value": "foreignOrigin", "sourceTag": "lsource:ita"}
        ]);
        db.execute(
            "INSERT INTO classification_groups VALUES (1, ?1)",
            [tags.to_string()],
        )
        .unwrap();
        let mut query = prepare_lookup(&db).unwrap();
        let senses = dictionary(&mut query, &track, "term").unwrap();
        assert_eq!(senses[0].entry, legacy[0].entry);
        assert_eq!(senses[1].entry, legacy[1].entry);
        let first = serde_json::to_value(&senses[0]).unwrap();
        assert_eq!(
            first["classifications"],
            json!({"edition": "fixture-1", "tags": tags})
        );
        assert!(senses[1].classifications.is_none());
        let levels = levels::Index::default();
        let lookup = WordLookup::new(&db, &track, &levels, &[]).unwrap();
        let mut unit: Unit = serde_json::from_value(json!({
            "text": "term", "gloss": {"en": "Editorial meaning"},
            "glossSenses": {"en": {"source": "jmdict", "entry": "101:1"}}
        }))
        .unwrap();
        let editorial = lookup.editorial(&unit).unwrap().unwrap();
        for group in [
            WordGroup::Noun,
            WordGroup::Verb,
            WordGroup::VerbalNoun,
            WordGroup::PlaceName,
        ] {
            assert!(lookup.in_group(group, &unit, &senses[0]).unwrap());
            assert!(!lookup.in_group(group, &unit, &senses[1]).unwrap());
            assert!(lookup.in_group(group, &unit, &editorial).unwrap());
        }
        assert!(
            !lookup
                .in_group(WordGroup::Adjective, &unit, &editorial)
                .unwrap()
        );
        unit.gloss_senses.get_mut("en").unwrap().entry = "101:2".into();
        assert!(!lookup.in_group(WordGroup::Noun, &unit, &editorial).unwrap());
        drop(lookup);
        track.reference = "zh-CN".into();
        let localized = dictionary(&mut query, &track, "term").unwrap();
        assert_eq!(localized[0].entry, "101:1");
        assert!(localized[0].classifications.is_none());
    }

    #[test]
    fn publisher_grades_are_independent_of_pos_and_sense_rank() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE senses (
                target TEXT, reference TEXT, search TEXT, headword TEXT, reading TEXT,
                gloss TEXT, source TEXT, entry TEXT, rank INTEGER
             );
             CREATE TABLE classification_editions (source TEXT PRIMARY KEY, edition TEXT);
             CREATE TABLE classification_groups (id INTEGER PRIMARY KEY, tags TEXT, publisher_tags TEXT);
             CREATE TABLE sense_classifications (source TEXT, entry TEXT, group_id INTEGER, PRIMARY KEY (source, entry));
             INSERT INTO classification_editions VALUES ('krdict', 'KRDict 2026-11-19');
             INSERT INTO senses VALUES
               ('ko', 'en', 'term', 'Term', '', 'Auxiliary', 'krdict', '28764:1', 0),
               ('ko', 'en', 'term', 'Term', '', 'First verb sense', 'krdict', '27500:1', 1),
               ('ko', 'en', 'term', 'Term', '', 'Ungraded term', 'krdict', '600020:1', 2),
               ('ko', 'en', 'term', 'Term', '', 'Grade only', 'krdict', '64369:1', 3),
               ('ko', 'en', 'term', 'Term', '', 'Missing grade', 'krdict', '64369:2', 4);
             INSERT INTO sense_classifications VALUES
               ('krdict', '28764:1', 1), ('krdict', '27500:1', 2),
               ('krdict', '600020:1', 3), ('krdict', '64369:1', 4),
               ('krdict', '64369:2', 5);
             PRAGMA user_version = 4;",
        ).unwrap();
        let auxiliary = json!([{"axis":"partOfSpeech","value":"auxiliary","sourceTag":"\u{bcf4}\u{c870} \u{b3d9}\u{c0ac}"}]);
        let verb = json!([{"axis":"partOfSpeech","value":"verb","sourceTag":"\u{b3d9}\u{c0ac}"}]);
        let beginner =
            json!([{"axis":"publisherGrade","value":"beginner","sourceTag":"\u{cd08}\u{ae09}"}]);
        let intermediate = json!([{"axis":"publisherGrade","value":"intermediate","sourceTag":"\u{c911}\u{ae09}"}]);
        let ungraded =
            json!([{"axis":"publisherGrade","value":"ungraded","sourceTag":"\u{c5c6}\u{c74c}"}]);
        for (id, tags, publisher_tags) in [
            (1, Some(&auxiliary), Some(&intermediate)),
            (2, Some(&verb), Some(&beginner)),
            (3, Some(&verb), Some(&ungraded)),
            (4, None, Some(&intermediate)),
            (5, Some(&verb), None),
        ] {
            db.execute(
                "INSERT INTO classification_groups VALUES (?1, ?2, ?3)",
                params![
                    id,
                    tags.map(ToString::to_string),
                    publisher_tags.map(ToString::to_string)
                ],
            )
            .unwrap();
        }

        let track = Track {
            id: "ko-en".into(),
            target: "ko".into(),
            reference: "en".into(),
        };
        let mut query = prepare_lookup(&db).unwrap();
        let senses = serde_json::to_value(dictionary(&mut query, &track, "term").unwrap()).unwrap();
        let ids: Vec<_> = senses
            .as_array()
            .unwrap()
            .iter()
            .map(|sense| sense["entry"].as_str().unwrap())
            .collect();
        assert_eq!(
            ids,
            ["28764:1", "27500:1", "600020:1", "64369:1", "64369:2"]
        );
        for (i, tags) in [
            json!([auxiliary[0], intermediate[0]]),
            json!([verb[0], beginner[0]]),
            json!([verb[0], ungraded[0]]),
            intermediate,
            verb,
        ]
        .into_iter()
        .enumerate()
        {
            assert_eq!(
                senses[i]["classifications"],
                json!({"edition":"KRDict 2026-11-19", "tags":tags})
            );
        }
    }
}

pub(crate) fn sense_id(
    pack: &str,
    lesson: &crate::pack::LessonView<'_>,
    unit: &Unit,
    sense: &Sense,
) -> Result<String> {
    let identity = if sense.source == "editorial" {
        serde_json::to_vec(&(
            "editorial",
            pack,
            lesson.id.as_ref(),
            lesson.revision.to_string(),
            unit.text.to_lowercase(),
            &sense.reading,
            &unit.gloss,
        ))
    } else {
        serde_json::to_vec(&(&sense.source, &sense.entry))
    }
    .map_err(Failure::pack)?;
    Ok(format!("{:x}", Sha256::digest(identity)))
}

pub(crate) fn word_observation_id(
    scope: &str,
    lesson: &crate::pack::LessonView<'_>,
    token: &Unit,
) -> Result<String> {
    let identity = serde_json::to_vec(&(
        "word-observation",
        scope,
        lesson.work_id.unwrap_or(lesson.id.as_ref()),
        lesson.revision,
        &token.text,
        &token.reading,
    ))
    .map_err(Failure::pack)?;
    Ok(format!("{:x}", Sha256::digest(identity)))
}

impl Application {
    pub(crate) fn review_vocabulary(&self, selection: &Selection) -> Result<Vec<Word>> {
        let (track, found) = self.find(selection)?;
        self.validate_saved_references(
            &*self.storage()?,
            &track.target,
            std::slice::from_ref(&track.reference),
        )?;
        let lesson = found.view();
        let mut words = self.project_words(
            track,
            &lesson,
            0,
            lesson.sentences.len(),
            WordProjection {
                unresolved_scope: Some(found.checkpoint_scope(self.pack.identity().0)),
                ..WordProjection::default()
            },
        )?;
        let unfamiliar = self.unfamiliar_words(&track.target)?;
        for word in &mut words {
            word.unfamiliar = unfamiliar.contains(&word.id);
        }
        Ok(words)
    }

    pub(crate) fn project_words(
        &self,
        track: &Track,
        lesson: &crate::pack::LessonView<'_>,
        start: usize,
        count: usize,
        projection: WordProjection<'_>,
    ) -> Result<Vec<Word>> {
        let WordProjection {
            group,
            level,
            unresolved_scope,
        } = projection;
        let allow_unresolved = unresolved_scope.filter(|_| group.is_none() && level.is_none());
        let dictionary_db = self.pack.dictionary_for(&track.target)?;
        let mut lookup = WordLookup::new(
            &dictionary_db,
            track,
            self.pack.levels(),
            self.pack.grammar_catalogs(),
        )?;
        let mut offsets = HashMap::new();
        let mut words: Vec<Word> = Vec::new();
        for (sentence, line) in lesson.sentences.iter().enumerate().skip(start).take(count) {
            let korean_predicates = lookup.korean_predicates(line)?;
            for (unit, token) in line.units.iter().enumerate() {
                if !token.text.chars().any(char::is_alphabetic) {
                    continue;
                }
                let curated = lookup.editorial(token)?;
                let candidates = if let Some(ref sense) = curated {
                    std::slice::from_ref(sense)
                } else {
                    &lookup.senses(token, korean_predicates.get(&unit), &line.units[..unit])?
                };
                let matches = candidates.iter().filter(|sense| {
                    curated.is_some() || reading_matches(token, sense, &track.target)
                });
                let compatible = matches.clone().take(2).count();
                let unresolved = allow_unresolved.filter(|_| compatible == 0).map(|scope| {
                    (
                        scope,
                        Sense {
                            headword: token.text.clone(),
                            reading: token.reading.clone().unwrap_or_default(),
                            gloss: String::new(),
                            source: String::new(),
                            entry: String::new(),
                            locator: None,
                            classifications: None,
                            level_assignments: Vec::new(),
                        },
                    )
                });
                for sense in matches.chain(unresolved.as_ref().map(|(_, sense)| sense)) {
                    if level.is_some_and(|filter| !filter.matches(&sense.level_assignments)) {
                        continue;
                    }
                    if let Some(group) = group
                        && !lookup.in_group(group, token, sense)?
                    {
                        continue;
                    }
                    let id = match &unresolved {
                        Some((scope, _)) => word_observation_id(scope, lesson, token)?,
                        None => sense_id(self.pack.identity().0, lesson, token, sense)?,
                    };
                    let index = *offsets.entry(id.clone()).or_insert_with(|| {
                        words.push(Word {
                            unfamiliar: false,
                            id,
                            sense: sense.clone(),
                            occurrences: Vec::new(),
                            unambiguous: HashSet::new(),
                        });
                        words.len() - 1
                    });
                    let occurrences = &mut words[index].occurrences;
                    if occurrences.last() != Some(&[sentence, unit]) {
                        occurrences.push([sentence, unit]);
                    }
                    if compatible == 1 {
                        words[index].unambiguous.insert([sentence, unit]);
                    }
                }
            }
        }
        Ok(words)
    }

    fn unfamiliar_words(&self, target: &str) -> Result<HashSet<String>> {
        let db = self.storage()?;
        let mut statement = db
            .prepare("SELECT id FROM unfamiliar_words WHERE target = ?1")
            .map_err(Failure::storage)?;
        statement
            .query_map([target], |row| row.get(0))
            .map_err(Failure::storage)?
            .collect::<std::result::Result<_, _>>()
            .map_err(Failure::storage)
    }

    pub(crate) fn set_review_unfamiliar(&self, request: Familiarity) -> Result<()> {
        let (track, _) = self.find(&request.selection)?;
        if request.id.len() != 64
            || !request
                .id
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(Failure::invalid("invalid word review ID"));
        }
        let query = if request.unfamiliar {
            "INSERT OR IGNORE INTO unfamiliar_words (target, id) VALUES (?1, ?2)"
        } else {
            "DELETE FROM unfamiliar_words WHERE target = ?1 AND id = ?2"
        };
        self.storage()?
            .execute(query, params![track.target, request.id])
            .map_err(Failure::storage)?;
        Ok(())
    }
}
