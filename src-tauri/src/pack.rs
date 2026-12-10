use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, BufReader, Read},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize, Serializer, ser::SerializeStruct};
use sha2::{Digest, Sha256};

use crate::{Failure, Result, grammar_catalog::published, levels};

mod morphology;

const MAX_ORIGINAL_RECORDING: u64 = 2 * 1024 * 1024;

pub(crate) enum OverviewVoice {
    OriginalMp3(Vec<u8>),
    PcmWave(Vec<u8>),
}

pub type Localized = BTreeMap<String, String>;

#[derive(Clone, Deserialize, Serialize)]
pub struct Track {
    pub id: String,
    pub target: String,
    pub reference: String,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Source {
    pub name: String,
    pub url: String,
    pub license: String,
    pub terms: String,
    #[serde(rename = "discoverGroup", skip_serializing_if = "Option::is_none")]
    pub discover_group: Option<String>,
}

pub(crate) fn bounded_dataset_text(value: &str, limit: usize) -> bool {
    !value.trim().is_empty() && value.len() <= limit && !value.chars().any(char::is_control)
}

pub(crate) fn valid_dataset_source(source: &Source) -> bool {
    bounded_dataset_text(&source.name, 256)
        && bounded_dataset_text(&source.license, 256)
        && bounded_dataset_text(&source.terms, 8192)
        && (source.url.is_empty() || valid_dataset_url(&source.url))
}

pub(crate) fn valid_dataset_url(value: &str) -> bool {
    bounded_dataset_text(value, 2048)
        && url::Url::parse(value).is_ok_and(|url| {
            matches!(url.scheme(), "https" | "http")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
        })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Manifest {
    pub schema_version: u32,
    pub id: String,
    pub revision: u32,
    pub tracks: Vec<Track>,
    sources: BTreeMap<String, Source>,
    pub files: Vec<Payload>,
    #[serde(default)]
    lesson_sequences: Vec<Vec<String>>,
}

#[derive(Deserialize)]
pub(crate) struct Payload {
    pub path: String,
    pub kind: String,
    pub bytes: u64,
    pub sha256: String,
    source: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Lesson {
    pub id: String,
    pub revision: u32,
    pub target: String,
    pub title: String,
    pub author: String,
    pub source: String,
    pub level: String,
    pub summary: Option<Summary>,
    pub sentences: Vec<Sentence>,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LessonView<'a> {
    pub id: Cow<'a, str>,
    pub revision: u32,
    pub target: &'a str,
    pub title: &'a str,
    pub author: &'a str,
    pub source: &'a str,
    pub level: &'a str,
    pub summary: Option<&'a Summary>,
    pub sentences: &'a [Sentence],
    #[serde(skip)]
    pub(crate) sentence_offset: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub work_id: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_url: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feed: Option<&'a crate::articles::FeedAttribution>,
}

impl<'a> From<&'a Lesson> for LessonView<'a> {
    fn from(lesson: &'a Lesson) -> Self {
        Self {
            id: Cow::Borrowed(&lesson.id),
            revision: lesson.revision,
            target: &lesson.target,
            title: &lesson.title,
            author: &lesson.author,
            source: &lesson.source,
            level: &lesson.level,
            summary: lesson.summary.as_ref(),
            sentences: &lesson.sentences,
            sentence_offset: 0,
            work_id: None,
            source_url: None,
            feed: None,
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Summary {
    pub text: String,
    pub translations: Localized,
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Sentence {
    pub text: String,
    pub speaker: Option<String>,
    pub units: Vec<Unit>,
    pub translations: Localized,
    pub grammar: Vec<Grammar>,
    #[serde(default, rename = "paragraphEnd")]
    pub paragraph_end: bool,
}

#[derive(Clone, Deserialize)]
pub struct Unit {
    pub text: String,
    pub reading: Option<String>,
    pub romaji: Option<String>,
    pub pronunciation: Option<String>,
    #[serde(default, rename = "speechReading")]
    pub speech_reading: Option<String>,
    #[serde(default, rename = "japaneseLexical")]
    pub japanese_lexical: Option<JapaneseLexical>,
    #[serde(default)]
    pub keys: Vec<String>,
    #[serde(default)]
    pub gloss: Localized,
    #[serde(default, rename = "glossSenses")]
    pub(crate) gloss_senses: BTreeMap<String, GlossSense>,
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GlossSense {
    pub source: String,
    pub entry: String,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JapaneseLexical {
    pub lemma: String,
    pub surface_reading: String,
    pub lemma_readings: Vec<String>,
    pub part_of_speech: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conjugation_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conjugation_form: Option<String>,
}

impl JapaneseLexical {
    fn valid(&self) -> bool {
        let bounded = |value: &str| {
            !value.trim().is_empty() && value.len() <= 512 && !value.chars().any(char::is_control)
        };
        bounded(&self.lemma)
            && bounded(&self.surface_reading)
            && bounded(&self.part_of_speech)
            && self.lemma_readings.len() <= 8
            && self.lemma_readings.iter().all(|reading| bounded(reading))
            && self.conjugation_type.as_deref().is_none_or(bounded)
            && self.conjugation_form.as_deref().is_none_or(bounded)
    }
}

#[derive(Serialize)]
struct ReadingFragment<'a> {
    text: &'a str,
    kana: &'a str,
    romaji: &'static str,
}

impl Unit {
    fn reading_fragments(&self) -> Option<[ReadingFragment<'_>; 2]> {
        let reading = self.reading.as_deref()?;
        let shown = self.romaji.as_deref()?;
        if self.pronunciation.is_some() {
            return None;
        }
        let (compact, first_romaji, second_romaji) = match (self.text.as_str(), reading) {
            ("\u{543e}\u{8f29}", "\u{308f}\u{304c}\u{306f}\u{3044}") => {
                ("wagahai", "wa ga", "ha i")
            }
            ("\u{5148}\u{8f29}", "\u{305b}\u{3093}\u{3071}\u{3044}") => ("senpai", "se n", "pa i"),
            _ => return None,
        };
        if !shown
            .bytes()
            .filter(|byte| *byte != b' ')
            .eq(compact.bytes())
        {
            return None;
        }
        let (first_text, second_text) = self.text.split_at(3);
        let (first_kana, second_kana) = reading.split_at(6);
        Some([
            ReadingFragment {
                text: first_text,
                kana: first_kana,
                romaji: first_romaji,
            },
            ReadingFragment {
                text: second_text,
                kana: second_kana,
                romaji: second_romaji,
            },
        ])
    }
}

impl Serialize for Unit {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let fragments = self.reading_fragments();
        let mut output = serializer.serialize_struct(
            "Unit",
            6 + usize::from(fragments.is_some())
                + usize::from(self.japanese_lexical.is_some())
                + usize::from(self.speech_reading.is_some()),
        )?;
        output.serialize_field("text", &self.text)?;
        output.serialize_field("reading", &self.reading)?;
        output.serialize_field("romaji", &self.romaji)?;
        output.serialize_field("pronunciation", &self.pronunciation)?;
        if let Some(reading) = &self.speech_reading {
            output.serialize_field("speechReading", reading)?;
        }
        if let Some(lexical) = &self.japanese_lexical {
            output.serialize_field("japaneseLexical", lexical)?;
        }
        output.serialize_field("keys", &self.keys)?;
        output.serialize_field("gloss", &self.gloss)?;
        if let Some(fragments) = fragments {
            output.serialize_field("readingFragments", &fragments)?;
        }
        output.end()
    }
}

#[derive(Clone, Deserialize, Serialize)]
pub struct Grammar {
    pub form: String,
    pub source: String,
    pub anchor: [usize; 2],
    pub explanation: Localized,
    #[serde(
        rename = "constructionId",
        skip_deserializing,
        skip_serializing_if = "Option::is_none"
    )]
    pub construction_id: Option<String>,
    #[serde(skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<crate::grammar_catalog::Evidence>,
    #[serde(
        rename = "levelAssignments",
        skip_deserializing,
        skip_serializing_if = "Vec::is_empty"
    )]
    pub(crate) level_assignments: Vec<levels::Assignment>,
    #[serde(skip)]
    pub(crate) fixed_expression: bool,
}

impl Grammar {
    pub(crate) fn identity(&self) -> (&str, &str) {
        (
            &self.source,
            self.construction_id.as_deref().unwrap_or(&self.form),
        )
    }
}

pub struct Pack {
    root: PathBuf,
    manifest: Manifest,
    tracks: Vec<Track>,
    lessons: Vec<Lesson>,
    next_lessons: HashMap<String, String>,
    works: Vec<crate::works::Work>,
    data: HashMap<String, String>,
    voices: HashSet<String>,
    japanese_morphology: Option<lindera::segmenter::Segmenter>,
    japanese_romaji: Option<crate::romaji::Table>,
    harness: crate::local_agent::HarnessBundle,
    grammar_catalogs: Vec<published::Catalog>,
    levels: levels::Index,
    word_groups: Mutex<HashMap<String, Vec<crate::review::WordGroup>>>,
}

fn is_id(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path).map_err(Failure::pack)?;
    serde_json::from_reader(BufReader::new(file)).map_err(Failure::pack)
}

fn manifest_id(path: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Header {
        id: String,
    }
    let file = File::open(path).ok()?;
    serde_json::from_reader::<_, Header>(BufReader::new(file))
        .ok()
        .map(|header| header.id)
}

fn lesson_successors(
    lessons: &[Lesson],
    sequences: &[Vec<String>],
) -> Result<HashMap<String, String>> {
    if sequences.is_empty() {
        return Ok(HashMap::new());
    }
    let targets: HashMap<&str, &str> = lessons
        .iter()
        .map(|lesson| (lesson.id.as_str(), lesson.target.as_str()))
        .collect();
    let mut members = HashSet::new();
    let mut successors = HashMap::new();
    for sequence in sequences {
        let [first, _, ..] = sequence.as_slice() else {
            return Err(Failure::pack(
                "a lesson sequence needs at least two lessons",
            ));
        };
        let Some(target) = targets.get(first.as_str()) else {
            return Err(Failure::pack("unknown lesson in a lesson sequence"));
        };
        for id in sequence {
            if targets.get(id.as_str()) != Some(target) || !members.insert(id.as_str()) {
                return Err(Failure::pack(
                    "invalid or repeated lesson in a lesson sequence",
                ));
            }
        }
        for pair in sequence.windows(2) {
            successors.insert(pair[0].clone(), pair[1].clone());
        }
    }
    Ok(successors)
}

impl Pack {
    pub fn empty(root: PathBuf) -> Result<Self> {
        let tracks = vec![
            Track {
                id: "ja-zh-CN".into(),
                target: "ja".into(),
                reference: "zh-CN".into(),
            },
            Track {
                id: "ja-en".into(),
                target: "ja".into(),
                reference: "en".into(),
            },
            Track {
                id: "en-zh-CN".into(),
                target: "en".into(),
                reference: "zh-CN".into(),
            },
            Track {
                id: "ko-zh-CN".into(),
                target: "ko".into(),
                reference: "zh-CN".into(),
            },
            Track {
                id: "ko-en".into(),
                target: "ko".into(),
                reference: "en".into(),
            },
            Track {
                id: "ko-ja".into(),
                target: "ko".into(),
                reference: "ja".into(),
            },
        ];
        let mut sources = BTreeMap::new();
        sources.insert(
            crate::grammar_catalog::SOURCE_ID.to_owned(),
            crate::grammar_catalog::source()?,
        );
        let manifest = Manifest {
            schema_version: 1,
            id: "typologue-empty".into(),
            revision: 1,
            tracks: tracks.clone(),
            sources,
            files: Vec::new(),
            lesson_sequences: Vec::new(),
        };
        Ok(Self {
            root,
            manifest,
            tracks,
            lessons: Vec::new(),
            next_lessons: HashMap::new(),
            works: Vec::new(),
            data: HashMap::new(),
            voices: HashSet::new(),
            japanese_morphology: None,
            japanese_romaji: Some(crate::romaji::Table::builtin_default()),
            harness: crate::local_agent::HarnessBundle::builtin_default(),
            grammar_catalogs: Vec::new(),
            levels: levels::Index::default(),
            word_groups: Mutex::default(),
        })
    }

    pub fn open_or_empty(root: &Path) -> Result<Self> {
        if root.join("manifest.json").is_file() {
            Self::open(root)
        } else {
            Self::empty(root.to_path_buf())
        }
    }

    /// Recursively discover an unpacked language pack containing `manifest.json`
    /// under `root` without hardcoding any repository-internal subdirectory layout.
    pub fn discover_in(
        root: &Path,
        expected_id: Option<&str>,
        preferred_dir: Option<&str>,
    ) -> Option<PathBuf> {
        if !root.is_dir() {
            return None;
        }
        if root.join("manifest.json").is_file() {
            if let Some(id) = expected_id {
                if manifest_id(&root.join("manifest.json")).as_deref() == Some(id) {
                    return Some(root.to_path_buf());
                }
            } else {
                return Some(root.to_path_buf());
            }
        }
        let mut queue = std::collections::VecDeque::from([(root.to_path_buf(), 0usize)]);
        let mut matches = Vec::new();
        while let Some((dir, depth)) = queue.pop_front() {
            if depth >= 6 {
                continue;
            }
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                if name.starts_with('.') || name == "node_modules" || name == "target" {
                    continue;
                }
                if !path.is_dir() {
                    continue;
                }
                let manifest = path.join("manifest.json");
                if manifest.is_file() {
                    let id_ok =
                        expected_id.is_none_or(|id| manifest_id(&manifest).as_deref() == Some(id));
                    if id_ok {
                        matches.push(path);
                    }
                } else {
                    queue.push_back((path, depth + 1));
                }
            }
        }
        matches.sort_by(|a, b| {
            let a_pref =
                preferred_dir.is_some_and(|p| a.file_name().and_then(|n| n.to_str()) == Some(p));
            let b_pref =
                preferred_dir.is_some_and(|p| b.file_name().and_then(|n| n.to_str()) == Some(p));
            b_pref
                .cmp(&a_pref)
                .then_with(|| a.as_os_str().len().cmp(&b.as_os_str().len()))
                .then_with(|| a.cmp(b))
        });
        matches.into_iter().next()
    }

    pub fn open(root: &Path) -> Result<Self> {
        let root = root.canonicalize().map_err(Failure::pack)?;
        let manifest: Manifest = read_json(&root.join("manifest.json"))?;
        if manifest.schema_version != 1 || !is_id(&manifest.id) || manifest.revision == 0 {
            return Err(Failure::pack("unsupported pack identity or schema version"));
        }
        for source in manifest.sources.values() {
            if let Some(group) = &source.discover_group
                && !manifest
                    .sources
                    .get(group)
                    .is_some_and(|root| root.discover_group.is_none())
            {
                return Err(Failure::pack("invalid Discover source group"));
            }
        }
        let mut data = HashMap::new();
        let mut voices = HashSet::new();
        let mut paths = HashSet::new();
        let mut grammar_catalogs = Vec::new();
        let mut grammar_sources = HashSet::new();
        let mut levels = levels::Index::default();
        let mut japanese_romaji = None;
        let mut harness = None;
        for item in &manifest.files {
            let relative = Path::new(&item.path);
            let valid_path = !item.path.is_empty()
                && relative
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)));
            if !valid_path || !paths.insert(&item.path) {
                return Err(Failure::pack("invalid or duplicate payload path"));
            }
            let path = root.join(relative).canonicalize().map_err(Failure::pack)?;
            if !path.starts_with(&root) || !path.is_file() {
                return Err(Failure::pack("payload must be a file within the pack"));
            }
            let mut file = File::open(&path).map_err(Failure::pack)?;
            let mut hash = Sha256::new();
            if file.metadata().map_err(Failure::pack)?.len() != item.bytes
                || io::copy(&mut file, &mut hash).map_err(Failure::pack)? != item.bytes
                || format!("{:x}", hash.finalize()) != item.sha256
            {
                return Err(Failure::pack(format!(
                    "payload integrity check failed for {}",
                    item.path
                )));
            }
            match item.kind.as_str() {
                "voice" => {
                    if !item
                        .source
                        .as_ref()
                        .is_some_and(|source| manifest.sources.contains_key(source))
                    {
                        return Err(Failure::pack("voice provenance is missing"));
                    }
                    voices.insert(item.path.clone());
                }
                "notice" | "morphology" => {}
                "grammar" => {
                    let (id, source) = item
                        .source
                        .as_ref()
                        .and_then(|id| manifest.sources.get_key_value(id))
                        .filter(|(id, _)| grammar_sources.insert(*id))
                        .ok_or_else(|| {
                            Failure::pack("grammar payload requires a unique catalog source")
                        })?;
                    if grammar_catalogs.len() == published::MAX_CATALOGS {
                        return Err(Failure::pack("too many grammar catalogs"));
                    }
                    grammar_catalogs.push(published::Catalog::open(&path, item.bytes, id, source)?);
                }
                "classification" => {
                    let (id, source) = item
                        .source
                        .as_ref()
                        .and_then(|id| manifest.sources.get_key_value(id))
                        .ok_or_else(|| Failure::pack("classification source is missing"))?;
                    levels.load(&path, item.bytes, id, source)?;
                }
                "romaji" => {
                    if japanese_romaji.is_some()
                        || !item
                            .source
                            .as_ref()
                            .is_some_and(|id| manifest.sources.contains_key(id))
                    {
                        return Err(Failure::pack(
                            "romaji payload requires a unique valid source",
                        ));
                    }
                    japanese_romaji =
                        Some(crate::romaji::Table::open(&path, item.bytes, &item.sha256)?);
                }
                "harness" => {
                    if harness.is_some() {
                        return Err(Failure::pack("duplicate harness payload"));
                    }
                    harness = Some(crate::local_agent::HarnessBundle::open(
                        &path,
                        item.bytes,
                        &item.sha256,
                    )?);
                }
                "curriculum" | "dictionary" | "translations" | "works" => {
                    if data.insert(item.kind.clone(), item.path.clone()).is_some() {
                        return Err(Failure::pack("duplicate database or curriculum payload"));
                    }
                }
                _ => return Err(Failure::pack("unsupported payload kind")),
            }
        }
        let curriculum = data
            .get("curriculum")
            .ok_or_else(|| Failure::pack("missing curriculum"))?;
        if !data.contains_key("dictionary") {
            return Err(Failure::pack("missing dictionary"));
        }
        let lessons: Vec<Lesson> = read_json(&root.join(curriculum))?;
        let works = data
            .get("works")
            .map(|path| read_json(&root.join(path)))
            .transpose()?
            .unwrap_or_default();
        let japanese_morphology = morphology::load(&root, &manifest)?;
        let next_lessons = lesson_successors(&lessons, &manifest.lesson_sequences)?;
        let mut pack = Self {
            root,
            tracks: manifest.tracks.clone(),
            manifest,
            lessons,
            next_lessons,
            works,
            data,
            voices,
            japanese_morphology,
            japanese_romaji,
            harness: harness.unwrap_or_else(crate::local_agent::HarnessBundle::builtin_default),
            grammar_catalogs,
            levels,
            word_groups: Mutex::default(),
        };
        let dictionary = pack.dictionary()?;
        pack.levels
            .load_dictionary_exams(&dictionary, &pack.manifest.sources)?;
        pack.validate_curriculum()?;
        if pack
            .manifest
            .sources
            .insert(
                crate::grammar_catalog::SOURCE_ID.to_owned(),
                crate::grammar_catalog::source()?,
            )
            .is_some()
        {
            return Err(Failure::pack("reserved built-in grammar source identity"));
        }
        for reference in ["zh-CN", "en", "ja"] {
            if !pack
                .tracks
                .iter()
                .any(|track| track.target == "ko" && track.reference == reference)
            {
                pack.tracks.push(Track {
                    id: format!("ko-{reference}"),
                    target: "ko".into(),
                    reference: reference.into(),
                });
            }
        }
        Ok(pack)
    }

    pub(crate) fn grammar_catalogs(&self) -> &[published::Catalog] {
        &self.grammar_catalogs
    }

    pub(crate) fn levels(&self) -> &levels::Index {
        &self.levels
    }

    pub(crate) fn japanese_romaji(&self) -> Option<&crate::romaji::Table> {
        self.japanese_romaji.as_ref()
    }

    pub(crate) fn harness(&self) -> &crate::local_agent::HarnessBundle {
        &self.harness
    }

    fn validate_curriculum(&mut self) -> Result<()> {
        let mut tracks = HashSet::new();
        for track in &self.manifest.tracks {
            if !matches!(
                (track.target.as_str(), track.reference.as_str()),
                ("ja", "zh-CN" | "en") | ("en", "zh-CN") | ("ko", "zh-CN" | "en" | "ja")
            ) || track.id != format!("{}-{}", track.target, track.reference)
                || !tracks.insert(&track.id)
                || !self
                    .lessons
                    .iter()
                    .any(|lesson| lesson.target == track.target)
            {
                return Err(Failure::pack("invalid or duplicate study track"));
            }
        }
        let mut ids = HashSet::new();
        if tracks.is_empty() || self.lessons.is_empty() {
            return Err(Failure::pack("pack must contain study tracks and lessons"));
        }
        for lesson in &self.lessons {
            let references: Vec<_> = self
                .manifest
                .tracks
                .iter()
                .filter(|track| track.target == lesson.target)
                .map(|track| &track.reference)
                .collect();
            let requires_voice = lesson.target != "ko" || self.has_lesson_voice(&lesson.id);
            if !is_id(&lesson.id)
                || lesson.revision == 0
                || !ids.insert(&lesson.id)
                || lesson.sentences.is_empty()
                || references.is_empty()
                || !self.manifest.sources.contains_key(&lesson.source)
            {
                return Err(Failure::pack("invalid lesson identity, source or contents"));
            }
            if let Some(summary) = &lesson.summary
                && (summary.text.trim().is_empty()
                    || references
                        .iter()
                        .any(|lang| !summary.translations.contains_key(*lang))
                    || requires_voice
                        && ["passage", "summary"].iter().any(|part| {
                            !self
                                .voices
                                .contains(&format!("voice/{}/{part}.wav", lesson.id))
                        }))
            {
                return Err(Failure::pack(format!("invalid overview in {}", lesson.id)));
            }
            for (index, sentence) in lesson.sentences.iter().enumerate() {
                if !valid_sentence(sentence, &lesson.target)
                    || !has_typing_units(sentence)
                    || references
                        .iter()
                        .any(|lang| !sentence.translations.contains_key(*lang))
                    || requires_voice && !self.voices.contains(&voice_path(&lesson.id, index, None))
                {
                    return Err(Failure::pack(format!("invalid sentence in {}", lesson.id)));
                }
                for (position, unit) in sentence.units.iter().enumerate() {
                    if unit.gloss_senses.iter().any(|(reference, evidence)| {
                        !unit.gloss.contains_key(reference)
                            || !self.manifest.sources.contains_key(&evidence.source)
                            || !bounded_dataset_text(&evidence.entry, 256)
                    }) {
                        return Err(Failure::pack(format!(
                            "invalid authored gloss evidence in {}",
                            lesson.id
                        )));
                    }
                    if requires_voice
                        && !unit.keys.is_empty()
                        && !unit.text.trim().is_empty()
                        && !self
                            .voices
                            .contains(&voice_path(&lesson.id, index, Some(position)))
                    {
                        return Err(Failure::pack(format!(
                            "missing unit voice in {}",
                            lesson.id
                        )));
                    }
                }
                if sentence.grammar.iter().any(|item| {
                    item.anchor[0] >= item.anchor[1]
                        || item.anchor[1] > sentence.units.len()
                        || !self.manifest.sources.contains_key(&item.source)
                        || references
                            .iter()
                            .any(|lang| !item.explanation.contains_key(*lang))
                }) {
                    return Err(Failure::pack(format!(
                        "invalid grammar anchor in {}",
                        lesson.id
                    )));
                }
            }
        }
        let mut work_revisions = HashSet::new();
        let mut current_works: HashMap<&str, (&str, u32)> = HashMap::new();
        for work in &self.works {
            let lesson = &work.lesson;
            if !is_id(&lesson.id)
                || lesson.id.contains("--")
                || ids.contains(&lesson.id)
                || !work_revisions.insert((lesson.id.as_str(), lesson.revision))
                || lesson.revision == 0
                || lesson.sentences.is_empty()
                || lesson.summary.is_some()
                || !self.manifest.sources.contains_key(&lesson.source)
                || !self
                    .tracks()
                    .iter()
                    .any(|track| track.target == lesson.target)
                || !work.valid_chapters()
                || !lesson
                    .sentences
                    .iter()
                    .all(|sentence| valid_sentence(sentence, &lesson.target))
                || !lesson.sentences.iter().any(has_typing_units)
            {
                return Err(Failure::pack(format!("invalid work in {}", lesson.id)));
            }
            let (language, revision) = current_works
                .entry(&lesson.id)
                .or_insert((&lesson.target, 0));
            if *language != lesson.target {
                return Err(Failure::pack(format!(
                    "work revisions change language in {}",
                    lesson.id
                )));
            }
            *revision = (*revision).max(lesson.revision);
        }
        let historical: Vec<_> = self
            .works
            .iter()
            .map(|work| current_works[work.lesson.id.as_str()].1 != work.lesson.revision)
            .collect();
        for (work, historical) in self.works.iter_mut().zip(historical) {
            work.historical = historical;
        }
        Ok(())
    }

    pub fn lessons(&self) -> &[Lesson] {
        &self.lessons
    }

    pub(crate) fn next_lesson_id(&self, id: &str) -> Option<&str> {
        self.next_lessons.get(id).map(String::as_str)
    }

    pub fn works(&self) -> &[crate::works::Work] {
        &self.works
    }

    pub(crate) fn current_works(&self) -> impl Iterator<Item = &crate::works::Work> {
        self.works.iter().filter(|work| !work.historical)
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn sources(&self) -> &BTreeMap<String, Source> {
        &self.manifest.sources
    }

    pub fn identity(&self) -> (&str, u32) {
        (&self.manifest.id, self.manifest.revision)
    }

    pub(crate) fn japanese_morphology(&self) -> Option<&lindera::segmenter::Segmenter> {
        self.japanese_morphology.as_ref()
    }

    pub fn dictionary(&self) -> Result<Connection> {
        if self.data.contains_key("dictionary") {
            self.database("dictionary")
        } else {
            empty_dictionary()
        }
    }

    pub(crate) fn word_groups(&self, track: &Track) -> Result<Vec<crate::review::WordGroup>> {
        let mut cached = self.word_groups.lock().map_err(Failure::pack)?;
        if let Some(groups) = cached.get(&track.id) {
            return Ok(groups.clone());
        }
        let groups = crate::review::available_word_groups(&self.dictionary()?, track)?;
        cached.insert(track.id.clone(), groups.clone());
        Ok(groups)
    }

    pub fn has_translations(&self) -> bool {
        self.data.contains_key("translations")
    }

    pub fn database(&self, kind: &str) -> Result<Connection> {
        let path = self
            .data
            .get(kind)
            .ok_or_else(|| Failure::pack(format!("missing {kind} payload")))?;
        Connection::open_with_flags(self.root.join(path), OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(Failure::pack)
    }

    pub fn voice(&self, lesson: &str, sentence: usize, unit: Option<usize>) -> Result<Vec<u8>> {
        self.read_voice(voice_path(lesson, sentence, unit))
    }

    pub(crate) fn has_voice(&self, lesson: &str, sentence: usize, unit: Option<usize>) -> bool {
        let path = voice_path(lesson, sentence, unit);
        self.voices.contains(&path) && self.root.join(path).is_file()
    }

    pub fn has_lesson_voice(&self, lesson: &str) -> bool {
        self.voices.contains(&voice_path(lesson, 0, None))
    }

    pub(crate) fn overview_voice(&self, lesson: &str, part: &str) -> Result<OverviewVoice> {
        if part == "passage" {
            let original = format!("voice/{lesson}/passage.mp3");
            let path = self.root.join(&original);
            if self.voices.contains(&original) && path.is_file() {
                let mut bytes = Vec::new();
                File::open(path)
                    .map_err(Failure::pack)?
                    .take(MAX_ORIGINAL_RECORDING + 1)
                    .read_to_end(&mut bytes)
                    .map_err(Failure::pack)?;
                let mp3_header = bytes.starts_with(b"ID3")
                    || bytes
                        .first_chunk::<2>()
                        .is_some_and(|[sync, flags]| *sync == 0xff && flags & 0xe6 == 0xe2);
                if !mp3_header || bytes.len() as u64 > MAX_ORIGINAL_RECORDING {
                    return Err(Failure::pack("invalid original passage recording"));
                }
                return Ok(OverviewVoice::OriginalMp3(bytes));
            }
        }
        self.read_voice(format!("voice/{lesson}/{part}.wav"))
            .map(OverviewVoice::PcmWave)
    }

    pub(crate) fn has_overview_voice(&self, lesson: &str, part: &str) -> bool {
        let path = format!("voice/{lesson}/{part}.wav");
        self.voices.contains(&path) && self.root.join(path).is_file()
    }

    fn read_voice(&self, path: String) -> Result<Vec<u8>> {
        if !self.voices.contains(&path) {
            return Err(Failure::missing("voice clip"));
        }
        fs::read(self.root.join(path)).map_err(Failure::pack)
    }
}

pub(crate) fn valid_sentence(sentence: &Sentence, target: &str) -> bool {
    !sentence.text.is_empty()
        && sentence.text
            == sentence
                .units
                .iter()
                .map(|unit| unit.text.as_str())
                .collect::<String>()
        && sentence.units.iter().all(|unit| {
            !unit.text.is_empty()
                && unit
                    .japanese_lexical
                    .as_ref()
                    .is_none_or(|lexical| target == "ja" && lexical.valid())
                && unit.speech_reading.as_deref().is_none_or(|reading| {
                    target == "ja" && crate::articles::text::supported_kana_reading(reading)
                })
                && unit.keys.iter().enumerate().all(|(index, pattern)| {
                    !pattern.is_empty()
                        && pattern
                            .bytes()
                            .all(|byte| byte.is_ascii_graphic() || byte == b' ')
                        && (target == "ko" || pattern == &pattern.to_ascii_lowercase())
                        && !unit.keys.iter().enumerate().any(|(other_index, other)| {
                            other_index != index && other.starts_with(pattern)
                        })
                })
        })
}

fn has_typing_units(sentence: &Sentence) -> bool {
    sentence.units.iter().any(|unit| !unit.keys.is_empty())
}

fn voice_path(lesson: &str, sentence: usize, unit: Option<usize>) -> String {
    let unit = unit.map_or_else(|| "sentence".to_owned(), |index| index.to_string());
    format!("voice/{lesson}/{sentence}-{unit}.wav")
}

const EMPTY_DICTIONARY_SCHEMA: &str = "
CREATE TABLE senses (
  target TEXT NOT NULL, reference TEXT NOT NULL,
  search TEXT NOT NULL, headword TEXT NOT NULL, reading TEXT NOT NULL,
  gloss TEXT NOT NULL, source TEXT NOT NULL, entry TEXT NOT NULL,
  rank INTEGER NOT NULL
);
CREATE INDEX senses_lookup ON senses(target, reference, search, rank, entry);
CREATE TABLE classification_editions (
  source TEXT PRIMARY KEY, edition TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE classification_groups (
  id INTEGER PRIMARY KEY, tags TEXT, publisher_tags TEXT
);
CREATE TABLE sense_classifications (
  source TEXT, entry TEXT, group_id INTEGER NOT NULL,
  PRIMARY KEY (source, entry)
) WITHOUT ROWID;
CREATE TABLE track_classifications (
  target TEXT NOT NULL, reference TEXT NOT NULL, group_id INTEGER NOT NULL,
  PRIMARY KEY (target, reference, group_id)
) WITHOUT ROWID;
CREATE TABLE ecdict_exam_tags (
  headword TEXT PRIMARY KEY, tags TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE jlpt_exam_terms (
  entry TEXT NOT NULL, headword TEXT NOT NULL, reading TEXT NOT NULL,
  level TEXT NOT NULL, source_entry TEXT NOT NULL,
  PRIMARY KEY (entry, headword, reading, level)
) WITHOUT ROWID;
CREATE TABLE cmudict_pronunciations (
  headword TEXT NOT NULL, line INTEGER NOT NULL, source_entry TEXT NOT NULL, phones TEXT NOT NULL,
  PRIMARY KEY (headword, line)
) WITHOUT ROWID;
CREATE TABLE japanese_sense_readings (
  source TEXT NOT NULL, entry TEXT NOT NULL, headword TEXT NOT NULL, alternates TEXT NOT NULL,
  PRIMARY KEY (source, entry, headword)
) WITHOUT ROWID;
CREATE TABLE kanjidic_characters (
  character TEXT PRIMARY KEY, data TEXT NOT NULL
) WITHOUT ROWID;
";

fn empty_dictionary() -> Result<Connection> {
    let conn = Connection::open_in_memory().map_err(Failure::pack)?;
    conn.execute_batch(EMPTY_DICTIONARY_SCHEMA)
        .map_err(Failure::pack)?;
    Ok(conn)
}

#[cfg(test)]
mod reading_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lesson_sequences_resolve_distinct_same_language_members() {
        let lesson = |id: &str, target: &str| Lesson {
            id: id.into(),
            revision: 1,
            target: target.into(),
            title: id.into(),
            author: String::new(),
            source: String::new(),
            level: String::new(),
            summary: None,
            sentences: Vec::new(),
        };
        let lessons = [
            lesson("first", "en"),
            lesson("second", "en"),
            lesson("last", "en"),
            lesson("other", "ja"),
        ];
        let sequence = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
        assert!(lesson_successors(&lessons, &[]).unwrap().is_empty());
        let successors =
            lesson_successors(&lessons, &[sequence(&["first", "second", "last"])]).unwrap();
        assert_eq!(successors.get("first").map(String::as_str), Some("second"));
        assert_eq!(successors.get("second").map(String::as_str), Some("last"));
        assert!(!successors.contains_key("last"));
        for invalid in [
            vec![sequence(&["first"])],
            vec![sequence(&["first", "missing"])],
            vec![sequence(&["first", "other"])],
            vec![sequence(&["first", "second", "first"])],
            vec![
                sequence(&["first", "second"]),
                sequence(&["second", "last"]),
            ],
        ] {
            assert!(lesson_successors(&lessons, &invalid).is_err());
        }
    }

    #[test]
    fn verified_fragments_follow_parent_readings_and_keep_the_input_plan() {
        for (text, kana, romaji, input, fragments) in [
            (
                "\u{543e}\u{8f29}",
                "\u{308f}\u{304c}\u{306f}\u{3044}",
                "wa ga ha i",
                "wagahai",
                json!([
                    {"text":"\u{543e}","kana":"\u{308f}\u{304c}","romaji":"wa ga"},
                    {"text":"\u{8f29}","kana":"\u{306f}\u{3044}","romaji":"ha i"}
                ]),
            ),
            (
                "\u{5148}\u{8f29}",
                "\u{305b}\u{3093}\u{3071}\u{3044}",
                "senpai",
                "sennpai",
                json!([
                    {"text":"\u{5148}","kana":"\u{305b}\u{3093}","romaji":"se n"},
                    {"text":"\u{8f29}","kana":"\u{3071}\u{3044}","romaji":"pa i"}
                ]),
            ),
        ] {
            let data = json!({"text":text, "reading":kana, "romaji":romaji, "keys":[input]});
            let unit: Unit = serde_json::from_value(data).unwrap();
            let wire = serde_json::to_value(&unit).unwrap();
            assert_eq!(wire["readingFragments"], fragments);
            assert_eq!(wire["keys"], json!([input]));
            assert_eq!(wire["romaji"], romaji);
            let different: Unit = serde_json::from_value(json!({
                "text": text, "reading": kana, "romaji": "different", "readingFragments": fragments
            }))
            .unwrap();
            assert!(
                serde_json::to_value(different)
                    .unwrap()
                    .get("readingFragments")
                    .is_none()
            );
        }
    }
}
