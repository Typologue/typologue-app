use std::{
    ffi::{CStr, CString, OsStr, c_char, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
    sync::mpsc::Sender,
};

use tauri::WebviewWindow;

use crate::{Failure, Result};

use super::{Picker, PickerLabels, complete};

unsafe extern "C" {
    fn typologue_macos_pick_file(
        owner: *mut c_void,
        title: *const c_char,
        accept: *const c_char,
        extensions: *const c_char,
        filename: *const c_char,
        context: *mut c_void,
        callback: unsafe extern "C" fn(*mut c_void, i32, *const c_char),
    );
}

unsafe extern "C" fn receive(context: *mut c_void, status: i32, path: *const c_char) {
    // AppKit invokes the callback once. The file system representation is borrowed for this call.
    let send = unsafe { Box::from_raw(context.cast::<Sender<Result<Option<PathBuf>>>>()) };
    let result = match status {
        0 => Ok(None),
        1 if !path.is_null() => {
            let path = unsafe { CStr::from_ptr(path) };
            Ok(Some(PathBuf::from(OsStr::from_bytes(path.to_bytes()))))
        }
        _ => Err(Failure::storage("macOS file picker did not return a file")),
    };
    complete(*send, result);
}

pub(super) fn present(
    window: &WebviewWindow,
    picker: &Picker,
    labels: &PickerLabels,
    send: Sender<Result<Option<PathBuf>>>,
) {
    let parameters = (|| -> Result<_> {
        Ok((
            window.ns_window().map_err(Failure::storage)?,
            CString::new(labels.title.as_str()).map_err(Failure::invalid)?,
            CString::new(labels.accept.as_str()).map_err(Failure::invalid)?,
            CString::new(picker.extensions().join(";")).map_err(Failure::invalid)?,
            picker
                .filename()
                .map(CString::new)
                .transpose()
                .map_err(Failure::invalid)?,
        ))
    })();
    let (owner, title, accept, extensions, filename) = match parameters {
        Ok(value) => value,
        Err(error) => {
            complete(send, Err(error));
            return;
        }
    };
    // The sheet supplies its cancel button in the macOS interface language.
    let _ = &labels.cancel;
    let filename = filename
        .as_ref()
        .map_or(std::ptr::null(), |value| value.as_ptr());
    // AppKit copies the labels during presentation and owns the sender until the callback.
    unsafe {
        typologue_macos_pick_file(
            owner,
            title.as_ptr(),
            accept.as_ptr(),
            extensions.as_ptr(),
            filename,
            Box::into_raw(Box::new(send)).cast(),
            receive,
        );
    }
}
