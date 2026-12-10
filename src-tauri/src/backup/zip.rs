use crate::{Failure, Result};

const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const DIRECTORY_SIGNATURE: u32 = 0x0201_4b50;
const END_SIGNATURE: u32 = 0x0605_4b50;
const VERSION: u16 = 20;
const DOS_DAY_ONE: u16 = 0x21;
const MANIFEST: &[u8] = b"manifest.json";
const DATABASE: &[u8] = b"study.sqlite3";

struct Entry<'a> {
    name: &'a [u8],
    size: u32,
    checksum: u32,
    offset: u32,
}

impl Entry<'_> {
    fn metadata(&self, bytes: &mut Vec<u8>) {
        push16(bytes, VERSION);
        push16(bytes, 0); // flags
        push16(bytes, 0); // stored compression method
        push16(bytes, 0); // time
        push16(bytes, DOS_DAY_ONE);
        push32(bytes, self.checksum);
        push32(bytes, self.size);
        push32(bytes, self.size);
        push16(bytes, self.name.len() as u16);
        push16(bytes, 0); // extra field length
    }

    fn directory(&self, bytes: &mut Vec<u8>) {
        push32(bytes, DIRECTORY_SIGNATURE);
        push16(bytes, VERSION);
        self.metadata(bytes);
        push16(bytes, 0); // comment
        push16(bytes, 0); // disk
        push16(bytes, 0); // internal attributes
        push32(bytes, 0); // external attributes
        push32(bytes, self.offset);
        bytes.extend_from_slice(self.name);
    }
}

fn push16(bytes: &mut Vec<u8>, value: u16) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

fn push32(bytes: &mut Vec<u8>, value: u32) {
    bytes.extend_from_slice(&value.to_le_bytes());
}

const fn crc_table() -> [u32; 256] {
    let mut table = [0; 256];
    let mut index = 0;
    while index < table.len() {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                (value >> 1) ^ 0xedb8_8320
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
}

fn crc32(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = crc_table();
    let mut checksum = !0u32;
    for &byte in data {
        checksum = TABLE[((checksum as u8) ^ byte) as usize] ^ (checksum >> 8);
    }
    !checksum
}

fn write_directory(bytes: &mut Vec<u8>, offset: u32, entries: &[Entry<'_>]) {
    let start = bytes.len();
    for entry in entries {
        entry.directory(bytes);
    }
    let size = (bytes.len() - start) as u32;
    let count = entries.len() as u16;
    push32(bytes, END_SIGNATURE);
    push16(bytes, 0);
    push16(bytes, 0);
    push16(bytes, count);
    push16(bytes, count);
    push32(bytes, size);
    push32(bytes, offset);
    push16(bytes, 0);
}

pub fn encode(manifest: &[u8], database: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(manifest.len() + database.len() + 256);
    let mut entries = Vec::with_capacity(2);
    for (name, data) in [(MANIFEST, manifest), (DATABASE, database)] {
        let entry = Entry {
            name,
            size: data.len() as u32,
            checksum: crc32(data),
            offset: bytes.len() as u32,
        };
        push32(&mut bytes, LOCAL_SIGNATURE);
        entry.metadata(&mut bytes);
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(data);
        entries.push(entry);
    }
    let offset = bytes.len() as u32;
    write_directory(&mut bytes, offset, &entries);
    bytes
}

fn invalid() -> Failure {
    Failure::invalid("invalid Typologue backup ZIP")
}

fn take_entry<'a>(
    bytes: &'a [u8],
    offset: usize,
    name: &'a [u8],
) -> Result<(Entry<'a>, &'a [u8], usize)> {
    let header = bytes.get(offset..offset + 30).ok_or_else(invalid)?;
    let size = u32::from_le_bytes(header[22..26].try_into().map_err(|_| invalid())?);
    let checksum = u32::from_le_bytes(header[14..18].try_into().map_err(|_| invalid())?);
    let entry = Entry {
        name,
        size,
        checksum,
        offset: offset as u32,
    };
    let mut expected = Vec::with_capacity(30);
    push32(&mut expected, LOCAL_SIGNATURE);
    entry.metadata(&mut expected);
    let start = offset + 30 + name.len();
    if header != expected || bytes.get(offset + 30..start) != Some(name) {
        return Err(invalid());
    }
    let end = start.checked_add(size as usize).ok_or_else(invalid)?;
    let data = bytes.get(start..end).ok_or_else(invalid)?;
    if crc32(data) != checksum {
        return Err(invalid());
    }
    Ok((entry, data, end))
}

pub fn decode(bytes: &[u8]) -> Result<(&[u8], &[u8])> {
    let (manifest_entry, manifest, offset) = take_entry(bytes, 0, MANIFEST)?;
    let (database_entry, database, end) = take_entry(bytes, offset, DATABASE)?;
    let mut expected = Vec::new();
    write_directory(&mut expected, end as u32, &[manifest_entry, database_entry]);
    if bytes[end..] != expected {
        return Err(invalid());
    }
    Ok((manifest, database))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_changed_archived_data_and_directory() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        let mut bytes = encode(b"manifest", b"db");
        assert_eq!(decode(&bytes).unwrap(), (&b"manifest"[..], &b"db"[..]));
        let directory_marker = bytes.len() - 22;
        bytes[directory_marker] ^= 1;
        assert!(decode(&bytes).is_err());
        bytes[directory_marker] ^= 1;
        bytes[30 + MANIFEST.len()] ^= 1;
        assert!(decode(&bytes).is_err());
    }
}
