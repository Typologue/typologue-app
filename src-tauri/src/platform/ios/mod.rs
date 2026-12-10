use super::Platform;

pub fn create(_data: &std::path::Path) -> Box<dyn Platform> {
    #[cfg(feature = "desktop-shell")]
    {
        super::mobile_lifecycle::watch_ios();
        Box::new(speech::Ios::new(_data))
    }
    #[cfg(not(feature = "desktop-shell"))]
    Box::new(super::OfflinePlatform("ios"))
}

#[cfg(feature = "desktop-shell")]
mod speech;

#[cfg(feature = "desktop-shell")]
mod document;
#[cfg(feature = "desktop-shell")]
pub(crate) mod network;
#[cfg(feature = "desktop-shell")]
pub(crate) use document::{
    ResourceDocument, choose_resource, choose_study_backup, save_study_export,
};

#[cfg(feature = "desktop-shell")]
unsafe extern "C" {
    fn typologue_ios_has_study_hardware_keyboard() -> i32;
}

#[cfg(feature = "desktop-shell")]
pub(crate) async fn has_study_hardware_keyboard(app: tauri::AppHandle) -> crate::Result<bool> {
    use crate::Failure;

    let (send, mut receive) = tauri::async_runtime::channel(1);
    app.run_on_main_thread(move || {
        // Query Game Controller on the same thread as keyboard lifecycle notifications.
        let connected = unsafe { typologue_ios_has_study_hardware_keyboard() } != 0;
        let _ = send.try_send(connected);
    })
    .map_err(Failure::storage)?;
    receive
        .recv()
        .await
        .ok_or_else(|| Failure::storage("iOS Study keyboard query ended without a reply"))
}
