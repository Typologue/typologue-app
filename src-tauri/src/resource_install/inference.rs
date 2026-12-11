use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File, Metadata, OpenOptions, TryLockError},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(unix)]
use super::sync_published_release;
use super::{
    CopyAndHash, Kind, MAX_ARCHIVE, RECORD, ResourceOriginal, SourceArchive, SourceOutcome,
    Staging, header, journal, matches_original, new_token, same_source, skip_padding,
    source_retention, write_marker,
};
use crate::{Failure, Result};

mod compatibility;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub use compatibility::retain_child_lease;

const DIRECTORY: &str = "installed-inference";
const ACTIVE: &str = "active-inference";
const PREFIX: &str = "model:";
const MODEL: &str = "model.gguf";
const NOTICE: &str = "NOTICE.txt";
const SUMS: &str = "SHA256SUMS";
const MAX_TEXT: u64 = 128 * 1024;
const MAX_RUNNER: u64 = 64 * 1024 * 1024;
pub(crate) const RUNNER: &str = if cfg!(windows) {
    "llama-completion.exe"
} else {
    "llama-completion"
};
const LINUX_AVX2_RUNNER: &str = "llama-completion-avx2";
const QWEN_LICENSE: &str = "licenses/Qwen.txt";
const PAYLOADS: &[&str] = &[
    NOTICE,
    MODEL,
    RUNNER,
    #[cfg(target_os = "linux")]
    LINUX_AVX2_RUNNER,
    QWEN_LICENSE,
    "licenses/cpp-httplib.txt",
    "licenses/llama.cpp.txt",
    "licenses/nlohmann-json.txt",
];
const MOBILE_PAYLOADS: [&str; 3] = [NOTICE, MODEL, QWEN_LICENSE];
const INFERENCE_FAMILY: Family = if cfg!(typologue_mobile_inference) {
    Family::MobileInference
} else {
    Family::Inference
};

pub mod speech;
mod translation;

pub use translation::direction_pair;
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    typologue_mobile_translation,
))]
pub use translation::{LANGUAGES, MODEL_FILES};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Family {
    Inference,
    MobileInference,
    Translation,
    Speech,
}

impl Family {
    fn from_kind(kind: Option<Kind>) -> Option<Self> {
        match kind {
            Some(Kind::LanguageModel) => Some(INFERENCE_FAMILY),
            Some(Kind::TranslationModel) => Some(Self::Translation),
            Some(Kind::SpeechModel) => Some(Self::Speech),
            _ => None,
        }
    }

    fn detect(name: &str) -> Result<Self> {
        match name.split('/').next() {
            Some("inference") => Ok(INFERENCE_FAMILY),
            Some("translation") => Ok(Self::Translation),
            Some("speech") => Ok(Self::Speech),
            _ => Err(Failure::pack("unknown model archive directory")),
        }
    }

    fn is_inference(self) -> bool {
        matches!(self, Self::Inference | Self::MobileInference)
    }

    fn kind(self) -> Kind {
        match self {
            Self::Inference | Self::MobileInference => Kind::LanguageModel,
            Self::Translation => Kind::TranslationModel,
            Self::Speech => Kind::SpeechModel,
        }
    }

    fn directory(self) -> &'static str {
        match self {
            Self::Inference | Self::MobileInference => DIRECTORY,
            Self::Translation => "installed-translation",
            Self::Speech => "installed-speech",
        }
    }

    fn marker(self, direction: Option<&str>) -> String {
        match self {
            Self::Inference | Self::MobileInference => ACTIVE.to_owned(),
            Self::Translation => format!(
                "active-translation-{}",
                direction.expect("translation direction")
            ),
            Self::Speech => format!("active-speech-{}", direction.expect("voice language")),
        }
    }

    fn prefix(self) -> &'static str {
        match self {
            Self::Inference | Self::MobileInference => PREFIX,
            Self::Translation => "translation:",
            Self::Speech => "speech:",
        }
    }

    fn require_host(self) -> Result<()> {
        match self {
            Self::Inference => compatibility::require_host(),
            Self::MobileInference if cfg!(typologue_mobile_inference) => Ok(()),
            Self::MobileInference => Err(Failure::missing("managed inference on this platform")),
            Self::Translation if translation_supported() => Ok(()),
            Self::Translation => Err(Failure::missing("managed translation on this platform")),
            Self::Speech if speech_supported() => Ok(()),
            Self::Speech => Err(Failure::missing("managed neural speech on this platform")),
        }
    }

    fn overridden(self) -> bool {
        match self {
            Self::Inference => environment_override(),
            Self::Translation => {
                !cfg!(typologue_mobile_translation)
                    && env::var_os("TYPOLOGUE_TRANSLATION_DIR").is_some()
            }
            Self::MobileInference | Self::Speech => false,
        }
    }

    fn payloads(self) -> &'static [&'static str] {
        match self {
            Self::Inference => PAYLOADS,
            Self::MobileInference => &MOBILE_PAYLOADS,
            Self::Translation => &translation::PAYLOADS,
            Self::Speech => speech::PAYLOADS,
        }
    }

    fn payload(self, name: &str) -> Option<&'static str> {
        let additional = if self == Self::Speech {
            speech::ESPEAK_PAYLOADS
        } else {
            &[]
        };
        self.payloads()
            .iter()
            .chain(additional)
            .copied()
            .find(|entry| *entry == name)
    }

    fn limit(self, name: &str) -> u64 {
        match self {
            Self::Inference | Self::MobileInference if name == MODEL => MAX_ARCHIVE,
            Self::Inference if self.executable(name) => MAX_RUNNER,
            Self::Translation => translation::limit(name).unwrap_or(MAX_TEXT),
            Self::Speech => speech::limit(name).unwrap_or(MAX_TEXT),
            _ => MAX_TEXT,
        }
    }

    fn executable(self, name: &str) -> bool {
        self == Self::Inference && is_companion_runner(name)
    }

    fn validate_payload(self, name: &str, file: &mut File, start: u64, length: u64) -> Result<()> {
        match self {
            Self::Inference | Self::MobileInference if name == MODEL => {
                compatibility::weights(file, length)
            }
            Self::Inference if self.executable(name) => compatibility::runner(file, start, length),
            Self::MobileInference if name == QWEN_LICENSE => {
                if read_text(file, length)?.trim().is_empty() {
                    return Err(Failure::pack("empty model license"));
                }
                Ok(())
            }
            Self::Translation => translation::validate_payload(name, file, length),
            Self::Speech => speech::validate_payload(name, file, length),
            _ => Ok(()),
        }
    }

    fn notice(self, notice: &str) -> Result<(String, Option<String>)> {
        match self {
            Self::Inference => parse_notice(notice, companion_notice())
                .or_else(|_| parse_notice(notice, "Typologue GGUF language model v1"))
                .map(|title| (title, None)),
            Self::MobileInference => Ok((
                parse_notice(notice, "Typologue GGUF language model v1")?,
                None,
            )),
            Self::Translation => translation::parse_notice(notice),
            Self::Speech => speech::parse_notice(notice),
        }
    }

    fn weights(self) -> &'static str {
        match self {
            Self::Inference | Self::MobileInference => MODEL,
            Self::Translation => "model.bin",
            Self::Speech => speech::MODEL,
        }
    }
    fn runner_configured(self, data: &Path) -> Option<bool> {
        match self {
            Self::Inference | Self::MobileInference => None,
            Self::Translation => Some(translation_runner_configured(data)),
            Self::Speech => Some(speech::runner_configured(data)),
        }
    }
}

pub(crate) fn is_companion_runner(name: &str) -> bool {
    name == RUNNER || (cfg!(target_os = "linux") && name == LINUX_AVX2_RUNNER)
}

fn companion_notice() -> &'static str {
    match (env::consts::OS, env::consts::ARCH) {
        ("windows", "x86_64") => "Typologue offline inference companion for Windows x86_64",
        ("windows", "aarch64") => "Typologue offline inference companion for Windows aarch64",
        ("macos", "x86_64") => "Typologue offline inference companion for macOS x86_64",
        ("macos", "aarch64") => "Typologue offline inference companion for macOS aarch64",
        _ => "Typologue offline inference companion for Linux x86_64, glibc 2.35 or later",
    }
}

pub fn local_runner_configured(data: &Path) -> bool {
    if cfg!(typologue_mobile_inference) {
        return true;
    }
    if env::var_os("TYPOLOGUE_LLAMA_COMPLETION").is_some()
        || env::var_os("TYPOLOGUE_LLAMA_SERVER").is_some()
    {
        return true;
    }
    let candidates = [
        if cfg!(windows) {
            "llama-server.exe"
        } else {
            "llama-server"
        },
        RUNNER,
        #[cfg(target_os = "linux")]
        LINUX_AVX2_RUNNER,
    ];
    let mut dirs = vec![data.join("inference")];
    if let Ok(exe) = env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("inference"));
        dirs.push(parent.to_path_buf());
    }
    if let Ok(Some((active_dir, _))) = load_active(data) {
        dirs.push(active_dir);
    }
    for dir in dirs {
        for name in candidates {
            if is_companion_executable(&dir.join(name)) {
                return true;
            }
        }
    }
    if let Some(path_var) = env::var_os("PATH") {
        for dir in env::split_paths(&path_var) {
            for name in candidates {
                if is_companion_executable(&dir.join(name)) {
                    return true;
                }
            }
        }
    }
    false
}

fn sanitize_gguf_filename(filename: &str) -> Result<String> {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or_default();
    if base.len() < 6 || !base[base.len() - 5..].eq_ignore_ascii_case(".gguf") {
        return Err(Failure::invalid("invalid GGUF model filename"));
    }
    let raw_stem = &base[..base.len() - 5];
    let mut stem = String::with_capacity(raw_stem.len().min(95));
    for ch in raw_stem.chars() {
        let mapped = if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            ch
        } else {
            '-'
        };
        if stem.len() < 95 {
            stem.push(mapped);
        }
    }
    let stem = stem.trim_start_matches('.').trim_matches('-');
    if stem.is_empty() {
        return Err(Failure::invalid("invalid GGUF model filename"));
    }
    Ok(format!("{stem}.gguf"))
}

pub(crate) fn install_gguf_file(root: &Path, source: &Path, filename: &str) -> Result<Installed> {
    let family = INFERENCE_FAMILY;
    family.require_host()?;
    let safe_name = sanitize_gguf_filename(filename)?;

    let mut file = File::open(source).map_err(Failure::storage)?;
    let length = file.metadata().map_err(Failure::storage)?.len();
    if !(4..=MAX_ARCHIVE).contains(&length) {
        return Err(Failure::invalid(
            "GGUF model file is outside the supported size range",
        ));
    }
    compatibility::standalone_weights(&mut file, length)?;

    let registry = Registry::open(root, family)?;
    let temporary = registry.directory.join(format!(".stage-{}", new_token()?));
    private_directory(&temporary)?;
    drop(registry);
    let mut cleanup = Staging(Some(temporary.clone()));
    private_directory(&temporary.join("licenses"))?;

    file.seek(SeekFrom::Start(0)).map_err(Failure::storage)?;
    let model_out = open_output(&temporary.join(MODEL), false)?;
    let mut writer = io::BufWriter::new(model_out);
    let model_hash = digest(&mut file.take(length), Some(&mut writer), length)?;
    writer.flush().map_err(Failure::storage)?;
    writer.get_ref().sync_all().map_err(Failure::storage)?;

    let notice_text = format!("Typologue GGUF language model v1\nWeights file {safe_name}\n");
    let (title, _) = family.notice(&notice_text)?;
    let notice_hash = format!("{:x}", Sha256::digest(notice_text.as_bytes()));
    {
        let mut out = open_output(&temporary.join(NOTICE), false)?;
        out.write_all(notice_text.as_bytes())
            .map_err(Failure::storage)?;
        out.sync_all().map_err(Failure::storage)?;
    }

    let mut sums = BTreeMap::new();
    sums.insert(NOTICE, notice_hash.clone());
    sums.insert(MODEL, model_hash.clone());
    let sums_text = format!("{notice_hash}  {NOTICE}\n{model_hash}  {MODEL}\n");
    {
        let mut out = open_output(&temporary.join(SUMS), false)?;
        out.write_all(sums_text.as_bytes())
            .map_err(Failure::storage)?;
        out.sync_all().map_err(Failure::storage)?;
    }

    let fp = fingerprint(family, &sums);
    let total_bytes = length + notice_text.len() as u64 + sums_text.len() as u64;
    let registry = Registry::open(root, family)?;
    let destination = registry.directory.join(&fp);
    let already_installed = match fs::symlink_metadata(&destination) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(error) => return Err(Failure::storage(error)),
    };
    if !already_installed {
        fs::rename(&temporary, &destination).map_err(Failure::storage)?;
        cleanup.0 = None;
    }
    #[cfg(unix)]
    sync_published_release(root, &registry.directory, &destination).map_err(Failure::storage)?;
    registry.select(&fp, None)?;

    Ok(Installed {
        kind: family.kind(),
        release_id: format!("{}{fp}", family.prefix()),
        fingerprint: fp,
        title,
        installed_bytes: total_bytes,
        already_installed,
        source_outcome: SourceOutcome::NotRequested,
        restart_required: !family.overridden(),
        direction: None,
        language: None,
        runner_configured: Some(local_runner_configured(root)),
    })
}

pub fn speech_supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        typologue_mobile_speech,
    ))
}

pub fn translation_supported() -> bool {
    cfg!(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        typologue_mobile_translation,
    ))
}

pub fn translation_runner(data: &Path) -> PathBuf {
    let runner = env::var_os("TYPOLOGUE_TRANSLATION_RUNNER").map(PathBuf::from);
    if let Some(runner) = &runner
        && translation_script().is_some()
    {
        return runner.clone();
    }
    if let Some(directory) = env::var_os("TYPOLOGUE_TRANSLATION_DIR") {
        return PathBuf::from(directory).join(translation_runner_name());
    }
    runner.unwrap_or_else(|| data.join("translation").join(translation_runner_name()))
}

fn translation_runner_name() -> &'static str {
    if cfg!(windows) {
        "typologue-translate.exe"
    } else {
        "typologue-translate"
    }
}

pub(crate) fn translation_script() -> Option<PathBuf> {
    env::var_os("TYPOLOGUE_TRANSLATION_SCRIPT").map(PathBuf::from)
}

pub fn translation_runner_configured(data: &Path) -> bool {
    cfg!(typologue_mobile_translation)
        || (translation_supported()
            && is_companion_executable(&translation_runner(data))
            && translation_script().is_none_or(|script| {
                fs::symlink_metadata(script).is_ok_and(|metadata| metadata.is_file())
            }))
}

pub(crate) fn is_companion_executable(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| {
        if !metadata.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            metadata.permissions().mode() & 0o111 != 0
        }
        #[cfg(windows)]
        {
            path.extension()
                .and_then(std::ffi::OsStr::to_str)
                .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
        }
        #[cfg(not(any(unix, windows)))]
        false
    })
}

#[derive(Clone, Copy, Default)]
pub struct Running<'a> {
    pub inference: Option<&'a Path>,
    pub translation: &'a [&'a Path],
    pub speech: Option<&'a dyn crate::speech::Provider>,
}

impl<'a> Running<'a> {
    fn matches(self, family: Family, root: &Path) -> bool {
        let expected = root.join(family.weights());
        self.paths(family).into_iter().any(|path| {
            path == expected
                || path
                    .canonicalize()
                    .ok()
                    .zip(expected.canonicalize().ok())
                    .is_some_and(|(left, right)| left == right)
        })
    }

    fn paths(self, family: Family) -> Vec<&'a Path> {
        match family {
            Family::Inference | Family::MobileInference => self.inference.into_iter().collect(),
            Family::Translation => self.translation.to_vec(),
            Family::Speech => self
                .speech
                .map_or_else(Vec::new, crate::speech::Provider::weights),
        }
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    kind: Kind,
    pub(super) token: String,
    filename: String,
    pub(super) source_bytes: u64,
    estimated_installed_bytes: u64,
    can_delete_original: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    original_removal: Option<&'static str>,
    title: String,
    fingerprint: String,
    existing_release: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    runner_configured: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    includes_executable: Option<bool>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Installed {
    pub kind: Kind,
    pub release_id: String,
    pub fingerprint: String,
    pub title: String,
    pub installed_bytes: u64,
    pub already_installed: bool,
    pub source_outcome: SourceOutcome,
    pub restart_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub direction: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner_configured: Option<bool>,
}

pub(super) struct Staged {
    pub(super) preview: Preview,
    family: Family,
    standalone_gguf: Option<String>,
    archive: SourceArchive,
    identity: Metadata,
    archive_signature: [u8; 32],
    original: Option<ResourceOriginal>,
}

impl Staged {
    fn open_file(path: &Path) -> Result<(File, String)> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            // Do not follow the selected name or block on a substituted FIFO.
            const O_NOFOLLOW: i32 = 0o400000;
            const O_NONBLOCK: i32 = 0o4000;
            options.custom_flags(O_NOFOLLOW | O_NONBLOCK);
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::OpenOptionsExt;
            const O_NOFOLLOW: i32 = 0x0100;
            const O_NONBLOCK: i32 = 0x0004;
            options.custom_flags(O_NOFOLLOW | O_NONBLOCK);
        }
        #[cfg(windows)]
        {
            use crate::platform::windows::file_id::{
                FILE_FLAG_OPEN_REPARSE_POINT, SECURITY_IDENTIFICATION,
            };
            use std::os::windows::fs::OpenOptionsExt;
            options
                .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
                .security_qos_flags(SECURITY_IDENTIFICATION);
        }
        let archive = options.open(path).map_err(Failure::storage)?;
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| Failure::invalid("invalid archive filename"))?;
        Ok((archive, filename.to_owned()))
    }

    pub(super) fn open(
        root: &Path,
        path: &Path,
        expected_kind: Option<Kind>,
        expected_variant: Option<&str>,
    ) -> Result<Self> {
        let (archive, filename) = Self::open_file(path)?;
        Self::open_archive(
            root,
            SourceArchive::linked(archive, path),
            &filename,
            expected_kind,
            expected_variant,
            None,
        )
    }

    pub(super) fn open_gguf(root: &Path, path: &Path, expected_kind: Option<Kind>) -> Result<Self> {
        let (archive, filename) = Self::open_file(path)?;
        Self::open_gguf_archive(
            root,
            SourceArchive::linked(archive, path),
            &filename,
            expected_kind,
            None,
        )
    }

    pub(super) fn open_gguf_archive(
        root: &Path,
        mut archive: SourceArchive,
        filename: &str,
        expected_kind: Option<Kind>,
        original: Option<ResourceOriginal>,
    ) -> Result<Self> {
        let family = INFERENCE_FAMILY;
        if Family::from_kind(expected_kind).is_some_and(|expected| expected != family) {
            return Err(Failure::new(
                "resource_wrong_model",
                false,
                "select the requested model archive",
            ));
        }
        family.require_host()?;
        let safe_name = sanitize_gguf_filename(filename)?;
        let identity = archive.file.metadata().map_err(Failure::storage)?;
        let source_bytes = identity.len();
        if !identity.is_file() || !(4..=MAX_ARCHIVE).contains(&source_bytes) {
            return Err(Failure::invalid(
                "GGUF model file is outside the supported size range",
            ));
        }
        compatibility::standalone_weights(&mut archive.file, source_bytes)?;
        let notice_text = format!("Typologue GGUF language model v1\nWeights file {safe_name}\n");
        let (title, _) = family.notice(&notice_text)?;
        let path = archive.path.as_deref();
        verify_source(path, &archive.file, &identity)?;
        let original = original.or_else(|| {
            path.and_then(|path| {
                super::original::OriginalArchive::prepare(path, &archive.file, &identity)
            })
            .map(ResourceOriginal::Local)
        });
        let can_delete_original = original.is_some();
        let preview = Preview {
            kind: family.kind(),
            token: new_token()?,
            filename: safe_name.to_owned(),
            title,
            existing_release: false,
            language: None,
            direction: None,
            runner_configured: Some(local_runner_configured(root)),
            includes_executable: Some(false),
            fingerprint: String::new(),
            source_bytes,
            estimated_installed_bytes: source_bytes + notice_text.len() as u64 + 160,
            can_delete_original,
            original_removal: original.as_ref().and_then(ResourceOriginal::removal),
        };
        Ok(Self {
            preview,
            family,
            standalone_gguf: Some(safe_name.to_owned()),
            archive,
            identity,
            archive_signature: [0u8; 32],
            original,
        })
    }

    pub(super) fn open_archive(
        root: &Path,
        mut archive: SourceArchive,
        filename: &str,
        expected_kind: Option<Kind>,
        expected_variant: Option<&str>,
        original: Option<ResourceOriginal>,
    ) -> Result<Self> {
        let identity = archive.file.metadata().map_err(Failure::storage)?;
        let source_bytes = identity.len();
        if !identity.is_file()
            || !(4 * RECORD..=MAX_ARCHIVE).contains(&source_bytes)
            || source_bytes % RECORD != 0
        {
            return Err(Failure::invalid(
                "model archive is outside the supported size range",
            ));
        }
        let first = header(&mut archive.file, source_bytes, true)?
            .ok_or_else(|| Failure::pack("empty model archive"))?;
        let family = Family::detect(&first.name)?;
        if Family::from_kind(expected_kind).is_some_and(|expected| expected != family) {
            return Err(Failure::new(
                "resource_wrong_model",
                false,
                "select the requested model archive",
            ));
        }
        family.require_host()?;
        let reviewed = scan(family, &mut archive.file, source_bytes, None, None)?;
        if expected_variant.is_some_and(|expected| reviewed.direction.as_deref() != Some(expected))
        {
            return Err(Failure::new(
                "resource_wrong_model",
                false,
                "the archive belongs to a different language or translation direction",
            ));
        }
        let path = archive.path.as_deref();
        verify_source(path, &archive.file, &identity)?;
        let original = original.or_else(|| {
            path.and_then(|path| {
                super::original::OriginalArchive::prepare(path, &archive.file, &identity)
            })
            .map(ResourceOriginal::Local)
        });
        let can_delete_original = original.is_some();
        let preview = Preview {
            kind: family.kind(),
            token: new_token()?,
            filename: filename.to_owned(),
            title: reviewed.title,
            existing_release: root
                .join(family.directory())
                .join(&reviewed.fingerprint)
                .is_dir(),
            language: (family == Family::Speech)
                .then(|| reviewed.direction.clone())
                .flatten(),
            direction: reviewed.direction.filter(|_| family == Family::Translation),
            runner_configured: family.runner_configured(root),
            includes_executable: family.is_inference().then_some(family == Family::Inference),
            fingerprint: reviewed.fingerprint,
            source_bytes,
            estimated_installed_bytes: reviewed.bytes,
            can_delete_original,
            original_removal: original.as_ref().and_then(ResourceOriginal::removal),
        };
        Ok(Self {
            preview,
            family,
            standalone_gguf: None,
            archive,
            identity,
            archive_signature: reviewed.archive_signature,
            original,
        })
    }

    fn verify_source(&self) -> Result<()> {
        verify_source(
            self.archive.path.as_deref(),
            &self.archive.file,
            &self.identity,
        )
    }

    pub(super) fn commit(
        &mut self,
        root: &Path,
        running: Running<'_>,
        delete_original: bool,
        work: &super::Work,
    ) -> Result<Installed> {
        work.check_cancelled()?;
        self.verify_source()?;
        let family = self.family;
        let registry = Registry::open(root, family)?;
        work.check_cancelled()?;
        let temporary = registry.directory.join(format!(".stage-{}", new_token()?));
        private_directory(&temporary)?;
        drop(registry);
        let mut cleanup = Staging(Some(temporary.clone()));
        if family.is_inference() {
            private_directory(&temporary.join("licenses"))?;
        }
        let completed = if let Some(safe_name) = self.standalone_gguf.as_deref() {
            let length = self.identity.len();
            self.archive
                .file
                .seek(SeekFrom::Start(0))
                .map_err(Failure::storage)?;
            let mut source = super::progress::Reader::new(
                Read::by_ref(&mut self.archive.file).take(length),
                Some(work),
                0,
            );
            let model_out = open_output(&temporary.join(MODEL), false)?;
            let mut writer = io::BufWriter::new(model_out);
            let model_hash = digest(&mut source, Some(&mut writer), length)?;
            writer.flush().map_err(Failure::storage)?;
            writer.get_ref().sync_all().map_err(Failure::storage)?;
            work.advance(super::Stage::Verifying)?;
            self.verify_source()?;

            let notice_text =
                format!("Typologue GGUF language model v1\nWeights file {safe_name}\n");
            let (title, _) = family.notice(&notice_text)?;
            let notice_hash = format!("{:x}", Sha256::digest(notice_text.as_bytes()));
            {
                let mut out = open_output(&temporary.join(NOTICE), false)?;
                out.write_all(notice_text.as_bytes())
                    .map_err(Failure::storage)?;
                out.sync_all().map_err(Failure::storage)?;
            }
            let mut sums = BTreeMap::new();
            sums.insert(NOTICE, notice_hash.clone());
            sums.insert(MODEL, model_hash.clone());
            let sums_text = format!("{notice_hash}  {NOTICE}\n{model_hash}  {MODEL}\n");
            {
                let mut out = open_output(&temporary.join(SUMS), false)?;
                out.write_all(sums_text.as_bytes())
                    .map_err(Failure::storage)?;
                out.sync_all().map_err(Failure::storage)?;
            }
            let fp = fingerprint(family, &sums);
            Scan {
                title,
                direction: None,
                fingerprint: fp,
                bytes: length + notice_text.len() as u64 + sums_text.len() as u64,
                archive_signature: [0u8; 32],
            }
        } else {
            let completed = scan(
                family,
                &mut self.archive.file,
                self.identity.len(),
                Some(&temporary),
                Some(work),
            )
            .map_err(|error| {
                if matches!(error.code, "invalid_pack" | "resource_incompatible") {
                    changed()
                } else {
                    error
                }
            })?;
            work.advance(super::Stage::Verifying)?;
            self.verify_source()?;
            if completed.fingerprint != self.preview.fingerprint
                || completed.bytes != self.preview.estimated_installed_bytes
                || completed.archive_signature != self.archive_signature
            {
                return Err(changed());
            }
            completed
        };
        if family == Family::Translation {
            translation::verify_source_tag(&temporary)?;
        }
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows",
            typologue_mobile_speech,
        ))]
        if family == Family::Speech
            && let Some(language) = completed.direction.as_deref()
        {
            crate::platform::verify_neural_voice(root, &temporary, language)?;
            self.verify_source()?;
        }

        let registry = Registry::open(root, family)?;
        work.check_cancelled()?;
        let destination = registry.directory.join(&completed.fingerprint);
        let already_installed = match fs::symlink_metadata(&destination) {
            Ok(_) => {
                let existing = registry.release(&completed.fingerprint)?;
                if existing.bytes != completed.bytes {
                    return Err(Failure::pack(
                        "installed model has a different payload size",
                    ));
                }
                verify_installed(family, &existing, true)?;
                true
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => return Err(Failure::storage(error)),
        };
        work.advance(super::Stage::Publishing)?;
        if !already_installed {
            fs::rename(&temporary, &destination).map_err(Failure::storage)?;
            cleanup.0 = None;
        }
        #[cfg(unix)]
        sync_published_release(root, &registry.directory, &destination)
            .map_err(Failure::storage)?;
        let runner_configured = family.runner_configured(root);
        let mut pending = journal::Pending {
            selection: completed.fingerprint.clone(),
            fingerprint: completed.fingerprint.clone(),
            receipt: journal::Receipt {
                token: self.preview.token.clone(),
                delete_original,
                result: Installed {
                    kind: family.kind(),
                    release_id: format!("{}{}", family.prefix(), completed.fingerprint),
                    title: completed.title,
                    fingerprint: completed.fingerprint,
                    installed_bytes: completed.bytes,
                    already_installed,
                    source_outcome: source_retention(delete_original),
                    restart_required: !family.overridden()
                        && runner_configured != Some(false)
                        && !running.matches(family, &destination),
                    direction: completed
                        .direction
                        .clone()
                        .filter(|_| family == Family::Translation),
                    language: completed
                        .direction
                        .clone()
                        .filter(|_| family == Family::Speech),
                    runner_configured,
                },
            },
        };
        journal::begin(&registry.directory, &pending)?;
        registry.select(&pending.selection, completed.direction.as_deref())?;
        if let Some(original) = self.original.as_ref().filter(|_| delete_original) {
            pending.receipt.result.source_outcome = SourceOutcome::Unconfirmed;
            journal::update(&registry.directory, &pending)?;
            work.advance(super::Stage::RemovingOriginal)?;
            pending.receipt.result.source_outcome = original.remove();
        }
        journal::finish(&registry.directory, &pending.receipt)?;
        Ok(pending.receipt.result)
    }
}

pub(super) fn import_receipt(
    root: &Path,
    token: &str,
) -> Result<Option<journal::Receipt<Installed>>> {
    for family in [INFERENCE_FAMILY, Family::Translation, Family::Speech] {
        if let Some(receipt) = family_receipt(root, token, family)? {
            return Ok(Some(receipt));
        }
    }
    Ok(None)
}

fn family_receipt(
    root: &Path,
    token: &str,
    family: Family,
) -> Result<Option<journal::Receipt<Installed>>> {
    let directory = root.join(family.directory());
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() => (),
        Ok(_) => return Err(Failure::invalid("model registry must be a local directory")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(Failure::storage(error)),
    }
    journal::validate_token(token)?;
    if journal::pending::<Installed>(&directory)?
        .is_some_and(|pending| pending.receipt.token == token)
    {
        Registry::try_recover(root, family)?;
    }
    journal::read(&directory, token)
}

pub fn environment_override() -> bool {
    env::var_os("TYPOLOGUE_LLAMA_COMPLETION").is_some() || env::var_os("TYPOLOGUE_MODEL").is_some()
}

fn changed() -> Failure {
    Failure::new(
        "resource_changed",
        true,
        "the selected model resource changed",
    )
}

fn verify_source(path: Option<&Path>, archive: &File, identity: &Metadata) -> Result<()> {
    let open = archive.metadata().map_err(|_| changed())?;
    if path.is_some_and(|path| !matches_original(path, identity)) || !same_source(&open, identity) {
        return Err(changed());
    }
    #[cfg(windows)]
    if let Some(path) = path {
        use crate::platform::windows::file_id::FileId;
        if FileId::at_path(path).map_err(|_| changed())?
            != FileId::read(archive).map_err(|_| changed())?
        {
            return Err(changed());
        }
    }
    Ok(())
}

fn private_directory(path: &Path) -> Result<()> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path).map_err(Failure::storage)
}

fn open_output(path: &Path, executable: bool) -> Result<File> {
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        open.mode(if executable { 0o500 } else { 0o400 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    open.open(path).map_err(Failure::storage)
}

struct Scan {
    title: String,
    direction: Option<String>,
    fingerprint: String,
    bytes: u64,
    archive_signature: [u8; 32],
}

fn scan(
    family: Family,
    archive: &mut File,
    length: u64,
    destination: Option<&Path>,
    work: Option<&super::Work>,
) -> Result<Scan> {
    archive.seek(SeekFrom::Start(0)).map_err(Failure::pack)?;
    let mut payloads = BTreeMap::new();
    let mut directories = BTreeSet::new();
    let mut checksums = None;
    let mut notice = None;
    let mut bytes = 0;
    let mut signature = Sha256::new();
    while let Some(member) = header(archive, length, true)? {
        if let Some(work) = work {
            work.check_cancelled()?;
        }
        signature.update(member.raw_hash.expect("companion archive header digest"));
        if member.directory {
            if member.length != 0
                || !match family {
                    Family::Inference | Family::MobileInference => {
                        matches!(member.name.as_str(), "inference" | "inference/licenses")
                    }
                    Family::Translation => member.name == "translation",
                    Family::Speech => {
                        member.name == "speech"
                            || member
                                .name
                                .strip_prefix("speech/")
                                .is_some_and(|name| speech::ESPEAK_DIRECTORIES.contains(&name))
                    }
                }
                || !directories.insert(member.name)
            {
                return Err(Failure::pack("unexpected directory in model archive"));
            }
            continue;
        }
        let prefix = match family {
            Family::Inference | Family::MobileInference => "inference/",
            Family::Translation => "translation/",
            Family::Speech => "speech/",
        };
        let name = member
            .name
            .strip_prefix(prefix)
            .and_then(|name| {
                if name == SUMS {
                    Some(SUMS)
                } else {
                    family.payload(name)
                }
            })
            .ok_or_else(|| Failure::pack("unlisted model archive file"))?;
        let maximum = family.limit(name);
        let offset = archive.stream_position().map_err(Failure::pack)?;
        if !(1..=maximum).contains(&member.length) || offset + member.length > length {
            return Err(Failure::pack("invalid model archive payload length"));
        }
        if (name == SUMS && checksums.is_some()) || payloads.contains_key(name) {
            return Err(Failure::pack("duplicate model archive file"));
        }
        match name {
            SUMS => checksums = Some(parse_sums(family, &read_text(archive, member.length)?)?),
            NOTICE => notice = Some(family.notice(&read_text(archive, member.length)?)?),
            _ => family.validate_payload(name, archive, offset, member.length)?,
        }
        archive
            .seek(SeekFrom::Start(offset))
            .map_err(Failure::pack)?;
        let mut source =
            super::progress::Reader::new(Read::by_ref(archive).take(member.length), work, offset);
        let digest = if let Some(root) = destination {
            let path = root.join(name);
            if family == Family::Speech && name.starts_with("espeak-ng-data/") {
                fs::create_dir_all(path.parent().expect("staged voice payload has a parent"))
                    .map_err(Failure::storage)?;
            }
            let output = open_output(&path, family.executable(name))?;
            let mut output = io::BufWriter::new(output);
            let digest = digest(&mut source, Some(&mut output), member.length)?;
            output.flush().map_err(Failure::storage)?;
            output.get_ref().sync_all().map_err(Failure::storage)?;
            digest
        } else {
            digest(&mut source, None, member.length)?
        };
        signature.update(digest.as_bytes());
        if name != SUMS {
            payloads.insert(name, digest);
        }
        bytes += member.length;
        skip_padding(archive, member.length, length)?;
    }
    let checksums = checksums.ok_or_else(|| Failure::pack("missing SHA256SUMS"))?;
    if payloads != checksums {
        return Err(Failure::pack("model archive bytes do not match SHA256SUMS"));
    }
    let (title, direction) = notice.ok_or_else(|| Failure::pack("missing model notice"))?;
    if family == Family::Speech {
        speech::validate_frontend(&checksums, direction.as_deref())?;
    }
    Ok(Scan {
        title,
        direction,
        fingerprint: fingerprint(family, &checksums),
        bytes,
        archive_signature: signature.finalize().into(),
    })
}

fn digest(
    reader: &mut impl Read,
    output: Option<&mut io::BufWriter<File>>,
    length: u64,
) -> Result<String> {
    let mut digest = Sha256::new();
    let copied = if let Some(output) = output {
        io::copy(reader, &mut CopyAndHash(output, &mut digest)).map_err(Failure::storage)?
    } else {
        io::copy(reader, &mut digest).map_err(Failure::pack)?
    };
    if copied != length {
        return Err(Failure::pack("truncated model payload"));
    }
    Ok(format!("{:x}", digest.finalize()))
}

fn read_text(file: &mut File, length: u64) -> Result<String> {
    if !(1..=MAX_TEXT).contains(&length) {
        return Err(Failure::pack("invalid model metadata length"));
    }
    let mut bytes = vec![0; length as usize];
    file.read_exact(&mut bytes).map_err(Failure::pack)?;
    String::from_utf8(bytes).map_err(Failure::pack)
}

fn is_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn parse_sums(family: Family, text: &str) -> Result<BTreeMap<&'static str, String>> {
    let mut checksums = BTreeMap::new();
    for line in text.lines() {
        let (hash, name) = line
            .split_once("  ")
            .filter(|(hash, _)| is_digest(hash))
            .ok_or_else(|| Failure::pack("malformed model SHA256SUMS"))?;
        let name = family
            .payload(name)
            .ok_or_else(|| Failure::pack("unlisted SHA256SUMS entry"))?;
        if checksums.insert(name, hash.to_owned()).is_some() {
            return Err(Failure::pack("duplicate SHA256SUMS entry"));
        }
    }
    let complete = match family {
        Family::Translation => translation::complete(&checksums),
        Family::Speech => speech::complete(&checksums),
        Family::Inference => {
            checksums.len() == family.payloads().len()
                || (checksums.contains_key(MODEL)
                    && checksums.contains_key(NOTICE)
                    && checksums
                        .keys()
                        .all(|k| matches!(*k, MODEL | NOTICE | QWEN_LICENSE)))
        }
        Family::MobileInference => checksums.len() == family.payloads().len(),
    };
    if !complete {
        return Err(Failure::pack("incomplete model SHA256SUMS"));
    }
    Ok(checksums)
}

fn parse_notice(notice: &str, header: &str) -> Result<String> {
    let mut lines = notice.lines();
    if lines.next() != Some(header) {
        return Err(Failure::pack("incompatible model companion notice"));
    }
    let weights = lines
        .find_map(|line| line.strip_prefix("Weights file "))
        .filter(|value| {
            (6..=100).contains(&value.len())
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_.".contains(&byte))
                && !value.starts_with('.')
        })
        .and_then(|value| value.strip_suffix(".gguf"))
        .ok_or_else(|| Failure::pack("missing model weights identity"))?;
    Ok(match weights {
        "qwen2.5-0.5b-instruct-q4_k_m" => "Qwen2.5-0.5B".to_owned(),
        "qwen2.5-1.5b-instruct-q4_k_m" => "Qwen2.5-1.5B".to_owned(),
        "Qwen_Qwen3-4B-Instruct-2507-Q4_K_M" | "Qwen3-4B-Instruct-2507-Q4_K_M" => {
            "Qwen3-4B-Instruct-2507".to_owned()
        }
        _ => weights.to_owned(),
    })
}

fn fingerprint(family: Family, checksums: &BTreeMap<&'static str, String>) -> String {
    let mut digest = Sha256::new();
    digest.update(match family {
        Family::Inference => b"typologue-inference-companion-v1\0".as_slice(),
        Family::MobileInference => b"typologue-gguf-model-v1\0".as_slice(),
        Family::Translation => b"typologue-translation-companion-v1\0".as_slice(),
        Family::Speech => b"typologue-sherpa-voice-v1\0".as_slice(),
    });
    for (name, hash) in checksums {
        digest.update(name.as_bytes());
        digest.update([0]);
        digest.update(hash.as_bytes());
    }
    format!("{:x}", digest.finalize())
}

struct Registry<'a> {
    root: &'a Path,
    family: Family,
    directory: PathBuf,
    lock: File,
}

impl<'a> Registry<'a> {
    fn open(root: &'a Path, family: Family) -> Result<Self> {
        Self::acquire(root, family, true)
    }

    fn try_recover(root: &'a Path, family: Family) -> Result<()> {
        Self::acquire(root, family, false).map(drop)
    }

    fn acquire(root: &'a Path, family: Family, wait: bool) -> Result<Self> {
        let directory = root.join(family.directory());
        match private_directory(&directory) {
            Err(error) if !directory.is_dir() => return Err(error),
            _ => {}
        }
        if !fs::symlink_metadata(&directory)
            .map_err(Failure::storage)?
            .is_dir()
        {
            return Err(Failure::invalid("model registry must be a local directory"));
        }
        let lock = lock_file(&directory.join(".registry-lock"))?;
        if wait {
            lock.lock().map_err(Failure::storage)?;
        } else {
            match lock.try_lock() {
                Ok(()) => {}
                Err(TryLockError::WouldBlock) => {
                    return Err(Failure::busy("resource import is already running"));
                }
                Err(TryLockError::Error(error)) => return Err(Failure::storage(error)),
            }
        }
        let registry = Self {
            root,
            family,
            directory,
            lock,
        };
        registry.recover()?;
        Ok(registry)
    }

    fn recover(&self) -> Result<()> {
        journal::recover(&self.directory, |pending: &journal::Pending<Installed>| {
            let result = &pending.receipt.result;
            let key = &pending.selection;
            let valid_source = matches!(
                (pending.receipt.delete_original, result.source_outcome),
                (false, SourceOutcome::NotRequested)
                    | (true, SourceOutcome::Retained | SourceOutcome::Unconfirmed)
            );
            if pending.fingerprint != *key
                || result.kind != self.family.kind()
                || result.fingerprint != *key
                || result.release_id.strip_prefix(self.family.prefix()) != Some(key.as_str())
                || !valid_source
            {
                return Err(Failure::pack("invalid pending model import receipt"));
            }
            let release = self.release(key)?;
            if result.installed_bytes != release.bytes
                || result.title != release.title
                || result.direction
                    != release
                        .direction
                        .clone()
                        .filter(|_| self.family == Family::Translation)
                || result.language
                    != release
                        .direction
                        .clone()
                        .filter(|_| self.family == Family::Speech)
            {
                return Err(Failure::pack(
                    "pending model receipt differs from its installed payload",
                ));
            }
            verify_installed(self.family, &release, true)?;
            self.select(key, release.direction.as_deref())
        })
    }

    fn active(&self, direction: Option<&str>) -> Result<Option<String>> {
        let path = self.root.join(self.family.marker(direction));
        let mut file = match fs::symlink_metadata(&path) {
            Ok(item) if item.is_file() && item.len() == 64 => {
                File::open(path).map_err(Failure::storage)?
            }
            Ok(_) => return Err(Failure::pack("invalid active model marker")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(Failure::storage(error)),
        };
        let value = read_text(&mut file, 64)?;
        if !is_digest(&value) {
            return Err(Failure::pack("invalid active model marker"));
        }
        Ok(Some(value))
    }

    fn select(&self, key: &str, direction: Option<&str>) -> Result<()> {
        write_marker(self.root, &self.family.marker(direction), key)?;
        journal::sync_directory(self.root)
    }

    fn lease(&self, key: &str) -> Result<File> {
        lock_file(&self.directory.join(format!(".lease-{key}")))
    }

    fn release(&self, key: &str) -> Result<ReleaseOnDisk> {
        if !is_digest(key) {
            return Err(Failure::invalid("invalid model release ID"));
        }
        let root = self.directory.join(key);
        if !fs::symlink_metadata(&root)
            .map_err(Failure::storage)?
            .is_dir()
            || (self.family.is_inference()
                && !fs::symlink_metadata(root.join("licenses"))
                    .map_err(Failure::storage)?
                    .is_dir())
        {
            return Err(Failure::pack("invalid installed model directory"));
        }
        for name in [NOTICE, SUMS] {
            let metadata = fs::symlink_metadata(root.join(name)).map_err(Failure::storage)?;
            if !metadata.is_file() || !(1..=MAX_TEXT).contains(&metadata.len()) {
                return Err(Failure::pack("invalid installed model metadata"));
            }
        }
        let sums = parse_sums(self.family, &read_metadata(&root.join(SUMS))?)?;
        if fingerprint(self.family, &sums) != key {
            return Err(Failure::pack("model release does not match its identity"));
        }
        if self.family == Family::Speech {
            speech::validate_directories(&root, &sums)?;
        }
        let mut files = Vec::new();
        let mut bytes = 0;
        for name in sums.keys().copied().chain([SUMS]) {
            let path = root.join(name);
            let metadata = fs::symlink_metadata(&path).map_err(Failure::storage)?;
            if !metadata.is_file() || !(1..=self.family.limit(name)).contains(&metadata.len()) {
                return Err(Failure::pack("invalid installed model file"));
            }
            bytes += metadata.len();
            files.push((path, false));
        }
        let notice = read_metadata(&root.join(NOTICE))?;
        if self.family != Family::Inference
            && format!("{:x}", Sha256::digest(notice.as_bytes())) != sums[NOTICE]
        {
            return Err(Failure::pack(
                "installed model notice differs from SHA256SUMS",
            ));
        }
        let (title, direction) = self.family.notice(&notice)?;
        if self.family == Family::Speech {
            speech::validate_frontend(&sums, direction.as_deref())?;
        }
        Ok(ReleaseOnDisk {
            root,
            files,
            bytes,
            sums,
            title,
            direction,
        })
    }
}

impl Drop for Registry<'_> {
    fn drop(&mut self) {
        // A child being spawned by another thread may briefly share this file description.
        let _ = self.lock.unlock();
    }
}

fn lock_file(path: &Path) -> Result<File> {
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(target_os = "linux")]
    options.custom_flags(0o400000 | 0o4000).mode(0o600);
    let file = options.open(path).map_err(Failure::storage)?;
    if !file.metadata().map_err(Failure::storage)?.is_file() {
        return Err(Failure::invalid("model lock must be a regular file"));
    }
    Ok(file)
}

fn read_metadata(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(Failure::storage)?;
    let length = file.metadata().map_err(Failure::storage)?.len();
    read_text(&mut file, length)
}

struct ReleaseOnDisk {
    root: PathBuf,
    files: Vec<(PathBuf, bool)>,
    bytes: u64,
    title: String,
    direction: Option<String>,
    sums: BTreeMap<&'static str, String>,
}

fn verify_installed(family: Family, release: &ReleaseOnDisk, keep_all: bool) -> Result<()> {
    for (name, expected) in &release.sums {
        let mut file = File::open(release.root.join(name)).map_err(Failure::storage)?;
        let length = file.metadata().map_err(Failure::storage)?.len();
        family.validate_payload(name, &mut file, 0, length)?;
        if keep_all || family.executable(name) {
            file.seek(SeekFrom::Start(0)).map_err(Failure::storage)?;
            if digest(&mut file.take(length), None, length)? != *expected {
                return Err(Failure::pack(
                    "installed model payload differs from SHA256SUMS",
                ));
            }
        }
    }
    Ok(())
}

pub fn supported() -> bool {
    INFERENCE_FAMILY.require_host().is_ok()
}

pub fn load_active(data: &Path) -> Result<Option<(PathBuf, File)>> {
    if !supported() || (!data.join(ACTIVE).exists() && !data.join(DIRECTORY).exists()) {
        return Ok(None);
    }
    let registry = Registry::open(data, INFERENCE_FAMILY)?;
    load_selection(&registry, None)
}

pub fn load_translation(data: &Path, direction: &str) -> Result<Option<(PathBuf, File)>> {
    let family = Family::Translation;
    if direction_pair(direction).is_none() {
        return Err(Failure::invalid("unknown translation direction"));
    }
    if !translation_supported() || !data.join(family.directory()).exists() {
        return Ok(None);
    }
    let registry = Registry::open(data, family)?;
    load_selection(&registry, Some(direction))
}

pub fn load_speech(data: &Path, language: &str) -> Result<Option<(PathBuf, File)>> {
    let family = Family::Speech;
    if !speech::valid_language(language) {
        return Err(Failure::invalid("unknown speech language"));
    }
    if !speech_supported() || !data.join(family.directory()).exists() {
        return Ok(None);
    }
    let registry = Registry::open(data, family)?;
    load_selection(&registry, Some(language))
}

pub fn speech_for_preview(
    data: &Path,
    request: &ReleaseRequest,
    language: &str,
) -> Result<(PathBuf, File)> {
    let family = Family::Speech;
    family.require_host()?;
    if request.family() != family || !speech::valid_language(language) {
        return Err(Failure::invalid("invalid neural voice preview address"));
    }
    let key = request.key()?;
    let registry = Registry::open(data, family)?;
    let release = registry.release(key)?;
    if release.direction.as_deref() != Some(language) {
        return Err(Failure::invalid("neural voice language does not match"));
    }
    let lease = registry.lease(key)?;
    lease.lock_shared().map_err(Failure::storage)?;
    verify_installed(family, &release, true)?;
    Ok((
        release.root.canonicalize().map_err(Failure::storage)?,
        lease,
    ))
}

fn load_selection(
    registry: &Registry<'_>,
    direction: Option<&str>,
) -> Result<Option<(PathBuf, File)>> {
    let Some(key) = registry.active(direction)? else {
        return Ok(None);
    };
    let release = registry.release(&key)?;
    if release.direction.as_deref() != direction {
        return Err(Failure::pack(
            "selected model has a different language or translation direction",
        ));
    }
    let lease = registry.lease(&key)?;
    lease.lock_shared().map_err(Failure::storage)?;
    verify_installed(registry.family, &release, !registry.family.is_inference())?;
    Ok(Some((
        release.root.canonicalize().map_err(Failure::storage)?,
        lease,
    )))
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn lease_overridden_paths(data: &Path, runner: &Path, model: &Path) -> Result<Vec<File>> {
    if Family::Inference.require_host().is_err() {
        return Ok(Vec::new());
    }
    let directory = match data.join(DIRECTORY).canonicalize() {
        Ok(path) => path,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(Failure::storage(error)),
    };
    let mut keys = BTreeSet::new();
    for path in [runner, model] {
        if let Ok(path) = path.canonicalize()
            && let Ok(relative) = path.strip_prefix(&directory)
            && let Some(key) = relative.iter().next().and_then(|name| name.to_str())
            && is_digest(key)
        {
            keys.insert(key.to_owned());
        }
    }
    if keys.is_empty() {
        return Ok(Vec::new());
    }
    let registry = Registry::open(data, Family::Inference)?;
    keys.iter()
        .map(|key| {
            registry.release(key)?;
            let lease = registry.lease(key)?;
            lease.lock_shared().map_err(Failure::storage)?;
            Ok(lease)
        })
        .collect()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Release {
    pub title: String,
    pub fingerprint: String,
    pub origin: &'static str,
    pub selected: bool,
    pub running: bool,
    pub restart_required: bool,
    pub can_select: bool,
    pub can_remove: bool,
    pub installed_bytes: u64,
}

pub struct ReleaseFiles {
    pub entry_id: String,
    pub release: Release,
    pub files: Vec<(PathBuf, bool)>,
    pub direction: Option<String>,
}

fn unused(lease: &File) -> Result<bool> {
    match lease.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(error)) => Err(Failure::storage(error)),
    }
}

pub fn inventory(data: &Path, running_model_path: Option<&Path>) -> Result<Vec<ReleaseFiles>> {
    inventory_family(
        data,
        INFERENCE_FAMILY,
        Running {
            inference: running_model_path,
            ..Running::default()
        },
    )
}

pub fn translation_inventory(data: &Path, running: &[&Path]) -> Result<Vec<ReleaseFiles>> {
    inventory_family(
        data,
        Family::Translation,
        Running {
            translation: running,
            ..Running::default()
        },
    )
}

pub fn speech_inventory(
    data: &Path,
    running: Option<&dyn crate::speech::Provider>,
) -> Result<Vec<ReleaseFiles>> {
    inventory_family(
        data,
        Family::Speech,
        Running {
            speech: running,
            ..Running::default()
        },
    )
}

fn inventory_family(
    data: &Path,
    family: Family,
    running: Running<'_>,
) -> Result<Vec<ReleaseFiles>> {
    if family.require_host().is_err() || !data.join(family.directory()).exists() {
        return Ok(Vec::new());
    }
    let registry = Registry::open(data, family)?;
    let mut files = Vec::new();
    for entry in fs::read_dir(&registry.directory).map_err(Failure::storage)? {
        let entry = entry.map_err(Failure::storage)?;
        let name = entry.file_name();
        let Some(key) = name.to_str().filter(|key| is_digest(key)) else {
            continue;
        };
        let release = match registry.release(key) {
            Ok(release) => release,
            Err(error) => {
                eprintln!("read installed model: {error}");
                continue;
            }
        };
        let (active, selection_valid) = match registry.active(release.direction.as_deref()) {
            Ok(active) => (active, true),
            Err(error) => {
                eprintln!("read selected model companion: {error}");
                (None, false)
            }
        };
        let selected = active.as_deref() == Some(key);
        let running = running.matches(family, &release.root);
        files.push(ReleaseFiles {
            entry_id: format!("{}{key}", family.prefix()),
            release: Release {
                title: release.title,
                fingerprint: key.to_owned(),
                origin: "installed",
                selected,
                running,
                restart_required: selection_valid
                    && !family.overridden()
                    && selected != running
                    && family.runner_configured(data) != Some(false),
                can_select: selected || !family.overridden(),
                can_remove: selection_valid
                    && !selected
                    && !running
                    && unused(&registry.lease(key)?)?,
                installed_bytes: release.bytes,
            },
            files: release.files,
            direction: release.direction,
        });
    }
    files.sort_by(|left, right| left.entry_id.cmp(&right.entry_id));
    Ok(files)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseRequest {
    release_id: String,
    fingerprint: String,
}

impl ReleaseRequest {
    fn family(&self) -> Family {
        [Family::Translation, Family::Speech]
            .into_iter()
            .find(|family| self.release_id.starts_with(family.prefix()))
            .unwrap_or(INFERENCE_FAMILY)
    }

    fn key(&self) -> Result<&str> {
        let key = self
            .release_id
            .strip_prefix(self.family().prefix())
            .filter(|key| is_digest(key))
            .ok_or_else(|| Failure::invalid("invalid model release ID"))?;
        if key != self.fingerprint {
            return Err(changed());
        }
        Ok(key)
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionResult {
    restart_required: bool,
}

pub fn select(
    data: &Path,
    running: Running<'_>,
    request: ReleaseRequest,
) -> Result<SelectionResult> {
    let family = request.family();
    family.require_host()?;
    if family.overridden() {
        return Err(Failure::new(
            "resource_override",
            false,
            "startup uses an external model override",
        ));
    }
    let key = request.key()?;
    let registry = Registry::open(data, family)?;
    let release = registry.release(key)?;
    verify_installed(family, &release, !family.is_inference())?;
    registry.select(key, release.direction.as_deref())?;
    Ok(SelectionResult {
        restart_required: family.runner_configured(data) != Some(false)
            && !running.matches(family, &release.root),
    })
}

pub fn deactivate(
    data: &Path,
    running: Running<'_>,
    request: ReleaseRequest,
) -> Result<SelectionResult> {
    let family = request.family();
    family.require_host()?;
    let key = request.key()?;
    let registry = Registry::open(data, family)?;
    let release = registry.release(key)?;
    let direction = release.direction.as_deref();
    if registry.active(direction)?.as_deref() != Some(key) {
        return Err(changed());
    }
    fs::remove_file(data.join(family.marker(direction))).map_err(Failure::storage)?;
    journal::sync_directory(data)?;
    let restart_required = !family.overridden()
        && running.paths(family).into_iter().any(|path| {
            let Some((path, directory)) = path
                .canonicalize()
                .ok()
                .zip(registry.directory.canonicalize().ok())
            else {
                return false;
            };
            let Some(release_root) = path
                .parent()
                .filter(|parent| parent.parent() == Some(&directory))
            else {
                return false;
            };
            family.is_inference()
                || release_root
                    .file_name()
                    .and_then(|name| name.to_str())
                    .and_then(|key| registry.release(key).ok())
                    .is_some_and(|running_release| running_release.direction == release.direction)
        });
    Ok(SelectionResult { restart_required })
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemovalResult {
    removed: bool,
    storage_reclaimed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    blocked: Option<&'static str>,
}

impl RemovalResult {
    fn blocked(reason: &'static str) -> Self {
        Self {
            removed: false,
            storage_reclaimed: false,
            blocked: Some(reason),
        }
    }
}

pub fn remove(data: &Path, request: ReleaseRequest) -> Result<RemovalResult> {
    let family = request.family();
    family.require_host()?;
    let key = match request.key() {
        Ok(key) => key,
        Err(error) if error.code == "resource_changed" => {
            return Ok(RemovalResult::blocked("changed"));
        }
        Err(error) => return Err(error),
    };
    let registry = Registry::open(data, family)?;
    let release = registry.release(key)?;
    if registry.active(release.direction.as_deref())?.as_deref() == Some(key) {
        return Ok(RemovalResult::blocked("selected"));
    }
    let lease = registry.lease(key)?;
    if !unused(&lease)? {
        return Ok(RemovalResult::blocked("running"));
    }
    let retired = registry
        .directory
        .join(format!(".removed-{}", new_token()?));
    fs::rename(&release.root, &retired).map_err(Failure::storage)?;
    let mut cleanup = Staging(Some(retired.clone()));
    let storage_reclaimed = match fs::remove_dir_all(&retired) {
        Ok(()) => {
            cleanup.0 = None;
            true
        }
        Err(error) => {
            eprintln!("reclaim removed model companion: {error}");
            false
        }
    };
    Ok(RemovalResult {
        removed: true,
        storage_reclaimed,
        blocked: None,
    })
}

#[cfg(all(
    test,
    any(
        all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
        all(
            any(windows, target_os = "macos"),
            any(target_arch = "x86_64", target_arch = "aarch64")
        )
    )
))]
mod desktop_tests;
#[cfg(all(test, target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod tests;
#[cfg(all(
    test,
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
mod translation_tests;
