use std::{
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::Instant,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{
    Manager, Wry,
    plugin::{Builder, PluginHandle, TauriPlugin},
};

use crate::{
    Failure, Result,
    articles::network::{PublicHttps, network_error, remaining},
    platform::{Platform, pcm_wave},
    resource_install::SourceOutcome,
    speech::{MAX_TEXT_BYTES, SAMPLES},
};

const MAX_WAVE_BYTES: usize = 4 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct Host(PluginHandle<Wry>);

static NETWORK_HOST: OnceLock<Host> = OnceLock::new();

pub(crate) fn socket_request(
    host: &str,
    port: u16,
    secure: bool,
    addresses: &[IpAddr],
    request: &[u8],
    deadline: Instant,
    limit: usize,
) -> Result<Vec<u8>> {
    #[derive(Deserialize)]
    struct Download {
        response: String,
    }
    let timeout = remaining(deadline)?;
    let reply: Download=NETWORK_HOST.get().ok_or_else(||network_error("Android provider transport unavailable"))?.0
        .run_mobile_plugin("requestProvider",json!({
            "host":host,"port":port,"secure":secure,"addresses":addresses,"request":STANDARD.encode(request),
            "timeoutMs":timeout.as_millis() as u64,"maxBytes":limit
        })).map_err(|_|network_error("Android provider request failed"))?;
    let bytes = STANDARD
        .decode(reply.response)
        .map_err(|_| network_error("invalid Android provider response"))?;
    if bytes.len() > limit {
        return Err(network_error("provider response exceeded its read limit"));
    }
    Ok(bytes)
}

pub(crate) fn init_host() -> TauriPlugin<Wry> {
    Builder::new("typologue-mobile")
        .setup(|app, api| {
            let host = Host(api.register_android_plugin("org.typologue.desktop", "MobileHost")?);
            let _ = NETWORK_HOST.set(host.clone());
            app.manage(host);
            Ok(())
        })
        .build()
}

#[derive(Deserialize)]
struct PackPath {
    path: Option<PathBuf>,
}

#[derive(Deserialize)]
struct Catalog {
    languages: Vec<String>,
}

#[derive(Deserialize)]
struct Spoken {
    audio: String,
}

#[derive(Deserialize, Serialize)]
struct DocumentIdentity {
    uri: String,
    stamp: String,
}

#[derive(Deserialize)]
struct SelectedDocument {
    filename: Option<String>,
    original: Option<DocumentIdentity>,
}

pub(crate) struct ResourceDocument {
    host: Host,
    identity: DocumentIdentity,
}

impl ResourceDocument {
    pub(crate) fn delete(&self) -> SourceOutcome {
        #[derive(Deserialize)]
        struct Removed {
            outcome: SourceOutcome,
        }
        match self
            .host
            .0
            .run_mobile_plugin::<Removed>("deleteResourceOriginal", &self.identity)
        {
            Ok(result) => result.outcome,
            Err(error) => {
                eprintln!("Android did not confirm source cleanup: {error}");
                SourceOutcome::Unconfirmed
            }
        }
    }
}

impl PublicHttps for Host {
    fn get(
        &self,
        host: &str,
        target: &str,
        addresses: &[IpAddr],
        deadline: Instant,
        limit: usize,
    ) -> Result<Vec<u8>> {
        #[derive(Deserialize)]
        struct Download {
            response: String,
        }
        let timeout = remaining(deadline)?;
        let download: Download = self
            .0
            .run_mobile_plugin(
                "fetchPublicArticle",
                json!({
                    "host": host,
                    "target": target,
                    "addresses": addresses,
                    "timeoutMs": timeout.as_millis() as u64,
                    "maxBytes": limit,
                    "userAgent": concat!("Typologue/", env!("CARGO_PKG_VERSION")),
                }),
            )
            .map_err(|_| network_error("Android could not retrieve the public response"))?;
        let bytes = STANDARD
            .decode(download.response)
            .map_err(|_| network_error("Android returned an invalid public response"))?;
        if bytes.len() > limit {
            return Err(network_error(
                "the article response exceeded its read limit",
            ));
        }
        Ok(bytes)
    }
}

impl Host {
    pub(crate) fn set_study_keyboard_capture(&self, enabled: bool) -> Result<bool> {
        #[derive(Deserialize)]
        struct Capture {
            enabled: bool,
        }

        self.0
            .run_mobile_plugin::<Capture>("setStudyKeyboardCapture", json!({ "enabled": enabled }))
            .map(|capture| capture.enabled)
            .map_err(Failure::storage)
    }

    pub(crate) fn choose_study_backup(
        &self,
        path: &Path,
        max_bytes: usize,
    ) -> Result<Option<String>> {
        self.0
            .run_mobile_plugin::<SelectedDocument>(
                "chooseStudyBackup",
                json!({"path": path, "maxBytes": max_bytes}),
            )
            .map(|reply| reply.filename)
            .map_err(Failure::storage)
    }

    pub(crate) fn choose_resource(
        &self,
        path: &Path,
        max_bytes: u64,
        packs: bool,
        translation_models: bool,
    ) -> Result<Option<(String, Option<ResourceDocument>)>> {
        let reply: SelectedDocument = self
            .0
            .run_mobile_plugin(
                "chooseResource",
                json!({
                    "path": path,
                    "maxBytes": max_bytes,
                    "packs": packs,
                    "translationModels": translation_models,
                }),
            )
            .map_err(Failure::storage)?;
        Ok(reply.filename.map(|filename| {
            let original = reply.original.map(|identity| ResourceDocument {
                host: self.clone(),
                identity,
            });
            (filename, original)
        }))
    }

    pub(crate) fn save_study_export(&self, path: &Path) -> Result<bool> {
        #[derive(Deserialize)]
        struct Saved {
            saved: bool,
        }
        self.0
            .run_mobile_plugin::<Saved>("saveStudyExport", json!({"path": path}))
            .map(|reply| reply.saved)
            .map_err(Failure::storage)
    }

    pub(crate) fn prepare_pack(&self, repair: bool) -> Result<Option<PathBuf>> {
        self.0
            .run_mobile_plugin::<PackPath>("preparePack", json!({"repair": repair}))
            .map(|reply| reply.path)
            .map_err(Failure::pack)
    }

    pub(crate) fn platform(&self, _data: &Path) -> Arc<dyn Platform> {
        Arc::new(Android {
            host: self.clone(),
            voices: OnceLock::new(),
            #[cfg(typologue_mobile_translation)]
            translator: crate::platform::translation::MobileTranslator::discover(_data),
            #[cfg(typologue_mobile_speech)]
            neural_speech: crate::platform::sherpa::Sherpa::discover(_data),
            #[cfg(typologue_mobile_inference)]
            inference: crate::platform::mobile_inference::MobileInference::discover(_data),
        })
    }
}

struct Android {
    host: Host,
    voices: OnceLock<Vec<&'static str>>,
    #[cfg(typologue_mobile_translation)]
    translator: Option<crate::platform::translation::MobileTranslator>,
    #[cfg(typologue_mobile_speech)]
    neural_speech: Option<crate::platform::sherpa::Sherpa>,
    #[cfg(typologue_mobile_inference)]
    inference: Option<crate::platform::mobile_inference::MobileInference>,
}

impl Android {
    fn voices(&self) -> &[&'static str] {
        self.voices.get_or_init(|| {
            match self
                .host
                .0
                .run_mobile_plugin::<Catalog>("speechCatalog", ())
            {
                Ok(catalog) => SAMPLES
                    .iter()
                    .filter_map(|&(tag, _)| {
                        catalog
                            .languages
                            .iter()
                            .any(|language| language == tag)
                            .then_some(tag)
                    })
                    .collect(),
                Err(error) => {
                    eprintln!("Android speech catalog: {error}");
                    Vec::new()
                }
            }
        })
    }
}

impl Platform for Android {
    fn name(&self) -> &'static str {
        "android"
    }

    fn public_https(&self) -> Option<&dyn PublicHttps> {
        Some(&self.host)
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
        (!self.voices().is_empty()).then_some("Android TextToSpeech")
    }

    fn native_speech_available(&self, language: &str) -> bool {
        self.voices().contains(&language)
    }

    fn synthesize_speech(&self, language: &str, text: &str) -> Result<Vec<u8>> {
        if !self.native_speech_available(language) {
            return Err(Failure::missing("local speech voice"));
        }
        if text.trim().is_empty() || text.len() > MAX_TEXT_BYTES || text.contains('\0') {
            return Err(Failure::invalid("invalid system speech text"));
        }
        let reply: Spoken = self
            .host
            .0
            .run_mobile_plugin("renderSpeech", json!({"language": language, "text": text}))
            .map_err(|error| Failure::new("speech_failure", true, error))?;
        if reply.audio.len() > MAX_WAVE_BYTES.div_ceil(3) * 4 {
            return Err(Failure::new(
                "speech_failure",
                true,
                "system speech output exceeds its size limit",
            ));
        }
        let audio = STANDARD
            .decode(reply.audio)
            .map_err(|error| Failure::new("speech_failure", true, error))?;
        if !(45..=MAX_WAVE_BYTES).contains(&audio.len()) {
            return Err(Failure::new(
                "speech_failure",
                true,
                "invalid system speech WAV length",
            ));
        }
        pcm_wave(audio)
    }

    #[cfg(typologue_mobile_inference)]
    fn local_inference(&self) -> Option<&dyn crate::platform::LocalInference> {
        self.inference.as_ref().map(|provider| provider as _)
    }
}
