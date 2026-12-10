use super::{OfflinePlatform, Platform};

#[cfg(feature = "desktop-shell")]
#[unsafe(no_mangle)]
extern "system" fn Java_org_typologue_desktop_MainActivity_nativeInferenceLifecycle(
    _environment: *mut std::ffi::c_void,
    _activity: *mut std::ffi::c_void,
    event: i32,
) {
    super::mobile_lifecycle::notify(event);
}

pub fn create() -> Box<dyn Platform> {
    Box::new(OfflinePlatform("android"))
}

#[cfg(feature = "desktop-shell")]
mod host;
#[cfg(feature = "desktop-shell")]
pub(crate) use host::{Host, ResourceDocument, init_host, socket_request};
