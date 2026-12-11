use std::{
    ffi::{CStr, OsStr, c_char, c_void},
    fs::{Metadata, OpenOptions},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    ptr::{self, NonNull},
    sync::mpsc::{Sender, channel},
};

use tauri::WebviewWindow;

use crate::{
    Failure, Result,
    resource_install::{SourceOutcome, matches_original, mobile_filename_matches, same_source},
};

type DocumentCallback = unsafe extern "C" fn(*mut c_void, i32, *const c_char, *mut c_void);
type CheckResourceIdentity = unsafe extern "C" fn(*const c_void, *const c_char) -> i32;
type OpenRequest<T, F> = (F, Sender<Result<Option<T>>>);

// Keep the resource type flags in sync with document.m. Zero selects a study backup.
const LANGUAGE_PACK: u32 = 1;
const TRANSLATION_MODEL: u32 = 2;

unsafe extern "C" {
    fn typologue_ios_save_export(
        controller: *mut c_void,
        path: *const c_char,
        path_len: usize,
        context: *mut c_void,
        complete: DocumentCallback,
    );
    fn typologue_ios_open_document(
        controller: *mut c_void,
        resource_types: u32,
        context: *mut c_void,
        complete: DocumentCallback,
    );
    fn typologue_ios_release_resource_original(original: *mut c_void);
    fn typologue_ios_trash_resource_original(
        original: *mut c_void,
        identity: *const c_void,
        check: CheckResourceIdentity,
    ) -> i32;
}

struct ResourceScope(NonNull<c_void>);

// The scope owns an immutable Foundation URL whose access can end on any thread.
unsafe impl Send for ResourceScope {}

impl Drop for ResourceScope {
    fn drop(&mut self) {
        unsafe { typologue_ios_release_resource_original(self.0.as_ptr()) };
    }
}

pub(crate) struct ResourceDocument {
    scope: ResourceScope,
    identity: Metadata,
}

impl ResourceDocument {
    pub(crate) fn move_to_trash(&self) -> SourceOutcome {
        // The coordinator invokes the identity check synchronously with its current URL.
        let moved = unsafe {
            typologue_ios_trash_resource_original(
                self.scope.0.as_ptr(),
                ptr::from_ref(&self.identity).cast(),
                check_resource_identity,
            )
        };
        if moved == 1 {
            SourceOutcome::Trashed
        } else {
            SourceOutcome::Retained
        }
    }
}

unsafe extern "C" fn check_resource_identity(identity: *const c_void, path: *const c_char) -> i32 {
    let identity = unsafe { &*identity.cast::<Metadata>() };
    let path = unsafe { CStr::from_ptr(path) };
    i32::from(matches_original(
        Path::new(OsStr::from_bytes(path.to_bytes())),
        identity,
    ))
}

unsafe extern "C" fn complete_save(
    context: *mut c_void,
    outcome: i32,
    _path: *const c_char,
    _original: *mut c_void,
) {
    // The document picker calls back once and transfers the sender back to Rust.
    let sender = unsafe { Box::from_raw(context.cast::<Sender<i32>>()) };
    let _ = sender.send(outcome);
}

unsafe extern "C" fn complete_open<T, F>(
    context: *mut c_void,
    outcome: i32,
    path: *const c_char,
    original: *mut c_void,
) where
    F: FnOnce(&Path, Option<ResourceScope>) -> Result<T>,
{
    let (load, sender) = *unsafe { Box::from_raw(context.cast::<OpenRequest<T, F>>()) };
    let original = NonNull::new(original).map(ResourceScope);
    let result = match outcome {
        0 => Ok(None),
        1 if !path.is_null() => {
            // Read while the coordinator supplies the path and its security scope is active.
            let path = unsafe { CStr::from_ptr(path) };
            load(Path::new(OsStr::from_bytes(path.to_bytes())), original).map(Some)
        }
        _ => Err(Failure::storage("the picker could not open the document")),
    };
    let _ = sender.send(result);
}

fn choose_document<T, F>(window: &WebviewWindow, resource_types: u32, load: F) -> Result<Option<T>>
where
    T: Send + 'static,
    F: FnOnce(&Path, Option<ResourceScope>) -> Result<T> + Send + 'static,
{
    let (send, receive) = channel();
    window
        .with_webview(move |webview| {
            let context = Box::into_raw(Box::new((load, send))).cast();
            // UIKit presents the picker on this thread and calls back once.
            unsafe {
                typologue_ios_open_document(
                    webview.view_controller(),
                    resource_types,
                    context,
                    complete_open::<T, F>,
                );
            }
        })
        .map_err(Failure::storage)?;
    receive.recv().map_err(Failure::storage)?
}

pub(crate) fn choose_study_backup(window: &WebviewWindow) -> Result<Option<(String, Vec<u8>)>> {
    choose_document(window, 0, |path, _| crate::backup::read_selected_file(path))
}

pub(crate) fn choose_resource(
    window: &WebviewWindow,
    destination: &Path,
    max_bytes: u64,
    packs: bool,
    translation_models: bool,
) -> Result<Option<(String, Option<ResourceDocument>)>> {
    let resource_types = match (packs, translation_models) {
        (true, true) => LANGUAGE_PACK | TRANSLATION_MODEL,
        (true, false) => LANGUAGE_PACK,
        (false, true) => TRANSLATION_MODEL,
        (false, false) => return Err(Failure::invalid("no supported resource archives")),
    };
    let destination = destination.to_owned();
    choose_document(window, resource_types, move |path, original| {
        let filename = path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or_else(|| Failure::invalid("invalid archive filename"))?;
        if !(packs && mobile_filename_matches(filename, ".typopack")
            || translation_models
                && (mobile_filename_matches(filename, ".tar")
                    || mobile_filename_matches(filename, ".gguf")))
        {
            return Err(Failure::invalid("select a supported resource archive"));
        }
        const O_NONBLOCK: i32 = 0x0004;
        let source = OpenOptions::new()
            .read(true)
            .custom_flags(O_NONBLOCK)
            .open(path)
            .map_err(Failure::storage)?;
        let selected = source.metadata().map_err(Failure::storage)?;
        if !selected.is_file() || selected.len() > max_bytes {
            return Err(Failure::invalid(
                "resource archive is outside the supported size range",
            ));
        }
        let mut target = OpenOptions::new()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&destination)
            .map_err(Failure::storage)?;
        let bytes =
            io::copy(&mut (&source).take(max_bytes + 1), &mut target).map_err(Failure::storage)?;
        if bytes > max_bytes {
            return Err(Failure::invalid("resource archive exceeds size limit"));
        }
        let original = original
            .filter(|_| {
                bytes == selected.len()
                    && source
                        .metadata()
                        .is_ok_and(|current| same_source(&current, &selected))
                    && matches_original(path, &selected)
            })
            .map(|scope| ResourceDocument {
                scope,
                identity: selected,
            });
        Ok((filename.to_owned(), original))
    })
}

pub(crate) fn save_study_export(window: &WebviewWindow, source: &Path) -> Result<bool> {
    let source = source.to_path_buf();
    let (send, receive) = channel();
    window
        .with_webview(move |webview| {
            let path = source.as_os_str().as_encoded_bytes();
            let context = Box::into_raw(Box::new(send)).cast();
            // UIKit obtains the presenting controller on this thread and copies the
            // path before returning. The callback owns the sender from this point.
            unsafe {
                typologue_ios_save_export(
                    webview.view_controller(),
                    path.as_ptr().cast(),
                    path.len(),
                    context,
                    complete_save,
                );
            }
        })
        .map_err(Failure::storage)?;
    match receive.recv().map_err(Failure::storage)? {
        1 => Ok(true),
        0 => Ok(false),
        _ => Err(Failure::storage(
            "the study export picker could not save the document",
        )),
    }
}
