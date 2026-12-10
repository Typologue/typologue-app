use std::{path::Path, time::Duration};

use crate::{Result, sentence_translation::Translator};

pub(crate) const INFERENCE_DEFERRED: &str = "inference_deferred";

pub(crate) fn defer_inference() -> crate::Failure {
    crate::Failure::new(
        INFERENCE_DEFERRED,
        true,
        "local inference is temporarily paused",
    )
}

pub trait LocalInference: Send + Sync {
    fn identity(&self) -> &str;
    fn weights(&self) -> &Path;
    fn generate(&self, prompt: &str, grammar: Option<&str>, timeout: Duration) -> Result<String>;
    fn paused(&self) -> bool;
    fn maintain(&self);
    fn stop(&self);
}

pub trait Platform: Send + Sync {
    fn name(&self) -> &'static str;
    #[cfg(all(
        feature = "desktop-shell",
        any(target_os = "android", target_os = "ios")
    ))]
    fn public_https(&self) -> Option<&dyn crate::articles::network::PublicHttps> {
        None
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>>;
    fn native_speech_provider(&self) -> Option<&'static str> {
        None
    }
    fn native_speech_available(&self, _language: &str) -> bool {
        false
    }
    fn synthesize_speech(&self, _language: &str, _text: &str) -> Result<Vec<u8>> {
        Err(crate::Failure::missing("local speech voice"))
    }
    fn neural_speech(&self) -> Option<&dyn crate::speech::Provider> {
        None
    }
    fn sentence_translator(&self) -> Option<&dyn Translator> {
        None
    }
    fn local_inference(&self) -> Option<&dyn LocalInference> {
        None
    }
    fn analysis_available(&self) -> bool {
        self.analysis_identity().is_some()
    }
    fn analysis_identity(&self) -> Option<String> {
        self.local_inference()
            .map(|provider| provider.identity().into())
    }
    fn analysis_files(&self) -> Option<(&Path, &Path)> {
        None
    }
    fn analysis_weights(&self) -> Option<&Path> {
        self.local_inference()
            .map(LocalInference::weights)
            .or_else(|| self.analysis_files().map(|(_, weights)| weights))
    }
    fn analysis_file_source(&self) -> Option<&'static str> {
        None
    }
    fn analyze(&self, prompt: &str) -> Result<String> {
        self.local_inference()
            .ok_or_else(|| crate::Failure::missing("local inference provider"))?
            .generate(prompt, None, Duration::from_secs(60))
    }
    fn analyze_with_grammar(&self, prompt: &str, grammar: &str) -> Result<String> {
        if let Some(provider) = self.local_inference() {
            provider.generate(prompt, Some(grammar), Duration::from_secs(60))
        } else {
            self.analyze(prompt)
        }
    }
    fn analyze_with_grammar_timeout(
        &self,
        prompt: &str,
        grammar: &str,
        timeout: Duration,
    ) -> Result<String> {
        if let Some(provider) = self.local_inference() {
            provider.generate(prompt, Some(grammar), timeout)
        } else {
            self.analyze_with_grammar(prompt, grammar)
        }
    }
    fn analyze_micro(&self, prompt: &str, grammar: &str, _max_tokens: u32) -> Result<String> {
        self.analyze_with_grammar(prompt, grammar)
    }
    fn supports_decomposed_harness(&self) -> bool {
        false
    }
    fn inference_paused(&self) -> bool {
        #[cfg(all(
            feature = "desktop-shell",
            any(target_os = "android", target_os = "ios")
        ))]
        if mobile_lifecycle::paused() {
            return true;
        }
        self.local_inference().is_some_and(LocalInference::paused)
    }
}

#[cfg(target_os = "android")]
pub(crate) mod android;
#[cfg(target_os = "macos")]
mod darwin;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod desktop;
#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
pub(crate) mod desktop_document;
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", test)
))]
mod desktop_speech;
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
mod warm_server;
#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
))]
pub(crate) static MOBILE_DOCUMENT_PICKER: std::sync::Mutex<()> = std::sync::Mutex::new(());
#[cfg(target_os = "ios")]
pub(crate) mod ios;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(typologue_mobile_inference)]
mod mobile_inference;
#[cfg(all(
    feature = "desktop-shell",
    any(target_os = "android", target_os = "ios")
))]
mod mobile_lifecycle;
#[cfg(any(target_os = "linux", target_os = "macos"))]
mod process;
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    typologue_mobile_speech,
))]
mod sherpa;
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    typologue_mobile_translation,
))]
mod translation;
#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    typologue_mobile_speech,
))]
mod wave;
#[cfg(target_os = "windows")]
pub(crate) mod windows;

#[cfg(any(target_os = "macos", target_os = "windows"))]
use desktop_speech as system_speech;
#[cfg(target_os = "linux")]
use linux::speech as system_speech;

pub fn create(_data: &Path) -> Box<dyn Platform> {
    #[cfg(target_os = "linux")]
    return linux::create(_data);
    #[cfg(target_os = "windows")]
    return windows::create(_data);
    #[cfg(target_os = "macos")]
    return darwin::create(_data);
    #[cfg(target_os = "android")]
    return android::create();
    #[cfg(target_os = "ios")]
    return ios::create(_data);
}

#[cfg(any(
    target_os = "linux",
    target_os = "macos",
    target_os = "windows",
    typologue_mobile_speech,
))]
pub(crate) fn verify_neural_voice(data: &Path, root: &Path, language: &str) -> Result<()> {
    sherpa::verify(data, root, language)
}

fn pcm_wave(clip: Vec<u8>) -> Result<Vec<u8>> {
    if clip.starts_with(b"RIFF") && clip.get(8..12) == Some(b"WAVE") {
        Ok(clip)
    } else {
        Err(crate::Failure::pack("invalid PCM WAV"))
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", test),
    all(target_os = "ios", feature = "desktop-shell"),
    typologue_mobile_speech,
))]
fn mono_pcm_wave_header(rate: u32, pcm_bytes: u32) -> [u8; 44] {
    let mut header =
        *b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\0\0\0\0\0\0\0\0\x02\0\x10\0data\0\0\0\0";
    header[4..8].copy_from_slice(&(36 + pcm_bytes).to_le_bytes());
    header[24..28].copy_from_slice(&rate.to_le_bytes());
    header[28..32].copy_from_slice(&(rate * 2).to_le_bytes());
    header[40..44].copy_from_slice(&pcm_bytes.to_le_bytes());
    header
}

#[cfg(any(
    target_os = "android",
    all(target_os = "ios", not(feature = "desktop-shell"))
))]
struct OfflinePlatform(&'static str);

#[cfg(any(
    target_os = "android",
    all(target_os = "ios", not(feature = "desktop-shell"))
))]
impl Platform for OfflinePlatform {
    fn name(&self) -> &'static str {
        self.0
    }
    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        pcm_wave(clip)
    }
    fn analysis_available(&self) -> bool {
        false
    }
    fn analyze(&self, _prompt: &str) -> Result<String> {
        Err(crate::Failure::missing(
            "local inference provider on this platform",
        ))
    }
}
