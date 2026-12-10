use std::{
    collections::{BTreeMap, HashSet},
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
};

use rusqlite::{Connection, OpenFlags, Statement, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result,
    pack::{Source, Track},
};

use super::{MAX_MANIFEST, valid_id};

pub(super) const FORMAT: &str = "typologue-language-exchange";
pub(super) const DATABASE: &str = "dictionary.sqlite3";
const DICTIONARY_SCHEMA: u32 = 1;
const DATASET_PATH: &str = "dictionary.jsonl";
const MAX_DATASET_BYTES: u64 = 256 * 1024 * 1024;
const MAX_ROWS: u64 = 1_000_000;
const MAX_LINE: u64 = 16 * 1024;
const PAGE: u64 = 4096;
const EXACT_ROWS: u64 = 50_000;
const EXACT_BYTES: u64 = 16 * 1024 * 1024;
const SAMPLE_WINDOWS: usize = 64;
const WINDOW_ROWS: u64 = 128;
const WINDOW_BYTES: u64 = 128 * 1024;

// Format-1 dictionaries use the same lookup layout as the published pack compiler.
const SCHEMA: &str = "
    PRAGMA page_size = 4096;
    PRAGMA journal_mode = DELETE;
    PRAGMA foreign_keys = ON;
    PRAGMA trusted_schema = OFF;
    CREATE TABLE sense_evidence (
        source TEXT NOT NULL, entry TEXT NOT NULL, locator TEXT NOT NULL,
        PRIMARY KEY (source, entry)
    ) WITHOUT ROWID;
    CREATE TABLE sense_forms (
        id INTEGER PRIMARY KEY, headword TEXT NOT NULL, reading TEXT NOT NULL,
        UNIQUE (headword, reading)
    );
    CREATE TABLE sense_lookup (
        target TEXT NOT NULL, reference TEXT NOT NULL,
        search TEXT NOT NULL, form INTEGER NOT NULL REFERENCES sense_forms(id),
        gloss TEXT NOT NULL, source TEXT NOT NULL, entry TEXT NOT NULL,
        rank INTEGER NOT NULL,
        UNIQUE (target, reference, search, source, entry),
        FOREIGN KEY (source, entry) REFERENCES sense_evidence(source, entry)
    );
    CREATE VIEW senses AS SELECT lookup.target, lookup.reference, lookup.search,
        form.headword, form.reading, lookup.gloss, lookup.source, lookup.entry, lookup.rank
        FROM sense_lookup AS lookup JOIN sense_forms AS form ON form.id = lookup.form;";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Manifest {
    format: String,
    exchange_version: u32,
    pub id: String,
    pub revision: u32,
    tracks: Vec<Track>,
    sources: BTreeMap<String, Source>,
    pub files: Vec<Payload>,
    datasets: [Dataset; 1],
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Payload {
    pub path: String,
    kind: String,
    pub bytes: u64,
    pub sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Dataset {
    id: String,
    pub path: String,
    schema_version: u32,
    entry_count: u64,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    target: String,
    reference: String,
    form: String,
    headword: String,
    #[serde(default)]
    reading: String,
    gloss: String,
    source: String,
    entry: String,
    locator: String,
    rank: u32,
}

pub(super) struct Estimate {
    pub minimum: u64,
    pub maximum: u64,
    pub peak: u64,
}

pub(super) struct BuiltDictionary {
    pub estimate: Estimate,
    pub payload: Option<Payload>,
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn bounded_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

fn bounded_gloss(value: &str) -> bool {
    !value.trim().is_empty()
        && value.len() <= 8192
        && value
            .chars()
            .all(|ch| !ch.is_control() || matches!(ch, '\t' | '\n' | '\r'))
}

impl Manifest {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let info: Self = serde_json::from_slice(bytes).map_err(Failure::pack)?;
        let dataset = info.dataset();
        if info.format != FORMAT
            || info.exchange_version != 1
            || !valid_id(&info.id)
            || info.revision == 0
            || dataset.id != "dictionary-senses"
            || dataset.schema_version != 1
            || dataset.path != DATASET_PATH
            || !(1..=MAX_ROWS).contains(&dataset.entry_count)
            || !(1..=MAX_DATASET_BYTES).contains(&dataset.bytes)
            || !is_digest(&dataset.sha256)
            || !(1..=4096).contains(&info.files.len())
            || !(1..=6).contains(&info.tracks.len())
            || !(1..=128).contains(&info.sources.len())
        {
            return Err(Failure::pack("incompatible dictionary exchange manifest"));
        }
        let mut tracks = HashSet::new();
        for track in &info.tracks {
            if !matches!(
                (track.target.as_str(), track.reference.as_str()),
                ("ja", "zh-CN" | "en") | ("en", "zh-CN") | ("ko", "zh-CN" | "en" | "ja")
            ) || track.id != format!("{}-{}", track.target, track.reference)
                || !tracks.insert(track.id.as_str())
            {
                return Err(Failure::pack("invalid exchange study track"));
            }
        }
        for (id, source) in &info.sources {
            if !valid_id(id)
                || !bounded_text(&source.name, 256)
                || !bounded_text(&source.license, 256)
                || (!source.terms.is_empty() && !bounded_text(&source.terms, 8192))
                || (!source.url.is_empty()
                    && (!bounded_text(&source.url, 2048)
                        || !url::Url::parse(&source.url).is_ok_and(|url| {
                            matches!(url.scheme(), "http" | "https")
                                && url.host().is_some()
                                && url.username().is_empty()
                                && url.password().is_none()
                        })))
            {
                return Err(Failure::pack("invalid exchange source attribution"));
            }
        }
        let mut curriculum = 0;
        let mut works = 0;
        for item in &info.files {
            if matches!(
                item.path.as_str(),
                "manifest.json" | DATASET_PATH | DATABASE
            ) || !is_digest(&item.sha256)
            {
                return Err(Failure::pack("invalid exchange asset"));
            }
            match item.kind.as_str() {
                "curriculum" => curriculum += 1,
                "works" => works += 1,
                "notice" => (),
                "voice" | "morphology" | "grammar" | "classification" | "romaji"
                    if item
                        .source
                        .as_ref()
                        .is_some_and(|id| info.sources.contains_key(id)) =>
                {
                    ()
                }
                _ => return Err(Failure::pack("unsupported exchange asset kind or source")),
            }
        }
        if curriculum != 1 || works > 1 {
            return Err(Failure::pack("invalid exchange curriculum payloads"));
        }
        Ok(info)
    }

    pub fn dataset(&self) -> &Dataset {
        &self.datasets[0]
    }

    // Include the lookup table, indexes, deduplicated locator table and final manifest.
    fn upper_dictionary_bytes(&self) -> u64 {
        let dataset = self.dataset();
        (256 * 1024 + dataset.bytes * 4 + dataset.entry_count * 256).div_ceil(PAGE) * PAGE
    }

    pub fn write_installed_manifest(
        self,
        root: &Path,
        dictionary: Payload,
        source_digest: &str,
        source_bytes: u64,
    ) -> Result<u64> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Build<'a> {
            source_sha256: &'a str,
            source_bytes: u64,
            profile: &'static str,
            dictionary_schema_version: u32,
        }

        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Installed {
            schema_version: u32,
            id: String,
            revision: u32,
            tracks: Vec<Track>,
            sources: BTreeMap<String, Source>,
            files: Vec<Payload>,
        }

        #[derive(Serialize)]
        struct Compiled<'a> {
            #[serde(flatten)]
            installed: Installed,
            exchange: Build<'a>,
        }

        let mut files = self.files;
        files.push(dictionary);
        let manifest = serde_json::to_vec(&Compiled {
            installed: Installed {
                schema_version: 1,
                id: self.id,
                revision: self.revision,
                tracks: self.tracks,
                sources: self.sources,
                files,
            },
            exchange: Build {
                source_sha256: source_digest,
                source_bytes,
                profile: "dictionary-senses-v1",
                dictionary_schema_version: DICTIONARY_SCHEMA,
            },
        })
        .map_err(Failure::storage)?;
        if manifest.len() as u64 > MAX_MANIFEST {
            return Err(Failure::pack(
                "compiled exchange manifest exceeds size limit",
            ));
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join("manifest.json"))
            .map_err(Failure::storage)?;
        file.write_all(&manifest).map_err(Failure::storage)?;
        file.sync_all().map_err(Failure::storage)?;
        Ok(manifest.len() as u64)
    }
}

impl Row {
    fn validate(&self, info: &Manifest) -> Result<()> {
        if !info
            .tracks
            .iter()
            .any(|track| track.target == self.target && track.reference == self.reference)
            || !info.sources.contains_key(&self.source)
            || !bounded_text(&self.form, 512)
            || self.form.trim() != self.form
            || !bounded_text(&self.headword, 512)
            || self.reading.len() > 512
            || self.reading.chars().any(char::is_control)
            || !bounded_gloss(&self.gloss)
            || !bounded_text(&self.entry, 160)
            || !bounded_text(&self.locator, 1024)
        {
            return Err(Failure::pack("invalid dictionary exchange row"));
        }
        Ok(())
    }
}

struct DictionaryWriter<'db> {
    evidence: Statement<'db>,
    form: Statement<'db>,
    lookup: Statement<'db>,
}

impl DictionaryWriter<'_> {
    fn insert(&mut self, row: Row, search: String) -> Result<()> {
        let changed = self
            .evidence
            .execute(params![row.source, row.entry, row.locator])
            .map_err(Failure::storage)?;
        if changed == 0 {
            return Err(Failure::pack(
                "dictionary sense has conflicting source locators",
            ));
        }
        self.form
            .execute(params![row.headword, row.reading])
            .map_err(Failure::storage)?;
        self.lookup
            .execute(params![
                row.target,
                row.reference,
                search,
                row.headword,
                row.reading,
                row.gloss,
                row.source,
                row.entry,
                row.rank
            ])
            .map_err(|error| match error {
                rusqlite::Error::SqliteFailure(ref error, _)
                    if error.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    Failure::pack("duplicate dictionary exchange lookup row")
                }
                _ => Failure::storage(error),
            })?;
        Ok(())
    }
}

fn initialize_dictionary(db: &Connection, capacity: u64) -> Result<()> {
    db.execute_batch(SCHEMA).map_err(Failure::storage)?;
    db.pragma_update(None, "max_page_count", capacity / PAGE)
        .map_err(Failure::storage)
}

fn compile_dictionary(
    db: &mut Connection,
    populate: impl FnOnce(&mut DictionaryWriter<'_>) -> Result<()>,
) -> Result<()> {
    let transaction = db.transaction().map_err(Failure::storage)?;
    {
        let mut writer = DictionaryWriter {
            evidence: transaction
                .prepare(
                    "INSERT INTO sense_evidence (source, entry, locator) VALUES (?1, ?2, ?3)
                 ON CONFLICT(source, entry) DO UPDATE SET locator = excluded.locator
                 WHERE sense_evidence.locator = excluded.locator",
                )
                .map_err(Failure::storage)?,
            form: transaction
                .prepare(
                    "INSERT INTO sense_forms (headword, reading) VALUES (?1, ?2)
                 ON CONFLICT(headword, reading) DO NOTHING",
                )
                .map_err(Failure::storage)?,
            lookup: transaction
                .prepare(
                    "INSERT INTO sense_lookup
                 SELECT ?1, ?2, ?3, id, ?6, ?7, ?8, ?9 FROM sense_forms
                 WHERE headword = ?4 AND reading = ?5",
                )
                .map_err(Failure::storage)?,
        };
        populate(&mut writer)?;
    }
    transaction
        .execute_batch(
            "CREATE INDEX senses_lookup ON sense_lookup(target, reference, search, rank, entry);
         PRAGMA user_version = 1;",
        )
        .map_err(Failure::storage)?;
    transaction.commit().map_err(Failure::storage)
}

fn read_dictionary(
    manifest: &Manifest,
    input: &mut impl Read,
    mut accept: impl FnMut(u64, u64, Row, String) -> Result<()>,
) -> Result<u64> {
    let dataset = manifest.dataset();
    let mut reader = BufReader::new(input);
    let mut digest = Sha256::new();
    let mut rows = 0;
    let mut bytes = 0;
    let mut stored_text_bytes = 0;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = Read::by_ref(&mut reader)
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)
            .map_err(Failure::pack)? as u64;
        if read == 0 {
            break;
        }
        if rows >= dataset.entry_count || read > MAX_LINE || bytes + read > dataset.bytes {
            return Err(Failure::pack(
                "dictionary exchange count or row exceeds its bound",
            ));
        }
        digest.update(&line);
        let row: Row = serde_json::from_slice(&line).map_err(Failure::pack)?;
        row.validate(manifest)?;
        let search = row.form.to_lowercase();
        stored_text_bytes += (row.target.len()
            + row.reference.len()
            + search.len()
            + row.gloss.len()
            + row.source.len()
            + row.entry.len()) as u64;
        accept(rows, read, row, search)?;
        rows += 1;
        bytes += read;
    }
    if rows != dataset.entry_count
        || bytes != dataset.bytes
        || format!("{:x}", digest.finalize()) != dataset.sha256
    {
        return Err(Failure::pack(
            "dictionary exchange content does not match the manifest",
        ));
    }
    Ok(stored_text_bytes.max(PAGE))
}

struct DictionarySample {
    population: u64,
    exact: bool,
    over_budget: bool,
    window_bytes: [u64; SAMPLE_WINDOWS],
    rows: Vec<(Row, String)>,
}

impl DictionarySample {
    fn new(dataset: &Dataset) -> Self {
        Self {
            population: dataset.entry_count,
            exact: dataset.entry_count <= EXACT_ROWS && dataset.bytes <= EXACT_BYTES,
            over_budget: false,
            window_bytes: [0; SAMPLE_WINDOWS],
            rows: Vec::new(),
        }
    }

    fn collect(&mut self, ordinal: u64, bytes: u64, row: Row, search: String) {
        if !self.exact {
            if self.over_budget {
                return;
            }
            // Take neighboring rows from the middle of equally spaced strata.
            // Keeping neighbors preserves some reuse of adjacent sense IDs and forms.
            let windows = SAMPLE_WINDOWS as u64;
            let window = ordinal * windows / self.population;
            let start = (window * self.population).div_ceil(windows);
            let end = ((window + 1) * self.population).div_ceil(windows);
            let width = (end - start).min(WINDOW_ROWS);
            let first = start + (end - start - width) / 2;
            if !(first..first + width).contains(&ordinal) {
                return;
            }
            let used = &mut self.window_bytes[window as usize];
            *used += bytes;
            if *used > WINDOW_BYTES {
                self.over_budget = true;
                return;
            }
        }
        self.rows.push((row, search));
    }

    fn measure(self, lower: u64, capacity: u64) -> Result<Option<(u64, u64)>> {
        if self.over_budget || self.rows.is_empty() {
            return Ok(None);
        }
        let mut db = Connection::open_in_memory().map_err(Failure::storage)?;
        initialize_dictionary(&db, capacity)?;
        let count = self.rows.len() as u64;
        let schema_pages = page_count(&db)? + 1; // The final lookup index starts with one page.
        compile_dictionary(&mut db, |writer| {
            for (row, search) in self.rows {
                writer.insert(row, search)?;
            }
            Ok(())
        })?;
        let measured_pages = page_count(&db)?;
        if count == self.population {
            let exact_bytes = measured_pages * PAGE;
            return Ok(Some((exact_bytes, exact_bytes)));
        }
        let data_pages = measured_pages.saturating_sub(schema_pages);
        let projected = schema_pages + (data_pages * self.population).div_ceil(count);
        // Dense windows preserve some locality, but not every shared form or B-tree page.
        // Pad the projection and clamp it to the validated row-byte and compiler bounds.
        let minimum = (projected * 75 / 100 * PAGE).max(lower);
        let maximum = ((projected * 130).div_ceil(100) * PAGE).min(capacity);
        Ok((minimum <= maximum).then_some((minimum, maximum)))
    }
}

fn page_count(db: &Connection) -> Result<u64> {
    db.pragma_query_value(None, "page_count", |row| row.get(0))
        .map_err(Failure::storage)
}

pub(super) fn process_dictionary(
    manifest: &Manifest,
    input: &mut impl Read,
    root: Option<&Path>,
) -> Result<BuiltDictionary> {
    let capacity = manifest.upper_dictionary_bytes();
    let (minimum, maximum, payload) = if let Some(root) = root {
        let path = root.join(DATABASE);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(Failure::storage)?;
        let mut db = Connection::open_with_flags(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(Failure::storage)?;
        initialize_dictionary(&db, capacity)?;
        compile_dictionary(&mut db, |writer| {
            read_dictionary(manifest, input, |_, _, row, search| {
                writer.insert(row, search)
            })?;
            Ok(())
        })?;
        drop(db);
        let mut file = File::open(path).map_err(Failure::storage)?;
        file.sync_all().map_err(Failure::storage)?;
        let mut digest = Sha256::new();
        let bytes = io::copy(&mut file, &mut digest).map_err(Failure::storage)?;
        (
            bytes,
            bytes,
            Some(Payload {
                path: DATABASE.into(),
                kind: "dictionary".into(),
                bytes,
                sha256: format!("{:x}", digest.finalize()),
                source: None,
            }),
        )
    } else {
        let mut sample = DictionarySample::new(manifest.dataset());
        let lower = read_dictionary(manifest, input, |ordinal, bytes, row, search| {
            sample.collect(ordinal, bytes, row, search);
            Ok(())
        })?;
        // Relational conflicts are still commit errors. Preview keeps the
        // conservative estimate if its provisional database cannot be built.
        let (minimum, maximum) = match sample.measure(lower, capacity) {
            Ok(range) => range.unwrap_or((lower, capacity)),
            Err(error) => {
                eprintln!("measure exchange dictionary size: {error}");
                (lower, capacity)
            }
        };
        (minimum, maximum, None)
    };
    Ok(BuiltDictionary {
        estimate: Estimate {
            minimum,
            maximum,
            // Allow space for SQLite's journal and index-sort workspace.
            peak: capacity * 3,
        },
        payload,
    })
}

#[cfg(test)]
mod estimate_tests;
