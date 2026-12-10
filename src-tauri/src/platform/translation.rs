use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

#[cfg(windows)]
use super::windows::file_id::FileId;
use crate::resource_install::{
    inference::{self, LANGUAGES, MODEL_FILES},
    matches_original, same_source,
};

const MAX_OUTPUT_BYTES: usize = 8 * 1024;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod desktop;
#[cfg(typologue_mobile_translation)]
mod mobile;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub(super) use desktop::LocalTranslator;
#[cfg(typologue_mobile_translation)]
pub(super) use mobile::MobileTranslator;

struct Asset {
    path: PathBuf,
    stamp: fs::Metadata,
    #[cfg(windows)]
    id: FileId,
}

impl Asset {
    fn read(path: PathBuf, hash: &mut Sha256) -> io::Result<Self> {
        let selected = path.symlink_metadata()?;
        if !selected.is_file() || !(1..=512 * 1024 * 1024).contains(&selected.len()) {
            return Err(io::Error::other("unexpected translation asset size"));
        }
        let mut source = fs::File::open(&path)?;
        let asset = Self {
            path,
            stamp: source.metadata()?,
            #[cfg(windows)]
            id: FileId::read(&source)?,
        };
        if !same_source(&selected, &asset.stamp) || !asset.unchanged() {
            return Err(io::Error::other(
                "translation asset changed before discovery",
            ));
        }
        let mut file_hash = Sha256::new();
        let count = io::copy(
            &mut (&mut source).take(asset.stamp.len() + 1),
            &mut file_hash,
        )?;
        hash.update(file_hash.finalize());
        if count != asset.stamp.len()
            || !same_source(&source.metadata()?, &asset.stamp)
            || !asset.unchanged()
        {
            return Err(io::Error::other(
                "translation asset changed during discovery",
            ));
        }
        Ok(asset)
    }

    fn unchanged(&self) -> bool {
        #[cfg(windows)]
        if !FileId::at_path(&self.path).is_ok_and(|id| id == self.id) {
            return false;
        }
        matches_original(&self.path, &self.stamp)
    }
}

struct Model {
    directory: PathBuf,
    files: Vec<Asset>,
    identity: String,
    lease: Option<fs::File>,
}

impl Model {
    fn load(directory: PathBuf, mut hash: Sha256, lease: Option<fs::File>) -> io::Result<Self> {
        if !directory.symlink_metadata()?.is_dir() {
            return Err(io::Error::other(
                "translation model must be a local directory",
            ));
        }
        let shared = directory.join("shared_vocabulary.json").exists();
        let vocabularies: &[&str] = if shared {
            &["shared_vocabulary.json"]
        } else {
            &["source_vocabulary.json", "target_vocabulary.json"]
        };
        let files = MODEL_FILES
            .into_iter()
            .chain(vocabularies.iter().copied())
            .map(|name| Asset::read(directory.join(name), &mut hash))
            .collect::<io::Result<Vec<_>>>()?;
        Ok(Self {
            directory,
            files,
            identity: format!("{:x}", hash.finalize()),
            lease,
        })
    }

    fn unchanged(&self) -> bool {
        self.files.iter().all(Asset::unchanged)
    }
}

type Models = BTreeMap<(&'static str, &'static str), Model>;

fn discover_models(
    data: &Path,
    identity: &Sha256,
    directory: Option<&Path>,
    managed: bool,
) -> Models {
    let mut models = Models::new();
    for source in LANGUAGES {
        for target in LANGUAGES.into_iter().filter(|&target| target != source) {
            let name = format!("{source}-{target}");
            let mut hash = identity.clone();
            hash.update(name.as_bytes());
            if managed {
                match inference::load_translation(data, &name) {
                    Ok(Some((path, lease))) => match Model::load(path, hash.clone(), Some(lease)) {
                        Ok(model) => {
                            models.insert((source, target), model);
                            continue;
                        }
                        Err(error) => {
                            eprintln!("load managed {name} translation files: {error}")
                        }
                    },
                    Ok(None) => {}
                    Err(error) => eprintln!("load selected {name} translation model: {error}"),
                }
            }
            if let Some(path) = directory
                .map(|root| root.join(&name))
                .filter(|p| p.is_dir())
            {
                match Model::load(path, hash, None) {
                    Ok(model) => {
                        models.insert((source, target), model);
                    }
                    Err(error) => eprintln!("load {name} translation files: {error}"),
                }
            }
        }
    }
    models
}

fn find_model<'a>(models: &'a Models, source: &str, target: &str) -> Option<&'a Model> {
    models
        .iter()
        .find_map(|(&(from, to), model)| (from == source && to == target).then_some(model))
}

fn managed_weights(models: &Models) -> Vec<&Path> {
    models
        .values()
        .filter(|model| model.lease.is_some())
        .flat_map(|model| &model.files)
        .filter(|file| {
            file.path
                .file_name()
                .is_some_and(|name| name == "model.bin")
        })
        .map(|file| file.path.as_path())
        .collect()
}
