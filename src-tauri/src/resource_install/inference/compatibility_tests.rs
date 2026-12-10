use std::io::Cursor;

use super::{desktop_mach_o, desktop_pe};

const PE_OFFSET: usize = 64;
const OPTIONAL_OFFSET: usize = PE_OFFSET + 24;
const SECTION_OFFSET: usize = OPTIONAL_OFFSET + 112;
const MACH_SEGMENT: usize = 32;
const MACH_BUILD: usize = MACH_SEGMENT + 72;
const MACH_MAIN: usize = MACH_BUILD + 24;
const MACH_LOADER: usize = MACH_MAIN + 24;

fn pe(machine: u16) -> Vec<u8> {
    let mut bytes = vec![0; 512];
    bytes[..2].copy_from_slice(b"MZ");
    bytes[60..64].copy_from_slice(&(PE_OFFSET as u32).to_le_bytes());
    bytes[PE_OFFSET..PE_OFFSET + 4].copy_from_slice(b"PE\0\0");
    bytes[PE_OFFSET + 4..PE_OFFSET + 6].copy_from_slice(&machine.to_le_bytes());
    bytes[PE_OFFSET + 6..PE_OFFSET + 8].copy_from_slice(&1_u16.to_le_bytes());
    bytes[PE_OFFSET + 20..PE_OFFSET + 22].copy_from_slice(&112_u16.to_le_bytes());
    bytes[PE_OFFSET + 22..OPTIONAL_OFFSET].copy_from_slice(&2_u16.to_le_bytes());
    bytes[OPTIONAL_OFFSET..OPTIONAL_OFFSET + 2].copy_from_slice(&0x20b_u16.to_le_bytes());
    bytes[OPTIONAL_OFFSET + 16..OPTIONAL_OFFSET + 20].copy_from_slice(&0x1000_u32.to_le_bytes());
    bytes[OPTIONAL_OFFSET + 56..OPTIONAL_OFFSET + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
    bytes[OPTIONAL_OFFSET + 60..OPTIONAL_OFFSET + 64].copy_from_slice(&256_u32.to_le_bytes());
    bytes[OPTIONAL_OFFSET + 68..OPTIONAL_OFFSET + 70].copy_from_slice(&3_u16.to_le_bytes());
    bytes[SECTION_OFFSET + 8..SECTION_OFFSET + 12].copy_from_slice(&256_u32.to_le_bytes());
    bytes[SECTION_OFFSET + 12..SECTION_OFFSET + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
    bytes[SECTION_OFFSET + 16..SECTION_OFFSET + 20].copy_from_slice(&256_u32.to_le_bytes());
    bytes[SECTION_OFFSET + 20..SECTION_OFFSET + 24].copy_from_slice(&256_u32.to_le_bytes());
    bytes[SECTION_OFFSET + 36..SECTION_OFFSET + 40].copy_from_slice(&0x6000_0020_u32.to_le_bytes());
    bytes
}

fn mach_o(cpu: u32, subtype: u32) -> Vec<u8> {
    let mut bytes = vec![0; 512];
    bytes[..4].copy_from_slice(&0xfeed_facf_u32.to_le_bytes());
    bytes[4..8].copy_from_slice(&cpu.to_le_bytes());
    bytes[8..12].copy_from_slice(&subtype.to_le_bytes());
    bytes[12..16].copy_from_slice(&2_u32.to_le_bytes());
    bytes[16..20].copy_from_slice(&4_u32.to_le_bytes());
    bytes[20..24].copy_from_slice(&(72_u32 + 24 + 24 + 32).to_le_bytes());
    bytes[MACH_SEGMENT..MACH_SEGMENT + 4].copy_from_slice(&0x19_u32.to_le_bytes());
    bytes[MACH_SEGMENT + 4..MACH_SEGMENT + 8].copy_from_slice(&72_u32.to_le_bytes());
    bytes[MACH_SEGMENT + 32..MACH_SEGMENT + 40].copy_from_slice(&4096_u64.to_le_bytes());
    bytes[MACH_SEGMENT + 48..MACH_SEGMENT + 56].copy_from_slice(&512_u64.to_le_bytes());
    bytes[MACH_SEGMENT + 60..MACH_SEGMENT + 64].copy_from_slice(&5_u32.to_le_bytes());
    bytes[MACH_BUILD..MACH_BUILD + 4].copy_from_slice(&0x32_u32.to_le_bytes());
    bytes[MACH_BUILD + 4..MACH_BUILD + 8].copy_from_slice(&24_u32.to_le_bytes());
    bytes[MACH_BUILD + 8..MACH_BUILD + 12].copy_from_slice(&1_u32.to_le_bytes());
    bytes[MACH_MAIN..MACH_MAIN + 4].copy_from_slice(&0x8000_0028_u32.to_le_bytes());
    bytes[MACH_MAIN + 4..MACH_MAIN + 8].copy_from_slice(&24_u32.to_le_bytes());
    bytes[MACH_MAIN + 8..MACH_MAIN + 16].copy_from_slice(&256_u64.to_le_bytes());
    bytes[MACH_LOADER..MACH_LOADER + 4].copy_from_slice(&0x0e_u32.to_le_bytes());
    bytes[MACH_LOADER + 4..MACH_LOADER + 8].copy_from_slice(&32_u32.to_le_bytes());
    bytes[MACH_LOADER + 8..MACH_LOADER + 12].copy_from_slice(&12_u32.to_le_bytes());
    bytes[MACH_LOADER + 12..MACH_LOADER + 26].copy_from_slice(b"/usr/lib/dyld\0");
    bytes
}

#[test]
fn accepts_native_pe_executables_at_an_archive_offset() {
    for machine in [0x8664, 0xaa64] {
        let mut archive = vec![0; 512];
        archive.extend(pe(machine));
        desktop_pe(&mut Cursor::new(archive), 512, 512, machine).unwrap();
    }
}

#[test]
fn pe_rejects_another_architecture_dlls_and_out_of_bounds_data() {
    assert!(desktop_pe(&mut Cursor::new(pe(0x8664)), 0, 512, 0xaa64).is_err());
    assert!(desktop_pe(&mut Cursor::new(mach_o(0x0100_0007, 3)), 0, 512, 0x8664).is_err());
    // The remaining bytes in the source belong to another archive member.
    assert!(desktop_pe(&mut Cursor::new(pe(0x8664)), 0, 511, 0x8664).is_err());

    let mut dll = pe(0x8664);
    dll[PE_OFFSET + 22..OPTIONAL_OFFSET].copy_from_slice(&0x2002_u16.to_le_bytes());
    assert!(desktop_pe(&mut Cursor::new(dll), 0, 512, 0x8664).is_err());
    let mut bad_entry = pe(0x8664);
    bad_entry[OPTIONAL_OFFSET + 16..OPTIONAL_OFFSET + 20]
        .copy_from_slice(&0x1200_u32.to_le_bytes());
    assert!(desktop_pe(&mut Cursor::new(bad_entry), 0, 512, 0x8664).is_err());
    let mut bad_optional_header = pe(0x8664);
    bad_optional_header[PE_OFFSET + 20..PE_OFFSET + 22].copy_from_slice(&111_u16.to_le_bytes());
    assert!(desktop_pe(&mut Cursor::new(bad_optional_header), 0, 512, 0x8664).is_err());
}

#[test]
fn accepts_thin_macos_executables_at_an_archive_offset() {
    for (cpu, subtype) in [(0x0100_0007, 3), (0x0100_000c, 0)] {
        let mut archive = vec![0; 512];
        archive.extend(mach_o(cpu, subtype));
        desktop_mach_o(&mut Cursor::new(archive), 512, 512, cpu, subtype).unwrap();
    }
}

#[test]
fn mach_o_rejects_foreign_platforms_dylibs_and_out_of_bounds_data() {
    let x64 = 0x0100_0007;
    let arm64 = 0x0100_000c;
    let check = |bytes| desktop_mach_o(&mut Cursor::new(bytes), 0, 512, x64, 3);
    assert!(check(mach_o(arm64, 0)).is_err());
    assert!(check(mach_o(x64, 8)).is_err());
    assert!(check(pe(0x8664)).is_err());
    assert!(desktop_mach_o(&mut Cursor::new(mach_o(x64, 3)), 0, 511, x64, 3).is_err());

    let mut ios = mach_o(x64, 3);
    ios[MACH_BUILD + 8..MACH_BUILD + 12].copy_from_slice(&7_u32.to_le_bytes());
    assert!(check(ios).is_err());
    let mut dylib = mach_o(x64, 3);
    dylib[12..16].copy_from_slice(&6_u32.to_le_bytes());
    assert!(check(dylib).is_err());
    let mut bad_entry = mach_o(x64, 3);
    bad_entry[MACH_MAIN + 8..MACH_MAIN + 16].copy_from_slice(&512_u64.to_le_bytes());
    assert!(check(bad_entry).is_err());
    let mut bad_command = mach_o(x64, 3);
    bad_command[MACH_BUILD + 4..MACH_BUILD + 8].copy_from_slice(&128_u32.to_le_bytes());
    assert!(check(bad_command).is_err());
    let mut missing_loader = mach_o(x64, 3);
    missing_loader[MACH_LOADER] = 0;
    assert!(check(missing_loader).is_err());
}
