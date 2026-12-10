use std::{collections::BTreeMap, fs::File, io::Read, path::Path};

use crate::{Failure, Result};

use super::NOTICE;

pub const LANGUAGES: [&str; 4] = ["en", "ja", "ko", "zh-CN"];
pub const MODEL_FILES: [&str; 4] = ["config.json", "model.bin", "source.spm", "target.spm"];
pub(super) const MAX_ASSET: u64 = 512 * 1024 * 1024;
const SHARED: &str = "shared_vocabulary.json";
const SOURCE: &str = "source_vocabulary.json";
const TARGET: &str = "target_vocabulary.json";
const LICENSE: &str = "LICENSE.txt";
const SOURCE_TAG: &str = "typologue_source_tag";
pub(super) const PAYLOADS: [&str; 9] = [
    NOTICE,
    LICENSE,
    MODEL_FILES[0],
    MODEL_FILES[1],
    MODEL_FILES[2],
    MODEL_FILES[3],
    SHARED,
    SOURCE,
    TARGET,
];

pub fn direction_pair(direction: &str) -> Option<(&'static str, &'static str)> {
    LANGUAGES.into_iter().find_map(|source| {
        let target = direction.strip_prefix(source)?.strip_prefix('-')?;
        LANGUAGES
            .into_iter()
            .find(|&tag| tag == target && tag != source)
            .map(|target| (source, target))
    })
}

pub(super) fn complete(sums: &BTreeMap<&str, String>) -> bool {
    [NOTICE, LICENSE]
        .into_iter()
        .chain(MODEL_FILES)
        .all(|name| sums.contains_key(name))
        && match (
            sums.contains_key(SHARED),
            sums.contains_key(SOURCE),
            sums.contains_key(TARGET),
        ) {
            (true, false, false) | (false, true, true) => true,
            _ => false,
        }
}

pub(super) fn limit(name: &str) -> Option<u64> {
    match name {
        "model.bin" => Some(MAX_ASSET),
        "source.spm" | "target.spm" => Some(32 * 1024 * 1024),
        SHARED | SOURCE | TARGET => Some(16 * 1024 * 1024),
        _ => None,
    }
}

pub(super) fn validate_payload(name: &str, file: &mut File, length: u64) -> Result<()> {
    match name {
        "config.json" => {
            source_tag(file.take(length))?;
        }
        SHARED | SOURCE | TARGET => {
            let vocabulary: Vec<String> =
                serde_json::from_reader(file.take(length)).map_err(Failure::pack)?;
            if vocabulary.is_empty() {
                return Err(Failure::pack("empty CTranslate2 vocabulary"));
            }
        }
        _ => {}
    }
    Ok(())
}

fn source_tag(reader: impl Read) -> Result<Option<String>> {
    let config: serde_json::Map<String, serde_json::Value> =
        serde_json::from_reader(reader).map_err(Failure::pack)?;
    if config.is_empty() {
        return Err(Failure::pack("empty CTranslate2 configuration"));
    }
    config
        .get(SOURCE_TAG)
        .map(|value| {
            value
                .as_str()
                .filter(|tag| {
                    tag.strip_prefix(">>")
                        .and_then(|tag| tag.strip_suffix("<<"))
                        .is_some_and(|tag| {
                            (1..=48).contains(&tag.len())
                                && tag.bytes().all(|byte| {
                                    byte.is_ascii_alphanumeric() || b"_-".contains(&byte)
                                })
                        })
                })
                .map(str::to_owned)
                .ok_or_else(|| Failure::pack("invalid translation source tag"))
        })
        .transpose()
}

pub(super) fn verify_source_tag(root: &Path) -> Result<()> {
    let config = File::open(root.join(MODEL_FILES[0])).map_err(Failure::storage)?;
    if let Some(tag) = source_tag(config)? {
        let shared = root.join(SHARED);
        let vocabulary = if shared.is_file() {
            shared
        } else {
            root.join(SOURCE)
        };
        let tokens: Vec<String> =
            serde_json::from_reader(File::open(vocabulary).map_err(Failure::storage)?)
                .map_err(Failure::pack)?;
        if !tokens.contains(&tag) {
            return Err(Failure::pack(
                "translation source tag is missing from the input vocabulary",
            ));
        }
    }
    Ok(())
}

pub(super) fn parse_notice(notice: &str) -> Result<(String, Option<String>)> {
    let mut lines = notice.lines();
    if lines.next() != Some("Typologue CTranslate2 sentence translation model v1") {
        return Err(Failure::pack("incompatible translation model notice"));
    }
    let title = lines
        .next()
        .and_then(|line| line.strip_prefix("Title "))
        .filter(|value| {
            !value.is_empty()
                && value.len() <= 120
                && value.trim() == *value
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| Failure::pack("missing translation model title"))?;
    let direction = lines
        .next()
        .and_then(|line| line.strip_prefix("Direction "))
        .filter(|value| direction_pair(value).is_some())
        .ok_or_else(|| Failure::pack("missing supported translation direction"))?;
    Ok((title.to_owned(), Some(direction.to_owned())))
}
