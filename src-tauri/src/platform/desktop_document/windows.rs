use std::{
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    path::PathBuf,
};

use tauri::WebviewWindow;

use crate::{Failure, Result};

use super::{Picker, PickerLabels};

// The layout matches OPENFILENAMEW from commdlg.h.
#[repr(C)]
#[derive(Default)]
struct OpenFilename {
    size: u32,
    owner: *mut c_void,
    instance: *mut c_void,
    filter: *const u16,
    custom_filter: *mut u16,
    max_custom_filter: u32,
    filter_index: u32,
    file: *mut u16,
    max_file: u32,
    file_title: *mut u16,
    max_file_title: u32,
    initial_dir: *const u16,
    title: *const u16,
    flags: u32,
    file_offset: u16,
    file_extension: u16,
    default_extension: *const u16,
    custom_data: isize,
    hook: *const c_void,
    template: *const u16,
    reserved_pointer: *mut c_void,
    reserved: u32,
    flags_ex: u32,
}

#[link(name = "comdlg32")]
unsafe extern "system" {
    fn GetOpenFileNameW(options: *mut OpenFilename) -> i32;
    fn GetSaveFileNameW(options: *mut OpenFilename) -> i32;
    fn CommDlgExtendedError() -> u32;
}

const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
const OFN_HIDEREADONLY: u32 = 0x0000_0004;
const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
const OFN_NOREADONLYRETURN: u32 = 0x0000_8000;
const OFN_EXPLORER: u32 = 0x0008_0000;

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(super) fn select(
    window: &WebviewWindow,
    picker: &Picker,
    labels: &PickerLabels,
) -> Result<Option<PathBuf>> {
    let owner = window.hwnd().map_err(Failure::storage)?;
    let extensions = picker.extensions();
    let patterns = extensions
        .iter()
        .map(|extension| format!("*.{extension}"))
        .collect::<Vec<_>>()
        .join(";");
    let filter = wide(&format!("Typologue ({patterns})\0{patterns}\0"));
    let title = wide(&labels.title);
    let default_extension = wide(extensions.first().copied().unwrap_or_default());
    let mut file = vec![0u16; 32_768];
    if let Some(suggested) = picker.filename() {
        for (slot, value) in file.iter_mut().zip(suggested.encode_utf16()) {
            *slot = value;
        }
    }
    // The system dialog supplies its buttons in the Windows interface language.
    let _ = (&labels.accept, &labels.cancel);
    let mode_flags = match picker {
        Picker::Open(_) => OFN_FILEMUSTEXIST,
        Picker::Save { .. } => OFN_NOREADONLYRETURN | OFN_OVERWRITEPROMPT,
    };
    let mut options = OpenFilename {
        size: std::mem::size_of::<OpenFilename>() as u32,
        owner: owner.0,
        filter: filter.as_ptr(),
        filter_index: 1,
        file: file.as_mut_ptr(),
        max_file: file.len() as u32,
        title: if labels.title.is_empty() {
            std::ptr::null()
        } else {
            title.as_ptr()
        },
        default_extension: default_extension.as_ptr(),
        flags: OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_NOCHANGEDIR | OFN_HIDEREADONLY | mode_flags,
        ..OpenFilename::default()
    };
    // The owner belongs to the UI thread and all buffers outlive this modal call.
    let selected = unsafe {
        match picker {
            Picker::Open(_) => GetOpenFileNameW(&mut options),
            Picker::Save { .. } => GetSaveFileNameW(&mut options),
        }
    };
    if selected == 0 {
        let error = unsafe { CommDlgExtendedError() };
        return if error == 0 {
            Ok(None)
        } else {
            Err(Failure::storage(format!(
                "Windows file dialog failed (0x{error:04x})"
            )))
        };
    }
    let end = file
        .iter()
        .position(|unit| *unit == 0)
        .filter(|end| *end > 0)
        .ok_or_else(|| Failure::storage("Windows file dialog returned an invalid path"))?;
    Ok(Some(PathBuf::from(OsString::from_wide(&file[..end]))))
}
