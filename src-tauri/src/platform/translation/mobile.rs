use std::{
    ffi::{CStr, CString, c_char},
    path::Path,
};

use sha2::{Digest, Sha256};

use super::{MAX_OUTPUT_BYTES, Models, discover_models, find_model, managed_weights};
use crate::{
    Failure, Result,
    sentence_translation::{MAX_TEXT_BYTES, Translator},
};

// Allow for a cold model load on mobile CPUs. The bridge checks the deadline at decoding steps.
const TIMEOUT_MS: u32 = 20_000;

unsafe extern "C" {
    fn typologue_translation_version() -> *const c_char;
    fn typologue_translate_sentence(
        model_dir: *const c_char,
        input: *const u8,
        input_len: usize,
        output: *mut u8,
        output_capacity: usize,
        output_len: *mut usize,
        timeout_ms: u32,
    ) -> i32;
}

pub(in crate::platform) struct MobileTranslator {
    models: Models,
}

impl MobileTranslator {
    pub(in crate::platform) fn discover(data: &Path) -> Option<Self> {
        // The linked bridge owns a static, NUL-terminated version string.
        let version = unsafe { typologue_translation_version() };
        if version.is_null() {
            return None;
        }
        let version = unsafe { CStr::from_ptr(version) }.to_bytes();
        if !version.starts_with(b"CTranslate2 ") {
            return None;
        }
        let mut identity = Sha256::new();
        identity.update(b"typologue-mobile-ctranslate2-sentence-v1");
        identity.update(version);
        let models = discover_models(data, &identity, None, true);
        (!models.is_empty()).then_some(Self { models })
    }
}

impl Translator for MobileTranslator {
    fn identity(&self, source: &str, target: &str) -> Option<&str> {
        find_model(&self.models, source, target).map(|model| model.identity.as_str())
    }

    fn translate(&self, source: &str, target: &str, identity: &str, text: &str) -> Result<String> {
        let model = find_model(&self.models, source, target)
            .filter(|model| model.identity == identity)
            .ok_or_else(|| Failure::missing("sentence translation direction"))?;
        if text.is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(Failure::invalid("invalid sentence translation text"));
        }
        if !model.unchanged() {
            return Err(Failure::inference("reload the changed translation model"));
        }
        let directory = CString::new(model.directory.as_os_str().as_encoded_bytes())
            .map_err(Failure::inference)?;
        let mut output = vec![0; MAX_OUTPUT_BYTES];
        let mut written = 0;
        // The bridge borrows these buffers for this call and writes at most output.len() bytes.
        let status = unsafe {
            typologue_translate_sentence(
                directory.as_ptr(),
                text.as_ptr(),
                text.len(),
                output.as_mut_ptr(),
                output.len(),
                &mut written,
                TIMEOUT_MS,
            )
        };
        match status {
            0 if (1..=output.len()).contains(&written) => {}
            2 => return Err(Failure::inference("sentence translation timed out")),
            3 => {
                return Err(Failure::inference(
                    "sentence translation exceeded a size limit",
                ));
            }
            _ => return Err(Failure::inference("sentence translation failed")),
        }
        if !model.unchanged() {
            return Err(Failure::inference(
                "the model changed during sentence translation",
            ));
        }
        output.truncate(written);
        String::from_utf8(output).map_err(Failure::inference)
    }

    fn unmanaged_directions(&self) -> Vec<(&str, &str)> {
        Vec::new()
    }

    fn files(&self) -> Vec<&Path> {
        Vec::new()
    }

    fn managed_weights(&self) -> Vec<&Path> {
        managed_weights(&self.models)
    }
}
