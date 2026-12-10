use std::{
    fs::{self, OpenOptions},
    io::{self, Read},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

use crate::{Failure, Result};

const PENDING: &str = ".import-pending.json";
const RECEIPTS: &str = ".import-receipts";
const MAX_BYTES: u64 = 16 * 1024;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Receipt<T> {
    pub token: String,
    pub delete_original: bool,
    pub result: T,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Pending<T> {
    pub selection: String,
    pub fingerprint: String,
    pub receipt: Receipt<T>,
}

pub(super) fn validate_token(token: &str) -> Result<()> {
    if !(1..=128).contains(&token.len())
        || !token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(Failure::invalid("invalid resource import token"));
    }
    Ok(())
}

fn receipt_dir(registry: &Path, create: bool) -> Result<Option<PathBuf>> {
    let path = registry.join(RECEIPTS);
    if create {
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        match builder.create(&path) {
            Ok(()) => sync_directory(registry)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(Failure::storage(error)),
        }
    }
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(Some(path)),
        Ok(_) => Err(Failure::storage(
            "invalid resource import receipt directory",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound && !create => Ok(None),
        Err(error) => Err(Failure::storage(error)),
    }
}

fn record_exists(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() && (1..=MAX_BYTES).contains(&metadata.len()) => Ok(true),
        Ok(_) => Err(Failure::storage("invalid resource import journal record")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(Failure::storage(error)),
    }
}

fn read_record<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    if !record_exists(path)? {
        return Ok(None);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0o400000;
        const O_NONBLOCK: i32 = 0o4000;
        options.custom_flags(O_NOFOLLOW | O_NONBLOCK);
    }
    let file = match options.open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Failure::storage(error)),
    };
    if !file.metadata().map_err(Failure::storage)?.is_file() {
        return Err(Failure::storage("invalid resource import journal record"));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::storage)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Failure::storage(
            "resource import journal record is too large",
        ));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(Failure::storage)
}

pub(super) fn sync_directory(directory: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(directory)
        .and_then(|file| file.sync_all())
        .map_err(Failure::storage)?;
    #[cfg(not(unix))]
    let _ = directory;
    Ok(())
}

fn write_record<T: Serialize>(directory: &Path, name: &str, record: &T) -> Result<()> {
    let text = serde_json::to_string(record).map_err(Failure::storage)?;
    if text.len() as u64 > MAX_BYTES {
        return Err(Failure::storage(
            "resource import journal record is too large",
        ));
    }
    super::write_marker(directory, name, &text)?;
    sync_directory(directory)
}

pub(super) fn has_pending(registry: &Path) -> Result<bool> {
    record_exists(&registry.join(PENDING))
}

pub(super) fn pending<T: DeserializeOwned>(registry: &Path) -> Result<Option<Pending<T>>> {
    let pending: Option<Pending<T>> = read_record(&registry.join(PENDING))?;
    if let Some(pending) = &pending {
        validate_token(&pending.receipt.token)?;
    }
    Ok(pending)
}

pub(super) fn read<T: DeserializeOwned>(
    registry: &Path,
    token: &str,
) -> Result<Option<Receipt<T>>> {
    validate_token(token)?;
    let Some(directory) = receipt_dir(registry, false)? else {
        return Ok(None);
    };
    let receipt: Option<Receipt<T>> = read_record(&directory.join(format!("{token}.json")))?;
    if receipt
        .as_ref()
        .is_some_and(|receipt| receipt.token != token)
    {
        return Err(Failure::storage("resource import receipt identity differs"));
    }
    Ok(receipt)
}

// All changes to a pending import take place with the resource registry locked.
pub(super) fn begin<T: Serialize>(registry: &Path, pending: &Pending<T>) -> Result<()> {
    validate_token(&pending.receipt.token)?;
    if has_pending(registry)? {
        return Err(Failure::busy("a resource import is being recovered"));
    }
    receipt_dir(registry, true)?;
    update(registry, pending)
}

pub(super) fn update<T: Serialize>(registry: &Path, pending: &Pending<T>) -> Result<()> {
    write_record(registry, PENDING, pending)
}

fn clear(registry: &Path) -> Result<()> {
    fs::remove_file(registry.join(PENDING)).map_err(Failure::storage)?;
    sync_directory(registry)
}

pub(super) fn finish<T: Serialize>(registry: &Path, receipt: &Receipt<T>) -> Result<()> {
    validate_token(&receipt.token)?;
    let directory = receipt_dir(registry, true)?.expect("receipt directory was created");
    write_record(&directory, &format!("{}.json", receipt.token), receipt)?;
    clear(registry)
}

pub(super) fn recover<T: DeserializeOwned + Serialize>(
    registry: &Path,
    activate: impl FnOnce(&Pending<T>) -> Result<()>,
) -> Result<()> {
    let Some(pending) = pending::<T>(registry)? else {
        return Ok(());
    };
    if let Some(completed) = read::<T>(registry, &pending.receipt.token)? {
        if completed.delete_original != pending.receipt.delete_original {
            return Err(Failure::storage("resource import receipt options differ"));
        }
        // A crash can leave both the final receipt and the older intent on disk.
        sync_directory(&registry.join(RECEIPTS))?;
        return clear(registry);
    }
    activate(&pending)?;
    finish(registry, &pending.receipt)
}
