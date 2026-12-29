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

/// An entry of a PAK.
struct Entry<'a> {
    ext: u32,
    /// Checksum of the short name.
    name: u32,
    flags: u32,
    data: &'a [u8],
}

/// A PAK's entries. Header: 32-byte entries (ext, offset relative to the entry, size, pak name, full name, short name,
/// unk, flags); flag 0x20 adds a 0xA0-byte name string. A '.last' entry ends the list.
fn entries(pak: &[u8]) -> impl Iterator<Item = Entry<'_>> {
    let last = [qbkey("last"), qbkey(".last")];
    let mut pos = 0;
    std::iter::from_fn(move || {
        if pos + 32 > pak.len() || last.contains(&be32(pak, pos)) {
            return None;
        }
        let field = |i: usize| be32(pak, pos + 4 * i);
        let start = (pos + field(1) as usize).min(pak.len());
        let end = (start + field(2) as usize).min(pak.len());
        let entry = Entry {
            ext: field(0),
            name: field(5),
            flags: field(7),
            data: &pak[start..end],
        };
        pos += 32 + if entry.flags & 0x20 != 0 { 0xA0 } else { 0 };
        Some(entry)
    })
}

/// A PAK's own files by extension key: the first flags-0 entry of each extension (later ones belong to embedded
/// .mdl props). Empty when the file doesn't exist.
pub fn pak_files(path: &Path) -> Files {
    let pak = std::fs::read(path).unwrap_or_default();
    let mut out = Files::new();
    for e in entries(&pak).filter(|e| e.flags == 0) {
        out.entry(e.ext).or_insert_with(|| e.data.to_vec());
    }
    out
}

/// Every non-empty entry of one extension, whatever its flags, with the checksum of its short name: the images of a
/// global pak.
pub fn pak_entries(path: &Path, ext: u32) -> Vec<(u32, Vec<u8>)> {
    let pak = std::fs::read(path).unwrap_or_default();
    entries(&pak)
        .filter(|e| e.ext == ext && !e.data.is_empty())
        .map(|e| (e.name, e.data.to_vec()))
        .collect()
}

/// Files by extension key.
pub type Files = HashMap<u32, Vec<u8>>;

/// The files of `<name>.PAK.PS3` and of its VRAM pak, which has the vertices and texels.
#[derive(Default)]
pub struct Archive {
    pub files: Files,
    pub vram: Files,
}

impl Archive {
    /// A pak's own files (see `pak_files`).
    pub fn load(dir: &Path, name: &str) -> Self {
        Self {
            files: pak_files(&dir.join(format!("{name}.PAK.PS3"))),
            vram: pak_files(&dir.join(format!("{name}_VRAM.PAK.PS3"))),
        }
    }

    /// The archives embedded in a pak, by the checksum of their short name.
    pub fn embedded(dir: &Path, name: &str) -> HashMap<u32, Self> {
        let read = |file: String| std::fs::read(dir.join(file)).unwrap_or_default();
        let mut pak = read(format!("{name}.PAK.PS3"));
        // a pak with a .PAB beside it (GLOBAL) has its data there
        pak.extend(read(format!("{name}.PAB.PS3")));
        let vram = read(format!("{name}_VRAM.PAK.PS3"));
        let mut out: HashMap<u32, Self> = HashMap::new();
        for e in entries(&pak).filter(|e| !e.data.is_empty()) {
            let files = &mut out.entry(e.name).or_default().files;
            files.entry(e.ext).or_insert_with(|| e.data.to_vec());
        }
        for e in entries(&vram).filter(|e| !e.data.is_empty()) {
            let files = &mut out.entry(e.name).or_default().vram;
            files.entry(e.ext).or_insert_with(|| e.data.to_vec());
        }
        out
    }

    /// The main pak's file with this extension.
    pub fn file(&self, ext: &str) -> Option<&[u8]> {
        self.files.get(&qbkey(ext)).map(Vec::as_slice)
    }

    /// The VRAM pak's non-empty file with this extension, else the main pak's, else nothing.
    pub fn data(&self, ext: &str) -> &[u8] {
        [&self.vram, &self.files]
            .into_iter()
            .filter_map(|files| files.get(&qbkey(ext)))
            .find(|d| !d.is_empty())
            .map_or(&[], Vec::as_slice)
    }
}
