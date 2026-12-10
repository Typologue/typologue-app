use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::File,
    io::BufReader,
    path::Path,
    sync::OnceLock,
};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result,
    pack::{Localized, Source, bounded_dataset_text as bounded_text},
};

const MAX_CATALOGS: usize = 8;
const MAX_ECDICT_TAGS: usize = 8;
pub(crate) const MAX_ASSIGNMENTS: usize = MAX_CATALOGS + MAX_ECDICT_TAGS;
pub(crate) const ECDICT_EXAM_DICTIONARY_VERSION: u32 = 6;
pub(crate) const JLPT_EXAM_DICTIONARY_VERSION: u32 = 7;
const MAX_JLPT_LEVELS: usize = 5;
const MAX_BYTES: u64 = 1024 * 1024;
const MAX_LEVELS: usize = 32;
const MAX_ENTRIES: usize = 4096;
const MAX_TARGETS: usize = 8;

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
enum Scheme {
    Curriculum,
    Exam,
}

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
enum Status {
    Mapped,
    Estimated,
    Uncertain,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Filter {
    source: String,
    revision: u32,
    level_id: String,
    status: Status,
}

impl Filter {
    pub(crate) fn valid(&self) -> bool {
        self.revision != 0 && slug(&self.source) && slug(&self.level_id)
    }

    pub(crate) fn matches(&self, assignments: &[Assignment]) -> bool {
        assignments.iter().any(|assignment| {
            assignment.source == self.source
                && assignment.revision == self.revision
                && assignment.level_id == self.level_id
                && assignment.status == self.status
        })
    }

    pub(crate) fn bindings(&self) -> (&str, u32, &str, &str) {
        let status = match self.status {
            Status::Mapped => "mapped",
            Status::Estimated => "estimated",
            Status::Uncertain => "uncertain",
        };
        (&self.source, self.revision, &self.level_id, status)
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Assignment {
    scheme: Scheme,
    status: Status,
    source: String,
    source_name: String,
    edition: String,
    revision: u32,
    entry_id: String,
    level_id: String,
    label: Localized,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    unit: Option<Localized>,
    locator: String,
}

impl Assignment {
    pub(crate) fn valid(&self) -> bool {
        slug(&self.source)
            && bounded_text(&self.source_name, 256)
            && bounded_text(&self.edition, 160)
            && self.revision != 0
            && slug(&self.entry_id)
            && slug(&self.level_id)
            && localized(&self.label)
            && self.unit.as_ref().is_none_or(localized)
            && bounded_text(&self.locator, 256)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EcdictExams {
    source_name: String,
    revision: u32,
    levels: BTreeMap<String, Localized>,
}

fn ecdict_assignment(edition: &str, tag: &str, headword: Option<&str>) -> Result<Assignment> {
    static EXAMS: OnceLock<serde_json::Result<EcdictExams>> = OnceLock::new();
    let exams = EXAMS
        .get_or_init(|| serde_json::from_str(include_str!("../../shared/rules/ecdict-exams.json")))
        .as_ref()
        .map_err(Failure::pack)?;
    let label = exams
        .levels
        .get(tag)
        .ok_or_else(|| Failure::pack("unknown ECDICT exam tag"))?;
    let (entry_id, locator) = match headword {
        Some(word) => (
            format!("{tag}-{:x}", Sha256::digest(word)),
            format!("tag={tag} ({word})"),
        ),
        None => (tag.into(), format!("tag={tag}")),
    };
    let assignment = Assignment {
        scheme: Scheme::Exam,
        status: Status::Estimated,
        source: "ecdict".into(),
        source_name: exams.source_name.clone(),
        edition: edition.into(),
        revision: exams.revision,
        entry_id,
        level_id: tag.into(),
        label: label.clone(),
        unit: None,
        locator,
    };
    if !assignment.valid() {
        return Err(Failure::pack("invalid ECDICT exam assignment"));
    }
    Ok(assignment)
}

pub(crate) fn ecdict_assignments(
    edition: &str,
    headword: &str,
    tags: &str,
) -> Result<Vec<Assignment>> {
    if tags.len() > 128 {
        return Err(Failure::pack("oversized ECDICT exam tag list"));
    }
    let tags: Vec<&str> = serde_json::from_str(tags).map_err(Failure::pack)?;
    if !(1..=MAX_ECDICT_TAGS).contains(&tags.len())
        || tags.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(Failure::pack("invalid ECDICT exam tag list"));
    }
    tags.into_iter()
        .map(|tag| ecdict_assignment(edition, tag, Some(headword)))
        .collect()
}

fn jlpt_assignment(edition: &str, level: &str, row: Option<&str>) -> Result<Assignment> {
    if !matches!(level, "n1" | "n2" | "n3" | "n4" | "n5")
        || row.is_some_and(|id| id.len() != 10 || !id.bytes().all(|byte| byte.is_ascii_hexdigit()))
    {
        return Err(Failure::pack("invalid OpenJLPT level or source row"));
    }
    let file = format!("vocab-{level}.csv");
    let assignment = Assignment {
        scheme: Scheme::Exam,
        status: Status::Estimated,
        source: "openjlpt".into(),
        source_name: "OpenJLPT".into(),
        edition: edition.into(),
        revision: 1,
        entry_id: row.unwrap_or(level).into(),
        level_id: level.into(),
        label: Localized::from([("en".into(), format!("JLPT {}", level.to_ascii_uppercase()))]),
        unit: None,
        locator: row.map_or_else(|| file.clone(), |id| format!("{file}#{id}")),
    };
    if !assignment.valid() {
        return Err(Failure::pack("invalid OpenJLPT assignment"));
    }
    Ok(assignment)
}

pub(crate) fn jlpt_assignments(edition: &str, payload: &str) -> Result<Vec<Assignment>> {
    if payload.len() > 256 {
        return Err(Failure::pack("oversized OpenJLPT assignment list"));
    }
    let rows: Vec<(&str, &str)> = serde_json::from_str(payload).map_err(Failure::pack)?;
    if rows.len() > MAX_JLPT_LEVELS || rows.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(Failure::pack("invalid OpenJLPT assignment list"));
    }
    rows.into_iter()
        .map(|(level, row)| jlpt_assignment(edition, level, Some(row)))
        .collect()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    id: String,
    revision: u32,
    language: String,
    scheme: Scheme,
    edition: String,
    levels: HashMap<String, Localized>,
    entries: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    id: String,
    level: String,
    status: Status,
    unit: Option<Localized>,
    locator: String,
    targets: Vec<Target>,
}

#[derive(Deserialize, PartialEq, Eq, Hash)]
#[serde(deny_unknown_fields)]
struct Target {
    kind: Kind,
    source: String,
    entry: String,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Kind {
    Sense,
    Construction,
}

type Entries = HashMap<String, Vec<Assignment>>;

#[derive(Default)]
pub(crate) struct Index {
    catalogs: HashSet<String>,
    entries: HashMap<String, HashMap<Kind, HashMap<String, Entries>>>,
    dictionary_exams: HashMap<&'static str, Vec<Assignment>>,
}

impl Index {
    pub(crate) fn load_dictionary_exams(
        &mut self,
        db: &Connection,
        sources: &BTreeMap<String, Source>,
    ) -> Result<()> {
        let version: u32 = db
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .map_err(Failure::pack)?;
        if version < ECDICT_EXAM_DICTIONARY_VERSION {
            return Ok(());
        }
        let jlpt = if version >= JLPT_EXAM_DICTIONARY_VERSION {
            "UNION
             SELECT 'openjlpt', term.level, provenance.edition
             FROM jlpt_exam_terms AS term
             LEFT JOIN classification_editions AS provenance ON provenance.source = 'openjlpt'"
        } else {
            ""
        };
        let mut statement = db
            .prepare(&format!(
                "SELECT DISTINCT 'ecdict', tag.value, provenance.edition
             FROM ecdict_exam_tags AS exam, json_each(exam.tags) AS tag
             LEFT JOIN classification_editions AS provenance ON provenance.source = 'ecdict'
             {jlpt} ORDER BY 1, 2 LIMIT ?1"
            ))
            .map_err(Failure::pack)?;
        let rows = statement
            .query_map([MAX_ECDICT_TAGS + MAX_JLPT_LEVELS + 1], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(Failure::pack)?;
        for row in rows {
            let (source, tag, edition) = row.map_err(Failure::pack)?;
            if !sources
                .get(&source)
                .is_some_and(crate::pack::valid_dataset_source)
            {
                return Err(Failure::pack("exam tags require a valid dictionary source"));
            }
            let (language, assignment) = if source == "ecdict" {
                ("en", ecdict_assignment(&edition, &tag, None)?)
            } else {
                ("ja", jlpt_assignment(&edition, &tag, None)?)
            };
            self.dictionary_exams
                .entry(language)
                .or_default()
                .push(assignment);
        }
        Ok(())
    }

    pub(crate) fn has_jlpt_exams(&self) -> bool {
        self.dictionary_exams.contains_key("ja")
    }

    pub(crate) fn merge(&mut self, other: Self) {
        self.catalogs.extend(other.catalogs);
        for (language, kinds) in other.entries {
            let lang_slot = self.entries.entry(language).or_default();
            for (kind, sources) in kinds {
                let kind_slot = lang_slot.entry(kind).or_default();
                for (source, entries) in sources {
                    let source_slot = kind_slot.entry(source).or_default();
                    for (entry, assignments) in entries {
                        source_slot.entry(entry).or_default().extend(assignments);
                    }
                }
            }
        }
        for (language, exams) in other.dictionary_exams {
            self.dictionary_exams
                .entry(language)
                .or_default()
                .extend(exams);
        }
    }

    pub(crate) fn load(
        &mut self,
        path: &Path,
        bytes: u64,
        id: &str,
        source: &Source,
    ) -> Result<()> {
        if !(1..=MAX_BYTES).contains(&bytes)
            || self.catalogs.len() >= MAX_CATALOGS
            || self.catalogs.contains(id)
            || !crate::pack::valid_dataset_source(source)
        {
            return Err(Failure::pack(
                "invalid level catalog registration or source",
            ));
        }
        let file = File::open(path).map_err(Failure::pack)?;
        let catalog: Catalog =
            serde_json::from_reader(BufReader::new(file)).map_err(Failure::pack)?;
        if catalog.schema_version != 1
            || catalog.id != id
            || !slug(id)
            || catalog.revision == 0
            || !matches!(catalog.language.as_str(), "ja" | "ko" | "en")
            || !bounded_text(&catalog.edition, 160)
            || !(1..=MAX_LEVELS).contains(&catalog.levels.len())
            || !catalog
                .levels
                .iter()
                .all(|(key, label)| slug(key) && localized(label))
            || !(1..=MAX_ENTRIES).contains(&catalog.entries.len())
        {
            return Err(Failure::pack("invalid level catalog identity or edition"));
        }
        let mut ids = HashSet::new();
        let mut targets = HashSet::new();
        let language = self.entries.entry(catalog.language).or_default();
        for entry in catalog.entries {
            let label = catalog
                .levels
                .get(&entry.level)
                .ok_or_else(|| Failure::pack("unknown level in classification entry"))?;
            let assignment = Assignment {
                scheme: catalog.scheme,
                status: entry.status,
                source: catalog.id.clone(),
                source_name: source.name.clone(),
                edition: catalog.edition.clone(),
                revision: catalog.revision,
                entry_id: entry.id,
                level_id: entry.level,
                label: label.clone(),
                unit: entry.unit,
                locator: entry.locator,
            };
            if !assignment.valid()
                || !ids.insert(assignment.entry_id.clone())
                || !(1..=MAX_TARGETS).contains(&entry.targets.len())
            {
                return Err(Failure::pack("invalid level classification entry"));
            }
            for target in entry.targets {
                if !(slug(&target.source)
                    || (target.kind == Kind::Construction
                        && target.source == crate::grammar_catalog::SOURCE_ID))
                    || !bounded_text(&target.entry, 256)
                    || !targets.insert((target.kind, target.source.clone(), target.entry.clone()))
                {
                    return Err(Failure::pack(
                        "invalid or duplicate level classification target",
                    ));
                }
                language
                    .entry(target.kind)
                    .or_default()
                    .entry(target.source)
                    .or_default()
                    .entry(target.entry)
                    .or_default()
                    .push(assignment.clone());
            }
        }
        self.catalogs.insert(catalog.id);
        Ok(())
    }

    pub(crate) fn get(
        &self,
        language: &str,
        kind: Kind,
        source: &str,
        entry: &str,
    ) -> &[Assignment] {
        self.entries
            .get(language)
            .and_then(|lookup| lookup.get(&kind))
            .and_then(|lookup| lookup.get(source))
            .and_then(|lookup| lookup.get(entry))
            .map_or(&[], Vec::as_slice)
    }

    pub(crate) fn has_constructions(&self, language: &str) -> bool {
        self.entries
            .get(language)
            .is_some_and(|lookup| lookup.contains_key(&Kind::Construction))
    }

    pub(crate) fn options(&self, language: &str, kind: Kind) -> Vec<Assignment> {
        let by_source = self
            .entries
            .get(language)
            .and_then(|entry| entry.get(&kind));
        let exams: &[Assignment] = if kind == Kind::Sense {
            self.dictionary_exams
                .get(language)
                .map_or(&[], Vec::as_slice)
        } else {
            &[]
        };
        let mut options = BTreeMap::new();
        for assignment in by_source
            .into_iter()
            .flat_map(HashMap::values)
            .flat_map(HashMap::values)
            .flatten()
            .chain(exams)
        {
            let key = (
                assignment.source.as_str(),
                assignment.revision,
                assignment.level_id.as_str(),
                assignment.status,
            );
            let option: &mut &Assignment = options.entry(key).or_insert(assignment);
            if assignment.entry_id < option.entry_id {
                *option = assignment;
            }
        }
        options.into_values().cloned().collect()
    }
}

fn localized(value: &Localized) -> bool {
    (1..=4).contains(&value.len())
        && value.contains_key("en")
        && value.iter().all(|(language, text)| {
            matches!(language.as_str(), "en" | "zh-CN" | "ja" | "ko") && bounded_text(text, 160)
        })
}

fn slug(value: &str) -> bool {
    (1..=100).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}
