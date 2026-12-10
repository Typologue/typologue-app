use std::{
    ffi::{CString, c_char},
    fs::File,
    path::Path,
    sync::Mutex,
};

use crate::{
    Failure, Result,
    platform::{
        mono_pcm_wave_header,
        wave::{MAX_WAVE_BYTES, WAVE_HEADER_BYTES},
    },
};

use super::{release, speech_error};

// Mobile calls include a cold ONNX session and frontend load.
const TIMEOUT_MS: u32 = 60_000;
static RUNNING: Mutex<()> = Mutex::new(());

type Render = unsafe extern "C" fn(
    *const c_char,
    *const c_char,
    *const c_char,
    *const c_char,
    *mut u8,
    usize,
    *mut usize,
    *mut u32,
    u32,
) -> i32;

unsafe extern "C" {
    fn typologue_render_neural_speech(
        model: *const c_char,
        tokens: *const c_char,
        lexicon: *const c_char,
        text: *const c_char,
        pcm: *mut u8,
        capacity: usize,
        bytes: *mut usize,
        sample_rate: *mut u32,
        timeout_ms: u32,
    ) -> i32;
    #[cfg(typologue_mobile_speech_espeak)]
    fn typologue_render_neural_speech_espeak(
        model: *const c_char,
        tokens: *const c_char,
        data: *const c_char,
        text: *const c_char,
        pcm: *mut u8,
        capacity: usize,
        bytes: *mut usize,
        sample_rate: *mut u32,
        timeout_ms: u32,
    ) -> i32;
}

pub(super) struct Runtime;

impl Runtime {
    pub(super) fn discover(_data: &Path) -> Option<Self> {
        Some(Self)
    }

    pub(super) fn render(&self, root: &Path, _lease: Option<&File>, text: &str) -> Result<Vec<u8>> {
        let _running = RUNNING
            .try_lock()
            .map_err(|_| Failure::busy("local neural speech is running"))?;
        let path = |name| CString::new(root.join(name).as_os_str().as_encoded_bytes());
        let model = path(release::MODEL).map_err(speech_error)?;
        let tokens = path(release::TOKENS).map_err(speech_error)?;
        let (frontend, render): (&str, Render) = match root.join(release::ESPEAK_DATA).is_dir() {
            #[cfg(typologue_mobile_speech_espeak)]
            true => (release::ESPEAK_DATA, typologue_render_neural_speech_espeak),
            #[cfg(not(typologue_mobile_speech_espeak))]
            true => {
                return Err(speech_error(
                    "this host requires lexicon-based neural voices",
                ));
            }
            false => (release::LEXICON, typologue_render_neural_speech),
        };
        let frontend = path(frontend).map_err(speech_error)?;
        let text = CString::new(text).map_err(speech_error)?;
        let mut wav = vec![0; MAX_WAVE_BYTES];
        let (mut bytes, mut rate) = (0, 0);
        // The bridge uses these UTF-8 paths and writes PCM only within this slice before returning.
        let status = unsafe {
            render(
                model.as_ptr(),
                tokens.as_ptr(),
                frontend.as_ptr(),
                text.as_ptr(),
                wav[WAVE_HEADER_BYTES..].as_mut_ptr(),
                MAX_WAVE_BYTES - WAVE_HEADER_BYTES,
                &mut bytes,
                &mut rate,
                TIMEOUT_MS,
            )
        };
        match status {
            0 if (2..=MAX_WAVE_BYTES - WAVE_HEADER_BYTES).contains(&bytes)
                && bytes.is_multiple_of(2)
                && (8_000..=48_000).contains(&rate) =>
            {
                wav.truncate(WAVE_HEADER_BYTES + bytes);
                wav[..WAVE_HEADER_BYTES].copy_from_slice(&mono_pcm_wave_header(rate, bytes as u32));
                Ok(wav)
            }
            2 => Err(speech_error("local neural speech timed out")),
            _ => Err(speech_error(
                "local neural speech did not return valid PCM audio",
            )),
        }
    }
}
