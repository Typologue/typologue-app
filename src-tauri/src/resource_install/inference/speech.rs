#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use std::path::PathBuf;
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::Path,
};

use crate::{Failure, Result};

pub(super) const NOTICE_HEADER: &str = "Typologue Sherpa-ONNX VITS speech model v1";
pub const MODEL: &str = "model.onnx";
pub const TOKENS: &str = "tokens.txt";
pub const LEXICON: &str = "lexicon.txt";
pub const ESPEAK_DATA: &str = "espeak-ng-data";
pub(super) const PAYLOADS: &[&str] = &[super::NOTICE, "LICENSE.txt", MODEL, TOKENS, LEXICON];
pub(super) const ESPEAK_PAYLOADS: &[&str] = &[
    "espeak-ng-data/LICENSE.txt",
    "espeak-ng-data/phondata",
    "espeak-ng-data/phonindex",
    "espeak-ng-data/phontab",
    "espeak-ng-data/intonations",
    "espeak-ng-data/ko_dict",
    "espeak-ng-data/en_dict",
    "espeak-ng-data/lang/ko",
];
pub(super) const ESPEAK_DIRECTORIES: &[&str] = &[ESPEAK_DATA, "espeak-ng-data/lang"];

pub(super) fn complete(sums: &BTreeMap<&str, String>) -> bool {
    if sums.contains_key(LEXICON) {
        return sums.len() == PAYLOADS.len() && PAYLOADS.iter().all(|name| sums.contains_key(name));
    }
    PAYLOADS
        .iter()
        .copied()
        .filter(|name| *name != LEXICON)
        .chain(ESPEAK_PAYLOADS.iter().copied())
        .all(|name| sums.contains_key(name))
}

pub(super) fn validate_frontend(
    sums: &BTreeMap<&str, String>,
    language: Option<&str>,
) -> Result<()> {
    if sums.contains_key(LEXICON) {
        return Ok(());
    }
    if language != Some("ko") {
        return Err(Failure::pack(
            "the included eSpeak data is for Korean voices",
        ));
    }
    if cfg!(all(
        any(target_os = "android", target_os = "ios"),
        not(typologue_mobile_speech_espeak)
    )) {
        return Err(Failure::new(
            "resource_incompatible",
            false,
            "this host requires lexicon-based neural voices",
        ));
    }
    Ok(())
}

pub(super) fn validate_directories(root: &Path, sums: &BTreeMap<&str, String>) -> Result<()> {
    if sums.contains_key(LEXICON) {
        return match fs::symlink_metadata(root.join(ESPEAK_DATA)) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            _ => Err(Failure::pack("unexpected installed eSpeak data")),
        };
    }
    for name in ESPEAK_DIRECTORIES {
        if !fs::symlink_metadata(root.join(name)).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(Failure::pack("invalid installed eSpeak data directory"));
        }
    }
    Ok(())
}

pub(super) fn valid_language(language: &str) -> bool {
    matches!(language, "en" | "ja" | "ko")
}

pub(super) fn parse_notice(notice: &str) -> Result<(String, Option<String>)> {
    let mut lines = notice.lines();
    if lines.next() != Some(NOTICE_HEADER) {
        return Err(Failure::pack("incompatible neural voice notice"));
    }
    let title = lines
        .next()
        .and_then(|line| line.strip_prefix("Title "))
        .filter(|value| {
            !value.trim().is_empty()
                && value.chars().count() <= 120
                && !value.chars().any(char::is_control)
        })
        .ok_or_else(|| Failure::pack("invalid neural voice title"))?;
    let language = lines
        .next()
        .and_then(|line| line.strip_prefix("Language "))
        .filter(|value| valid_language(value))
        .ok_or_else(|| Failure::pack("invalid neural voice language"))?;
    Ok((title.to_owned(), Some(language.to_owned())))
}

pub(super) fn limit(name: &str) -> Option<u64> {
    match name {
        MODEL => Some(512 * 1024 * 1024),
        TOKENS => Some(1024 * 1024),
        LEXICON => Some(64 * 1024 * 1024),
        "espeak-ng-data/phondata" | "espeak-ng-data/ko_dict" | "espeak-ng-data/en_dict" => {
            Some(4 * 1024 * 1024)
        }
        _ => None,
    }
}

pub(super) fn validate_payload(name: &str, file: &mut File, length: u64) -> Result<()> {
    if name != MODEL {
        return Ok(());
    }
    if length < 1024 {
        return Err(Failure::pack("truncated neural voice model"));
    }
    // ONNX ModelProto's first field is its nonzero varint IR version.
    let mut header = [0_u8; 2];
    file.read_exact(&mut header).map_err(Failure::pack)?;
    if header[0] != 8 || header[1] == 0 {
        return Err(Failure::pack("invalid neural voice model header"));
    }
    Ok(())
}

pub(super) fn runner_configured(_data: &Path) -> bool {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    return runner(_data).is_some();
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    return cfg!(typologue_mobile_speech);
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
pub fn runner(data: &Path) -> Option<PathBuf> {
    let filename = if cfg!(windows) {
        "sherpa-onnx-offline-tts.exe"
    } else {
        "sherpa-onnx-offline-tts"
    };
    let path = std::env::var_os("TYPOLOGUE_SHERPA_TTS")
        .map(PathBuf::from)
        .unwrap_or_else(|| data.join("speech").join(filename));
    let executable = path.canonicalize().ok()?;
    super::is_companion_executable(&executable).then_some(executable)
}
