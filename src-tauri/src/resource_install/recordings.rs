use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    path::{Component, Path},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{MAX_MANIFEST, releases};
use crate::{
    Failure, Result,
    pack::{Manifest, Payload},
};

const MAX_CURRICULUM: u64 = 8 * 1024 * 1024;
const MAX_SAMPLE: u64 = 2 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Request {
    pub release_id: String,
    pub fingerprint: String,
    pub language: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Language {
    pub tag: String,
    pub clip_count: usize,
    pub can_preview: bool,
}

#[derive(Deserialize)]
struct Lesson {
    id: String,
    target: String,
}

fn manifest(root: &Path, fingerprint: Option<&str>) -> Result<Manifest> {
    let input = File::open(root.join("manifest.json")).map_err(Failure::pack)?;
    let mut bytes = Vec::new();
    input
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::pack)?;
    if bytes.len() as u64 > MAX_MANIFEST
        || fingerprint.is_some_and(|value| format!("{:x}", Sha256::digest(&bytes)) != value)
    {
        return Err(Failure::pack("recording release manifest changed"));
    }
    serde_json::from_slice(&bytes).map_err(Failure::pack)
}

fn verified_file(root: &Path, payload: &Payload, limit: u64) -> Result<Vec<u8>> {
    let relative = Path::new(&payload.path);
    if payload.bytes > limit
        || !relative
            .components()
            .all(|item| matches!(item, Component::Normal(_)))
    {
        return Err(Failure::pack(
            "resource preview payload exceeds its allowed scope",
        ));
    }
    let path = root.join(relative).canonicalize().map_err(Failure::pack)?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(Failure::pack(
            "resource preview payload is outside its release",
        ));
    }
    let input = File::open(path).map_err(Failure::pack)?;
    let mut bytes = Vec::new();
    input
        .take(payload.bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::pack)?;
    if bytes.len() as u64 != payload.bytes
        || format!("{:x}", Sha256::digest(&bytes)) != payload.sha256
    {
        return Err(Failure::pack("resource preview payload changed"));
    }
    Ok(bytes)
}

fn lesson_languages(root: &Path, manifest: &Manifest) -> Result<BTreeMap<String, String>> {
    let curriculum = manifest
        .files
        .iter()
        .find(|file| file.kind == "curriculum")
        .ok_or_else(|| Failure::pack("recordings are missing their curriculum"))?;
    let bytes = verified_file(root, curriculum, MAX_CURRICULUM)?;
    let lessons = serde_json::from_slice::<Vec<Lesson>>(&bytes).map_err(Failure::pack)?;
    Ok(lessons
        .into_iter()
        .map(|lesson| (lesson.id, lesson.target))
        .collect())
}

fn recorded_lesson(path: &str) -> Option<(&str, &str)> {
    path.strip_prefix("voice/")?.split_once('/')
}

fn sample(file: &Payload, name: &str) -> bool {
    file.bytes <= MAX_SAMPLE && name.ends_with("-sentence.wav")
}

pub fn catalog(root: &Path) -> Result<Vec<Language>> {
    let manifest = manifest(root, None)?;
    let languages = lesson_languages(root, &manifest)?;
    let mut rows = BTreeMap::new();
    for file in manifest.files.iter().filter(|file| file.kind == "voice") {
        let Some((lesson, name)) = recorded_lesson(&file.path) else {
            continue;
        };
        let Some(tag) = languages.get(lesson) else {
            continue;
        };
        let row = rows.entry(tag).or_insert_with(|| Language {
            tag: tag.clone(),
            clip_count: 0,
            can_preview: false,
        });
        row.clip_count += 1;
        row.can_preview |= sample(file, name);
    }
    Ok(rows.into_values().collect())
}

pub fn preview(data: &Path, startup: &releases::Startup, request: Request) -> Result<Vec<u8>> {
    let _registry = releases::registry_lock(data)?;
    let release = releases::inventory_locked(data, startup)?
        .into_iter()
        .find(|release| {
            release.entry_id == request.release_id
                && release.release.fingerprint == request.fingerprint
        })
        .ok_or_else(|| Failure::missing("recording release or revision"))?;
    let manifest = manifest(&release.root, Some(&request.fingerprint))?;
    let languages = lesson_languages(&release.root, &manifest)?;
    let file = manifest
        .files
        .iter()
        .filter(|file| file.kind == "voice")
        .filter(|file| {
            recorded_lesson(&file.path).is_some_and(|(lesson, name)| {
                languages.get(lesson) == Some(&request.language) && sample(file, name)
            })
        })
        .min_by_key(|file| (&file.path, file.bytes))
        .ok_or_else(|| Failure::missing("recorded sentence for this language"))?;
    verified_file(&release.root, file, MAX_SAMPLE)
}
