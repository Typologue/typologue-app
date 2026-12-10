use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, Read},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Mutex,
    time::Duration,
};

use serde::Deserialize;

use super::desktop::{Scratch, wait_for_child};
use crate::{
    Failure, Result,
    speech::{MAX_TEXT_BYTES, SAMPLES},
};

const MAX_CATALOG: usize = 64 * 1024;
const MAX_WAVE: usize = 4 * 1024 * 1024;
const CATALOG_TIMEOUT: Duration = Duration::from_secs(5);
const SPEECH_TIMEOUT: Duration = Duration::from_secs(12);
const WINDOWS_SCRIPT: &str = include_str!("windows/speech.ps1");

#[derive(Clone, Copy)]
enum Engine {
    Say,
    Sapi,
}

#[derive(Deserialize)]
struct Voice {
    name: String,
    locale: String,
}

pub(super) struct Speech {
    executable: PathBuf,
    engine: Engine,
    voices: BTreeMap<&'static str, Voice>,
    active: Mutex<()>,
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
pub(super) fn system() -> Option<&'static Speech> {
    static SYSTEM: std::sync::OnceLock<Option<Speech>> = std::sync::OnceLock::new();
    SYSTEM
        .get_or_init(|| {
            let (engine, executable) = if cfg!(windows) {
                let root = std::env::var_os("SystemRoot").map(PathBuf::from)?;
                (
                    Engine::Sapi,
                    root.join("System32/WindowsPowerShell/v1.0/powershell.exe"),
                )
            } else {
                (Engine::Say, PathBuf::from("/usr/bin/say"))
            };
            if !executable.is_absolute() || !executable.is_file() {
                return None;
            }
            match Speech::discover(engine, executable) {
                Ok(speech) if !speech.voices.is_empty() => Some(speech),
                Ok(_) => None,
                Err(error) => {
                    eprintln!("{} voice discovery: {error}", engine.name());
                    None
                }
            }
        })
        .as_ref()
}

impl Speech {
    fn discover(engine: Engine, executable: PathBuf) -> io::Result<Self> {
        let scratch = Scratch::create()?;
        let output = scratch.0.join("voices");
        let mut command = engine.command(&executable);
        match engine {
            Engine::Say => {
                command.args(["-v", "?"]).stdout(File::create(&output)?);
            }
            Engine::Sapi => {
                command
                    .env("TYPOLOGUE_SPEECH_MODE", "voices")
                    .env("TYPOLOGUE_SPEECH_OUTPUT", &output);
            }
        }
        run(command, CATALOG_TIMEOUT)?;
        let bytes = read_bounded(&output, MAX_CATALOG)?;
        let voices = match engine {
            Engine::Say => say_voices(std::str::from_utf8(&bytes).map_err(io::Error::other)?),
            Engine::Sapi => serde_json::from_slice(&bytes).map_err(io::Error::other)?,
        };
        Ok(Self {
            executable,
            engine,
            voices: matching_voices(voices),
            active: Mutex::new(()),
        })
    }

    pub(super) fn provider(&self) -> &'static str {
        self.engine.name()
    }

    pub(super) fn supports(&self, language: &str) -> bool {
        self.voices.contains_key(language)
    }

    pub(super) fn synthesize(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        let voice = self
            .voices
            .get(language)
            .ok_or_else(|| Failure::missing("local speech voice"))?;
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(Failure::invalid("invalid system speech text"));
        }
        let _active = self
            .active
            .try_lock()
            .map_err(|_| Failure::busy("local speech provider is busy"))?;
        self.render(voice, text)
            .map_err(|error| Failure::new("speech_failure", true, error))
    }

    fn render(&self, voice: &Voice, text: &str) -> io::Result<Vec<u8>> {
        let scratch = Scratch::create()?;
        let input = scratch.0.join("text");
        let output = scratch.0.join("speech.wav");
        let mut command = self.engine.command(&self.executable);
        match self.engine {
            Engine::Say => {
                // Separate bracket pairs so source text cannot become embedded speech commands.
                if text.contains("[[") {
                    fs::write(&input, text.replace('[', "[\u{200b}"))?;
                } else {
                    fs::write(&input, text)?;
                }
                command
                    .arg("-v")
                    .arg(&voice.name)
                    .arg("-f")
                    .arg(&input)
                    .arg("-o")
                    .arg(&output)
                    .args([
                        "--file-format=WAVE",
                        "--data-format=LEI16@22050",
                        "--channels=1",
                    ]);
            }
            Engine::Sapi => {
                fs::write(&input, text)?;
                command
                    .env("TYPOLOGUE_SPEECH_MODE", "render")
                    .env("TYPOLOGUE_SPEECH_NAME", &voice.name)
                    .env("TYPOLOGUE_SPEECH_LOCALE", &voice.locale)
                    .env("TYPOLOGUE_SPEECH_INPUT", &input)
                    .env("TYPOLOGUE_SPEECH_OUTPUT", &output);
            }
        }
        run(command, SPEECH_TIMEOUT)?;
        let bytes = read_bounded(&output, MAX_WAVE)?;
        wave(&bytes)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid system speech WAV"))
    }
}

impl Engine {
    fn name(self) -> &'static str {
        match self {
            Self::Say => "macOS System Speech",
            Self::Sapi => "Windows SAPI",
        }
    }

    fn command(self, executable: &Path) -> Command {
        let mut command = Command::new(executable);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        match self {
            Self::Say => {
                command.env("LC_ALL", "en_US.UTF-8");
            }
            Self::Sapi => {
                command.args([
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    WINDOWS_SCRIPT,
                ]);
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt;
                    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
            }
        }
        command
    }
}

fn say_voices(list: &str) -> Vec<Voice> {
    list.lines()
        .filter_map(|line| {
            let (voice, _) = line.split_once('#')?;
            let (name, locale) = voice.trim_end().rsplit_once(char::is_whitespace)?;
            Some(Voice {
                name: name.trim().to_owned(),
                locale: locale.to_owned(),
            })
        })
        .collect()
}

fn matching_voices(voices: Vec<Voice>) -> BTreeMap<&'static str, Voice> {
    let mut found = BTreeMap::new();
    for voice in voices {
        if voice.name.trim().is_empty()
            || voice.name == "?"
            || voice.name.chars().any(char::is_control)
        {
            continue;
        }
        let Some(locale) = voice.locale.split(['-', '_']).next() else {
            continue;
        };
        if let Some((tag, _)) = SAMPLES
            .iter()
            .find(|(tag, _)| locale.eq_ignore_ascii_case(tag))
        {
            found.entry(*tag).or_insert(voice);
        }
    }
    found
}

fn run(mut command: Command, timeout: Duration) -> io::Result<()> {
    let child = command.spawn()?;
    if !wait_for_child(child, timeout)?.success() {
        return Err(io::Error::other("local system speech process failed"));
    }
    Ok(())
}

fn read_bounded(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "system speech output exceeds its size limit",
        ));
    }
    Ok(bytes)
}

fn wave(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 12
        || &bytes[..4] != b"RIFF"
        || &bytes[8..12] != b"WAVE"
        || little_u32(&bytes[4..]) as usize != bytes.len() - 8
    {
        return None;
    }
    let mut remaining = &bytes[12..];
    let mut format = None;
    let mut data = None;
    while !remaining.is_empty() {
        let (header, body) = remaining.split_at_checked(8)?;
        let size = little_u32(&header[4..]) as usize;
        let payload = body.get(..size)?;
        match &header[..4] {
            b"fmt " if format.is_none() => format = Some(sample_rate(payload)?),
            b"data" if data.is_none() => data = Some(payload),
            b"fmt " | b"data" => return None,
            _ => {}
        }
        remaining = body.get(size.checked_add(size % 2)?..)?;
    }
    let rate = format?;
    let pcm = data.filter(|data| !data.is_empty() && data.len() % 2 == 0)?;
    let mut output = Vec::with_capacity(44 + pcm.len());
    output.extend_from_slice(&super::mono_pcm_wave_header(rate, pcm.len() as u32));
    output.extend_from_slice(pcm);
    Some(output)
}

fn sample_rate(format: &[u8]) -> Option<u32> {
    let fixed = format.get(..16)?;
    const PCM_GUID: [u8; 16] = [1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113];
    let pcm = fixed[..2] == [1, 0]
        || (fixed[..2] == [254, 255]
            && format.get(16..20) == Some(&[22, 0, 16, 0])
            && format.get(24..40) == Some(&PCM_GUID));
    let rate = little_u32(&fixed[4..]);
    (pcm && fixed[2..4] == [1, 0]
        && fixed[12..16] == [2, 0, 16, 0]
        && (8_000..=48_000).contains(&rate)
        && little_u32(&fixed[8..]) == rate * 2)
        .then_some(rate)
}

fn little_u32(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes[..4].try_into().expect("validated PCM field"))
}

#[cfg(all(test, any(target_os = "macos", target_os = "windows")))]
#[test]
#[ignore = "requires an installed English system voice and a local starter pack"]
fn native_desktop_system_speech() {
    use base64::Engine as _;
    use serde_json::{Value, json};

    let profile = Scratch::create().unwrap();
    let pack = crate::optional_starter_pack()
        .expect("set TYPOLOGUE_TEST_PACK to an external language pack directory");
    let app = crate::Application::open(&pack, &profile.0).unwrap();
    let call = |operation, payload: Value| {
        app.dispatch(
            serde_json::from_value(json!({ "operation": operation, "payload": payload })).unwrap(),
        )
        .unwrap()
    };
    let overview = call("getStorageOverview", Value::Null);
    let entry = overview["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["id"] == "system-speech")
        .expect("installed native system voices");
    assert_eq!(entry["sizeBytes"], 0);
    assert_eq!(entry["details"]["provider"], system().unwrap().provider());
    let languages = entry["details"]["languages"].as_array().unwrap();
    assert!(languages.iter().any(|language| language == "en"));
    let validate_audio = |value: Value| {
        let encoded = value
            .as_str()
            .unwrap()
            .strip_prefix("data:audio/wav;base64,")
            .unwrap();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert!(wave(&bytes).is_some());
    };
    for language in languages {
        validate_audio(call("previewSystemVoice", json!({ "language": language })));
    }
    let imported = call(
        "importArticle",
        json!({ "requestId": "native-speech", "language": "en",
                "source": { "kind": "text", "text": "I am Pete." } }),
    );
    let selected = &imported["selection"];
    let open = call("open", selected.clone());
    assert_eq!(open["nativeSpeech"]["sentences"], json!([true]));
    validate_audio(call(
        "speak",
        json!({ "selection": selected, "sentence": 0 }),
    ));
    validate_audio(call(
        "speak",
        json!({ "selection": selected, "sentence": 0, "unit": 0 }),
    ));
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn riff(format: &[u8]) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVE".to_vec();
        for (name, body) in [
            (b"JUNK", &[48_u8][..]),
            (b"fmt ", format),
            (b"data", &[1, 0, 2, 0]),
        ] {
            bytes.extend_from_slice(name);
            bytes.extend_from_slice(&(body.len() as u32).to_le_bytes());
            bytes.extend_from_slice(body);
            if body.len() % 2 == 1 {
                bytes.push(0);
            }
        }
        let size = (bytes.len() - 8) as u32;
        bytes[4..8].copy_from_slice(&size.to_le_bytes());
        bytes
    }

    const PCM: &[u8] = b"\x01\0\x01\0\x22\x56\0\0\x44\xac\0\0\x02\0\x10\0";

    fn worker(script: &str) -> (Scratch, PathBuf) {
        let scratch = Scratch::create().unwrap();
        let executable = scratch.0.join("speech worker");
        fs::write(&executable, script).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(scratch.0.join("sample"), riff(PCM)).unwrap();
        (scratch, executable)
    }

    #[test]
    fn macos_catalog_selects_installed_languages_and_sends_literal_source_to_file() {
        let (fixture, executable) = worker(
            r#"#!/bin/sh
set -eu
if [ "$2" = '?' ]; then
    printf '%s\n' 'Martha Premium   en_GB # Sample' 'Kyoko (Enhanced) ja_JP # Sample' 'Thomas fr_FR # Sample'
else
    [ "$1" = '-v' ] && [ "$2" = 'Kyoko (Enhanced)' ]
    [ "$3" = '-f' ] && [ "$5" = '-o' ]
    [ "$7" = '--file-format=WAVE' ] && [ "$8" = '--data-format=LEI16@22050' ]
    cp "$4" "$(dirname "$0")/recited"
    cp "$(dirname "$0")/sample" "$6"
fi
"#,
        );
        let speech = Speech::discover(Engine::Say, executable).unwrap();
        assert_eq!(speech.provider(), "macOS System Speech");
        assert!(speech.supports("en") && speech.supports("ja") && !speech.supports("ko"));
        let bytes = speech.synthesize("ja", "[[[text.").unwrap();
        assert_eq!(&bytes[44..], &[1, 0, 2, 0]);
        assert_eq!(
            fs::read_to_string(fixture.0.join("recited")).unwrap(),
            "[\u{200b}[\u{200b}[\u{200b}text."
        );
    }

    #[test]
    fn windows_catalog_and_render_keep_locale_and_text_in_separate_fields() {
        let (fixture, executable) = worker(
            r#"#!/bin/sh
set -eu
[ "$#" = 5 ] && [ "$1" = '-NoLogo' ] && [ "$3" = '-NonInteractive' ] && [ "$4" = '-Command' ]
case "$5" in *'GetInstalledVoices'*'SetOutputToWaveFile'*) ;; *) exit 1 ;; esac
if [ "$TYPOLOGUE_SPEECH_MODE" = 'voices' ]; then
    printf '%s' '[{"name":"Sample English","locale":"en-US"},{"name":"Sample Korean","locale":"ko-KR"},{"name":"Sample","locale":"eng"}]' > "$TYPOLOGUE_SPEECH_OUTPUT"
else
    [ "$TYPOLOGUE_SPEECH_MODE" = 'render' ]
    [ "$TYPOLOGUE_SPEECH_NAME" = 'Sample Korean' ] && [ "$TYPOLOGUE_SPEECH_LOCALE" = 'ko-KR' ]
    cp "$TYPOLOGUE_SPEECH_INPUT" "$(dirname "$0")/recited"
    cp "$(dirname "$0")/sample" "$TYPOLOGUE_SPEECH_OUTPUT"
fi
"#,
        );
        let speech = Speech::discover(Engine::Sapi, executable).unwrap();
        assert_eq!(speech.provider(), "Windows SAPI");
        assert!(speech.supports("en") && speech.supports("ko") && !speech.supports("ja"));
        assert!(speech.synthesize("ja", "Unavailable.").is_err());
        let sample = "Sample \u{d55c}\u{ad6d}\u{c5b4}.";
        let bytes = speech.synthesize("ko", sample).unwrap();
        assert_eq!(&bytes[44..], &[1, 0, 2, 0]);
        assert_eq!(
            fs::read_to_string(fixture.0.join("recited")).unwrap(),
            sample
        );
    }

    #[test]
    fn normalizes_pcm_extensions_and_rejects_malformed_audio() {
        let mut extensible = PCM.to_vec();
        extensible[..2].copy_from_slice(&[254, 255]);
        extensible.extend_from_slice(&[
            22, 0, 16, 0, 4, 0, 0, 0, 1, 0, 0, 0, 0, 0, 16, 0, 128, 0, 0, 170, 0, 56, 155, 113,
        ]);
        assert_eq!(wave(&riff(&extensible)), wave(&riff(PCM)));
        extensible[24] = 3;
        assert!(wave(&riff(&extensible)).is_none());
        let mut truncated = riff(PCM);
        truncated.pop();
        assert!(wave(&truncated).is_none());
    }

    #[test]
    fn local_process_timeout_and_output_bounds_are_enforced() {
        let mut command = Command::new("/bin/sleep");
        command.arg("20");
        let error = run(command, Duration::from_millis(50)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        let scratch = Scratch::create().unwrap();
        let output = scratch.0.join("oversized");
        File::create(&output)
            .unwrap()
            .set_len(MAX_WAVE as u64 + 1)
            .unwrap();
        assert_eq!(
            read_bounded(&output, MAX_WAVE).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
