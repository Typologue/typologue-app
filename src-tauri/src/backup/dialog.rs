use std::sync::Arc;

#[cfg(any(target_os = "android", target_os = "ios"))]
use tauri::Manager;
use tauri::{State, WebviewWindow};

use crate::{Failure, Result, shell::AppStartup};

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
use crate::platform::desktop_document as desktop;

#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::platform::MOBILE_DOCUMENT_PICKER as STUDY_PICKER;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
static STUDY_PICKER: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(any(target_os = "android", target_os = "ios"))]
fn document_cache(window: &WebviewWindow) -> Result<super::Scratch> {
    let cache = window.path().app_cache_dir().map_err(Failure::storage)?;
    std::fs::create_dir_all(&cache).map_err(Failure::storage)?;
    super::Scratch::create(&cache)
}

#[derive(serde::Deserialize)]
pub struct OpenLabels {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    title: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    open: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    cancel: String,
}

#[tauri::command]
pub async fn choose_study_backup(
    window: WebviewWindow,
    labels: Option<OpenLabels>,
    app: State<'_, Arc<AppStartup>>,
) -> Result<Option<super::Preview>> {
    let app = Arc::clone(app.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let app = app.ready()?;
        let _picker = STUDY_PICKER
            .try_lock()
            .map_err(|_| Failure::busy("a study document picker is already open"))?;
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = labels;
        #[cfg(target_os = "android")]
        let document = {
            let scratch = document_cache(&window)?;
            let path = scratch.0.join(super::BACKUP_FILENAME);
            let Some(filename) = window
                .state::<crate::platform::android::Host>()
                .choose_study_backup(&path, super::MAX_BYTES)?
            else {
                return Ok(None);
            };
            Some((filename, super::read_limited(&path)?))
        };
        #[cfg(target_os = "ios")]
        let document = crate::platform::ios::choose_study_backup(&window)?;
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        let document = {
            let labels = labels.map_or_else(desktop::PickerLabels::default, |labels| {
                desktop::PickerLabels {
                    title: labels.title,
                    accept: labels.open,
                    cancel: labels.cancel,
                }
            });
            desktop::select(window, desktop::Picker::Open(&["zip"]), labels)?
                .map(|path| super::read_selected_file(&path))
                .transpose()?
        };
        document
            .map(|(filename, bytes)| app.stage_backup_bytes(filename, &bytes))
            .transpose()
    })
    .await
    .map_err(Failure::storage)?
}

#[derive(serde::Deserialize)]
pub struct Labels {
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    title: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    save: String,
    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    cancel: String,
}

#[tauri::command]
pub async fn save_study_export(
    request: super::Export,
    labels: Labels,
    window: WebviewWindow,
    app: State<'_, Arc<AppStartup>>,
) -> Result<bool> {
    let app = Arc::clone(app.inner());
    tauri::async_runtime::spawn_blocking(move || {
        let app = app.ready()?;
        let _picker = STUDY_PICKER
            .try_lock()
            .map_err(|_| Failure::busy("a study document picker is already open"))?;
        #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
        {
            let extension = request.extension();
            let picker = desktop::Picker::Save {
                filename: request.filename(),
                extension,
            };
            let labels = desktop::PickerLabels {
                title: labels.title,
                accept: labels.save,
                cancel: labels.cancel,
            };
            let Some(destination) = desktop::select(window, picker, labels)? else {
                return Ok(false);
            };
            if !destination
                .extension()
                .and_then(|value| value.to_str())
                .is_some_and(|value| value.eq_ignore_ascii_case(extension))
            {
                return Err(Failure::invalid(format!(
                    "expected a .{extension} destination"
                )));
            }
            super::write_export(&destination, &app.export_study(&request)?)?;
            Ok(true)
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = labels;
            let scratch = document_cache(&window)?;
            let source = scratch.0.join(request.filename());
            super::write_export(&source, &app.export_study(&request)?)?;

            #[cfg(target_os = "android")]
            return window
                .state::<crate::platform::android::Host>()
                .save_study_export(&source);
            #[cfg(target_os = "ios")]
            return crate::platform::ios::save_study_export(&window, &source);
        }
    })
    .await
    .map_err(Failure::storage)?
}
