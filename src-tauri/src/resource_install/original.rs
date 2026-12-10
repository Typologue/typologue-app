use std::{
    fs::{File, Metadata},
    path::{Path, PathBuf},
};

use super::SourceOutcome;

#[derive(Clone)]
pub(super) struct OriginalArchive {
    path: PathBuf,
    identity: Metadata,
    #[cfg(all(feature = "desktop-shell", target_os = "windows"))]
    file_id: host::FileId,
}

impl OriginalArchive {
    pub fn prepare(path: &Path, _archive: &File, identity: &Metadata) -> Option<Self> {
        let authorized = Self {
            path: path.to_owned(),
            identity: identity.clone(),
            #[cfg(all(feature = "desktop-shell", target_os = "windows"))]
            file_id: host::FileId::read(_archive).ok()?,
        };
        (authorized.still_selected() && host::can_trash(&authorized)).then_some(authorized)
    }

    fn still_selected(&self) -> bool {
        #[cfg(all(feature = "desktop-shell", target_os = "windows"))]
        return host::still_selected(self);

        #[cfg(not(all(feature = "desktop-shell", target_os = "windows")))]
        super::matches_original(&self.path, &self.identity)
    }

    pub fn move_to_trash(&self) -> SourceOutcome {
        if self.still_selected() {
            host::trash(self)
        } else {
            SourceOutcome::Retained
        }
    }
}

#[cfg(all(feature = "desktop-shell", target_os = "linux"))]
mod host {
    use gtk::gio::{Cancellable, File, FileQueryInfoFlags, prelude::FileExt};

    use super::{OriginalArchive, SourceOutcome};

    pub fn can_trash(archive: &OriginalArchive) -> bool {
        File::for_path(&archive.path)
            .query_info(
                "access::can-trash",
                FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                Cancellable::NONE,
            )
            .is_ok_and(|info| info.boolean("access::can-trash"))
    }

    pub fn trash(archive: &OriginalArchive) -> SourceOutcome {
        match File::for_path(&archive.path).trash(Cancellable::NONE) {
            Ok(()) => SourceOutcome::Trashed,
            Err(error) => {
                eprintln!("could not move the selected resource archive to the trash: {error}");
                SourceOutcome::Retained
            }
        }
    }
}

#[cfg(all(feature = "desktop-shell", target_os = "macos"))]
mod host {
    use std::{
        ffi::{CString, c_char},
        os::unix::ffi::OsStrExt,
    };

    use super::{OriginalArchive, SourceOutcome};

    unsafe extern "C" {
        fn typologue_macos_can_trash_file(path: *const c_char) -> i32;
        fn typologue_macos_trash_file(path: *const c_char) -> i32;
    }

    pub fn can_trash(archive: &OriginalArchive) -> bool {
        CString::new(archive.path.as_os_str().as_bytes())
            .is_ok_and(|path| unsafe { typologue_macos_can_trash_file(path.as_ptr()) != 0 })
    }

    pub fn trash(archive: &OriginalArchive) -> SourceOutcome {
        if CString::new(archive.path.as_os_str().as_bytes())
            .is_ok_and(|path| unsafe { typologue_macos_trash_file(path.as_ptr()) != 0 })
        {
            SourceOutcome::Trashed
        } else {
            SourceOutcome::Retained
        }
    }
}

#[cfg(all(feature = "desktop-shell", target_os = "windows"))]
#[path = "original/windows.rs"]
mod host;

#[cfg(not(all(
    feature = "desktop-shell",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
mod host {
    use super::{OriginalArchive, SourceOutcome};

    pub fn can_trash(_archive: &OriginalArchive) -> bool {
        false
    }

    pub fn trash(_archive: &OriginalArchive) -> SourceOutcome {
        SourceOutcome::Retained
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::{fs, os::unix::fs::symlink};

    use super::*;
    use crate::resource_install::{Staging, new_token};

    #[test]
    fn cleanup_rejects_a_symlink_to_the_original_at_the_selected_path() {
        let root =
            std::env::temp_dir().join(format!("typologue-trash-test-{}", new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Staging(Some(root.clone()));
        let selected = root.join("selected.typopack");
        let payload = root.join("payload.typopack");
        fs::write(&payload, b"selected archive").unwrap();
        let archive = OriginalArchive {
            path: selected.clone(),
            identity: fs::metadata(&payload).unwrap(),
        };
        symlink(&payload, &selected).unwrap();

        assert!(super::super::same_source(
            &fs::metadata(&selected).unwrap(),
            &archive.identity
        ));
        assert!(!archive.still_selected());
        assert_eq!(archive.move_to_trash(), SourceOutcome::Retained);
        assert_eq!(fs::read_link(selected).unwrap(), payload);
        assert_eq!(fs::read(payload).unwrap(), b"selected archive");
    }
}
