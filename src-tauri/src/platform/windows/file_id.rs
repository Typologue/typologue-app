use std::{
    ffi::c_void,
    fs::{File, OpenOptions},
    io,
    mem::size_of,
    os::windows::{
        fs::{MetadataExt, OpenOptionsExt},
        io::AsRawHandle,
    },
    path::Path,
    ptr,
};

const FILE_ID_INFO_CLASS: i32 = 18;
const ERROR_NOT_SUPPORTED: i32 = 50;
const ERROR_INVALID_PARAMETER: i32 = 87;
pub(crate) const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
pub(crate) const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
pub(crate) const SECURITY_IDENTIFICATION: u32 = 0x0001_0000;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFileInformationByHandleEx(
        file: *mut c_void,
        class: i32,
        output: *mut c_void,
        output_size: u32,
    ) -> i32;
    fn GetFileInformationByHandle(
        file: *mut c_void,
        information: *mut LegacyFileInformation,
    ) -> i32;
}

#[derive(Default)]
#[repr(C)]
struct LegacyFileInformation {
    attributes: u32,
    times: [u32; 6],
    volume: u32,
    size: [u32; 2],
    links: u32,
    index_high: u32,
    index_low: u32,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct FileId {
    volume: u64,
    identifier: [u8; 16],
}

impl FileId {
    pub(crate) fn at_path(path: &Path) -> io::Result<Self> {
        const FILE_READ_ATTRIBUTES: u32 = 0x0080;
        let file = OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(path)?;
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(io::Error::other("expected a local regular file"));
        }
        Self::read(&file)
    }

    pub(crate) fn read(file: &File) -> io::Result<Self> {
        let mut id = Self::default();
        let read = unsafe {
            GetFileInformationByHandleEx(
                file.as_raw_handle(),
                FILE_ID_INFO_CLASS,
                ptr::from_mut(&mut id).cast(),
                size_of::<Self>() as u32,
            )
        };
        if read != 0 {
            return Ok(id);
        }
        let error = io::Error::last_os_error();
        if !matches!(
            error.raw_os_error(),
            Some(ERROR_NOT_SUPPORTED | ERROR_INVALID_PARAMETER)
        ) {
            return Err(error);
        }
        // FAT and exFAT provide the older 64-bit file index instead of FILE_ID_INFO.
        let mut legacy = LegacyFileInformation::default();
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut legacy) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = (u64::from(legacy.index_high) << 32) | u64::from(legacy.index_low);
        let mut identifier = [0; 16];
        identifier[..8].copy_from_slice(&index.to_le_bytes());
        Ok(Self {
            volume: u64::from(legacy.volume),
            identifier,
        })
    }
}
