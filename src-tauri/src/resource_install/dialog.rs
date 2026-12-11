use std::sync::Arc;

use serde::Deserialize;
use tauri::{State, WebviewWindow};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use crate::platform::desktop_document::{self, Picker, PickerLabels};
#[cfg(any(target_os = "android", target_os = "ios"))]
use std::{
    fs, io,
    path::{Path, PathBuf},
};
#[cfg(any(target_os = "android", target_os = "ios"))]
use tauri::Manager;

use super::{Kind, ResourcePreview};
use crate::{Failure, Result, shell::AppStartup};

#[derive(Deserialize)]
pub struct Labels {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    title: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    open: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    cancel: String,
}

fn model_import_supported(expected_pack_id: Option<&str>, expected_kind: Option<Kind>) -> bool {
    use super::inference;

    expected_pack_id.is_none()
        && match expected_kind {
            Some(Kind::LanguagePack) => false,
            Some(Kind::LanguageModel) => inference::supported(),
            Some(Kind::TranslationModel) => inference::translation_supported(),
            Some(Kind::SpeechModel) => inference::speech_supported(),
            None => {
                inference::supported()
                    || inference::translation_supported()
                    || inference::speech_supported()
            }
        }
}

#[tauri::command]
pub async fn choose_resource_file(
    labels: Labels,
    expected_pack_id: Option<String>,
    expected_kind: Option<Kind>,
    expected_direction: Option<String>,
    expected_language: Option<String>,
    window: WebviewWindow,
    app: State<'_, Arc<AppStartup>>,
) -> Result<Option<ResourcePreview>> {
    let app = Arc::clone(app.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let app = app.ready()?;
        let expected_variant = if expected_kind == Some(Kind::SpeechModel) {
            expected_language.as_deref()
        } else {
            expected_direction.as_deref()
        };
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = labels;
            choose_mobile_resource(
                &app,
                window,
                expected_pack_id.as_deref(),
                expected_kind,
                expected_variant,
            )
        }
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        choose_desktop_resource(
            &app,
            window,
            labels,
            expected_pack_id.as_deref(),
            expected_kind,
            expected_variant,
        )
    })
    .await
    .map_err(Failure::storage)?
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn choose_desktop_resource(
    app: &crate::Application,
    window: WebviewWindow,
    labels: Labels,
    expected_pack_id: Option<&str>,
    expected_kind: Option<Kind>,
    expected_variant: Option<&str>,
) -> Result<Option<ResourcePreview>> {
    let packs = !matches!(
        expected_kind,
        Some(Kind::LanguageModel | Kind::TranslationModel | Kind::SpeechModel)
    );
    let models = model_import_supported(expected_pack_id, expected_kind);
    let extensions: &'static [&'static str] = match (packs, models) {
        (true, true) => &["typopack", "tar", "gguf"],
        (true, false) => &["typopack"],
        (false, true) => &["tar", "gguf"],
        (false, false) => return Err(Failure::missing("managed model import on this platform")),
    };
    let labels = PickerLabels {
        title: labels.title,
        accept: labels.open,
        cancel: labels.cancel,
    };
    let Some(path) = desktop_document::select(window, Picker::Open(extensions), labels)? else {
        return Ok(None);
    };
    if !path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extensions
                .iter()
                .any(|allowed| extension.eq_ignore_ascii_case(allowed))
        })
        || !std::fs::metadata(&path)
            .map_err(Failure::storage)?
            .is_file()
    {
        return Err(Failure::invalid(
            "select a supported local resource archive",
        ));
    }
    app.preview_resource_file(&path, expected_pack_id, expected_kind, expected_variant)
        .map(Some)
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn mobile_copy_path(app: &tauri::AppHandle) -> Result<PathBuf> {
    let cache = app.path().app_cache_dir().map_err(Failure::storage)?;
    Ok(cache.join(super::MOBILE_COPY_ARCHIVE))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn discard_copy(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(Failure::storage(error)),
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn discard_abandoned_copy(cache: &Path) -> Result<()> {
    discard_copy(&cache.join(super::LEGACY_MOBILE_COPY_ARCHIVE))?;
    discard_copy(&cache.join(super::MOBILE_COPY_ARCHIVE))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
struct MobileCopy(PathBuf);

#[cfg(any(target_os = "android", target_os = "ios"))]
impl Drop for MobileCopy {
    fn drop(&mut self) {
        if let Err(error) = discard_copy(&self.0) {
            eprintln!("discard private resource archive copy: {error}");
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn prepare_mobile_copy(app: &tauri::AppHandle) -> Result<MobileCopy> {
    let path = mobile_copy_path(app)?;
    fs::create_dir_all(path.parent().expect("resource copy has a cache directory"))
        .map_err(Failure::storage)?;
    discard_copy(&path)?;
    Ok(MobileCopy(path))
}

#[cfg(any(target_os = "android", target_os = "ios"))]
fn choose_mobile_resource(
    app: &crate::Application,
    window: WebviewWindow,
    expected_pack_id: Option<&str>,
    expected_kind: Option<Kind>,
    expected_variant: Option<&str>,
) -> Result<Option<ResourcePreview>> {
    let packs = expected_kind.is_none_or(|kind| kind == Kind::LanguagePack);
    let models = model_import_supported(expected_pack_id, expected_kind);
    if !packs && !models {
        return Err(Failure::missing("managed model import on this platform"));
    }
    let _picker = crate::platform::MOBILE_DOCUMENT_PICKER
        .try_lock()
        .map_err(|_| Failure::busy("a document picker is already open"))?;
    let copy = prepare_mobile_copy(window.app_handle())?;
    #[cfg(target_os = "android")]
    let selected = window
        .state::<crate::platform::android::Host>()
        .choose_resource(&copy.0, super::MAX_ARCHIVE, packs, models)?
        .map(|(name, original)| (name, original.map(super::ResourceOriginal::Android)));
    #[cfg(target_os = "ios")]
    let selected =
        crate::platform::ios::choose_resource(&window, &copy.0, super::MAX_ARCHIVE, packs, models)?
            .map(|(name, original)| (name, original.map(super::ResourceOriginal::Ios)));
    let Some((filename, original)) = selected else {
        return Ok(None);
    };
    if models
        && (super::mobile_filename_matches(&filename, ".tar")
            || super::mobile_filename_matches(&filename, ".gguf"))
    {
        app.resource_transfers
            .stage_private_model(
                &app.data_root,
                &copy.0,
                &filename,
                expected_kind,
                expected_variant,
                original,
            )
            .map(Some)
    } else if packs {
        app.resource_transfers
            .stage_private_copy(&copy.0, &filename, expected_pack_id, original)
            .map(|preview| Some(ResourcePreview::Pack(preview)))
    } else {
        Err(Failure::invalid("select a .tar or .gguf model resource"))
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
#[tauri::command]
pub fn activate_imported_resource(app: tauri::AppHandle) {
    app.restart();
}

#[cfg(any(target_os = "android", target_os = "ios"))]
#[tauri::command]
pub async fn activate_imported_resource(
    window: WebviewWindow,
    app: State<'_, Arc<AppStartup>>,
) -> Result<()> {
    let app = Arc::clone(app.inner());
    tauri::async_runtime::spawn_blocking(move || {
        #[cfg(all(
            target_os = "android",
            any(
                typologue_mobile_translation,
                typologue_mobile_speech,
                typologue_mobile_inference
            )
        ))]
        app.reload_pack(&window.state::<crate::platform::android::Host>())?;
        #[cfg(not(all(
            target_os = "android",
            any(
                typologue_mobile_translation,
                typologue_mobile_speech,
                typologue_mobile_inference
            )
        )))]
        app.reload_pack()?;
        window
            .eval("window.location.reload()")
            .map_err(Failure::storage)
    })
    .await
    .map_err(Failure::storage)?
}
