#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::{BTreeMap, HashSet},
    fs, io,
    path::Path,
    sync::LazyLock,
};

use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::analysis_cache::CACHE_ROWS;
use crate::articles::{CHECKPOINT_SCOPE, offline::RETAINED_REVISION};
use crate::resource_install::{
    LEGACY_MOBILE_COPY_ARCHIVE, MOBILE_COPY_ARCHIVE, inference, recordings,
};
use crate::{Application, Failure, Result};

#[derive(Clone, Copy, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
enum Category {
    LanguagePack,
    LanguageModel,
    TranslationModel,
    VoicePack,
    ArticleCache,
    OtherLocalData,
}

impl Category {
    const ALL: [Self; 6] = [
        Self::LanguagePack,
        Self::LanguageModel,
        Self::TranslationModel,
        Self::VoicePack,
        Self::ArticleCache,
        Self::OtherLocalData,
    ];
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum Basis {
    Measured,
    Estimated,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    id: String,
    category: Category,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label_key: Option<&'static str>,
    size_bytes: u64,
    size_basis: Basis,
    #[serde(skip_serializing_if = "Option::is_none")]
    protected_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    release: Option<crate::resource_install::releases::Release>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pack_language: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_release: Option<inference::Release>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<Details>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    children: Vec<Entry>,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct RecommendedPack {
    pack_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pack_kind: Option<String>,
    revision: u32,
    language: String,
    description_key: String,
    archive_bytes: u64,
    archive_sha256: String,
}

static PACK_CATALOG: LazyLock<Vec<RecommendedPack>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../../shared/configs/recommended_packs.json"))
        .expect("bundled recommended pack catalog")
});

#[derive(Serialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
enum Details {
    LanguageModel {
        runtime: &'static str,
        #[serde(skip_serializing_if = "Option::is_none")]
        source: Option<&'static str>,
    },
    Translation {
        model_entry: String,
        shared_bytes: u64,
        directions: BTreeMap<String, Vec<String>>,
    },
    DedicatedTranslation {
        runtime: &'static str,
        directions: BTreeMap<String, Vec<String>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        direction: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        runner_configured: Option<bool>,
    },
    Recordings {
        release_entry: String,
        pack_id: String,
        revision: u32,
        fingerprint: String,
        languages: Vec<recordings::Language>,
    },
    SystemSpeech {
        provider: &'static str,
        languages: Vec<&'static str>,
    },
    NeuralSpeech {
        provider: &'static str,
        language: String,
        runner_configured: bool,
    },
}

impl Entry {
    fn new(
        id: impl Into<String>,
        category: Category,
        label_key: &'static str,
        size_bytes: u64,
        size_basis: Basis,
    ) -> Self {
        Self {
            id: id.into(),
            category,
            title: None,
            label_key: Some(label_key),
            size_bytes,
            size_basis,
            protected_bytes: None,
            release: None,
            pack_language: None,
            model_release: None,
            details: None,
            children: Vec::new(),
        }
    }

    fn named(mut self, title: String) -> Self {
        self.title = Some(title);
        self.label_key = None;
        self
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    generation: String,
    total_bytes: u64,
    categories: BTreeMap<Category, u64>,
    entries: Vec<Entry>,
    recommended_packs: Vec<&'static RecommendedPack>,
    compaction_pending: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ListRequest {
    generation: String,
    category: Option<Category>,
    parent_id: Option<String>,
    page_size: Option<usize>,
    cursor: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryPage {
    generation: String,
    refresh: bool,
    entries: Vec<Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

pub fn list(app: &Application, request: ListRequest) -> Result<EntryPage> {
    let page_size = request.page_size.unwrap_or(50);
    if !(1..=100).contains(&page_size) {
        return Err(Failure::invalid(
            "storage page size must be between 1 and 100",
        ));
    }
    let Snapshot {
        generation,
        entries,
        ..
    } = overview(app)?;
    let mut page = EntryPage {
        refresh: generation != request.generation,
        generation,
        entries: Vec::new(),
        next_cursor: None,
    };
    if page.refresh {
        return Ok(page);
    }

    let entries = match request.parent_id {
        Some(parent_id) => {
            entries
                .into_iter()
                .find(|entry| entry.id == parent_id)
                .ok_or_else(|| Failure::invalid("unknown storage parent entry"))?
                .children
        }
        None => entries,
    };
    let mut scoped = entries.into_iter().filter(|entry| {
        request
            .category
            .is_none_or(|category| entry.category == category)
    });
    if let Some(cursor) = request.cursor
        && !scoped.any(|entry| entry.id == cursor)
    {
        return Err(Failure::invalid("unknown storage cursor in this scope"));
    }
    page.entries = scoped.by_ref().take(page_size).collect();
    if scoped.next().is_some() {
        page.next_cursor = page.entries.last().map(|entry| entry.id.clone());
    }
    Ok(page)
}

#[cfg(unix)]
type FileIdentity = (u64, u64);
#[cfg(not(unix))]
type FileIdentity = std::path::PathBuf;

fn file_bytes(path: &Path, seen: &mut HashSet<FileIdentity>) -> Result<u64> {
    let metadata = match path.metadata() {
        Ok(metadata) if metadata.is_file() => metadata,
        Ok(_) => return Ok(0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(Failure::storage(error)),
    };
    #[cfg(unix)]
    let id = (metadata.dev(), metadata.ino());
    #[cfg(not(unix))]
    let id = path.canonicalize().map_err(Failure::storage)?;
    Ok(if seen.insert(id) { metadata.len() } else { 0 })
}

fn directory_bytes(root: &Path, seen: &mut HashSet<FileIdentity>) -> Result<u64> {
    let mut pending = vec![root.to_owned()];
    let mut bytes = 0;
    while let Some(path) = pending.pop() {
        for entry in directory_entries(&path)?.into_iter().flatten() {
            let entry = entry.map_err(Failure::storage)?;
            let Some(kind) = entry_type(&entry)? else {
                continue;
            };
            if kind.is_dir() {
                pending.push(entry.path());
            } else if kind.is_file() {
                bytes += file_bytes(&entry.path(), seen)?;
            }
        }
    }
    Ok(bytes)
}

fn directory_entries(path: &Path) -> Result<Option<fs::ReadDir>> {
    match fs::read_dir(path) {
        Ok(entries) => Ok(Some(entries)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::storage(error)),
    }
}

fn entry_type(entry: &fs::DirEntry) -> Result<Option<fs::FileType>> {
    match entry.file_type() {
        Ok(kind) => Ok(Some(kind)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(Failure::storage(error)),
    }
}

fn mobile_cache_bytes(cache: &Path, seen: &mut HashSet<FileIdentity>) -> Result<u64> {
    let mut bytes = 0;
    for entry in directory_entries(cache)?.into_iter().flatten() {
        let entry = entry.map_err(Failure::storage)?;
        let filename = entry.file_name();
        let Some(name) = filename.to_str() else {
            continue;
        };
        let backup = crate::backup::is_scratch_directory(name);
        let file = matches!(name, MOBILE_COPY_ARCHIVE | LEGACY_MOBILE_COPY_ARCHIVE)
            || name.starts_with("typologue-speech-") && name.ends_with(".wav");
        if (backup || file)
            && let Some(kind) = entry_type(&entry)?
        {
            if backup && kind.is_dir() {
                bytes += directory_bytes(&entry.path(), seen)?;
            } else if file && kind.is_file() {
                bytes += file_bytes(&entry.path(), seen)?;
            }
        }
    }
    Ok(bytes)
}

fn database_bytes(root: &Path, seen: &mut HashSet<FileIdentity>) -> Result<u64> {
    ["study.sqlite3", "study.sqlite3-wal", "study.sqlite3-shm"]
        .into_iter()
        .try_fold(0, |total, file| {
            Ok(total + file_bytes(&root.join(file), seen)?)
        })
}

fn payload_size(db: &Connection, sql: &str) -> Result<u64> {
    db.query_row(sql, [], |row| row.get(0))
        .map_err(Failure::storage)
}

pub fn overview(app: &Application) -> Result<Snapshot> {
    let mut seen = HashSet::new();
    let mut entries = Vec::new();
    for release in
        crate::resource_install::releases::inventory(&app.data_root, &app.resource_startup)?
    {
        let mut records = pack_entries(&release.entry_id, release.files, &mut seen)?;
        if let Some(voice) = records.get_mut(1) {
            voice.details = Some(Details::Recordings {
                release_entry: release.entry_id,
                pack_id: release.release.pack_id.clone(),
                revision: release.release.revision,
                fingerprint: release.release.fingerprint.clone(),
                languages: recordings::catalog(&release.root).unwrap_or_default(),
            });
        }
        records[0].pack_language = PACK_CATALOG
            .iter()
            .find(|pack| pack.pack_id == release.release.pack_id)
            .map(|pack| pack.language.as_str());
        records[0].release = Some(release.release);
        entries.extend(records);
    }
    let analysis_files = app.platform.analysis_files();
    let analysis_weights = app.platform.analysis_weights();
    let active_runner = analysis_files.and_then(|(runner, _)| runner.canonicalize().ok());
    let mut managed_model = None;
    for installed in inference::inventory(&app.data_root, analysis_weights)? {
        if installed.release.running && analysis_files.is_none() {
            managed_model = Some(installed.entry_id.clone());
        }
        let (mut runners, mut weights, mut support) = (0, 0, 0);
        for (path, _) in installed.files {
            let bytes = file_bytes(&path, &mut seen)?;
            match path.file_name().and_then(|name| name.to_str()) {
                Some("model.gguf") => weights += bytes,
                Some(name) if inference::is_companion_runner(name) => {
                    runners += bytes;
                    if installed.release.running
                        && path
                            .canonicalize()
                            .is_ok_and(|runner| Some(&runner) == active_runner.as_ref())
                    {
                        managed_model = Some(installed.entry_id.clone());
                    }
                }
                _ => support += bytes,
            }
        }
        let mut entry = Entry::new(
            installed.entry_id,
            Category::LanguageModel,
            "resources.local_language_model",
            runners + weights + support,
            Basis::Measured,
        )
        .named(installed.release.title.clone());
        entry.model_release = Some(installed.release);
        entry.details = Some(Details::LanguageModel {
            runtime: "llama.cpp",
            source: Some("managed"),
        });
        entry.children = [
            ("runner", "resources.model_runner", runners),
            ("weights", "resources.model_weights", weights),
            ("support", "resources.model_support_files", support),
        ]
        .into_iter()
        .filter(|(id, _, bytes)| *id != "runner" || *bytes > 0)
        .map(|(id, key, bytes)| {
            Entry::new(id, Category::LanguageModel, key, bytes, Basis::Measured)
        })
        .collect();
        entries.push(entry);
    }
    if let Some(weights) = analysis_weights
        && app.analysis.is_some()
        && app.platform.analysis_available()
    {
        const MODEL_ENTRY: &str = "local-inference";
        let mut model_files = HashSet::new();
        let runner_bytes =
            analysis_files.map_or(Ok(0), |(runner, _)| file_bytes(runner, &mut model_files))?;
        let weight_bytes = file_bytes(weights, &mut model_files)?;
        let shared_bytes = runner_bytes + weight_bytes;
        let model_entry = if let Some(id) = managed_model {
            id
        } else {
            let measured_runner =
                analysis_files.map_or(Ok(0), |(runner, _)| file_bytes(runner, &mut seen))?;
            let measured_weights = file_bytes(weights, &mut seen)?;
            let mut model = Entry::new(
                MODEL_ENTRY,
                Category::LanguageModel,
                "resources.local_language_model",
                measured_runner + measured_weights,
                Basis::Measured,
            );
            model.details = Some(Details::LanguageModel {
                runtime: "llama.cpp",
                source: app.platform.analysis_file_source(),
            });
            if analysis_files.is_some() {
                model.children.push(Entry::new(
                    "runner",
                    Category::LanguageModel,
                    "resources.model_runner",
                    measured_runner,
                    Basis::Measured,
                ));
            }
            model.children.push(Entry::new(
                "weights",
                Category::LanguageModel,
                "resources.model_weights",
                measured_weights,
                Basis::Measured,
            ));
            entries.push(model);
            MODEL_ENTRY.into()
        };

        let mut directions = BTreeMap::<String, Vec<String>>::new();
        for track in app.pack.tracks() {
            if crate::analysis::can_translate_to(&track.reference)
                && track.target != track.reference
            {
                directions
                    .entry(track.target.clone())
                    .or_default()
                    .push(track.reference.clone());
            }
        }
        if !directions.is_empty() {
            for references in directions.values_mut() {
                references.sort();
                references.dedup();
            }
            let mut translation = Entry::new(
                "local-translation",
                Category::TranslationModel,
                "resources.translation_model",
                0,
                Basis::Measured,
            );
            translation.details = Some(Details::Translation {
                model_entry,
                shared_bytes,
                directions,
            });
            entries.push(translation);
        }
    }

    let translator = app.platform.sentence_translator();
    let running_translation = translator.map_or_else(
        Vec::new,
        crate::sentence_translation::Translator::managed_weights,
    );
    for installed in inference::translation_inventory(&app.data_root, &running_translation)? {
        let Some(direction) = installed.direction else {
            continue;
        };
        let Some((source, target)) = inference::direction_pair(&direction) else {
            continue;
        };
        let mut bytes = 0;
        for (path, _) in installed.files {
            bytes += file_bytes(&path, &mut seen)?;
        }
        let mut entry = Entry::new(
            installed.entry_id,
            Category::TranslationModel,
            "resources.dedicated_translation_model",
            bytes,
            Basis::Measured,
        )
        .named(installed.release.title.clone());
        entry.details = Some(Details::DedicatedTranslation {
            runtime: "CTranslate2",
            directions: BTreeMap::from([(source.to_owned(), vec![target.to_owned()])]),
            direction: Some(direction),
            runner_configured: Some(inference::translation_runner_configured(&app.data_root)),
        });
        entry.model_release = Some(installed.release);
        entries.push(entry);
    }

    if let Some(translator) = translator
        && !translator.unmanaged_directions().is_empty()
    {
        let mut directions = BTreeMap::<String, Vec<String>>::new();
        for (source, target) in translator.unmanaged_directions() {
            directions
                .entry(source.to_owned())
                .or_default()
                .push(target.to_owned());
        }
        let mut bytes = 0;
        for path in translator.files() {
            bytes += file_bytes(path, &mut seen)?;
        }
        let mut entry = Entry::new(
            "dedicated-translation",
            Category::TranslationModel,
            "resources.dedicated_translation_model",
            bytes,
            Basis::Measured,
        );
        entry.details = Some(Details::DedicatedTranslation {
            runtime: "CTranslate2",
            directions,
            direction: None,
            runner_configured: None,
        });
        entries.push(entry);
    }

    let neural = app.platform.neural_speech();
    for installed in inference::speech_inventory(&app.data_root, neural)? {
        let Some(language) = installed.direction else {
            continue;
        };
        let mut bytes = 0;
        for (path, _) in installed.files {
            bytes += file_bytes(&path, &mut seen)?;
        }
        let mut entry = Entry::new(
            installed.entry_id,
            Category::VoicePack,
            "resources.voice_pack",
            bytes,
            Basis::Measured,
        )
        .named(installed.release.title.clone());
        entry.details = Some(Details::NeuralSpeech {
            provider: "Sherpa-ONNX",
            language,
            runner_configured: neural.is_some(),
        });
        entry.model_release = Some(installed.release);
        entries.push(entry);
    }

    if let Some(provider) = app.platform.native_speech_provider() {
        let languages = crate::speech::SAMPLES
            .into_iter()
            .map(|(tag, _)| tag)
            .filter(|&tag| app.platform.native_speech_available(tag))
            .collect();
        let mut voice = Entry::new(
            "system-speech",
            Category::VoicePack,
            "resources.system_voice",
            0,
            Basis::Measured,
        );
        voice.details = Some(Details::SystemSpeech {
            provider,
            languages,
        });
        entries.push(voice);
    }

    let db = app.storage()?;
    let compaction_pending = app.compaction.pending(&db)?;
    let mut remaining = database_bytes(&app.data_root, &mut seen)?;
    let indexed = crate::personal::occurrence_index::ESTIMATED_BYTES;
    let mut statement = db
        .prepare(&format!(
            "WITH imported_payloads AS MATERIALIZED (
            SELECT r.article,
                length(CAST(json_extract(r.record, '$.lesson.sentences') AS BLOB))
                + length(CAST(json_extract(r.record, '$.blocks') AS BLOB))
                + COALESCE(length(CAST(json_extract(r.record, '$.sourceRuby') AS BLOB)), 0) AS parse_and_plan,
                (SELECT COALESCE(SUM(length(CAST(json_extract(unit.value, '$.keys') AS BLOB))), 0)
                    FROM json_each(r.record, '$.lesson.sentences') AS sentence,
                         json_each(sentence.value, '$.units') AS unit) AS plans,
                {RETAINED_REVISION} AS protected
            FROM imported_article_revisions AS r WHERE r.sentence_count > 0
        ), sizes(article, analysis, indexed, parse, plans, protected_parse, protected_plans) AS (
            SELECT article, bytes, 0, 0, 0, 0, 0 FROM ({CACHE_ROWS})
            UNION ALL SELECT article, 0, 0, 0, 0, 0, 0 FROM analysis_cache_policy
            UNION ALL SELECT article, 0, bytes, 0, 0, 0, 0 FROM ({indexed})
            UNION ALL SELECT article, 0, 0, parse_and_plan - plans, plans,
                CASE WHEN protected THEN parse_and_plan - plans ELSE 0 END,
                CASE WHEN protected THEN plans ELSE 0 END
            FROM imported_payloads
        )
        SELECT sizes.article, MAX(imported.title), SUM(sizes.analysis), SUM(sizes.indexed),
            SUM(sizes.parse), SUM(sizes.plans), SUM(sizes.protected_parse), SUM(sizes.protected_plans)
        FROM sizes
        LEFT JOIN imported_articles AS saved ON saved.id = sizes.article
        LEFT JOIN imported_article_revisions AS imported
            ON imported.article = saved.id AND imported.revision = saved.current_revision
        GROUP BY sizes.article ORDER BY sizes.article",
        ))
        .map_err(Failure::storage)?;
    let mut rows = statement
        .query([CHECKPOINT_SCOPE])
        .map_err(Failure::storage)?;
    while let Some(row) = rows.next().map_err(Failure::storage)? {
        let id: String = row.get(0).map_err(Failure::storage)?;
        let imported_title: Option<String> = row.get(1).map_err(Failure::storage)?;
        let analysis = row.get::<_, u64>(2).map_err(Failure::storage)?;
        let indexed = row.get::<_, u64>(3).map_err(Failure::storage)?;
        let parse = row.get::<_, u64>(4).map_err(Failure::storage)?;
        let plans = row.get::<_, u64>(5).map_err(Failure::storage)?;
        let protected_parse = row.get::<_, u64>(6).map_err(Failure::storage)?;
        let protected_plans = row.get::<_, u64>(7).map_err(Failure::storage)?;
        let title = imported_title.or_else(|| {
            app.pack
                .lessons()
                .iter()
                .chain(app.pack.current_works().map(|work| &work.lesson))
                .find(|lesson| lesson.id == id)
                .map(|lesson| lesson.title.clone())
        });
        let mut article = Entry::new(
            format!("article:{id}"),
            Category::ArticleCache,
            "storage.cache.title",
            0,
            Basis::Estimated,
        )
        .named(title.unwrap_or(id));
        for (id, label_key, bytes, protected) in [
            (
                "parse",
                "storage.cache.tokenization_boundaries",
                parse,
                protected_parse,
            ),
            (
                "analysis",
                "storage.cache.analysis_and_translations",
                analysis,
                0,
            ),
            ("plans", "storage.cache.input_plans", plans, protected_plans),
            ("occurrences", "storage.cache.occurrences", indexed, 0),
        ] {
            let size = bytes.min(remaining);
            if id == "occurrences" && size == 0 {
                continue;
            }
            remaining -= size;
            article.size_bytes += size;
            let mut group = Entry::new(
                id,
                Category::ArticleCache,
                label_key,
                size,
                Basis::Estimated,
            );
            let pinned = protected.min(size);
            group.protected_bytes = (pinned > 0).then_some(pinned);
            article.children.push(group);
        }
        entries.push(article);
    }
    drop(rows);
    drop(statement);

    let source = payload_size(
        &db, "SELECT COALESCE(SUM(length(CAST(json_extract(record, '$.body') AS BLOB))), 0) FROM imported_article_revisions",
    )?.min(remaining);
    remaining -= source;
    let practice = payload_size(
        &db,
        "SELECT (SELECT COALESCE(SUM(length(CAST(value AS BLOB))), 0) FROM checkpoints)
              + (SELECT COALESCE(SUM(length(CAST(value AS BLOB))), 0) FROM practice_attempts)
              + (SELECT COALESCE(SUM(length(CAST(value AS BLOB))), 0) FROM personal_items)
              + (SELECT COALESCE(SUM(length(CAST(language || day || pack || lesson AS BLOB))), 0)
                 FROM study_activity)",
    )?
    .min(remaining);
    remaining -= practice;
    drop(db);

    let files = app.resource_transfers.temporary_storage_bytes(|| {
        let profile = directory_bytes(&app.data_root, &mut seen)?;
        let cache = app
            .mobile_cache_root
            .as_deref()
            .map_or(Ok(0), |root| mobile_cache_bytes(root, &mut seen))?;
        Ok(profile + cache)
    })?;
    let mut other = Entry::new(
        "other",
        Category::OtherLocalData,
        "storage.other_local_data",
        source + practice + remaining + files,
        Basis::Measured,
    );
    for (id, label_key, size_bytes) in [
        ("article-text", "storage.saved_article_text", source),
        ("practice-records", "storage.practice_and_notes", practice),
        (
            "database-and-files",
            "storage.database_temporary",
            remaining + files,
        ),
    ] {
        other.children.push(Entry::new(
            id,
            Category::OtherLocalData,
            label_key,
            size_bytes,
            Basis::Estimated,
        ));
    }
    entries.push(other);

    let mut categories = BTreeMap::from(Category::ALL.map(|category| (category, 0)));
    for entry in &entries {
        *categories
            .get_mut(&entry.category)
            .expect("registered storage category") += entry.size_bytes;
    }
    let generation = serde_json::to_vec(&entries).map_err(Failure::storage)?;
    let recommended_packs = PACK_CATALOG
        .iter()
        .filter(|recommended| {
            !entries
                .iter()
                .filter_map(|entry| entry.release.as_ref())
                .any(|release| {
                    release.pack_id == recommended.pack_id
                        && release.revision >= recommended.revision
                })
        })
        .collect();
    Ok(Snapshot {
        generation: format!("{:x}", Sha256::digest(generation)),
        total_bytes: categories.values().sum(),
        categories,
        entries,
        recommended_packs,
        compaction_pending,
    })
}

fn pack_entries(
    release: &str,
    files: impl IntoIterator<Item = (std::path::PathBuf, bool)>,
    seen: &mut HashSet<FileIdentity>,
) -> Result<Vec<Entry>> {
    let mut pack_bytes = 0;
    let mut voice_bytes = 0;
    for (path, voice) in files {
        let bytes = file_bytes(&path, seen)?;
        if voice {
            voice_bytes += bytes;
        } else {
            pack_bytes += bytes;
        }
    }
    let mut entries = vec![Entry::new(
        release,
        Category::LanguagePack,
        "resources.language_pack",
        pack_bytes,
        Basis::Measured,
    )];
    if voice_bytes > 0 {
        entries.push(Entry::new(
            format!("{release}-voice"),
            Category::VoicePack,
            "resources.pack_voices",
            voice_bytes,
            Basis::Measured,
        ));
    }
    Ok(entries)
}
