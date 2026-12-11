use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
};

use crate::{Failure, Result};

const LOADER: &str = "/lib64/ld-linux-x86-64.so.2";

type Version = (u32, u32, u32);

fn incompatible() -> Failure {
    Failure::new(
        "resource_incompatible",
        false,
        "this companion requires Linux x86_64 with glibc 2.35 or later",
    )
}

fn host_version() -> Result<Version> {
    #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
    {
        use std::{
            ffi::{CStr, c_char},
            path::Path,
        };

        unsafe extern "C" {
            fn gnu_get_libc_version() -> *const c_char;
        }
        // glibc returns a process-lifetime, NUL-terminated version string.
        let raw = unsafe { CStr::from_ptr(gnu_get_libc_version()) };
        if let Ok(raw) = raw.to_str()
            && let Some(found) = version(raw)
            && found >= (2, 35, 0)
            && Path::new(LOADER).is_file()
        {
            return Ok(found);
        }
    }
    Err(incompatible())
}

pub fn require_host() -> Result<()> {
    if cfg!(any(windows, target_os = "macos")) {
        desktop_executable()
            .map(|_| ())
            .ok_or_else(unsupported_desktop)
    } else {
        host_version().map(|_| ())
    }
}

fn unsupported_desktop() -> Failure {
    Failure::new(
        "resource_incompatible",
        false,
        "this companion requires a native x86_64 or aarch64 desktop host",
    )
}

enum DesktopExecutable {
    Pe(u16),
    MachO(u32, u32),
}

fn desktop_executable() -> Option<DesktopExecutable> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Some(DesktopExecutable::Pe(0x8664)),
        ("windows", "aarch64") => Some(DesktopExecutable::Pe(0xaa64)),
        ("macos", "x86_64") => Some(DesktopExecutable::MachO(0x0100_0007, 3)),
        ("macos", "aarch64") => Some(DesktopExecutable::MachO(0x0100_000c, 0)),
        _ => None,
    }
}

fn version(text: &str) -> Option<Version> {
    let mut parts = text.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().map_or(Some(0), |part| part.parse().ok())?;
    parts.next().is_none().then_some((major, minor, patch))
}

fn invalid_elf() -> Failure {
    Failure::pack("the runner is not a supported Linux x86_64 ELF executable")
}

fn invalid_pe() -> Failure {
    Failure::pack("the runner is not a native Windows PE64 executable for this architecture")
}

fn invalid_mach_o() -> Failure {
    Failure::pack("the runner is not a native macOS Mach-O executable for this architecture")
}

fn u16le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("two byte field"),
    )
}

fn u32le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("four byte field"),
    )
}

fn u64le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("eight byte field"),
    )
}

struct ArchiveMember<'a, R> {
    file: &'a mut R,
    start: u64,
    length: u64,
    invalid: fn() -> Failure,
}

impl<R: Read + Seek> ArchiveMember<'_, R> {
    fn read(&mut self, offset: u64, bytes: &mut [u8]) -> Result<()> {
        let end = offset
            .checked_add(bytes.len() as u64)
            .filter(|end| *end <= self.length)
            .and_then(|end| self.start.checked_add(end))
            .ok_or_else(self.invalid)?;
        self.file
            .seek(SeekFrom::Start(end - bytes.len() as u64))
            .map_err(Failure::pack)?;
        self.file.read_exact(bytes).map_err(Failure::pack)
    }
}

pub fn runner(file: &mut File, start: u64, length: u64) -> Result<()> {
    match desktop_executable() {
        Some(DesktopExecutable::Pe(machine)) => desktop_pe(file, start, length, machine),
        Some(DesktopExecutable::MachO(cpu, subtype)) => {
            desktop_mach_o(file, start, length, cpu, subtype)
        }
        None if cfg!(any(windows, target_os = "macos")) => Err(unsupported_desktop()),
        None => elf_runner(file, start, length),
    }
}

fn desktop_pe(file: &mut (impl Read + Seek), start: u64, length: u64, machine: u16) -> Result<()> {
    let mut member = ArchiveMember {
        file,
        start,
        length,
        invalid: invalid_pe,
    };
    let mut dos = [0; 64];
    member.read(0, &mut dos)?;
    let header = u64::from(u32le(&dos, 60));
    if &dos[..2] != b"MZ" || header < dos.len() as u64 {
        return Err(invalid_pe());
    }

    let mut coff = [0; 24];
    member.read(header, &mut coff)?;
    let section_count = u64::from(u16le(&coff, 6));
    let optional_len = u64::from(u16le(&coff, 20));
    let flags = u16le(&coff, 22);
    let mut optional = [0; 112];
    if &coff[..4] != b"PE\0\0"
        || u16le(&coff, 4) != machine
        || !(1..=96).contains(&section_count)
        || optional_len < optional.len() as u64
        || flags & 0x0002 == 0
        || flags & 0x3100 != 0
    {
        return Err(invalid_pe());
    }

    let optional_start = header + coff.len() as u64;
    member.read(optional_start, &mut optional)?;
    let first_section = optional_start + optional_len;
    let header_size = u64::from(u32le(&optional, 60));
    let image_size = u64::from(u32le(&optional, 56));
    let entry = u64::from(u32le(&optional, 16));
    let data_directories = u64::from(u32le(&optional, 108));
    if u16le(&optional, 0) != 0x020b
        || !matches!(u16le(&optional, 68), 2 | 3)
        || entry == 0
        || entry >= image_size
        || data_directories * 8 > optional_len - optional.len() as u64
        || first_section + section_count * 40 > header_size
        || header_size > length
    {
        return Err(invalid_pe());
    }

    let mut runnable = false;
    for index in 0..section_count {
        let mut section = [0; 40];
        member.read(first_section + index * 40, &mut section)?;
        let virtual_len = u64::from(u32le(&section, 8));
        let virtual_start = u64::from(u32le(&section, 12));
        let raw_len = u64::from(u32le(&section, 16));
        let raw_start = u64::from(u32le(&section, 20));
        if raw_len == 0 {
            continue;
        }
        if raw_start < header_size || raw_start + raw_len > length {
            return Err(invalid_pe());
        }
        let executable = u32le(&section, 36) & 0x2000_0000 != 0;
        runnable |= executable
            && entry
                .checked_sub(virtual_start)
                .is_some_and(|offset| offset < raw_len && offset < virtual_len);
    }
    if runnable { Ok(()) } else { Err(invalid_pe()) }
}

fn desktop_mach_o(
    file: &mut (impl Read + Seek),
    start: u64,
    length: u64,
    cpu: u32,
    subtype: u32,
) -> Result<()> {
    let mut member = ArchiveMember {
        file,
        start,
        length,
        invalid: invalid_mach_o,
    };
    let mut header = [0; 32];
    member.read(0, &mut header)?;
    if u32le(&header, 0) != 0xfeed_facf
        || u32le(&header, 4) != cpu
        || u32le(&header, 8) & 0x00ff_ffff != subtype
        || u32le(&header, 12) != 2
    {
        return Err(invalid_mach_o());
    }
    let command_count = u64::from(u32le(&header, 16));
    let command_bytes = u64::from(u32le(&header, 20));
    let mut offset = header.len() as u64;
    let commands_end = offset + command_bytes;
    if commands_end > length
        || command_count == 0
        || command_count > command_bytes / 8
        || command_count > 4096
    {
        return Err(invalid_mach_o());
    }

    let mut macos = false;
    let mut has_loader = false;
    let mut entry = None;
    let mut executable_segments = Vec::new();
    for _ in 0..command_count {
        let mut prefix = [0; 8];
        if offset + prefix.len() as u64 > commands_end {
            return Err(invalid_mach_o());
        }
        member.read(offset, &mut prefix)?;
        let size = u64::from(u32le(&prefix, 4));
        if size < 8 || !size.is_multiple_of(8) || offset + size > commands_end {
            return Err(invalid_mach_o());
        }
        match u32le(&prefix, 0) {
            0x0e if !has_loader => {
                const DYLD: &[u8] = b"/usr/lib/dyld\0";
                let mut name_offset = [0; 4];
                if size < 12 {
                    return Err(invalid_mach_o());
                }
                member.read(offset + 8, &mut name_offset)?;
                let name_offset = u64::from(u32::from_le_bytes(name_offset));
                if name_offset < 12 || name_offset + DYLD.len() as u64 > size {
                    return Err(invalid_mach_o());
                }
                let mut name = [0; DYLD.len()];
                member.read(offset + name_offset, &mut name)?;
                if name != DYLD {
                    return Err(invalid_mach_o());
                }
                has_loader = true;
            }
            0x19 => {
                // LC_SEGMENT_64 may carry section_64 records after its header.
                let mut segment = [0; 72];
                if size < segment.len() as u64 {
                    return Err(invalid_mach_o());
                }
                member.read(offset, &mut segment)?;
                let file_start = u64le(&segment, 40);
                let file_len = u64le(&segment, 48);
                let file_end = file_start
                    .checked_add(file_len)
                    .filter(|end| *end <= length)
                    .ok_or_else(invalid_mach_o)?;
                if size != segment.len() as u64 + u64::from(u32le(&segment, 64)) * 80
                    || file_len > u64le(&segment, 32)
                {
                    return Err(invalid_mach_o());
                }
                if u32le(&segment, 60) & 0x04 != 0 && file_len != 0 {
                    executable_segments.push(file_start..file_end);
                }
            }
            0x24 if size == 16 => macos = true, // LC_VERSION_MIN_MACOSX
            0x32 => {
                // LC_BUILD_VERSION distinguishes macOS from other Apple platforms.
                let mut build = [0; 24];
                if size < build.len() as u64 {
                    return Err(invalid_mach_o());
                }
                member.read(offset, &mut build)?;
                if u32le(&build, 8) != 1
                    || size != build.len() as u64 + u64::from(u32le(&build, 20)) * 8
                {
                    return Err(invalid_mach_o());
                }
                macos = true;
            }
            0x8000_0028 if size == 24 && entry.is_none() => {
                let mut main = [0; 24];
                member.read(offset, &mut main)?;
                entry = Some(u64le(&main, 8));
            }
            0x0e | 0x24 | 0x25 | 0x2f | 0x30 | 0x8000_0028 => return Err(invalid_mach_o()),
            _ => {}
        }
        offset += size;
    }
    if macos
        && has_loader
        && offset == commands_end
        && entry.is_some_and(|entry| {
            entry >= commands_end
                && executable_segments
                    .iter()
                    .any(|segment| segment.contains(&entry))
        })
    {
        Ok(())
    } else {
        Err(invalid_mach_o())
    }
}

fn elf_runner(file: &mut File, start: u64, length: u64) -> Result<()> {
    let mut elf = ArchiveMember {
        file,
        start,
        length,
        invalid: invalid_elf,
    };
    let mut header = [0; 64];
    elf.read(0, &mut header)?;
    if &header[..7] != b"\x7fELF\x02\x01\x01"
        || !matches!(u16le(&header, 16), 2 | 3)
        || u16le(&header, 18) != 62
        || u32le(&header, 20) != 1
        || u64le(&header, 24) == 0
        || u16le(&header, 52) != 64
        || u16le(&header, 54) != 56
    {
        return Err(invalid_elf());
    }

    let program_start = u64le(&header, 32);
    let program_count = u16le(&header, 56) as u64;
    if !(1..=128).contains(&program_count)
        || program_start
            .checked_add(56 * program_count)
            .is_none_or(|end| end > length)
    {
        return Err(invalid_elf());
    }
    let mut load = false;
    let mut interpreter = false;
    for index in 0..program_count {
        let mut item = [0; 56];
        elf.read(program_start + index * 56, &mut item)?;
        match u32le(&item, 0) {
            1 if u32le(&item, 4) & 1 != 0 => load = true,
            3 if !interpreter => {
                let mut expected = [0; LOADER.len() + 1];
                if u64le(&item, 32) != expected.len() as u64 {
                    return Err(invalid_elf());
                }
                elf.read(u64le(&item, 8), &mut expected)?;
                if &expected[..LOADER.len()] != LOADER.as_bytes() || expected[LOADER.len()] != 0 {
                    return Err(invalid_elf());
                }
                interpreter = true;
            }
            3 => return Err(invalid_elf()),
            _ => {}
        }
    }
    if !load || !interpreter {
        return Err(invalid_elf());
    }
    validate_abi(&mut elf, &header, host_version()?)
}

fn validate_abi(elf: &mut ArchiveMember<'_, File>, header: &[u8; 64], host: Version) -> Result<()> {
    let sections = u64le(header, 40);
    let count = u16le(header, 60) as u64;
    if u16le(header, 58) != 64
        || !(1..=512).contains(&count)
        || sections
            .checked_add(count * 64)
            .is_none_or(|end| end > elf.length)
    {
        return Err(invalid_elf());
    }
    // The GNU version-needs section links directly to the dynamic string table.
    for index in 0..count {
        let mut section = [0; 64];
        elf.read(sections + index * 64, &mut section)?;
        if u32le(&section, 4) != 0x6fff_fffe {
            continue;
        }
        let link = u32le(&section, 40) as u64;
        if link >= count {
            return Err(invalid_elf());
        }
        elf.read(sections + link * 64, &mut section)?;
        let size = u64le(&section, 32);
        if u32le(&section, 4) != 3 || !(1..=2 * 1024 * 1024).contains(&size) {
            return Err(invalid_elf());
        }
        let mut strings = vec![0; size as usize];
        elf.read(u64le(&section, 24), &mut strings)?;
        let mut stated = false;
        for name in strings.split(|byte| *byte == 0) {
            if let Some(raw) = name.strip_prefix(b"GLIBC_") {
                let required = std::str::from_utf8(raw)
                    .ok()
                    .and_then(version)
                    .ok_or_else(incompatible)?;
                if required > host {
                    return Err(incompatible());
                }
                stated = true;
            }
        }
        return if stated { Ok(()) } else { Err(invalid_elf()) };
    }
    Err(invalid_elf())
}

pub fn weights(file: &mut File, length: u64) -> Result<()> {
    let invalid = || Failure::pack("model weights are not a supported GGUF file");
    const ARCHITECTURE: &[u8; 20] = b"general.architecture";
    if length < 69 {
        return Err(invalid());
    }
    let mut header = [0; 24];
    file.read_exact(&mut header).map_err(Failure::pack)?;
    let tensors = u64le(&header, 8);
    let metadata = u64le(&header, 16);
    if &header[..4] != b"GGUF"
        || !matches!(u32le(&header, 4), 2 | 3)
        || !(1..=65_536).contains(&tensors)
        || !(1..=65_536).contains(&metadata)
        || 24 + tensors * 24 + metadata * 13 >= length
    {
        return Err(invalid());
    }
    // The pinned Qwen2 and Qwen3 exports declare their architecture in the first field.
    let mut architecture = [0; 45];
    file.read_exact(&mut architecture).map_err(Failure::pack)?;
    if u64le(&architecture, 0) != ARCHITECTURE.len() as u64
        || &architecture[8..28] != ARCHITECTURE
        || u32le(&architecture, 28) != 8
        || u64le(&architecture, 32) != 5
        || !matches!(&architecture[40..], b"qwen2" | b"qwen3")
    {
        return Err(invalid());
    }
    Ok(())
}

pub fn standalone_weights(file: &mut File, length: u64) -> Result<()> {
    let invalid = || Failure::pack("model weights are not a supported GGUF file");
    if length < 48 {
        return Err(invalid());
    }
    let mut header = [0; 24];
    file.read_exact(&mut header).map_err(Failure::pack)?;
    let tensors = u64le(&header, 8);
    let metadata = u64le(&header, 16);
    let min_bytes = tensors
        .checked_mul(24)
        .and_then(|value| value.checked_add(24))
        .and_then(|value| {
            metadata
                .checked_mul(13)
                .and_then(|meta| value.checked_add(meta))
        });
    if &header[..4] != b"GGUF"
        || !matches!(u32le(&header, 4), 2 | 3)
        || !(1..=65_536).contains(&tensors)
        || !(1..=65_536).contains(&metadata)
        || min_bytes.is_none_or(|min| min >= length)
    {
        return Err(invalid());
    }
    // Accept any valid llama.cpp GGUF v2/v3 architecture regardless of metadata key order.
    let mut key_len_bytes = [0; 8];
    file.read_exact(&mut key_len_bytes).map_err(Failure::pack)?;
    let key_len = u64le(&key_len_bytes, 0);
    if !(1..=256).contains(&key_len) || 24 + 8 + key_len + 4 > length {
        return Err(invalid());
    }
    let mut key_and_type = vec![0; key_len as usize + 4];
    file.read_exact(&mut key_and_type).map_err(Failure::pack)?;
    let key = &key_and_type[..key_len as usize];
    let value_type = u32le(&key_and_type, key_len as usize);
    if !key.iter().all(|byte| matches!(byte, 0x21..=0x7e)) || value_type > 12 {
        return Err(invalid());
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub fn retain_child_lease(command: &mut std::process::Command, lease: &File) {
    use std::os::{fd::AsRawFd, unix::process::CommandExt};

    unsafe extern "C" {
        fn fcntl(fd: std::ffi::c_int, command: std::ffi::c_int, ...) -> std::ffi::c_int;
    }
    const F_SETFD: std::ffi::c_int = 2;
    let descriptor = lease.as_raw_fd();
    // Only the forked child clears close-on-exec for this already held lock.
    // The parent keeps the descriptor borrowed through spawn.
    unsafe {
        command.pre_exec(move || {
            if fcntl(descriptor, F_SETFD, 0) == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

#[cfg(test)]
#[path = "compatibility_tests.rs"]
mod tests;
