use std::{ffi::c_char, path::Path, sync::OnceLock};

use crate::{
    Failure, Result,
    articles::network::PublicHttps,
    platform::{mono_pcm_wave_header, pcm_wave},
    speech::MAX_TEXT_BYTES,
};

use super::Platform;

const WAV_HEADER: usize = 44;
const MAX_PCM_BYTES: usize = 4 * 1024 * 1024 - WAV_HEADER;

unsafe extern "C" {
    fn typologue_ios_voices() -> u32;
    fn typologue_ios_render(
        voice: u32,
        text: *const c_char,
        text_len: usize,
        pcm: *mut u8,
        limit: usize,
        bytes: *mut usize,
        rate: *mut u32,
    ) -> i32;
}

pub(super) struct Ios {
    voices: OnceLock<u32>,
    #[cfg(typologue_mobile_translation)]
    translator: Option<crate::platform::translation::MobileTranslator>,
    #[cfg(typologue_mobile_speech)]
    neural_speech: Option<crate::platform::sherpa::Sherpa>,
    #[cfg(typologue_mobile_inference)]
    inference: Option<crate::platform::mobile_inference::MobileInference>,
}

impl Ios {
    pub(super) fn new(_data: &Path) -> Self {
        Self {
            voices: OnceLock::new(),
            #[cfg(typologue_mobile_translation)]
            translator: crate::platform::translation::MobileTranslator::discover(_data),
            #[cfg(typologue_mobile_speech)]
            neural_speech: crate::platform::sherpa::Sherpa::discover(_data),
            #[cfg(typologue_mobile_inference)]
            inference: crate::platform::mobile_inference::MobileInference::discover(_data),
        }
    }

    fn voices(&self) -> u32 {
        // The native query only returns the supported installed Apple voices.
        *self
            .voices
            .get_or_init(|| unsafe { typologue_ios_voices() })
    }
}

fn language_bit(language: &str) -> u32 {
    match language {
        "en" => 1,
        "ja" => 2,
        "ko" => 4,
        _ => 0,
    }
}

impl Platform for Ios {
    fn name(&self) -> &'static str {
        "ios"
    }

    fn public_https(&self) -> Option<&dyn PublicHttps> {
        Some(self)
    }

    #[cfg(typologue_mobile_translation)]
    fn sentence_translator(&self) -> Option<&dyn crate::sentence_translation::Translator> {
        self.translator.as_ref().map(|translator| translator as _)
    }

    #[cfg(typologue_mobile_speech)]
    fn neural_speech(&self) -> Option<&dyn crate::speech::Provider> {
        self.neural_speech.as_ref().map(|voice| voice as _)
    }

    fn voice(&self, clip: Vec<u8>) -> Result<Vec<u8>> {
        pcm_wave(clip)
    }

    fn native_speech_provider(&self) -> Option<&'static str> {
        (self.voices() != 0).then_some("Apple AVSpeechSynthesizer")
    }

    fn native_speech_available(&self, language: &str) -> bool {
        self.voices() & language_bit(language) != 0
    }

    fn synthesize_speech(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(Failure::invalid("invalid system speech text"));
        }
        let voice = language_bit(language);
        if voice == 0 || self.voices() & voice == 0 {
            return Err(Failure::missing("local speech voice"));
        }

        let mut wav = vec![0; WAV_HEADER + MAX_PCM_BYTES];
        let (mut length, mut rate) = (0, 0);
        // The bridge copies the text before queueing work and writes to these pointers
        // only on this thread, before the call returns.
        let status = unsafe {
            typologue_ios_render(
                voice,
                text.as_ptr().cast(),
                text.len(),
                wav[WAV_HEADER..].as_mut_ptr(),
                MAX_PCM_BYTES,
                &mut length,
                &mut rate,
            )
        };
        let detail = match status {
            0 if (2..=MAX_PCM_BYTES).contains(&length)
                && length.is_multiple_of(2)
                && (8_000..=96_000).contains(&rate) =>
            {
                wav.truncate(WAV_HEADER + length);
                wav[..WAV_HEADER].copy_from_slice(&mono_pcm_wave_header(rate, length as u32));
                return Ok(wav);
            }
            1 => return Err(Failure::missing("local speech voice")),
            2 => "system speech is already running",
            3 => "system speech timed out",
            4 => "system speech stopped when the app entered the background",
            _ => "system speech did not return valid PCM audio",
        };
        Err(Failure::new("speech_failure", true, detail))
    }

    #[cfg(typologue_mobile_inference)]
    fn local_inference(&self) -> Option<&dyn crate::platform::LocalInference> {
        self.inference.as_ref().map(|provider| provider as _)
    }
}
