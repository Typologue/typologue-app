#[cfg(feature = "desktop-shell")]
pub mod dialog;
mod exchange;
#[cfg(test)]
#[path = "resource_install/exchange_tests.rs"]
mod exchange_tests;
pub mod hub;
pub mod inference;
mod journal;
mod original;
mod progress;
pub mod recordings;
pub mod releases;

use std::{
    collections::BTreeMap,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    Failure, Result,
    pack::{Manifest, Pack},
};
pub use progress::Status as ImportProgress;
use progress::{Stage, Work};

const RECORD: u64 = 512;
const MAX_ARCHIVE: u64 = 8 * 1024 * 1024 * 1024;
const MAX_MANIFEST: u64 = 2 * 1024 * 1024;
const DIRECTORY: &str = "installed-packs";
const ACTIVE: &str = "active-pack";
const ACTIVE_SET: &str = "active-packs";
pub(crate) const MOBILE_COPY_ARCHIVE: &str = "typologue-resource-import.archive";
pub(crate) const LEGACY_MOBILE_COPY_ARCHIVE: &str = "typologue-resource-import.typopack";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    token: String,
    filename: String,
    pack_id: String,
    revision: u32,
    source_bytes: u64,
    estimated_installed_bytes: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_installed_min_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    estimated_peak_additional_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    builds_database: Option<bool>,
    can_delete_original: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_removal: Option<&'static str>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pack_id: String,
    revision: u32,
    installed_bytes: u64,
    source_outcome: SourceOutcome,
    restart_required: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    LanguagePack,
    LanguageModel,
    TranslationModel,
    SpeechModel,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum SourceOutcome {
    NotRequested,
    Retained,
    Trashed,
    Deleted,
    Unconfirmed,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum ResourcePreview {
    Pack(Preview),
    Model(inference::Preview),
}

#[derive(Clone, Serialize)]
#[serde(untagged)]
pub enum ResourceInstalled {
    Pack(Installed),
    Model(inference::Installed),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    token: String,
    #[serde(default)]
    delete_original: bool,
}

#[derive(Deserialize)]
pub struct Token {
    token: String,
}

struct Staged {
    preview: Preview,
    archive: SourceArchive,
    identity: Metadata,
    signature: String,
    original: Option<ResourceOriginal>,
}

struct SourceArchive {
    file: File,
    path: Option<PathBuf>,
    // The file field closes before its temporary storage charge is released.
    _private_space: Option<PrivateArchiveSpace>,
}

impl SourceArchive {
    fn linked(file: File, path: &Path) -> Self {
        Self {
            file,
            path: Some(path.to_owned()),
            _private_space: None,
        }
    }
}

struct PrivateArchiveSpace {
    bytes: u64,
    total: Arc<Mutex<u64>>,
}

impl Drop for PrivateArchiveSpace {
    fn drop(&mut self) {
        *self
            .total
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) -= self.bytes;
    }
}

enum ResourceOriginal {
    Local(original::OriginalArchive),
    #[cfg(all(feature = "desktop-shell", target_os = "android"))]
    Android(crate::platform::android::ResourceDocument),
    #[cfg(all(feature = "desktop-shell", target_os = "ios"))]
    Ios(crate::platform::ios::ResourceDocument),
}

impl ResourceOriginal {
    fn removal(&self) -> Option<&'static str> {
        match self {
            Self::Local(_) => None,
            #[cfg(all(feature = "desktop-shell", target_os = "android"))]
            Self::Android(_) => Some("delete"),
            #[cfg(all(feature = "desktop-shell", target_os = "ios"))]
            Self::Ios(_) => None,
        }
    }

    fn remove(&self) -> SourceOutcome {
        match self {
            Self::Local(original) => original.move_to_trash(),
            #[cfg(all(feature = "desktop-shell", target_os = "android"))]
            Self::Android(original) => original.delete(),
            #[cfg(all(feature = "desktop-shell", target_os = "ios"))]
            Self::Ios(original) => original.move_to_trash(),
        }
    }
}

enum Phase {
    Preview(Staged),
    Inference(inference::Staged),
    Building { token: String, work: Arc<Work> },
    Installed(String, bool, ResourceInstalled),
}

#[derive(Default)]
pub struct Transfers {
    phase: Mutex<Option<Phase>>,
    private_archive_bytes: Arc<Mutex<u64>>,
}

impl Transfers {
    pub(crate) fn temporary_storage_bytes(
        &self,
        measure_files: impl FnOnce() -> Result<u64>,
    ) -> Result<u64> {
        let detached = self
            .private_archive_bytes
            .lock()
            .map_err(Failure::storage)?;
        Ok(measure_files()? + *detached)
    }

    #[cfg(all(test, unix))]
    fn private_archive_bytes(&self) -> u64 {
        *self.private_archive_bytes.lock().unwrap()
    }

    #[cfg(test)]
    pub fn stage(&self, path: &Path) -> Result<Preview> {
        self.stage_expected(path, None)
    }

    pub fn stage_resource(
        &self,
        root: &Path,
        path: &Path,
        expected_pack_id: Option<&str>,
        expected_kind: Option<Kind>,
        expected_variant: Option<&str>,
    ) -> Result<ResourcePreview> {
        let extension = path.extension().and_then(|value| value.to_str());
        if extension.is_some_and(|value| value.eq_ignore_ascii_case("gguf")) {
            if expected_pack_id.is_some()
                || matches!(
                    expected_kind,
                    Some(Kind::LanguagePack | Kind::TranslationModel | Kind::SpeechModel)
                )
            {
                return Err(Failure::invalid("select a language model GGUF file"));
            }
            let staged = inference::Staged::open_gguf(root, path, expected_kind)?;
            return self.remember_model(staged);
        }
        if extension.is_some_and(|value| value.eq_ignore_ascii_case("tar")) {
            if expected_pack_id.is_some() || expected_kind == Some(Kind::LanguagePack) {
                return Err(Failure::invalid("select a language pack archive"));
            }
            let staged = inference::Staged::open(root, path, expected_kind, expected_variant)?;
            return self.remember_model(staged);
        }
        if matches!(
            expected_kind,
            Some(Kind::LanguageModel | Kind::TranslationModel | Kind::SpeechModel)
        ) {
            return Err(Failure::invalid("select a model companion archive"));
        }
        self.stage_expected(path, expected_pack_id)
            .map(ResourcePreview::Pack)
    }

    fn stage_expected(&self, path: &Path, expected_pack_id: Option<&str>) -> Result<Preview> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            const O_NONBLOCK: i32 = 0o4000;
            options.custom_flags(O_NONBLOCK);
        }
        let archive = options.open(path).map_err(Failure::storage)?;
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Failure::invalid("invalid archive filename"))?;
        self.stage_pack(
            SourceArchive::linked(archive, path),
            filename,
            expected_pack_id,
            None,
        )
    }

    #[cfg(any(
        all(test, unix),
        all(
            feature = "desktop-shell",
            any(target_os = "android", target_os = "ios")
        )
    ))]
    fn stage_private_copy(
        &self,
        path: &Path,
        filename: &str,
        expected_pack_id: Option<&str>,
        original: Option<ResourceOriginal>,
    ) -> Result<Preview> {
        if !mobile_filename_matches(filename, ".typopack") {
            return Err(Failure::invalid("select a .typopack language pack"));
        }
        let archive = self.open_private_copy(path)?;
        self.stage_pack(archive, filename, expected_pack_id, original)
    }

    #[cfg(any(
        all(test, unix),
        all(
            feature = "desktop-shell",
            any(target_os = "android", target_os = "ios")
        )
    ))]
    fn stage_private_model(
        &self,
        root: &Path,
        path: &Path,
        filename: &str,
        expected_kind: Option<Kind>,
        expected_variant: Option<&str>,
        original: Option<ResourceOriginal>,
    ) -> Result<ResourcePreview> {
        let staged = if mobile_filename_matches(filename, ".gguf") {
            inference::Staged::open_gguf_archive(
                root,
                self.open_private_copy(path)?,
                filename,
                expected_kind,
                original,
            )?
        } else if mobile_filename_matches(filename, ".tar") {
            inference::Staged::open_archive(
                root,
                self.open_private_copy(path)?,
                filename,
                expected_kind,
                expected_variant,
                original,
            )?
        } else {
            return Err(Failure::invalid("select a .tar or .gguf model resource"));
        };
        self.remember_model(staged)
    }

    fn remember_model(&self, staged: inference::Staged) -> Result<ResourcePreview> {
        let preview = staged.preview.clone();
        self.remember_preview(Phase::Inference(staged))?;
        Ok(ResourcePreview::Model(preview))
    }

    #[cfg(any(
        all(test, unix),
        all(
            feature = "desktop-shell",
            any(target_os = "android", target_os = "ios")
        )
    ))]
    fn open_private_copy(&self, path: &Path) -> Result<SourceArchive> {
        let file = File::open(path).map_err(Failure::storage)?;
        let bytes = file.metadata().map_err(Failure::storage)?.len();
        // Inventory reads see either the linked file or the retained handle during this handoff.
        let mut detached = self
            .private_archive_bytes
            .lock()
            .map_err(Failure::storage)?;
        fs::remove_file(path).map_err(Failure::storage)?;
        *detached += bytes;
        Ok(SourceArchive {
            file,
            path: None,
            _private_space: Some(PrivateArchiveSpace {
                bytes,
                total: Arc::clone(&self.private_archive_bytes),
            }),
        })
    }

    fn stage_pack(
        &self,
        mut archive: SourceArchive,
        filename: &str,
        expected_pack_id: Option<&str>,
        original: Option<ResourceOriginal>,
    ) -> Result<Preview> {
        let metadata = archive.file.metadata().map_err(Failure::storage)?;
        let source_bytes = metadata.len();
        if !metadata.is_file() || !(RECORD..=MAX_ARCHIVE).contains(&source_bytes) {
            return Err(Failure::invalid(
                "resource archive is outside the supported size range",
            ));
        }
        let scan = process(&mut archive.file, source_bytes, None, None)?;
        let builds_database = scan.estimate.is_some();
        let path = archive.path.as_deref();
        check_source(path, &archive.file, &metadata, builds_database)?;
        if expected_pack_id.is_some_and(|expected| expected != scan.id) {
            return Err(Failure::new(
                "resource_wrong_pack",
                false,
                "the archive belongs to a different language pack",
            ));
        }
        let original = original.or_else(|| {
            path.and_then(|path| original::OriginalArchive::prepare(path, &archive.file, &metadata))
                .map(ResourceOriginal::Local)
        });
        let can_delete_original = original.is_some();
        let preview = Preview {
            token: new_token()?,
            filename: filename.into(),
            pack_id: scan.id,
            revision: scan.revision,
            source_bytes,
            estimated_installed_bytes: scan.bytes,
            estimated_installed_min_bytes: scan.estimate.as_ref().map(|value| value.minimum),
            estimated_peak_additional_bytes: scan.estimate.as_ref().map(|value| value.peak),
            builds_database: builds_database.then_some(true),
            can_delete_original,
            original_removal: original.as_ref().and_then(ResourceOriginal::removal),
        };
        self.remember_preview(Phase::Preview(Staged {
            preview: preview.clone(),
            archive,
            identity: metadata,
            signature: scan.signature,
            original,
        }))?;
        Ok(preview)
    }

    fn remember_preview(&self, preview: Phase) -> Result<()> {
        let mut state = self.phase.lock().map_err(Failure::storage)?;
        if matches!(*state, Some(Phase::Building { .. })) {
            return Err(Failure::busy("resource import is already running"));
        }
        *state = Some(preview);
        Ok(())
    }

    pub fn cancel(&self, request: Token) -> Result<bool> {
        let mut state = self.phase.lock().map_err(Failure::storage)?;
        let matching = match state.as_ref() {
            Some(Phase::Preview(staged)) => staged.preview.token == request.token,
            Some(Phase::Inference(staged)) => staged.preview.token == request.token,
            Some(Phase::Building { token, work }) if token == &request.token => {
                return work.cancel();
            }
            _ => false,
        };
        if matching {
            *state = None;
            return Ok(true);
        }
        Ok(false)
    }

    pub fn progress(&self, request: Token) -> Result<Option<ImportProgress>> {
        journal::validate_token(&request.token)?;
        let state = self.phase.lock().map_err(Failure::storage)?;
        match state.as_ref() {
            Some(Phase::Building { token, work }) if token == &request.token => {
                work.status().map(Some)
            }
            _ => Ok(None),
        }
    }

    #[cfg(test)]
    fn install(&self, root: &Path, request: Commit) -> Result<Installed> {
        match self.commit(root, inference::Running::default(), request)? {
            ResourceInstalled::Pack(release) => Ok(release),
            ResourceInstalled::Model(_) => panic!("expected a language pack"),
        }
    }

    pub fn commit(
        &self,
        root: &Path,
        running: inference::Running<'_>,
        request: Commit,
    ) -> Result<ResourceInstalled> {
        if let Some(receipt) = import_receipt(root, &request.token)? {
            if receipt.delete_original != request.delete_original {
                return Err(Failure::invalid("the import request changed"));
            }
            return Ok(receipt.result);
        }
        let mut state = self.phase.lock().map_err(Failure::storage)?;
        if let Some(Phase::Installed(token, removal, installed)) = state.as_ref()
            && token == &request.token
        {
            if *removal != request.delete_original {
                return Err(Failure::invalid("the import request changed"));
            }
            return Ok(installed.clone());
        }
        if matches!(state.as_ref(), Some(Phase::Inference(staged)) if staged.preview.token == request.token)
        {
            let Some(Phase::Inference(mut staged)) = state.take() else {
                unreachable!("checked model preview state");
            };
            let work = Arc::new(Work::new(staged.preview.source_bytes));
            *state = Some(Phase::Building {
                token: request.token.clone(),
                work: Arc::clone(&work),
            });
            drop(state);
            let result = staged
                .commit(root, running, request.delete_original, &work)
                .map(ResourceInstalled::Model);
            let mut state = self.phase.lock().map_err(Failure::storage)?;
            *state = match &result {
                Ok(installed) => Some(Phase::Installed(
                    request.token,
                    request.delete_original,
                    installed.clone(),
                )),
                Err(_) if work.is_cancelled() => None,
                Err(_) => Some(Phase::Inference(staged)),
            };
            work.check_cancelled()?;
            return result;
        }
        if matches!(state.as_ref(), Some(Phase::Building { .. })) {
            return Err(Failure::busy("resource import is already running"));
        }
        if !matches!(state.as_ref(), Some(Phase::Preview(staged)) if staged.preview.token == request.token)
        {
            return Err(Failure::invalid("resource import preview expired"));
        }
        let Some(Phase::Preview(mut staged)) = state.take() else {
            unreachable!("checked pack preview state");
        };
        let work = Arc::new(Work::new(staged.preview.source_bytes));
        *state = Some(Phase::Building {
            token: request.token.clone(),
            work: Arc::clone(&work),
        });
        drop(state);

        let result = (|| {
            let prepared = prepare_pack(root, &mut staged, &work)?;
            let _registry = releases::registry_lock(root)?;
            work.check_cancelled()?;
            let release = inspect_destination(root, &prepared)?;
            work.advance(Stage::Publishing)?;
            let installed = ResourceInstalled::Pack(publish_pack(
                root, &staged, prepared, release, &request, &work,
            )?);
            let mut state = self.phase.lock().map_err(Failure::storage)?;
            *state = Some(Phase::Installed(
                request.token.clone(),
                request.delete_original,
                installed.clone(),
            ));
            Ok(installed)
        })();
        if result.is_err() {
            let mut state = self.phase.lock().map_err(Failure::storage)?;
            if matches!(state.as_ref(), Some(Phase::Building { token, .. }) if token == &request.token)
            {
                *state = (!work.is_cancelled()).then_some(Phase::Preview(staged));
            }
            work.check_cancelled()?;
        }
        result
    }

    pub fn completed_result(
        &self,
        root: &Path,
        request: Token,
    ) -> Result<Option<ResourceInstalled>> {
        if let Some(receipt) = import_receipt(root, &request.token)? {
            return Ok(Some(receipt.result));
        }
        let state = self.phase.lock().map_err(Failure::storage)?;
        if matches!(state.as_ref(), Some(Phase::Building { token, .. }) if token == &request.token)
        {
            return Err(Failure::busy("resource import is already running"));
        }
        drop(state);
        Ok(import_receipt(root, &request.token)?.map(|receipt| receipt.result))
    }
}

#[cfg(any(
    all(test, unix),
    all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    )
))]
pub(crate) fn mobile_filename_matches(filename: &str, extension: &str) -> bool {
    filename.len() <= 1024
        && !filename
            .chars()
            .any(|ch| ch.is_control() || matches!(ch, '/' | '\\'))
        && filename.to_ascii_lowercase().ends_with(extension)
}

fn import_receipt(root: &Path, token: &str) -> Result<Option<journal::Receipt<ResourceInstalled>>> {
    let directory = root.join(DIRECTORY);
    journal::validate_token(token)?;
    if journal::pending::<Installed>(&directory)?
        .is_some_and(|pending| pending.receipt.token == token)
    {
        let _registry = releases::try_registry_lock(root)?
            .ok_or_else(|| Failure::busy("resource import is already running"))?;
    }
    if let Some(receipt) = journal::read::<Installed>(&directory, token)? {
        return Ok(Some(journal::Receipt {
            token: receipt.token,
            delete_original: receipt.delete_original,
            result: ResourceInstalled::Pack(receipt.result),
        }));
    }
    Ok(
        inference::import_receipt(root, token)?.map(|receipt| journal::Receipt {
            token: receipt.token,
            delete_original: receipt.delete_original,
            result: ResourceInstalled::Model(receipt.result),
        }),
    )
}

struct PreparedPack {
    cleanup: Staging,
    scan: Scan,
}

struct ReleaseDestination {
    key: String,
    path: PathBuf,
    fingerprint: String,
    exists: bool,
}

fn prepare_pack(root: &Path, staged: &mut Staged, work: &Work) -> Result<PreparedPack> {
    work.check_cancelled()?;
    verify_pack_source(staged)?;
    let installs = root.join(DIRECTORY);
    let stage = installs.join(format!(".stage-{}", new_token()?));
    {
        let _registry = releases::registry_lock(root)?;
        work.check_cancelled()?;
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&stage).map_err(Failure::storage)?;
    }
    let cleanup = Staging(Some(stage.clone()));
    let scan = process(
        &mut staged.archive.file,
        staged.preview.source_bytes,
        Some(&stage),
        Some(work),
    )?;
    verify_pack_source(staged)?;
    if scan.signature != staged.signature {
        return Err(changed_source());
    }
    work.advance(Stage::Verifying)?;
    validate(&stage)?;
    #[cfg(unix)]
    sync_published_release(root, &installs, &stage).map_err(Failure::storage)?;
    Ok(PreparedPack { cleanup, scan })
}

fn inspect_destination(root: &Path, prepared: &PreparedPack) -> Result<ReleaseDestination> {
    let stage = prepared.cleanup.0.as_deref().expect("active staging path");
    let key = format!("{}@{}", prepared.scan.id, prepared.scan.revision);
    let path = root.join(DIRECTORY).join(&key);
    let exists = match fs::symlink_metadata(&path) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(Failure::invalid(
                    "installed release path is not a directory",
                ));
            }
            let mut existing_manifest = Vec::new();
            File::open(path.join("manifest.json"))
                .map_err(Failure::storage)?
                .take(MAX_MANIFEST + 1)
                .read_to_end(&mut existing_manifest)
                .map_err(Failure::storage)?;
            if existing_manifest
                != fs::read(stage.join("manifest.json")).map_err(Failure::storage)?
            {
                return Err(Failure::invalid(
                    "a different pack uses this release identity",
                ));
            }
            validate(&path)?;
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(Failure::storage(error)),
    };
    let fingerprint = pack_paths(stage)?.fingerprint;
    Ok(ReleaseDestination {
        key,
        path,
        fingerprint,
        exists,
    })
}

fn publish_pack(
    root: &Path,
    staged: &Staged,
    prepared: PreparedPack,
    release: ReleaseDestination,
    request: &Commit,
    work: &Work,
) -> Result<Installed> {
    let PreparedPack { mut cleanup, scan } = prepared;
    let installs = root.join(DIRECTORY);
    verify_pack_source(staged)?;
    if !release.exists {
        let stage = cleanup.0.as_deref().expect("active staging path");
        fs::rename(stage, &release.path).map_err(Failure::storage)?;
        cleanup.0 = Some(release.path.clone());
        #[cfg(unix)]
        File::open(&installs)
            .and_then(|directory| directory.sync_all())
            .map_err(Failure::storage)?;
    }
    let result = Installed {
        pack_id: scan.id,
        revision: scan.revision,
        installed_bytes: scan.bytes,
        source_outcome: source_retention(request.delete_original),
        restart_required: true,
    };
    let mut pending = journal::Pending {
        selection: release.key,
        fingerprint: release.fingerprint,
        receipt: journal::Receipt {
            token: request.token.clone(),
            delete_original: request.delete_original,
            result,
        },
    };
    let intent = journal::begin(&installs, &pending);
    if !release.exists && (intent.is_ok() || !matches!(journal::has_pending(&installs), Ok(false)))
    {
        // The release belongs to recovery once the intent can be observed.
        cleanup.0 = None;
    }
    intent?;
    set_active(root, &pending.selection)?;
    journal::sync_directory(root)?;
    if request.delete_original
        && let Some(archive) = &staged.original
    {
        pending.receipt.result.source_outcome = SourceOutcome::Unconfirmed;
        journal::update(&installs, &pending)?;
        work.advance(Stage::RemovingOriginal)?;
        pending.receipt.result.source_outcome = archive.remove();
    }
    journal::finish(&installs, &pending.receipt)?;
    Ok(pending.receipt.result)
}

fn changed_source() -> Failure {
    Failure::new(
        "resource_changed",
        true,
        "selected archive changed after review",
    )
}

fn verify_pack_source(staged: &Staged) -> Result<()> {
    check_source(
        staged.archive.path.as_deref(),
        &staged.archive.file,
        &staged.identity,
        staged.preview.builds_database == Some(true),
    )
}

fn check_source(
    path: Option<&Path>,
    archive: &File,
    identity: &Metadata,
    regular: bool,
) -> Result<()> {
    if let Some(path) = path {
        let unchanged = if regular {
            matches_original(path, identity)
        } else {
            fs::metadata(path)
                .is_ok_and(|current| current.is_file() && same_source(&current, identity))
        };
        if !unchanged {
            return Err(changed_source());
        }
    }
    let open = archive.metadata().map_err(|_| changed_source())?;
    if same_source(&open, identity) {
        Ok(())
    } else {
        Err(changed_source())
    }
}

pub(crate) fn matches_original(path: &Path, identity: &Metadata) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|current| current.is_file() && same_source(&current, identity))
}

pub(crate) fn same_source(left: &Metadata, right: &Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        left.dev() == right.dev()
            && left.ino() == right.ino()
            && left.len() == right.len()
            && left.mtime() == right.mtime()
            && left.mtime_nsec() == right.mtime_nsec()
            && left.ctime() == right.ctime()
            && left.ctime_nsec() == right.ctime_nsec()
    }
    #[cfg(not(unix))]
    {
        left.len() == right.len()
            && left.modified().ok() == right.modified().ok()
            && left.created().ok() == right.created().ok()
    }
}

fn source_retention(requested: bool) -> SourceOutcome {
    if requested {
        SourceOutcome::Retained
    } else {
        SourceOutcome::NotRequested
    }
}

#[cfg(unix)]
fn sync_published_release(root: &Path, installs: &Path, destination: &Path) -> io::Result<()> {
    let mut directories = vec![destination.to_owned()];
    while let Some(directory) = directories.pop() {
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            if entry.file_type()?.is_dir() {
                directories.push(entry.path());
            }
        }
        File::open(directory)?.sync_all()?;
    }
    File::open(installs)?.sync_all()?;
    File::open(root)?.sync_all()
}

struct Staging(Option<PathBuf>);

impl Drop for Staging {
    fn drop(&mut self) {
        if let Some(path) = &self.0
            && let Err(error) = fs::remove_dir_all(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            eprintln!("remove staged resource data: {error}");
        }
    }
}

fn validate(root: &Path) -> Result<()> {
    let pack = Pack::open(root)?;
    if pack.has_dictionary() {
        let db = pack.dictionary()?;
        db.execute_batch("PRAGMA trusted_schema = OFF;")
            .map_err(Failure::pack)?;
        crate::review::prepare_lookup(&db)?;
        let integrity: String = db
            .query_row("PRAGMA quick_check(1)", [], |row| row.get(0))
            .map_err(Failure::pack)?;
        if integrity != "ok" {
            return Err(Failure::pack("the pack dictionary is corrupt"));
        }
    }
    Ok(())
}

#[cfg(test)]
pub fn active(root: &Path) -> Result<Option<PathBuf>> {
    Ok(active_key(root)?.map(|key| root.join(DIRECTORY).join(key)))
}

fn parse_active_key(raw: &str) -> Result<String> {
    let key = raw.trim();
    let Some((id, revision)) = key.split_once('@') else {
        return Err(Failure::pack("invalid active pack marker"));
    };
    if !valid_id(id)
        || !revision
            .parse::<u32>()
            .is_ok_and(|value| value > 0 && value.to_string() == revision)
    {
        return Err(Failure::pack("invalid active pack marker"));
    }
    Ok(key.to_owned())
}

fn active_keys(root: &Path) -> Result<Vec<String>> {
    match fs::read_to_string(root.join(ACTIVE_SET)) {
        Ok(value) => {
            let mut keys = Vec::new();
            for line in value.lines() {
                let trimmed = line.trim();
                if trimmed.is_empty() {
                    continue;
                }
                let parsed = parse_active_key(trimmed)?;
                if !keys.contains(&parsed) {
                    keys.push(parsed);
                }
            }
            return Ok(keys);
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(Failure::storage(error)),
    }
    match fs::read_to_string(root.join(ACTIVE)) {
        Ok(value) => Ok(vec![parse_active_key(&value)?]),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(Failure::storage(error)),
    }
}

#[cfg(test)]
fn active_key(root: &Path) -> Result<Option<String>> {
    Ok(active_keys(root)?.into_iter().next())
}

fn set_active(root: &Path, key: &str) -> Result<()> {
    let parsed = parse_active_key(key)?;
    let (pack_id, _) = parsed.split_once('@').expect("validated key");
    let mut keys = active_keys(root).unwrap_or_default();
    keys.retain(|existing| existing.split_once('@').map(|(id, _)| id) != Some(pack_id));
    keys.push(parsed);
    keys.sort();
    write_marker(root, ACTIVE_SET, &keys.join("\n"))?;
    if let Err(error) = fs::remove_file(root.join(ACTIVE))
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(Failure::storage(error));
    }
    Ok(())
}

fn clear_active(root: &Path) -> Result<()> {
    for name in [ACTIVE_SET, ACTIVE] {
        if let Err(error) = fs::remove_file(root.join(name))
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(Failure::storage(error));
        }
    }
    Ok(())
}

fn write_marker(root: &Path, name: &str, key: &str) -> Result<()> {
    let staging = root.join(format!(".{name}-{}", new_token()?));
    let result = (|| -> Result<()> {
        let mut marker = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&staging)
            .map_err(Failure::storage)?;
        marker.write_all(key.as_bytes()).map_err(Failure::storage)?;
        marker.sync_all().map_err(Failure::storage)?;
        drop(marker);
        fs::rename(&staging, root.join(name)).map_err(Failure::storage)
    })();
    if result.is_err()
        && let Err(error) = fs::remove_file(&staging)
        && error.kind() != io::ErrorKind::NotFound
    {
        eprintln!("remove staged pack marker: {error}");
    }
    result
}

fn new_token() -> Result<String> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(Failure::storage)?
        .as_nanos();
    Ok(format!("{}-{millis}-{counter}", std::process::id()))
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 100
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

pub struct InstalledPaths {
    pub key: String,
    pub pack_id: String,
    pub pack_kind: Option<String>,
    pub revision: u32,
    pub languages: Vec<String>,
    pub contents: Vec<&'static str>,
    pub root: PathBuf,
    pub fingerprint: String,
    pub files: Vec<(PathBuf, bool)>,
}

fn pack_paths(root: &Path) -> Result<InstalledPaths> {
    let root = root.canonicalize().map_err(Failure::storage)?;
    let manifest = root.join("manifest.json");
    let input = File::open(&manifest).map_err(Failure::pack)?;
    let mut bytes = Vec::new();
    input
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut bytes)
        .map_err(Failure::pack)?;
    if bytes.len() as u64 > MAX_MANIFEST {
        return Err(Failure::pack("installed resource manifest is too large"));
    }
    let release: Manifest = serde_json::from_slice(&bytes).map_err(Failure::pack)?;
    if !valid_id(&release.id) || release.revision == 0 {
        return Err(Failure::pack("invalid installed resource identity"));
    }
    let key = format!("{}@{}", release.id, release.revision);
    let mut files = vec![(manifest, false)];
    for file in &release.files {
        let path = root
            .join(&file.path)
            .canonicalize()
            .map_err(Failure::pack)?;
        if !path.starts_with(&root) || !path.is_file() {
            return Err(Failure::pack(
                "installed resource payload falls outside its pack",
            ));
        }
        files.push((path, file.kind == "voice"));
    }
    let mut languages = release
        .tracks
        .into_iter()
        .map(|track| track.target)
        .collect::<Vec<_>>();
    languages.sort();
    languages.dedup();
    let contents: Vec<&'static str> = [
        "dictionary",
        "curriculum",
        "works",
        "grammar",
        "classification",
        "translations",
        "morphology",
        "romaji",
        "voice",
    ]
    .into_iter()
    .filter(|kind| release.files.iter().any(|file| file.kind == *kind))
    .collect();
    let pack_kind = release.pack_kind.or_else(|| {
        let has_dict = contents.contains(&"dictionary");
        let has_corpus = contents.contains(&"curriculum") || contents.contains(&"works");
        match (has_dict, has_corpus) {
            (true, false) => Some("language".into()),
            (false, true) => Some("corpus".into()),
            _ => None,
        }
    });
    Ok(InstalledPaths {
        key,
        pack_id: release.id,
        pack_kind,
        revision: release.revision,
        languages,
        contents,
        root,
        fingerprint: format!("{:x}", Sha256::digest(bytes)),
        files,
    })
}

pub fn installed_paths(root: &Path) -> Result<Vec<InstalledPaths>> {
    let releases = match fs::read_dir(root.join(DIRECTORY)) {
        Ok(releases) => releases,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::storage(error)),
    };
    let mut installed = Vec::new();
    for item in releases {
        let item = item.map_err(Failure::storage)?;
        if !item.file_type().map_err(Failure::storage)?.is_dir()
            || item.file_name().to_string_lossy().starts_with('.')
        {
            continue;
        }
        let paths = match pack_paths(&item.path()) {
            Ok(paths) => paths,
            Err(error) => {
                eprintln!("read installed language pack: {error}");
                continue;
            }
        };
        if item.file_name() != paths.key.as_str() {
            eprintln!(
                "installed resource identity does not match its path: {}",
                item.path().display()
            );
            continue;
        }
        installed.push(paths);
    }
    installed.sort_by(|left, right| left.key.cmp(&right.key));
    Ok(installed)
}

struct FileHeader {
    name: String,
    length: u64,
    directory: bool,
    raw_hash: Option<[u8; 32]>,
}

fn text(field: &[u8]) -> Result<&str> {
    let value = field.split(|byte| *byte == 0).next().unwrap_or_default();
    std::str::from_utf8(value).map_err(Failure::pack)
}

fn octal(field: &[u8]) -> Result<u64> {
    let value = text(field)?.trim();
    u64::from_str_radix(value, 8).map_err(Failure::pack)
}

fn header(
    archive: &mut (impl Read + Seek),
    archive_size: u64,
    companion: bool,
) -> Result<Option<FileHeader>> {
    let mut bytes = [0u8; RECORD as usize];
    archive.read_exact(&mut bytes).map_err(Failure::pack)?;
    if bytes.iter().all(|byte| *byte == 0) {
        archive.read_exact(&mut bytes).map_err(Failure::pack)?;
        if bytes.iter().any(|byte| *byte != 0) {
            return Err(Failure::pack("invalid resource archive terminator"));
        }
        let position = archive.stream_position().map_err(Failure::pack)?;
        let mut remaining = archive_size
            .checked_sub(position)
            .ok_or_else(|| Failure::pack("invalid resource archive length"))?;
        let mut trailing = [0u8; 4096];
        while remaining > 0 {
            let amount = remaining.min(trailing.len() as u64) as usize;
            archive
                .read_exact(&mut trailing[..amount])
                .map_err(Failure::pack)?;
            if trailing[..amount].iter().any(|byte| *byte != 0) {
                return Err(Failure::pack("unexpected trailing archive payload"));
            }
            remaining -= amount as u64;
        }
        return Ok(None);
    }
    let checksum = octal(&bytes[148..156])?;
    let measured: u64 = bytes
        .iter()
        .enumerate()
        .map(|(index, byte)| {
            u64::from(if (148..156).contains(&index) {
                b' '
            } else {
                *byte
            })
        })
        .sum();
    let gnu = companion && &bytes[257..265] == b"ustar  \0";
    let directory = companion && bytes[156] == b'5';
    let valid_type = directory || matches!(bytes[156], 0 | b'0');
    if checksum != measured
        || (!gnu && &bytes[257..263] != b"ustar\0")
        || !valid_type
        || (companion && bytes[157..257].iter().any(|byte| *byte != 0))
    {
        return Err(Failure::pack("unsupported resource archive record"));
    }
    let mut leaf = text(&bytes[..100])?;
    if directory {
        leaf = leaf.strip_suffix('/').unwrap_or(leaf);
    }
    let prefix = if gnu { "" } else { text(&bytes[345..500])? };
    let name = if prefix.is_empty() {
        leaf.to_owned()
    } else {
        format!("{prefix}/{leaf}")
    };
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'_' | b'.'))
        || name
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'))
        || !Path::new(&name)
            .components()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err(Failure::pack("invalid resource archive path"));
    }
    Ok(Some(FileHeader {
        name,
        length: octal(&bytes[124..136])?,
        directory,
        raw_hash: companion.then(|| Sha256::digest(bytes).into()),
    }))
}

struct Scan {
    id: String,
    revision: u32,
    bytes: u64,
    signature: String,
    estimate: Option<exchange::Estimate>,
}

struct ArchiveReader<'a> {
    file: progress::Reader<'a, &'a mut File>,
    digest: Sha256,
}

impl Read for ArchiveReader<'_> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.file.read(bytes)?;
        self.digest.update(&bytes[..count]);
        Ok(count)
    }
}

impl Seek for ArchiveReader<'_> {
    fn seek(&mut self, position: SeekFrom) -> io::Result<u64> {
        if position != SeekFrom::Current(0) {
            return Err(io::Error::other(
                "resource archive reader only supports position queries",
            ));
        }
        Ok(self.file.position)
    }
}

fn process(
    file: &mut File,
    length: u64,
    destination: Option<&Path>,
    work: Option<&Work>,
) -> Result<Scan> {
    file.seek(SeekFrom::Start(0)).map_err(Failure::pack)?;
    let mut archive = ArchiveReader {
        file: progress::Reader::new(file, work, 0),
        digest: Sha256::new(),
    };
    let manifest = header(&mut archive, length, false)?
        .ok_or_else(|| Failure::pack("missing resource manifest"))?;
    if manifest.name != "manifest.json" || !(1..=MAX_MANIFEST).contains(&manifest.length) {
        return Err(Failure::pack(
            "the archive must start with its pack manifest",
        ));
    }
    let mut manifest_bytes = vec![0; manifest.length as usize];
    archive
        .read_exact(&mut manifest_bytes)
        .map_err(Failure::pack)?;
    #[derive(Deserialize)]
    struct Format {
        format: Option<String>,
    }
    let marker: Format = serde_json::from_slice(&manifest_bytes).map_err(Failure::pack)?;
    let mut remaining = BTreeMap::new();
    let (id, revision, exchange) = if marker.format.as_deref() == Some(exchange::FORMAT) {
        let exchange = exchange::Manifest::parse(&manifest_bytes)?;
        for item in &exchange.files {
            if remaining
                .insert(item.path.clone(), (item.bytes, item.sha256.clone()))
                .is_some()
            {
                return Err(Failure::pack("duplicate pack payload"));
            }
        }
        let dataset = exchange.dataset();
        remaining.insert(
            dataset.path.clone(),
            (dataset.bytes, dataset.sha256.clone()),
        );
        (exchange.id.clone(), exchange.revision, Some(exchange))
    } else {
        let info: Manifest = serde_json::from_slice(&manifest_bytes).map_err(Failure::pack)?;
        if info.schema_version != 1 || !valid_id(&info.id) || info.revision == 0 {
            return Err(Failure::pack("incompatible language pack"));
        }
        for payload in info.files {
            if remaining
                .insert(payload.path, (payload.bytes, payload.sha256))
                .is_some()
            {
                return Err(Failure::pack("duplicate pack payload"));
            }
        }
        (info.id, info.revision, None)
    };
    let mut bytes = 0;
    let mut built = None;
    skip_padding(&mut archive, manifest.length, length)?;
    while let Some(member) = header(&mut archive, length, false)? {
        let (declared_bytes, expected_checksum) = remaining
            .remove(&member.name)
            .ok_or_else(|| Failure::pack("unlisted archive file"))?;
        let end = archive
            .stream_position()
            .map_err(Failure::pack)?
            .checked_add(member.length);
        if declared_bytes != member.length || end.is_none_or(|end| end > length) {
            return Err(Failure::pack("invalid resource payload length"));
        }
        let mut source = Read::by_ref(&mut archive).take(member.length);
        if let Some(exchange) = exchange
            .as_ref()
            .filter(|info| info.dataset().path == member.name)
        {
            built = Some(exchange::process_dictionary(
                exchange,
                &mut source,
                destination,
            )?);
        } else {
            copy_pack_payload(&mut source, &member, &expected_checksum, destination)?;
            bytes += member.length;
        }
        skip_padding(&mut archive, member.length, length)?;
    }
    if !remaining.is_empty() {
        return Err(Failure::pack("resource archive is incomplete"));
    }
    if let Some(work) = work {
        work.check_cancelled()?;
    }
    let signature = format!("{:x}", archive.digest.finalize());
    let mut estimate = None;
    if let Some(exchange) = exchange {
        let built = built.ok_or_else(|| Failure::pack("missing exchange dictionary"))?;
        let manifest_allowance = manifest.length + 4096;
        estimate = Some(exchange::Estimate {
            minimum: bytes + built.estimate.minimum,
            maximum: bytes + manifest_allowance + built.estimate.maximum,
            peak: bytes + manifest_allowance + built.estimate.peak,
        });
        if let Some(root) = destination {
            let dictionary = built.payload.expect("compiled dictionary");
            bytes += dictionary.bytes;
            bytes += exchange.write_installed_manifest(root, dictionary, &signature, length)?;
        } else {
            bytes += manifest_allowance + built.estimate.maximum;
        }
    } else {
        bytes += manifest.length;
        if let Some(root) = destination {
            let mut file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(root.join("manifest.json"))
                .map_err(Failure::storage)?;
            file.write_all(&manifest_bytes).map_err(Failure::storage)?;
            file.sync_all().map_err(Failure::storage)?;
        }
    }
    Ok(Scan {
        id,
        revision,
        bytes,
        signature,
        estimate,
    })
}

fn copy_pack_payload(
    source: &mut impl Read,
    member: &FileHeader,
    expected_checksum: &str,
    destination: Option<&Path>,
) -> Result<()> {
    let mut digest = Sha256::new();
    let written = if let Some(root) = destination {
        let path = root.join(&member.name);
        fs::create_dir_all(path.parent().expect("archive payload parent"))
            .map_err(Failure::storage)?;
        let output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(Failure::storage)?;
        let mut output = io::BufWriter::new(output);
        let copied = io::copy(source, &mut CopyAndHash(&mut output, &mut digest))
            .map_err(Failure::storage)?;
        output.flush().map_err(Failure::storage)?;
        output.get_ref().sync_all().map_err(Failure::storage)?;
        copied
    } else {
        io::copy(source, &mut digest).map_err(Failure::pack)?
    };
    if written != member.length || format!("{:x}", digest.finalize()) != expected_checksum {
        return Err(Failure::pack(
            "resource payload checksum differs from the manifest",
        ));
    }
    Ok(())
}

fn skip_padding(archive: &mut (impl Read + Seek), size: u64, archive_size: u64) -> Result<()> {
    let padding = (RECORD - size % RECORD) % RECORD;
    let next = archive.stream_position().map_err(Failure::pack)? + padding;
    if next + 2 * RECORD > archive_size {
        return Err(Failure::pack("truncated resource archive"));
    }
    let mut bytes = [0u8; RECORD as usize];
    let padding = &mut bytes[..padding as usize];
    archive.read_exact(padding).map_err(Failure::pack)?;
    if padding.iter().any(|byte| *byte != 0) {
        return Err(Failure::pack("invalid resource archive padding"));
    }
    Ok(())
}

struct CopyAndHash<'a, W>(&'a mut W, &'a mut Sha256);

impl<W: Write> Write for CopyAndHash<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.0.write(bytes)?;
        self.1.update(&bytes[..written]);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    pub(super) fn append(output: &mut File, name: &str, data: &[u8]) {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let size = format!("{:011o}\0", data.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum = header.iter().map(|byte| u32::from(*byte)).sum::<u32>();
        header[148..156].copy_from_slice(format!("{checksum:06o}\0 ").as_bytes());
        output.write_all(&header).unwrap();
        output.write_all(data).unwrap();
        output
            .write_all(&[0; 512][..(512 - data.len() % 512) % 512])
            .unwrap();
    }

    #[test]
    fn installs_verified_archive_and_preserves_source_on_cancel_and_failure() {
        let root =
            std::env::temp_dir().join(format!("typologue-resource-test-{}", new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Staging(Some(root.clone()));
        let Some(source_root) = crate::optional_single_corpus_pack() else {
            return;
        };
        let file = root.join("starter.typopack");
        let mut archive = File::create(&file).unwrap();
        let mut manifest: Value =
            serde_json::from_slice(&fs::read(source_root.join("manifest.json")).unwrap()).unwrap();
        manifest["id"] = Value::String("test-language-pack".into());
        append(
            &mut archive,
            "manifest.json",
            &serde_json::to_vec(&manifest).unwrap(),
        );
        for item in manifest["files"].as_array().unwrap() {
            let path = item["path"].as_str().unwrap();
            append(
                &mut archive,
                path,
                &fs::read(source_root.join(path)).unwrap(),
            );
        }
        archive.write_all(&[0; 1024]).unwrap();
        archive.sync_all().unwrap();

        let transfers = Transfers::default();
        let first = transfers.stage(&file).unwrap();
        assert!(!first.can_delete_original);
        assert!(first.source_bytes > first.estimated_installed_bytes);
        assert!(transfers.cancel(Token { token: first.token }).unwrap());
        assert!(active(&root).unwrap().is_none());
        assert!(file.is_file());

        let preview = transfers.stage(&file).unwrap();
        let result = transfers
            .install(
                &root,
                Commit {
                    token: preview.token.clone(),
                    delete_original: false,
                },
            )
            .unwrap();
        assert_eq!(result.installed_bytes, preview.estimated_installed_bytes);
        assert_eq!(result.source_outcome, SourceOutcome::NotRequested);
        assert_eq!(
            active(&root).unwrap().unwrap().file_name().unwrap(),
            format!("test-language-pack@{}", preview.revision).as_str()
        );
        assert!(file.is_file());
        assert_eq!(installed_paths(&root).unwrap().len(), 1);
        assert_eq!(
            transfers
                .install(
                    &root,
                    Commit {
                        token: preview.token,
                        delete_original: false
                    }
                )
                .unwrap()
                .installed_bytes,
            result.installed_bytes
        );

        let next = transfers.stage(&file).unwrap();
        archive
            .seek(SeekFrom::Start(next.source_bytes - 1))
            .unwrap();
        archive.write_all(&[42]).unwrap();
        archive.sync_all().unwrap();
        assert!(
            transfers
                .install(
                    &root,
                    Commit {
                        token: next.token,
                        delete_original: false
                    }
                )
                .is_err()
        );
        assert!(file.is_file());
        assert_eq!(installed_paths(&root).unwrap().len(), 1);
        assert!(
            active(&root)
                .unwrap()
                .unwrap()
                .join("manifest.json")
                .is_file()
        );
    }

    #[test]
    fn archive_rejects_paths_outside_the_installation() {
        let root =
            std::env::temp_dir().join(format!("typologue-resource-test-{}", new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Staging(Some(root.clone()));
        let path = root.join("malformed.typopack");
        let mut output = File::create(&path).unwrap();
        append(&mut output, "../manifest.json", b"{}");
        output.write_all(&[0; 1024]).unwrap();
        assert!(Transfers::default().stage(&path).is_err());
        assert!(active(&root).unwrap().is_none());
    }

    #[test]
    fn standalone_gguf_stages_preview_commits_and_appears_in_inventory() {
        fn minimal_gguf(arch: &[u8]) -> Vec<u8> {
            let mut gguf = Vec::new();
            gguf.extend_from_slice(b"GGUF");
            gguf.extend_from_slice(&3u32.to_le_bytes());
            gguf.extend_from_slice(&1u64.to_le_bytes());
            gguf.extend_from_slice(&1u64.to_le_bytes());
            gguf.extend_from_slice(&(20u64).to_le_bytes());
            gguf.extend_from_slice(b"general.architecture");
            gguf.extend_from_slice(&8u32.to_le_bytes());
            gguf.extend_from_slice(&(arch.len() as u64).to_le_bytes());
            gguf.extend_from_slice(arch);
            gguf.extend_from_slice(&[0u8; 64]);
            gguf
        }

        let root =
            std::env::temp_dir().join(format!("typologue-gguf-test-{}", new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Staging(Some(root.clone()));

        let path = root.join("qwen2.5-1.5b-instruct-q4_k_m.gguf");
        fs::write(&path, minimal_gguf(b"qwen2")).unwrap();

        let transfers = Transfers::default();
        let preview = match transfers
            .stage_resource(&root, &path, None, None, None)
            .unwrap()
        {
            ResourcePreview::Model(preview) => preview,
            ResourcePreview::Pack(_) => panic!("expected model preview"),
        };
        // Staging a .gguf must NOT install before commit!
        assert!(inference::inventory(&root, None).unwrap().is_empty());

        let installed = match transfers
            .commit(
                &root,
                inference::Running::default(),
                Commit {
                    token: preview.token,
                    delete_original: false,
                },
            )
            .unwrap()
        {
            ResourceInstalled::Model(installed) => installed,
            ResourceInstalled::Pack(_) => panic!("expected installed model"),
        };
        assert_eq!(installed.title, "Qwen2.5-1.5B");
        assert_eq!(installed.kind, Kind::LanguageModel);

        // Also verify arbitrary llama.cpp GGUF architectures and uppercase/spaced filenames work.
        let other = root.join("Gemma-2-2B (1).GGUF");
        fs::write(&other, minimal_gguf(b"gemma2")).unwrap();
        let preview2 = match transfers
            .stage_resource(&root, &other, None, None, None)
            .unwrap()
        {
            ResourcePreview::Model(preview) => preview,
            ResourcePreview::Pack(_) => panic!("expected model preview"),
        };
        let installed2 = match transfers
            .commit(
                &root,
                inference::Running::default(),
                Commit {
                    token: preview2.token,
                    delete_original: false,
                },
            )
            .unwrap()
        {
            ResourceInstalled::Model(installed) => installed,
            ResourceInstalled::Pack(_) => panic!("expected installed model"),
        };
        assert_eq!(installed2.title, "Gemma-2-2B--1");

        let inv = inference::inventory(&root, None).unwrap();
        assert_eq!(inv.len(), 2);
        assert!(
            inv.iter()
                .any(|entry| entry.release.title == "Qwen2.5-1.5B")
        );
        assert!(
            inv.iter()
                .any(|entry| entry.release.title == "Gemma-2-2B--1" && entry.release.selected)
        );
    }
}
