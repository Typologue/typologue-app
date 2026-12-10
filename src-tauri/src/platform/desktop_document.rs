use std::{
    path::PathBuf,
    sync::{
        Mutex,
        mpsc::{Sender, channel},
    },
};

use tauri::WebviewWindow;

use crate::{Failure, Result};

#[cfg(target_os = "macos")]
#[path = "desktop_document/macos.rs"]
mod host;
#[cfg(target_os = "windows")]
#[path = "desktop_document/windows.rs"]
mod host;

static ACTIVE_PICKER: Mutex<()> = Mutex::new(());

pub(crate) enum Picker {
    Open(&'static [&'static str]),
    Save {
        filename: &'static str,
        extension: &'static str,
    },
}

impl Picker {
    fn extensions(&self) -> &[&str] {
        match self {
            Self::Open(extensions) => extensions,
            Self::Save { extension, .. } => std::slice::from_ref(extension),
        }
    }

    fn filename(&self) -> Option<&'static str> {
        match self {
            Self::Open(_) => None,
            Self::Save { filename, .. } => Some(filename),
        }
    }
}

#[derive(Default)]
pub(crate) struct PickerLabels {
    pub title: String,
    pub accept: String,
    pub cancel: String,
}

pub(crate) fn select(
    window: WebviewWindow,
    picker: Picker,
    labels: PickerLabels,
) -> Result<Option<PathBuf>> {
    let _guard = ACTIVE_PICKER
        .try_lock()
        .map_err(|_| Failure::busy("a document picker is already open"))?;
    let (send, receive) = channel();
    let parent = window.clone();
    window
        .run_on_main_thread(move || {
            #[cfg(target_os = "macos")]
            host::present(&parent, &picker, &labels, send);
            #[cfg(target_os = "linux")]
            complete(send, gtk_select(&parent, &picker, &labels));
            #[cfg(target_os = "windows")]
            complete(send, host::select(&parent, &picker, &labels));
        })
        .map_err(Failure::storage)?;
    receive.recv().map_err(Failure::storage)?
}

fn complete(send: Sender<Result<Option<PathBuf>>>, result: Result<Option<PathBuf>>) {
    if let Err(error) = send.send(result) {
        eprintln!("desktop document picker closed: {error}");
    }
}

#[cfg(target_os = "linux")]
fn gtk_select(
    window: &WebviewWindow,
    mode: &Picker,
    labels: &PickerLabels,
) -> Result<Option<PathBuf>> {
    use gtk::{FileChooserAction, FileChooserNative, FileFilter, ResponseType, prelude::*};

    fn provided(label: &str) -> Option<&str> {
        (!label.is_empty()).then_some(label)
    }

    let parent = window.gtk_window().map_err(Failure::storage)?;
    let action = match mode {
        Picker::Open(_) => FileChooserAction::Open,
        Picker::Save { .. } => FileChooserAction::Save,
    };
    let chooser = FileChooserNative::new(
        provided(&labels.title),
        Some(&parent),
        action,
        provided(&labels.accept),
        provided(&labels.cancel),
    );
    let extensions = mode.extensions();
    let filter = FileFilter::new();
    filter.set_name(Some(&extensions.join(", ")));
    for extension in extensions {
        filter.add_pattern(&format!("*.{extension}"));
        filter.add_pattern(&format!("*.{}", extension.to_ascii_uppercase()));
    }
    if matches!(mode, Picker::Open(_)) && extensions == ["zip"] {
        filter.add_mime_type("application/zip");
    }
    chooser.add_filter(filter);
    chooser.set_select_multiple(false);
    chooser.set_local_only(true);
    if let Some(filename) = mode.filename() {
        chooser.set_current_name(filename);
        chooser.set_do_overwrite_confirmation(true);
    }
    if chooser.run() != ResponseType::Accept {
        return Ok(None);
    }
    chooser
        .filename()
        .map(Some)
        .ok_or_else(|| Failure::invalid("select a local file"))
}
