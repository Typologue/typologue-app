use std::{
    collections::BTreeMap,
    fs::File,
    path::{Path, PathBuf},
};

use crate::{
    Failure, Result,
    resource_install::inference::{self, speech as release},
    speech::{MAX_TEXT_BYTES, Provider, SAMPLES, neural_sample},
};

use super::wave::has_pcm_variation;

#[cfg(not(typologue_mobile_speech))]
mod desktop;
#[cfg(not(typologue_mobile_speech))]
use desktop::Runtime;
#[cfg(typologue_mobile_speech)]
mod mobile;
#[cfg(typologue_mobile_speech)]
use mobile::Runtime;

pub(in crate::platform) struct Sherpa {
    runtime: Runtime,
    voices: BTreeMap<&'static str, (PathBuf, File)>,
}

impl Sherpa {
    pub(in crate::platform) fn discover(data: &Path) -> Option<Self> {
        let runtime = Runtime::discover(data)?;
        let mut voices = BTreeMap::new();
        for (language, _) in SAMPLES {
            match inference::load_speech(data, language) {
                Ok(Some((root, lease))) => {
                    voices.insert(language, (root.join(release::MODEL), lease));
                }
                Ok(None) => {}
                Err(error) => eprintln!("load {language} neural voice: {error}"),
            }
        }
        Some(Self { runtime, voices })
    }
}

impl Provider for Sherpa {
    fn supports(&self, language: &str) -> bool {
        self.voices.contains_key(language)
    }

    fn weights(&self) -> Vec<&Path> {
        self.voices
            .values()
            .map(|voice| voice.0.as_path())
            .collect()
    }

    fn synthesize(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        let (model, lease) = self
            .voices
            .get(language)
            .ok_or_else(|| Failure::missing("neural voice for this language"))?;
        let root = model.parent().expect("verified neural voice directory");
        self.render_release(root, lease, text)
    }

    fn render_release(&self, root: &Path, lease: &File, text: &str) -> Result<Vec<u8>> {
        validate_text(text)?;
        render(&self.runtime, root, Some(lease), text)
    }
}

pub(in crate::platform) fn verify(data: &Path, root: &Path, language: &str) -> Result<()> {
    if let Some(runtime) = Runtime::discover(data) {
        render(&runtime, root, None, neural_sample(language)?).map_err(|error| {
            if error.code == "busy" {
                error
            } else {
                eprintln!("verify {language} neural voice: {error}");
                Failure::new("resource_incompatible", false, error)
            }
        })?;
    }
    Ok(())
}

fn render(runtime: &Runtime, root: &Path, lease: Option<&File>, text: &str) -> Result<Vec<u8>> {
    let wave = runtime.render(root, lease, text)?;
    if !has_pcm_variation(&wave) {
        return Err(speech_error("local neural speech returned constant PCM"));
    }
    Ok(wave)
}

fn validate_text(text: &str) -> Result<()> {
    if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
        return Err(Failure::invalid("invalid neural speech text"));
    }
    Ok(())
}

fn speech_error(error: impl std::fmt::Display) -> Failure {
    Failure::new("speech_failure", true, error)
}
