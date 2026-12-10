use std::{
    collections::BTreeMap,
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock},
    time::{Duration, Instant},
};

use crate::platform::{
    process::{capture, remaining},
    wave::{MAX_WAVE_BYTES, normalize_wave},
};

use crate::{
    Failure, Result,
    speech::{MAX_TEXT_BYTES, SAMPLES},
};

const MAX_VOICE_LIST_BYTES: usize = 64 * 1024;
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(3);

pub(crate) struct Speech {
    executable: PathBuf,
    voices: BTreeMap<&'static str, String>,
    active: Mutex<()>,
}

pub(crate) fn system() -> Option<&'static Speech> {
    static SYSTEM: OnceLock<Option<Speech>> = OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            [
                "/usr/bin/espeak-ng",
                "/usr/local/bin/espeak-ng",
                "/run/current-system/sw/bin/espeak-ng",
            ]
            .iter()
            .find_map(|candidate| Speech::probe(Path::new(candidate)))
        })
        .as_ref()
}

impl Speech {
    pub(crate) fn provider(&self) -> &'static str {
        "eSpeak NG"
    }

    fn probe(candidate: &Path) -> Option<Self> {
        let executable = candidate.canonicalize().ok()?;
        let metadata = executable.metadata().ok()?;
        if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
            return None;
        }
        let mut voices = BTreeMap::new();
        for (language, sample) in SAMPLES {
            let deadline = Instant::now() + PROBE_TIMEOUT;
            let mut command = command(&executable);
            command.arg(format!("--voices={language}"));
            let Ok(listing) = capture(command, None, MAX_VOICE_LIST_BYTES, PROBE_TIMEOUT) else {
                continue;
            };
            let Ok(listing) = std::str::from_utf8(&listing) else {
                continue;
            };
            let voice = built_in_voices(listing, language).find(|voice| {
                remaining(deadline)
                    .and_then(|time| render(&executable, voice, sample, time))
                    .is_ok()
            });
            if let Some(voice) = voice {
                voices.insert(language, voice.into());
            }
        }
        (!voices.is_empty()).then_some(Self {
            executable,
            voices,
            active: Mutex::new(()),
        })
    }

    pub(crate) fn supports(&self, language: &str) -> bool {
        self.voices.contains_key(language)
    }

    pub(crate) fn synthesize(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        let voice = self
            .voices
            .get(language)
            .ok_or_else(|| Failure::missing("local speech voice"))?;
        let _active = self
            .active
            .try_lock()
            .map_err(|_| Failure::busy("local speech provider is busy"))?;
        render(&self.executable, voice, text, SPEECH_TIMEOUT)
            .map_err(|error| Failure::new("speech_failure", true, error))
    }
}

fn built_in_voices<'a>(listing: &'a str, language: &'a str) -> impl Iterator<Item = &'a str> {
    listing
        .lines()
        .filter_map(move |row| {
            let mut fields = row.split_ascii_whitespace();
            fields.next()?.parse::<u32>().ok()?;
            let code = fields.next()?;
            if code != language
                && !code
                    .strip_prefix(language)
                    .is_some_and(|rest| rest.starts_with('-'))
            {
                return None;
            }
            let file = fields.nth(2)?;
            (!file.starts_with("mb/")
                && file.split('/').all(|part| {
                    part.as_bytes()
                        .first()
                        .is_some_and(u8::is_ascii_alphanumeric)
                        && part
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                }))
            .then_some(file)
        })
        .take(3)
}

fn command(executable: &Path) -> Command {
    let mut command = Command::new(executable);
    command.env("LC_ALL", "C");
    command
}

fn render(executable: &Path, voice: &str, text: &str, timeout: Duration) -> io::Result<Vec<u8>> {
    if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid local speech text",
        ));
    }
    let mut command = command(executable);
    command.args(["--stdout", "--stdin", "-b", "1", "-v", voice]);
    let bytes = capture(command, Some(text.as_bytes()), MAX_WAVE_BYTES, timeout)?;
    normalize_wave(bytes)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid local speech wave"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_executable_and_mbrola_only_voices_are_unavailable() {
        assert!(Speech::probe(Path::new("/nonexistent/typologue/espeak-ng")).is_none());
        let rows = "1 ja --/M japanese-mbrola-1 mb/mb-jp1\n5 variant --/M Variant !v/Voice\n5 ko --/M Korean ko\n";
        assert_eq!(built_in_voices(rows, "ja").next(), None);
        assert_eq!(built_in_voices(rows, "ko").next(), Some("ko"));
        assert_eq!(
            built_in_voices("2 en-gb --/M English gmw/en (en 2)", "en").next(),
            Some("gmw/en")
        );
    }
}
