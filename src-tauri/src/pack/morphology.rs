use std::{collections::BTreeMap, fs, path::Path, sync::LazyLock};

use lindera::{dictionary::load_fs_dictionary, mode::Mode, segmenter::Segmenter};
use serde::Deserialize;

use super::Manifest;
use crate::{Failure, Result};

#[derive(Deserialize)]
struct DictionarySpec {
    source: String,
    directory: String,
    files: BTreeMap<String, FileSpec>,
}

#[derive(Deserialize)]
struct FileSpec {
    bytes: u64,
    sha256: String,
}

static IPADIC: LazyLock<DictionarySpec> = LazyLock::new(|| {
    serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../shared/rules/japanese-ipadic.json"
    )))
    .expect("bundled IPADIC specification")
});

pub(super) fn load(root: &Path, manifest: &Manifest) -> Result<Option<Segmenter>> {
    let assets = manifest
        .files
        .iter()
        .filter(|item| item.kind == "morphology" || item.path.starts_with("morphology/"))
        .collect::<Vec<_>>();
    if assets.is_empty() {
        return Ok(None);
    }
    let invalid = || Failure::pack("unsupported or incomplete IPADIC payload");
    let directory = root.join(&IPADIC.directory);
    if assets.len() != IPADIC.files.len()
        || !manifest.sources.contains_key(&IPADIC.source)
        || directory.canonicalize().map_err(Failure::pack)? != directory
    {
        return Err(invalid());
    }
    let prefix = format!("{}/", IPADIC.directory);
    for item in assets {
        let file = item
            .path
            .strip_prefix(&prefix)
            .and_then(|name| IPADIC.files.get(name))
            .ok_or_else(invalid)?;
        if item.kind != "morphology"
            || item.source.as_deref() != Some(IPADIC.source.as_str())
            || item.bytes != file.bytes
            || item.sha256 != file.sha256
            || !fs::symlink_metadata(root.join(&item.path))
                .map_err(Failure::pack)?
                .is_file()
        {
            return Err(invalid());
        }
    }
    let dictionary = load_fs_dictionary(&directory).map_err(Failure::pack)?;
    Ok(Some(Segmenter::new(Mode::Normal, dictionary, None)))
}
