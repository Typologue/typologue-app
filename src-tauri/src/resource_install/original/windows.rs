use std::{
    ffi::c_void,
    fs::OpenOptions,
    io,
    mem::size_of,
    os::windows::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::Path,
    ptr::{self, NonNull},
    sync::atomic::{AtomicBool, AtomicU32, Ordering},
};

use super::{OriginalArchive, SourceOutcome};
pub(super) use crate::platform::windows::file_id::FileId;
use crate::platform::windows::file_id::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};

const FILE_READ_ATTRIBUTES: u32 = 0x0080;
const DELETE: u32 = 0x0001_0000;
const DRIVE_REMOVABLE: u32 = 2;
const DRIVE_FIXED: u32 = 3;
const COINIT_APARTMENTTHREADED: u32 = 2;
const CLSCTX_INPROC_SERVER: u32 = 1;
const FOF_SILENT: u32 = 0x0004;
const FOF_NOCONFIRMATION: u32 = 0x0010;
const FOF_NOERRORUI: u32 = 0x0400;
const FOFX_RECYCLEONDELETE: u32 = 0x0008_0000;
const FOFX_EARLYFAILURE: u32 = 0x0010_0000;
const FOFX_ADDUNDORECORD: u32 = 0x2000_0000;
const TSF_DELETE_RECYCLE_IF_POSSIBLE: u32 = 0x0080;

type HResult = i32;
type RawCom = *mut c_void;

const S_OK: HResult = 0;
const E_ABORT: HResult = 0x8000_4004_u32 as i32;
const E_NOINTERFACE: HResult = 0x8000_4002_u32 as i32;
const E_POINTER: HResult = 0x8000_4003_u32 as i32;

#[derive(PartialEq, Eq)]
#[repr(C)]
struct Guid {
    first: u32,
    second: u16,
    third: u16,
    tail: [u8; 8],
}

impl Guid {
    const fn new(value: u128) -> Self {
        Self {
            first: (value >> 96) as u32,
            second: (value >> 80) as u16,
            third: (value >> 64) as u16,
            tail: (value as u64).to_be_bytes(),
        }
    }
}

const IID_IUNKNOWN: Guid = Guid::new(0x00000000_0000_0000_c000_000000000046);
const IID_SHELL_ITEM: Guid = Guid::new(0x43826d1e_e718_42ee_bc55_a1e261c37bfe);
const IID_FILE_OPERATION: Guid = Guid::new(0x947aab5f_0a5c_4c13_b4d6_4bf7836fc9f8);
const IID_PROGRESS_SINK: Guid = Guid::new(0x04b0f1a7_9490_44bc_96e1_4296a31252e2);
const CLSID_FILE_OPERATION: Guid = Guid::new(0x3ad05575_8857_4850_9277_11b85bdb8e09);

#[derive(Default)]
#[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
#[cfg_attr(not(target_arch = "x86"), repr(C))]
struct RecycleBinInfo {
    size: u32,
    occupied_bytes: i64,
    items: i64,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetVolumePathNameW(path: *const u16, volume: *mut u16, length: u32) -> i32;
    fn GetDriveTypeW(volume: *const u16) -> u32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    fn SHQueryRecycleBinW(volume: *const u16, info: *mut RecycleBinInfo) -> HResult;
    fn SHCreateItemFromParsingName(
        name: *const u16,
        binding: RawCom,
        interface: *const Guid,
        item: *mut RawCom,
    ) -> HResult;
}

#[link(name = "ole32")]
unsafe extern "system" {
    fn CoInitializeEx(reserved: *mut c_void, mode: u32) -> HResult;
    fn CoUninitialize();
    fn CoCreateInstance(
        class: *const Guid,
        outer: RawCom,
        context: u32,
        interface: *const Guid,
        instance: *mut RawCom,
    ) -> HResult;
}

pub(super) fn still_selected(archive: &OriginalArchive) -> bool {
    matches_selected(archive, FILE_READ_ATTRIBUTES)
}

fn matches_selected(archive: &OriginalArchive, access: u32) -> bool {
    let Ok(selected) = OpenOptions::new()
        .access_mode(access)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(&archive.path)
    else {
        return false;
    };
    selected.metadata().is_ok_and(|current| {
        current.is_file()
            && current.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
            && super::super::same_source(&current, &archive.identity)
            && FileId::read(&selected).is_ok_and(|id| id == archive.file_id)
    })
}

fn wide_path(path: &Path) -> Option<Vec<u16>> {
    if !path.is_absolute() {
        return None;
    }
    let mut name: Vec<_> = path.as_os_str().encode_wide().collect();
    if name.contains(&0) {
        return None;
    }
    name.push(0);
    Some(name)
}

pub(super) fn can_trash(archive: &OriginalArchive) -> bool {
    let Some(name) = wide_path(&archive.path) else {
        return false;
    };
    if !matches_selected(archive, DELETE | FILE_READ_ATTRIBUTES) {
        return false;
    }
    let Ok(_apartment) = Apartment::enter() else {
        return false;
    };
    let mut root = vec![0u16; 32_768];
    let mut info = RecycleBinInfo {
        size: size_of::<RecycleBinInfo>() as u32,
        ..Default::default()
    };
    unsafe {
        GetVolumePathNameW(name.as_ptr(), root.as_mut_ptr(), root.len() as u32) != 0
            && matches!(GetDriveTypeW(root.as_ptr()), DRIVE_REMOVABLE | DRIVE_FIXED)
            && SHQueryRecycleBinW(root.as_ptr(), &mut info) == S_OK
    }
}

fn check(result: HResult) -> Result<(), HResult> {
    if result < 0 { Err(result) } else { Ok(()) }
}

struct Apartment;

impl Apartment {
    fn enter() -> Result<Self, HResult> {
        check(unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) })?;
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() };
    }
}

#[repr(C)]
struct UnknownVtable {
    query: unsafe extern "system" fn(RawCom, *const Guid, *mut RawCom) -> HResult,
    add_ref: unsafe extern "system" fn(RawCom) -> u32,
    release: unsafe extern "system" fn(RawCom) -> u32,
}

#[repr(C)]
struct FileOperationVtable {
    unknown: UnknownVtable,
    _advise_unadvise: [usize; 2],
    set_flags: unsafe extern "system" fn(RawCom, u32) -> HResult,
    // SetProgressMessage through CopyItems.
    _before_delete_item: [usize; 12],
    delete_item: unsafe extern "system" fn(RawCom, RawCom, RawCom) -> HResult,
    _delete_items_new_item: [usize; 2],
    perform: unsafe extern "system" fn(RawCom) -> HResult,
}

struct Com<T>(NonNull<*const T>);

impl<T> Com<T> {
    // The pointer must own a reference to the COM interface with vtable T.
    unsafe fn from_owned(raw: RawCom) -> Result<Self, HResult> {
        NonNull::new(raw.cast()).map(Self).ok_or(E_POINTER)
    }

    fn raw(&self) -> RawCom {
        self.0.as_ptr().cast()
    }

    fn vtable(&self) -> &T {
        unsafe { &**self.0.as_ptr() }
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // Every interface used here begins with IUnknown.
        let table = unsafe { &**self.0.cast::<*const UnknownVtable>().as_ptr() };
        unsafe { (table.release)(self.raw()) };
    }
}

pub(super) fn trash(archive: &OriginalArchive) -> SourceOutcome {
    let Some(path) = wide_path(&archive.path) else {
        return SourceOutcome::Retained;
    };
    match recycle(archive, &path) {
        Ok(outcome) => outcome,
        Err(error) => {
            eprintln!(
                "could not recycle the selected resource archive (HRESULT 0x{:08x})",
                error as u32
            );
            SourceOutcome::Retained
        }
    }
}

fn recycle(archive: &OriginalArchive, path: &[u16]) -> Result<SourceOutcome, HResult> {
    let _apartment = Apartment::enter()?;
    // The apartment outlives each interface. Only the selected item is queued.
    let mut raw_operation = ptr::null_mut();
    let mut raw_item = ptr::null_mut();
    unsafe {
        check(CoCreateInstance(
            &CLSID_FILE_OPERATION,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_FILE_OPERATION,
            &mut raw_operation,
        ))?;
        let operation = Com::<FileOperationVtable>::from_owned(raw_operation)?;
        let methods = operation.vtable();
        check((methods.set_flags)(
            operation.raw(),
            FOFX_RECYCLEONDELETE
                | FOFX_ADDUNDORECORD
                | FOFX_EARLYFAILURE
                | FOF_NOERRORUI
                | FOF_SILENT
                | FOF_NOCONFIRMATION,
        ))?;
        check(SHCreateItemFromParsingName(
            path.as_ptr(),
            ptr::null_mut(),
            &IID_SHELL_ITEM,
            &mut raw_item,
        ))?;
        let item = Com::<UnknownVtable>::from_owned(raw_item)?;
        let sink_ptr = Box::into_raw(Box::new(RecycleSink {
            vtable: &RECYCLE_SINK,
            references: AtomicU32::new(1),
            archive: archive.clone(),
            authorized: AtomicBool::new(false),
            recycled: AtomicBool::new(false),
        }));
        let sink = Com::<RecycleSinkVtable>::from_owned(sink_ptr.cast())?;
        check((methods.delete_item)(
            operation.raw(),
            item.raw(),
            sink.raw(),
        ))?;
        let performed = (methods.perform)(operation.raw());
        let events = &*sink_ptr;
        if events.recycled.load(Ordering::Acquire) {
            return Ok(SourceOutcome::Trashed);
        }
        if events.authorized.load(Ordering::Acquire) && !archive.still_selected() {
            return Ok(SourceOutcome::Unconfirmed);
        }
        check(performed)?;
        Ok(SourceOutcome::Retained)
    }
}

#[repr(C)]
struct RecycleSink {
    vtable: &'static RecycleSinkVtable,
    references: AtomicU32,
    archive: OriginalArchive,
    authorized: AtomicBool,
    recycled: AtomicBool,
}

// IFileOperationProgressSink method order and signatures follow shobjidl_core.h.
#[repr(C)]
struct RecycleSinkVtable {
    unknown: UnknownVtable,
    start: extern "system" fn(RawCom) -> HResult,
    finish: extern "system" fn(RawCom, HResult) -> HResult,
    pre_rename: extern "system" fn(RawCom, u32, RawCom, *const u16) -> HResult,
    post_rename: extern "system" fn(RawCom, u32, RawCom, *const u16, HResult, RawCom) -> HResult,
    pre_move: extern "system" fn(RawCom, u32, RawCom, RawCom, *const u16) -> HResult,
    post_move:
        extern "system" fn(RawCom, u32, RawCom, RawCom, *const u16, HResult, RawCom) -> HResult,
    pre_copy: extern "system" fn(RawCom, u32, RawCom, RawCom, *const u16) -> HResult,
    post_copy:
        extern "system" fn(RawCom, u32, RawCom, RawCom, *const u16, HResult, RawCom) -> HResult,
    pre_delete: unsafe extern "system" fn(RawCom, u32, RawCom) -> HResult,
    post_delete: unsafe extern "system" fn(RawCom, u32, RawCom, HResult, RawCom) -> HResult,
    pre_new: extern "system" fn(RawCom, u32, RawCom, *const u16) -> HResult,
    post_new: extern "system" fn(
        RawCom,
        u32,
        RawCom,
        *const u16,
        *const u16,
        u32,
        HResult,
        RawCom,
    ) -> HResult,
    progress: extern "system" fn(RawCom, u32, u32) -> HResult,
    reset_timer: extern "system" fn(RawCom) -> HResult,
    pause_timer: extern "system" fn(RawCom) -> HResult,
    resume_timer: extern "system" fn(RawCom) -> HResult,
}

const _: () = {
    let slot = size_of::<RawCom>();
    assert!(std::mem::offset_of!(FileOperationVtable, set_flags) == 5 * slot);
    assert!(std::mem::offset_of!(FileOperationVtable, delete_item) == 18 * slot);
    assert!(std::mem::offset_of!(FileOperationVtable, perform) == 21 * slot);
    assert!(std::mem::offset_of!(RecycleSinkVtable, pre_delete) == 11 * slot);
    assert!(std::mem::offset_of!(RecycleSinkVtable, post_delete) == 12 * slot);
};

static RECYCLE_SINK: RecycleSinkVtable = RecycleSinkVtable {
    unknown: UnknownVtable {
        query,
        add_ref,
        release,
    },
    start: idle,
    finish,
    pre_rename: unexpected_name,
    post_rename: post_name,
    pre_move: unexpected_transfer,
    post_move: post_transfer,
    pre_copy: unexpected_transfer,
    post_copy: post_transfer,
    pre_delete,
    post_delete,
    pre_new: unexpected_name,
    post_new,
    progress,
    reset_timer: idle,
    pause_timer: idle,
    resume_timer: idle,
};

unsafe extern "system" fn query(
    this: RawCom,
    interface: *const Guid,
    output: *mut RawCom,
) -> HResult {
    if output.is_null() || interface.is_null() {
        return E_POINTER;
    }
    unsafe {
        *output = ptr::null_mut();
        if *interface != IID_IUNKNOWN && *interface != IID_PROGRESS_SINK {
            return E_NOINTERFACE;
        }
        add_ref(this);
        *output = this;
    }
    S_OK
}

unsafe extern "system" fn add_ref(this: RawCom) -> u32 {
    let sink = unsafe { &*this.cast::<RecycleSink>() };
    sink.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn release(this: RawCom) -> u32 {
    let pointer = this.cast::<RecycleSink>();
    let remaining = unsafe { (*pointer).references.fetch_sub(1, Ordering::AcqRel) } - 1;
    if remaining == 0 {
        unsafe { drop(Box::from_raw(pointer)) };
    }
    remaining
}

unsafe extern "system" fn pre_delete(this: RawCom, flags: u32, _item: RawCom) -> HResult {
    let sink = unsafe { &*this.cast::<RecycleSink>() };
    // Some volumes and files lack a recycle operation. Decline the Shell's delete fallback.
    let authorized = flags & TSF_DELETE_RECYCLE_IF_POSSIBLE != 0 && sink.archive.still_selected();
    sink.authorized.store(authorized, Ordering::Release);
    if authorized { S_OK } else { E_ABORT }
}

unsafe extern "system" fn post_delete(
    this: RawCom,
    _flags: u32,
    _item: RawCom,
    result: HResult,
    recycled_item: RawCom,
) -> HResult {
    let sink = unsafe { &*this.cast::<RecycleSink>() };
    if result >= 0 && !recycled_item.is_null() && sink.authorized.load(Ordering::Acquire) {
        sink.recycled.store(true, Ordering::Release);
    }
    S_OK
}

extern "system" fn idle(_: RawCom) -> HResult {
    S_OK
}

extern "system" fn finish(_: RawCom, _: HResult) -> HResult {
    S_OK
}

extern "system" fn unexpected_name(_: RawCom, _: u32, _: RawCom, _: *const u16) -> HResult {
    E_ABORT
}

extern "system" fn post_name(
    _: RawCom,
    _: u32,
    _: RawCom,
    _: *const u16,
    _: HResult,
    _: RawCom,
) -> HResult {
    S_OK
}

extern "system" fn unexpected_transfer(
    _: RawCom,
    _: u32,
    _: RawCom,
    _: RawCom,
    _: *const u16,
) -> HResult {
    E_ABORT
}

extern "system" fn post_transfer(
    _: RawCom,
    _: u32,
    _: RawCom,
    _: RawCom,
    _: *const u16,
    _: HResult,
    _: RawCom,
) -> HResult {
    S_OK
}

extern "system" fn post_new(
    _: RawCom,
    _: u32,
    _: RawCom,
    _: *const u16,
    _: *const u16,
    _: u32,
    _: HResult,
    _: RawCom,
) -> HResult {
    S_OK
}

extern "system" fn progress(_: RawCom, _: u32, _: u32) -> HResult {
    S_OK
}

#[cfg(test)]
mod tests {
    use std::{
        fs::{self, File, FileTimes},
        os::windows::fs::FileTimesExt,
    };

    use super::*;
    use crate::resource_install::{Staging, new_token, same_source};

    #[test]
    fn recycle_callback_checks_shell_flags_and_file_id() {
        let root = std::env::temp_dir().join(format!("typologue-recycle-{}", new_token().unwrap()));
        fs::create_dir(&root).unwrap();
        let _cleanup = Staging(Some(root.clone()));
        let path = root.join("chosen.typopack");
        fs::write(&path, b"pack").unwrap();
        let file = File::open(&path).unwrap();
        let identity = file.metadata().unwrap();
        let mut sink = RecycleSink {
            vtable: &RECYCLE_SINK,
            references: AtomicU32::new(1),
            archive: OriginalArchive {
                path: path.clone(),
                identity,
                file_id: FileId::read(&file).unwrap(),
            },
            authorized: AtomicBool::new(false),
            recycled: AtomicBool::new(false),
        };
        let this = ptr::from_mut(&mut sink).cast();
        assert_eq!(unsafe { pre_delete(this, 0, ptr::null_mut()) }, E_ABORT);
        assert_eq!(
            unsafe { pre_delete(this, TSF_DELETE_RECYCLE_IF_POSSIBLE, ptr::null_mut()) },
            S_OK
        );

        let replacement = root.join("replacement.typopack");
        fs::write(&replacement, b"pack").unwrap();
        fs::rename(&path, root.join("original.typopack")).unwrap();
        fs::rename(&replacement, &path).unwrap();
        let new_file = OpenOptions::new().write(true).open(&path).unwrap();
        let old = &sink.archive.identity;
        new_file
            .set_times(
                FileTimes::new()
                    .set_created(old.created().unwrap())
                    .set_modified(old.modified().unwrap()),
            )
            .unwrap();
        assert!(same_source(&new_file.metadata().unwrap(), old));
        assert_eq!(
            unsafe { pre_delete(this, TSF_DELETE_RECYCLE_IF_POSSIBLE, ptr::null_mut()) },
            E_ABORT
        );
    }
}
