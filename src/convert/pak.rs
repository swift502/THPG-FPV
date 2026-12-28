//! Neversoft PAK archives, QB checksums and the big-endian readers the formats share.

use std::{collections::HashMap, path::Path};

/// Neversoft checksum of a name (case-insensitive, '/' == '\').
pub fn qbkey(s: &str) -> u32 {
    let bytes: Vec<u8> = s
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c == '/' { b'\\' } else { c as u8 }
        })
        .collect();
    !crc32fast::hash(&bytes)
}

pub fn be32(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(d[o..o + 4].try_into().unwrap())
}

pub fn be16(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes(d[o..o + 2].try_into().unwrap())
}

pub fn bef32(d: &[u8], o: usize) -> f32 {
    f32::from_bits(be32(d, o))
}

pub fn le32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}

/// A PAK's own files by extension key: the first flags-0 entry of each extension (later ones belong to embedded
/// .mdl props). Empty when the file doesn't exist.
///
/// Header: 32-byte entries (ext, offset relative to the entry, size, pak name, full name, short name, unk, flags);
/// flag 0x20 adds a 0xA0-byte name string. A '.last' entry ends the list.
pub fn pak_files(path: &Path) -> HashMap<u32, Vec<u8>> {
    let Ok(pak) = std::fs::read(path) else {
        return HashMap::new();
    };
    let last = [qbkey("last"), qbkey(".last")];
    let mut out = HashMap::new();
    let mut pos = 0;
    while pos + 32 <= pak.len() {
        let ext = be32(&pak, pos);
        let (off, size, flags) = (
            be32(&pak, pos + 4) as usize,
            be32(&pak, pos + 8) as usize,
            be32(&pak, pos + 28),
        );
        if last.contains(&ext) {
            break;
        }
        if flags == 0 {
            let a = (pos + off).min(pak.len());
            let b = (pos + off + size).min(pak.len());
            out.entry(ext).or_insert_with(|| pak[a..b].to_vec());
        }
        pos += 32 + if flags & 0x20 != 0 { 0xA0 } else { 0 };
    }
    out
}

/// Every non-empty entry of one extension, whatever its flags, with the checksum of its short name: a zone's further
/// node arrays, the images of a global pak.
pub fn pak_entries(path: &Path, ext: u32) -> Vec<(u32, Vec<u8>)> {
    let Ok(pak) = std::fs::read(path) else {
        return vec![];
    };
    let last = [qbkey("last"), qbkey(".last")];
    let mut out = Vec::new();
    let mut pos = 0;
    while pos + 32 <= pak.len() {
        let key = be32(&pak, pos);
        if last.contains(&key) {
            break;
        }
        let flags = be32(&pak, pos + 28);
        let a = (pos + be32(&pak, pos + 4) as usize).min(pak.len());
        let b = (a + be32(&pak, pos + 8) as usize).min(pak.len());
        if key == ext && a < b {
            out.push((be32(&pak, pos + 20), pak[a..b].to_vec()));
        }
        pos += 32 + if flags & 0x20 != 0 { 0xA0 } else { 0 };
    }
    out
}

/// The non-empty file of one of the keys, in order (a VRAM pak's data before the main pak's).
pub fn first_of<'a>(sources: &[(&'a HashMap<u32, Vec<u8>>, u32)]) -> &'a [u8] {
    sources
        .iter()
        .filter_map(|(files, key)| files.get(key).filter(|d| !d.is_empty()))
        .map(Vec::as_slice)
        .next()
        .unwrap_or(&[])
}
