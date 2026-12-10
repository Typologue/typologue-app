use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::{Application, Failure, Result, pack::Track, review};

const MAX_LINKS: usize = 8;
const MAX_FORM_PAYLOAD: usize = 16_384;
const CMUDICT_DICTIONARY_VERSION: u32 = 8;
const WORDNET_DICTIONARY_VERSION: u32 = 10;
const MAX_PRONUNCIATIONS: usize = 4;
const IRODORI_GRAMMAR: &str = "https://www.irodori.jpf.go.jp/assets/data/Grammar_all.pdf";
const LOCATION_QUESTION_ENTRY: &str = "1577140:1";

struct DemonstrativeFamily {
    entry: &'static str,
    locator: &'static str,
    page: u8,
    members: [(&'static str, &'static str); 3],
}

const DEMONSTRATIVES: [DemonstrativeFamily; 3] = [
    DemonstrativeFamily {
        entry: "starter:8:4",
        locator: "Lesson 8, point 4 (L8-20)",
        page: 23,
        members: [
            ("1288810:1", "\u{3053}\u{3053}"),
            ("1006670:1", "\u{305d}\u{3053}"),
            ("1000320:1", "\u{3042}\u{305d}\u{3053}"),
        ],
    },
    DemonstrativeFamily {
        entry: "starter:16:1",
        locator: "Lesson 16, point 1 (L16-22)",
        page: 50,
        members: [
            ("1628530:1", "\u{3053}\u{308c}"),
            ("1006970:1", "\u{305d}\u{308c}"),
            ("1000580:1", "\u{3042}\u{308c}"),
        ],
    },
    DemonstrativeFamily {
        entry: "starter:16:2",
        locator: "Lesson 16, point 2 (L16-23)",
        page: 51,
        members: [
            ("1582920:1", "\u{3053}\u{306e}"),
            ("1006830:1", "\u{305d}\u{306e}"),
            ("1000420:1", "\u{3042}\u{306e}"),
        ],
    },
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
    track_id: String,
    sense: SenseRef,
    surface: Option<String>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SenseRef {
    source: String,
    entry: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Neighborhood {
    track_id: String,
    reference_language: String,
    sense: SenseRef,
    links: Vec<Link>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pronunciations: Vec<Pronunciation>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    english_definitions: Vec<EnglishDefinition>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EnglishDefinition {
    #[serde(flatten)]
    sense: RelatedSense,
    part_of_speech: String,
    evidence: Evidence,
}

#[derive(Serialize)]
struct Pronunciation {
    phones: String,
    evidence: Evidence,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Kind {
    AlternateForm,
    Inflection,
    Synonym,
    NearSynonym,
    Antonym,
    Derivation,
    DemonstrativeContrast,
    CrossReference,
    HonorificForm,
    LowerRegisterForm,
    ShortenedForm,
    FullForm,
    SmallSoundVariant,
    LargeSoundVariant,
    SoftSoundVariant,
    StrongSoundVariant,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    form: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reading: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    related_sense: Option<RelatedSense>,
    evidence: Evidence,
}

#[derive(Serialize)]
struct RelatedSense {
    source: String,
    entry: String,
    headword: String,
    reading: String,
    gloss: String,
}

#[derive(Serialize)]
struct Evidence {
    source: String,
    edition: String,
    entry: String,
    field: String,
    locator: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Form {
    kind: Kind,
    form: String,
    reading: Option<String>,
    field: String,
    locator: String,
}

impl Application {
    pub(crate) fn lexical_relations(&self, request: Request) -> Result<Neighborhood> {
        let track = self.track(&request.track_id)?;
        let source = request.sense.source.as_str();
        let chinese_reference = track.target == "en" && track.reference == "zh-CN";
        let ecdict = chinese_reference && source == "ecdict";
        let wordnet = chinese_reference && matches!(source, "ecdict" | "wordnet" | "unresolved");
        let mut pronunciations = Vec::new();
        let mut english_definitions = Vec::new();
        let links = if wordnet
            || japanese_source(track, source)
            || (track.target == "ko" && source == "krdict")
        {
            let entry = &request.sense.entry;
            let surface = request.surface.as_deref();
            let valid_entry = match source {
                "wordnet" => wordnet_spelling(entry).is_some(),
                "unresolved" => entry.is_empty() && surface.is_some(),
                _ => valid_entry(entry, ecdict),
            };
            if !valid_entry
                || request
                    .surface
                    .as_ref()
                    .is_some_and(|surface| !crate::pack::bounded_dataset_text(surface, 512))
            {
                return Err(Failure::invalid("invalid lexical relation seed"));
            }
            let db = self.pack.dictionary_for(&track.target)?;
            if ecdict && let Some(source) = self.pack.sources().get("cmudict") {
                pronunciations =
                    cmudict_pronunciations(&db, track, &request.sense, surface, &source.url)?;
            }
            let mut relations = if matches!(source, "wordnet" | "unresolved") {
                Vec::new()
            } else {
                links(&db, track, &request.sense, surface)?
            };
            if wordnet
                && let Some(source_info) = self.pack.sources().get("wordnet")
                && let Some(edition) = wordnet_edition(&db)?
            {
                let seed = &request.sense;
                if source == "wordnet" {
                    relations =
                        wordnet_links(&db, track, seed, surface, &edition, &source_info.url)?;
                } else {
                    let spelling = if ecdict {
                        ecdict_sense(&db, track, seed, surface)?.map(|sense| sense.headword)
                    } else {
                        surface.map(str::to_owned)
                    };
                    if let Some(spelling) = spelling {
                        english_definitions =
                            wordnet_definitions(&db, &spelling, &edition, &source_info.url)?;
                    }
                }
            }
            relations
        } else {
            Vec::new()
        };
        Ok(Neighborhood {
            track_id: track.id.clone(),
            reference_language: review::dictionary_reference(track, source).into(),
            sense: request.sense,
            links,
            pronunciations,
            english_definitions,
        })
    }
}

fn ecdict_sense(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
) -> Result<Option<crate::Sense>> {
    let Some((spelling, _)) = seed.entry.rsplit_once(':') else {
        return Ok(None);
    };
    review::dictionary_entry(
        db,
        track,
        &seed.source,
        &seed.entry,
        surface.unwrap_or(spelling),
    )
}

fn cmudict_pronunciations(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
    url: &str,
) -> Result<Vec<Pronunciation>> {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(Failure::pack)?;
    if version < CMUDICT_DICTIONARY_VERSION {
        return Ok(Vec::new());
    }
    let Some(sense) = ecdict_sense(db, track, seed, surface)? else {
        return Ok(Vec::new());
    };
    let mut statement = db
        .prepare(
            "SELECT p.phones, p.source_entry, p.line, provenance.edition
         FROM cmudict_pronunciations AS p
         LEFT JOIN classification_editions AS provenance ON provenance.source = 'cmudict'
         WHERE p.headword = ?1 ORDER BY p.line LIMIT ?2",
        )
        .map_err(Failure::pack)?;
    let rows = statement
        .query_map(
            params![
                surface.unwrap_or(&sense.headword).to_lowercase(),
                MAX_PRONUNCIATIONS
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, u32>(2)?,
                    row.get::<_, String>(3)?,
                ))
            },
        )
        .map_err(Failure::pack)?;
    let mut pronunciations = Vec::new();
    for row in rows {
        let (phones, entry, line, edition) = row.map_err(Failure::pack)?;
        if !crate::pack::bounded_dataset_text(&entry, 512)
            || !crate::pack::bounded_dataset_text(&edition, 160)
            || line == 0
            || phones.is_empty()
            || phones.len() > 256
            || !phones.split(' ').all(|phone| {
                let base = phone.trim_end_matches(['0', '1', '2']);
                (1..=2).contains(&base.len())
                    && base.bytes().all(|byte| byte.is_ascii_uppercase())
                    && phone.len() - base.len() <= 1
            })
        {
            return Err(Failure::pack("invalid CMUdict pronunciation record"));
        }
        pronunciations.push(Pronunciation {
            phones,
            evidence: Evidence {
                source: "cmudict".into(),
                edition,
                entry,
                field: "pronunciation".into(),
                locator: format!("cmudict.dict:{line}"),
                url: Some(url.into()),
            },
        });
    }
    Ok(pronunciations)
}

fn wordnet_edition(db: &Connection) -> Result<Option<String>> {
    let version: u32 = db
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .map_err(Failure::pack)?;
    if version < WORDNET_DICTIONARY_VERSION {
        return Ok(None);
    }
    db.query_row(
        "SELECT edition FROM classification_editions WHERE source = 'wordnet'",
        [],
        |row| row.get(0),
    )
    .optional()
    .map_err(Failure::pack)
}

fn wordnet_spelling(entry: &str) -> Option<String> {
    if !crate::pack::bounded_dataset_text(entry, 128)
        || entry.bytes().any(|byte| byte.is_ascii_whitespace())
    {
        return None;
    }
    let (lemma, sense) = entry.rsplit_once('%')?;
    let (category, suffix) = sense.split_once(':')?;
    (!lemma.is_empty()
        && matches!(category, "1" | "2" | "3" | "4" | "5")
        && suffix.matches(':').count() == 3)
        .then(|| lemma.replace('_', " "))
}

fn wordnet_sense(row: &rusqlite::Row<'_>) -> rusqlite::Result<RelatedSense> {
    Ok(RelatedSense {
        source: "wordnet".into(),
        entry: row.get(0)?,
        headword: row.get(1)?,
        reading: String::new(),
        gloss: row.get(2)?,
    })
}

fn wordnet_definitions(
    db: &Connection,
    spelling: &str,
    edition: &str,
    url: &str,
) -> Result<Vec<EnglishDefinition>> {
    // Drive the lookups from the requested spellings before joining the classification index.
    let mut statement = db.prepare(
        "WITH spellings(lemma, pos) AS (
            SELECT ?1, NULL UNION ALL
            SELECT lemma, part FROM wordnet_aliases WHERE surface = ?1
         )
         SELECT DISTINCT sense.entry, sense.headword, sense.gloss, json_extract(tags.tags, '$[0].value') AS pos
         FROM spellings CROSS JOIN senses AS sense ON sense.search = spellings.lemma
         CROSS JOIN sense_classifications AS metadata USING (source, entry)
         CROSS JOIN classification_groups AS tags ON tags.id = metadata.group_id
         WHERE sense.target = 'en' AND sense.reference = 'en' AND sense.source = 'wordnet'
           AND (spellings.pos IS NULL OR spellings.pos = json_extract(tags.tags, '$[0].value'))
         ORDER BY sense.rank, sense.entry LIMIT ?2",
    ).map_err(Failure::pack)?;
    let rows = statement
        .query_map(params![spelling.to_lowercase(), MAX_LINKS], |row| {
            let sense = wordnet_sense(row)?;
            let evidence = Evidence {
                source: sense.source.clone(),
                edition: edition.into(),
                entry: sense.entry.clone(),
                field: "sense".into(),
                locator: format!("index.sense {}", sense.entry),
                url: Some(url.into()),
            };
            Ok(EnglishDefinition {
                sense,
                part_of_speech: row.get(3)?,
                evidence,
            })
        })
        .map_err(Failure::pack)?;
    rows.collect::<rusqlite::Result<_>>().map_err(Failure::pack)
}

fn wordnet_links(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
    edition: &str,
    url: &str,
) -> Result<Vec<Link>> {
    let Some(spelling) = wordnet_spelling(&seed.entry) else {
        return Ok(Vec::new());
    };
    if review::dictionary_entry(
        db,
        track,
        &seed.source,
        &seed.entry,
        surface.unwrap_or(&spelling),
    )?
    .is_none()
    {
        return Ok(Vec::new());
    }
    let mut statement = db
        .prepare(
            "SELECT sense.entry, sense.headword, sense.gloss, edge.kind, edge.locator
         FROM wordnet_links AS edge JOIN senses AS sense
           ON sense.entry = edge.target_entry AND sense.search = lower(edge.surface)
         WHERE edge.entry = ?1 AND sense.target = 'en' AND sense.reference = 'en'
           AND sense.source = 'wordnet' AND sense.headword = edge.surface
         ORDER BY CASE edge.kind WHEN 'antonym' THEN 0 WHEN 'synonym' THEN 1 ELSE 2 END,
                  edge.ordinal LIMIT ?2",
        )
        .map_err(Failure::pack)?;
    let rows = statement
        .query_map(params![seed.entry, MAX_LINKS], |row| {
            Ok((
                wordnet_sense(row)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })
        .map_err(Failure::pack)?;
    rows.map(|row| {
        let (sense, field, locator) = row.map_err(Failure::pack)?;
        let kind = match field.as_str() {
            "synonym" => Kind::Synonym,
            "antonym" => Kind::Antonym,
            "derivation" => Kind::Derivation,
            _ => return Err(Failure::pack("invalid WordNet relation kind")),
        };
        Ok(Link {
            kind,
            form: None,
            reading: None,
            related_sense: Some(sense),
            evidence: Evidence {
                source: seed.source.clone(),
                edition: edition.into(),
                entry: seed.entry.clone(),
                field,
                locator,
                url: Some(url.into()),
            },
        })
    })
    .collect()
}

fn japanese_source(track: &Track, source: &str) -> bool {
    track.target == "ja"
        && matches!(
            (track.reference.as_str(), source),
            ("en", "jmdict") | ("zh-CN", "tomoshi")
        )
}

fn demonstrative_family(
    source: &str,
    entry: &str,
) -> Option<(&'static DemonstrativeFamily, &'static str)> {
    if !matches!(source, "jmdict" | "tomoshi") {
        return None;
    }
    DEMONSTRATIVES.iter().find_map(|family| {
        family
            .members
            .iter()
            .find(|(member, _)| *member == entry)
            .map(|(_, surface)| (family, *surface))
    })
}

pub(crate) fn is_demonstrative(source: &str, entry: &str) -> bool {
    demonstrative_family(source, entry).is_some()
}

pub(crate) fn is_location_expression(source: &str, entry: &str) -> bool {
    // Irodori Starter lesson 8, point 4 also identifies the location question word.
    matches!(source, "jmdict" | "tomoshi")
        && (entry == LOCATION_QUESTION_ENTRY
            || DEMONSTRATIVES[0]
                .members
                .iter()
                .any(|(member, _)| *member == entry))
}

pub(crate) fn available_location_groups(db: &Connection, track: &Track) -> Result<(bool, bool)> {
    if track.target != "ja" {
        return Ok((false, false));
    }
    let entries: Vec<_> = DEMONSTRATIVES
        .iter()
        .flat_map(|family| family.members.iter().map(|member| member.0))
        .chain([LOCATION_QUESTION_ENTRY])
        .collect();
    let entries = serde_json::to_string(&entries).map_err(Failure::pack)?;
    let mut query = db
        .prepare(
            "SELECT DISTINCT source, entry FROM senses WHERE target = 'ja' AND reference = ?1
               AND entry IN (SELECT value FROM json_each(?2)) AND source IN ('jmdict', 'tomoshi')",
        )
        .map_err(Failure::pack)?;
    let mut rows = query
        .query(params![track.reference, entries])
        .map_err(Failure::pack)?;
    let mut has_location = false;
    let mut has_demonstrative = false;
    while let Some(row) = rows.next().map_err(Failure::pack)? {
        let source: String = row.get(0).map_err(Failure::pack)?;
        let entry: String = row.get(1).map_err(Failure::pack)?;
        has_demonstrative |= is_demonstrative(&source, &entry);
        has_location |= is_location_expression(&source, &entry);
        if has_demonstrative && has_location {
            break;
        }
    }
    Ok((has_demonstrative, has_location))
}

fn valid_entry(entry: &str, english: bool) -> bool {
    let ordinal = |part: &str| {
        !part.is_empty() && part.len() <= 12 && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    entry.rsplit_once(':').is_some_and(|(word, sense)| {
        ordinal(sense)
            && if english {
                !word.trim().is_empty() && word.len() <= 512 && !word.chars().any(char::is_control)
            } else {
                ordinal(word)
            }
    })
}

fn links(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
) -> Result<Vec<Link>> {
    let mut links = demonstrative_links(db, track, seed, surface)?;
    if seed.source == "tomoshi" {
        return Ok(links);
    }
    let version = db
        .pragma_query_value(None, "user_version", |row| row.get::<_, u32>(0))
        .map_err(Failure::pack)?;
    if version < 3 {
        return Ok(links);
    }
    let edition: Option<String> = db
        .query_row(
            "SELECT edition FROM classification_editions WHERE source = ?1",
            [&seed.source],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::pack)?;
    let Some(edition) = edition else {
        return Ok(links);
    };
    let form_data: Option<String> = db
        .query_row(
            "SELECT data.forms FROM lexical_forms AS relation
         JOIN lexical_form_sets AS data ON data.id = relation.form_set
         WHERE relation.source = ?1 AND relation.entry = ?2 AND length(CAST(data.forms AS BLOB)) <= ?3",
            params![seed.source, seed.entry, MAX_FORM_PAYLOAD],
            |row| row.get(0),
        )
        .optional()
        .map_err(Failure::pack)?;
    let forms: Vec<Form> = form_data
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(Failure::pack)?
        .unwrap_or_default();

    let evidence = |field: String, locator: String| Evidence {
        source: seed.source.clone(),
        edition: edition.clone(),
        entry: seed.entry.clone(),
        field,
        locator,
        url: None,
    };
    let korean = seed.source == "krdict";
    let excluded = if korean {
        let headword: Option<String> = db.query_row(
            "SELECT headword FROM senses WHERE source = 'krdict' AND entry = ?1 AND reference = ?2
             AND (?3 IS NULL OR search = ?3) ORDER BY rank, search LIMIT 1",
            params![seed.entry, track.reference, surface.map(str::to_lowercase)], |row| row.get(0),
        ).optional().map_err(Failure::pack)?;
        let Some(headword) = headword else {
            return Ok(links);
        };
        let mut statement = db.prepare(
            "SELECT edge.kind, edge.ordinal, sense.entry, sense.headword, sense.reading, sense.gloss
             FROM krdict_relations AS edge JOIN senses AS sense ON sense.rowid = (
                 SELECT rowid FROM senses WHERE source = 'krdict' AND entry = edge.target_entry AND reference = ?2
                 ORDER BY rank, search LIMIT 1
             ) WHERE edge.entry = ?1 ORDER BY edge.ordinal LIMIT ?3",
        ).map_err(Failure::pack)?;
        let related = statement
            .query_map(params![seed.entry, track.reference, MAX_LINKS], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    RelatedSense {
                        source: "krdict".into(),
                        entry: row.get(2)?,
                        headword: row.get(3)?,
                        reading: row.get(4)?,
                        gloss: row.get(5)?,
                    },
                ))
            })
            .map_err(Failure::pack)?;
        for row in related {
            let (kind, ordinal, sense) = row.map_err(Failure::pack)?;
            let kind = match kind.as_str() {
                "nearSynonym" => Kind::NearSynonym,
                "antonym" => Kind::Antonym,
                _ => return Err(Failure::pack("invalid sourced lexical relation kind")),
            };
            links.push(Link {
                kind,
                form: None,
                reading: None,
                related_sense: Some(sense),
                evidence: evidence("SenseRelation".into(), format!("SenseRelation[{ordinal}]")),
            });
        }
        surface.map(str::to_owned).or(Some(headword))
    } else {
        surface
            .map(str::to_owned)
            .or_else(|| forms.first().map(|form| form.form.clone()))
    };
    let same_form = |form: &str, surface: &str| {
        form == surface
            || (seed.source == "ecdict" && form.to_lowercase() == surface.to_lowercase())
    };
    let matches_forms = korean
        || surface.is_none_or(|surface| forms.iter().any(|form| same_form(&form.form, surface)));
    let visible_forms = forms.iter().filter(|form| {
        matches_forms
            && excluded
                .as_deref()
                .is_none_or(|surface| !same_form(&form.form, surface))
    });
    if version >= 5 {
        let form_slots = visible_forms.clone().take(2).count();
        let relation_slots = MAX_LINKS.saturating_sub(links.len() + form_slots);
        links.extend(extended_links(
            db,
            track,
            seed,
            surface,
            &edition,
            relation_slots,
        )?);
    }
    let remaining = MAX_LINKS - links.len();
    links.extend(visible_forms.take(remaining).map(|form| {
        Link {
            kind: form.kind,
            form: Some(form.form.clone()),
            reading: form
                .reading
                .as_ref()
                .filter(|reading| !reading.is_empty())
                .cloned(),
            related_sense: None,
            evidence: evidence(form.field.clone(), form.locator.clone()),
        }
    }));
    Ok(links)
}

fn extended_links(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
    edition: &str,
    limit: usize,
) -> Result<Vec<Link>> {
    if limit == 0 {
        return Ok(Vec::new());
    }
    // Use the source literals so SQLite can use the dictionary's partial indexes.
    let source = match seed.source.as_str() {
        "jmdict" => "'jmdict'",
        "krdict" => "'krdict'",
        _ => return Ok(Vec::new()),
    };
    let mut statement = db
        .prepare(&format!(
            "SELECT edge.kind, edge.ordinal, sense.entry, sense.headword,
                coalesce(edge.reading, sense.reading), sense.gloss
         FROM lexical_sense_relations AS edge JOIN senses AS sense ON sense.rowid = (
             SELECT rowid FROM senses WHERE source = {source} AND entry = edge.target_entry
               AND reference = ?2 AND search = edge.search AND headword = edge.surface
             ORDER BY rank, rowid LIMIT 1
         )
         WHERE edge.source = {source} AND edge.entry = ?1 AND edge.target_entry <> edge.entry
           AND EXISTS (
               SELECT 1 FROM senses WHERE source = {source} AND entry = ?1 AND reference = ?2
                 AND (?3 IS NULL OR search = ?3)
           )
         ORDER BY CASE edge.kind WHEN 'antonym' THEN 0 ELSE 1 END, edge.ordinal LIMIT ?4"
        ))
        .map_err(Failure::pack)?;
    let rows = statement
        .query_map(
            params![
                seed.entry,
                track.reference,
                surface.map(str::to_lowercase),
                limit
            ],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u32>(1)?,
                    RelatedSense {
                        source: seed.source.clone(),
                        entry: row.get(2)?,
                        headword: row.get(3)?,
                        reading: row.get(4)?,
                        gloss: row.get(5)?,
                    },
                ))
            },
        )
        .map_err(Failure::pack)?;
    let mut links = Vec::new();
    for row in rows {
        let (kind, ordinal, sense) = row.map_err(Failure::pack)?;
        let (kind, field) = match (seed.source.as_str(), kind.as_str()) {
            ("jmdict", "crossReference") => (Kind::CrossReference, "xref"),
            ("jmdict", "antonym") => (Kind::Antonym, "ant"),
            ("krdict", kind) => {
                let kind = match kind {
                    "crossReference" => Kind::CrossReference,
                    "honorificForm" => Kind::HonorificForm,
                    "lowerRegisterForm" => Kind::LowerRegisterForm,
                    "shortenedForm" => Kind::ShortenedForm,
                    "fullForm" => Kind::FullForm,
                    "smallSoundVariant" => Kind::SmallSoundVariant,
                    "largeSoundVariant" => Kind::LargeSoundVariant,
                    "softSoundVariant" => Kind::SoftSoundVariant,
                    "strongSoundVariant" => Kind::StrongSoundVariant,
                    _ => return Err(Failure::pack("invalid sourced lexical relation kind")),
                };
                (kind, "SenseRelation")
            }
            _ => return Err(Failure::pack("invalid sourced lexical relation kind")),
        };
        links.push(Link {
            kind,
            form: None,
            reading: None,
            related_sense: Some(sense),
            evidence: Evidence {
                source: seed.source.clone(),
                edition: edition.to_owned(),
                entry: seed.entry.clone(),
                field: field.into(),
                locator: format!("{field}[{ordinal}]"),
                url: None,
            },
        });
    }
    Ok(links)
}

fn demonstrative_links(
    db: &Connection,
    track: &Track,
    seed: &SenseRef,
    surface: Option<&str>,
) -> Result<Vec<Link>> {
    let mut links = Vec::new();
    let Some((family, default_surface)) = demonstrative_family(&seed.source, &seed.entry) else {
        return Ok(links);
    };
    if !japanese_source(track, &seed.source)
        || review::dictionary_entry(
            db,
            track,
            &seed.source,
            &seed.entry,
            surface.unwrap_or(default_surface),
        )?
        .is_none()
    {
        return Ok(links);
    }
    for (entry, surface) in family.members {
        if entry == seed.entry {
            continue;
        }
        if let Some(sense) = review::dictionary_entry(db, track, &seed.source, entry, surface)? {
            links.push(Link {
                kind: Kind::DemonstrativeContrast,
                form: None,
                reading: None,
                related_sense: Some(RelatedSense {
                    source: sense.source,
                    entry: sense.entry,
                    headword: sense.headword,
                    reading: sense.reading,
                    gloss: sense.gloss,
                }),
                evidence: Evidence {
                    source: "irodori".into(),
                    edition: "Irodori Starter (A1), Grammar Notes".into(),
                    entry: family.entry.into(),
                    field: "grammarNote".into(),
                    locator: family.locator.into(),
                    url: Some(format!("{IRODORI_GRAMMAR}#page={}", family.page)),
                },
            });
        }
    }
    Ok(links)
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use serde_json::{Value, json};

    use super::*;

    #[test]
    fn location_expressions_use_the_exact_location_senses() {
        for source in ["jmdict", "tomoshi"] {
            assert!(is_location_expression(source, "1288810:1"));
            assert!(is_demonstrative(source, "1288810:1"));
            assert!(is_location_expression(source, "1577140:1"));
            assert!(!is_demonstrative(source, "1577140:1"));
            assert!(!is_location_expression(source, "1577140:2"));
            assert!(!is_location_expression(source, "1628530:1"));
        }
        assert!(!is_location_expression("other", "1288810:1"));
    }

    fn relations(
        db: &Connection,
        target: &str,
        reference: &str,
        source: &str,
        entry: &str,
        surface: &str,
    ) -> Value {
        let track = Track {
            id: format!("{target}-{reference}"),
            target: target.into(),
            reference: reference.into(),
        };
        let seed = SenseRef {
            source: source.into(),
            entry: entry.into(),
        };
        serde_json::to_value(links(db, &track, &seed, Some(surface)).unwrap()).unwrap()
    }

    #[test]
    fn legacy_dictionaries_return_empty_lexical_links() {
        let db = Connection::open_in_memory().unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
        assert_eq!(
            relations(
                &db,
                "ko",
                "en",
                "krdict",
                "31663:1",
                "\u{ac80}\u{c740}\u{c0c9}"
            ),
            json!([])
        );
    }

    #[test]
    fn extended_relations_require_the_exact_seed_and_installed_target_form() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA user_version = 5;
             CREATE TABLE senses (
                target TEXT, reference TEXT, search TEXT, headword TEXT, reading TEXT,
                gloss TEXT, source TEXT, entry TEXT, rank INTEGER
             );
             CREATE TABLE classification_editions (source TEXT, edition TEXT);
             CREATE TABLE lexical_forms (source TEXT, entry TEXT, form_set INTEGER);
             CREATE TABLE lexical_form_sets (id INTEGER, forms TEXT);
             CREATE TABLE lexical_sense_relations (
                source TEXT, entry TEXT, kind TEXT, ordinal INTEGER, target_entry TEXT, surface TEXT,
                search TEXT, reading TEXT
             );
             INSERT INTO classification_editions VALUES ('jmdict', 'Fixture 1');
             INSERT INTO senses VALUES
               ('ja','en','seed','Seed','a','first','jmdict','1:1',0),
               ('ja','en','seed','Seed','a','second','jmdict','1:2',0),
               ('ja','en','other','Other','b','first','jmdict','2:1',0),
               ('ja','en','exact','EXACT','b','different form','jmdict','2:1',0),
               ('ja','en','exact','Exact','b','second','jmdict','2:1',1),
               ('ja','en','exact','Exact','b','third','jmdict','2:2',0);
             INSERT INTO lexical_sense_relations VALUES
               ('jmdict','1:1','crossReference',2,'2:1','Exact','exact','c'),
               ('jmdict','1:1','antonym',1,'2:1','Uninstalled','uninstalled',NULL),
               ('jmdict','1:1','crossReference',3,'1:1','Seed','seed',NULL),
               ('krdict','1:2','crossReference',1,'2:1','Exact','exact',NULL);",
        )
        .unwrap();
        let exact = relations(&db, "ja", "en", "jmdict", "1:1", "Seed");
        assert_eq!(exact.as_array().unwrap().len(), 1);
        assert_eq!(exact[0]["kind"], "crossReference");
        assert_eq!(
            exact[0]["relatedSense"],
            json!({"source": "jmdict", "entry": "2:1", "headword": "Exact", "reading": "c", "gloss": "second"})
        );
        assert_eq!(
            exact[0]["evidence"],
            json!({"source": "jmdict", "edition": "Fixture 1", "entry": "1:1",
                   "field": "xref", "locator": "xref[2]"})
        );
        assert_eq!(
            relations(&db, "ja", "en", "jmdict", "1:2", "Seed"),
            json!([])
        );
        assert_eq!(
            relations(&db, "ja", "en", "jmdict", "1:1", "Other"),
            json!([])
        );
    }

    #[test]
    fn demonstrative_contrasts_use_exact_installed_senses_on_legacy_dictionaries() {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE senses (target, reference, search, headword, reading, gloss, source, entry, rank);
             CREATE TABLE sense_evidence (source, entry, locator);",
        )
        .unwrap();
        let insert = |reference: &str, source: &str, entry: &str, surface: &str, rank: u32| {
            db.execute(
                "INSERT INTO senses VALUES ('ja', ?1, ?2, ?2, ?2, ?3, ?4, ?5, ?6)",
                params![
                    reference,
                    surface,
                    format!("{source}-{entry}"),
                    source,
                    entry,
                    rank
                ],
            )
            .unwrap();
        };
        for (reference, source) in [("en", "jmdict"), ("zh-CN", "tomoshi")] {
            for family in &DEMONSTRATIVES {
                for (entry, surface) in family.members {
                    insert(reference, source, entry, surface, 9);
                }
            }
        }
        let [(here, here_form), (there, there_form), (over_there, _)] = DEMONSTRATIVES[0].members;
        for distractor in 1..=8 {
            insert("en", "jmdict", &format!("{distractor}:1"), there_form, 0);
        }
        db.execute(
            "INSERT INTO sense_evidence VALUES ('jmdict', ?1, 'sense[1]')",
            [there],
        )
        .unwrap();

        for (reference, source) in [("en", "jmdict"), ("zh-CN", "tomoshi")] {
            for family in &DEMONSTRATIVES {
                for (entry, surface) in family.members {
                    let report = relations(&db, "ja", reference, source, entry, surface);
                    let entries: Vec<_> = report
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|link| {
                            assert_eq!(link["kind"], "demonstrativeContrast");
                            assert_eq!(link["relatedSense"]["source"], source);
                            assert_eq!(link["evidence"]["entry"], family.entry);
                            assert_eq!(link["evidence"]["locator"], family.locator);
                            assert_eq!(
                                link["evidence"]["url"],
                                format!("{IRODORI_GRAMMAR}#page={}", family.page)
                            );
                            link["relatedSense"]["entry"].as_str().unwrap()
                        })
                        .collect();
                    let expected: Vec<_> = family
                        .members
                        .iter()
                        .filter_map(|(related, _)| (*related != entry).then_some(*related))
                        .collect();
                    assert_eq!(entries, expected);
                }
            }
        }
        let track = Track {
            id: "ja-en".into(),
            target: "ja".into(),
            reference: "en".into(),
        };
        let exact = review::dictionary_entry(&db, &track, "jmdict", there, there_form)
            .unwrap()
            .unwrap();
        assert_eq!(exact.entry, there);
        assert_eq!(exact.locator.as_deref(), Some("sense[1]"));
        assert_eq!(
            relations(&db, "ja", "en", "jmdict", here, there_form),
            json!([])
        );
        assert_eq!(
            relations(&db, "ja", "en", "jmdict", "1:1", there_form),
            json!([])
        );
        assert_eq!(
            relations(&db, "ja", "en", "tomoshi", here, here_form),
            json!([])
        );
        db.execute(
            "DELETE FROM senses WHERE source = 'jmdict' AND entry = ?1",
            [over_there],
        )
        .unwrap();
        let report = relations(&db, "ja", "en", "jmdict", here, here_form);
        assert_eq!(report.as_array().unwrap().len(), 1);
        assert_eq!(report[0]["relatedSense"]["entry"], there);
        assert_eq!(
            report[0]["evidence"],
            json!({
                "source": "irodori", "edition": "Irodori Starter (A1), Grammar Notes",
                "entry": "starter:8:4", "field": "grammarNote", "locator": "Lesson 8, point 4 (L8-20)",
                "url": "https://www.irodori.jpf.go.jp/assets/data/Grammar_all.pdf#page=23"
            })
        );
    }

    #[test]
    #[ignore = "requires a compiled revision-8 pack in TYPOLOGUE_LEXICAL_TEST_PACK"]
    fn pinned_lexical_relations_preserve_forms_homographs_and_provenance() {
        let pack =
            std::env::var_os("TYPOLOGUE_LEXICAL_TEST_PACK").expect("set the compiled pack path");
        let db = Connection::open_with_flags(
            Path::new(&pack).join("dictionary.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();

        let bear = relations(&db, "ja", "en", "jmdict", "1246850:1", "\u{718a}");
        let bear = bear.as_array().unwrap();
        let spellings: Vec<_> = bear
            .iter()
            .map(|link| link["form"].as_str().unwrap())
            .collect();
        assert_eq!(spellings, ["\u{304f}\u{307e}", "\u{30af}\u{30de}"]);
        assert_eq!(
            bear[1]["evidence"],
            json!({
                "source": "jmdict", "edition": "JMdict 2026-11-30", "entry": "1246850:1",
                "field": "kana", "locator": "kana[2]"
            })
        );
        let old_cat = relations(&db, "ja", "en", "jmdict", "2698030:1", "\u{732b}");
        assert_eq!(old_cat.as_array().unwrap().len(), 1);
        assert_eq!(old_cat[0]["form"], "\u{306d}\u{3053}\u{307e}");
        assert_eq!(
            relations(
                &db,
                "ja",
                "en",
                "jmdict",
                "1467640:1",
                "\u{306d}\u{3053}\u{307e}"
            ),
            json!([])
        );

        let black = "\u{ac80}\u{c740}\u{c0c9}";
        let english = relations(&db, "ko", "en", "krdict", "31663:1", black);
        let chinese = relations(&db, "ko", "zh-CN", "krdict", "31663:1", black);
        let position = |report: &Value, entry: &str| {
            report
                .as_array()
                .unwrap()
                .iter()
                .position(|link| link["relatedSense"]["entry"] == entry)
                .unwrap()
        };
        let synonym = position(&english, "15935:1");
        let antonym = position(&english, "62883:1");
        assert!(synonym < antonym);
        assert_eq!(english[synonym]["kind"], "nearSynonym");
        assert_eq!(english[antonym]["kind"], "antonym");
        assert!(
            english[antonym]["relatedSense"]["gloss"]
                .as_str()
                .unwrap()
                .starts_with("white")
        );
        assert_ne!(
            english[antonym]["relatedSense"]["gloss"],
            chinese[position(&chinese, "62883:1")]["relatedSense"]["gloss"]
        );
        assert_eq!(
            english[antonym]["evidence"],
            json!({
                "source": "krdict", "edition": "KRDict 2026-11-19", "entry": "31663:1",
                "field": "SenseRelation", "locator": "SenseRelation[5]"
            })
        );
        let nearby = "\u{ac00}\u{ae4c}\u{c774}";
        let noun = relations(&db, "ko", "en", "krdict", "62493:1", nearby);
        let adverb = relations(&db, "ko", "en", "krdict", "62494:1", nearby);
        assert_eq!(noun[0]["relatedSense"]["entry"], "93620:1");
        assert_eq!(adverb[0]["relatedSense"]["entry"], "54965:1");
        let verbs = relations(&db, "ko", "en", "krdict", "27500:1", "\u{ac00}\u{b2e4}");
        let inflection = verbs
            .as_array()
            .unwrap()
            .iter()
            .find(|link| link["form"] == "\u{ac11}\u{b2c8}\u{b2e4}")
            .unwrap();
        assert_eq!(inflection["kind"], "inflection");
        assert_eq!(inflection["reading"], "\u{ac10}\u{b2c8}\u{b2e4}");
        assert_eq!(inflection["evidence"]["locator"], "WordForm[5]");
    }

    #[test]
    #[ignore = "requires a compiled revision-15 pack in TYPOLOGUE_LEXICAL_TEST_PACK"]
    fn pinned_extended_lexical_relations_keep_exact_published_kinds() {
        let pack =
            std::env::var_os("TYPOLOGUE_LEXICAL_TEST_PACK").expect("set the compiled pack path");
        let db = Connection::open_with_flags(
            Path::new(&pack).join("dictionary.sqlite3"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
        )
        .unwrap();
        let examples = [
            (
                "ja",
                "en",
                "jmdict",
                "1000320:1",
                "\u{3042}\u{305d}\u{3053}",
                "crossReference",
                "1577140:1",
                "xref[1]",
            ),
            (
                "ja",
                "en",
                "jmdict",
                "1153930:1",
                "\u{5b89}\u{5168}",
                "antonym",
                "1218560:1",
                "ant[1]",
            ),
            (
                "ko",
                "zh-CN",
                "krdict",
                "60486:1",
                "\u{b098}\u{c774}",
                "honorificForm",
                "14018:1",
                "SenseRelation[2]",
            ),
            (
                "ko",
                "en",
                "krdict",
                "17189:1",
                "\u{c544}\u{b2c8}\u{c694}",
                "shortenedForm",
                "65978:1",
                "SenseRelation[1]",
            ),
        ];
        for (language, reference, source, entry, spelling, kind, target, locator) in examples {
            let links = relations(&db, language, reference, source, entry, spelling);
            let link = links
                .as_array()
                .unwrap()
                .iter()
                .find(|link| link["kind"] == kind && link["relatedSense"]["entry"] == target)
                .unwrap_or_else(|| panic!("missing {target} link in {links}"));
            assert_eq!(link["evidence"]["source"], source);
            assert_eq!(link["evidence"]["entry"], entry);
            assert_eq!(link["evidence"]["locator"], locator);
            assert_eq!(link["relatedSense"]["source"], source);
        }
        let straight = relations(&db, "ja", "en", "jmdict", "1430580:1", "\u{76f4}");
        let cited = straight
            .as_array()
            .unwrap()
            .iter()
            .find(|link| link["relatedSense"]["entry"] == "2267380:1")
            .unwrap();
        assert_eq!(cited["relatedSense"]["headword"], "\u{771f}\u{76f4}");
        assert_eq!(cited["relatedSense"]["reading"], "\u{307e}\u{306a}\u{304a}");
    }
}
