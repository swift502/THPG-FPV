//! The finished bake on disk, `cache\lighting.bin` in the home folder, so a launch with the same map, sun and GI
//! settings loads it instead of baking again. A change to the bake's inputs deletes it; the next full bake writes
//! it again. Uninstalling removes it with the map.
//!
//! The file starts with its key (format, map, bake inputs, probe layout), then the volume's probes, zstd-compressed.
//! A file whose key doesn't match is ignored and replaced by the next full bake.

use std::{
    fs::File,
    io::{BufReader, Read, Write},
    path::PathBuf,
};

use bevy::prelude::*;

/// Bump when the bake's output changes, so older caches are ignored.
const FORMAT: &[u8] = b"THPG lighting 1";

fn path() -> PathBuf {
    crate::paths::cache().join("lighting.bin")
}

/// The cache key: the format, the map (its version, and `world.json`'s size and time, which every conversion
/// rewrites) and `parts` (the bake's inputs and layout).
pub(super) fn key(parts: &[u8]) -> Vec<u8> {
    let mut key = FORMAT.to_vec();
    key.extend_from_slice(crate::setup::MAP_VERSION.as_bytes());
    if let Ok(meta) = std::fs::metadata(crate::paths::assets().join("world.json")) {
        key.extend_from_slice(&meta.len().to_le_bytes());
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        key.extend_from_slice(&modified.to_le_bytes());
    }
    key.extend_from_slice(parts);
    key
}

/// The probes saved under `key`: the volume's data and its probes' validity; `None` without a matching file.
pub(super) fn load(key: &[u8]) -> Option<(Vec<u8>, Vec<bool>)> {
    let mut file = BufReader::new(File::open(path()).ok()?);
    let mut len = [0; 4];
    file.read_exact(&mut len).ok()?;
    if u32::from_le_bytes(len) as usize != key.len() {
        return None;
    }
    let mut saved = vec![0; key.len()];
    file.read_exact(&mut saved).ok()?;
    if saved != key {
        return None;
    }
    let mut payload = Vec::new();
    ruzstd::decoding::StreamingDecoder::new(&mut file)
        .ok()?
        .read_to_end(&mut payload)
        .ok()?;
    let (len, rest) = payload.split_first_chunk::<8>()?;
    let len = u64::from_le_bytes(*len) as usize;
    if rest.len() < len {
        return None;
    }
    let (data, valid) = rest.split_at(len);
    Some((data.to_vec(), valid.iter().map(|&v| v != 0).collect()))
}

/// Writes the probes under `key`, on a background thread.
pub(super) fn save(key: Vec<u8>, data: Vec<u8>, valid: Vec<bool>) {
    std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut payload = Vec::with_capacity(8 + data.len() + valid.len());
        payload.extend_from_slice(&(data.len() as u64).to_le_bytes());
        payload.extend_from_slice(&data);
        payload.extend(valid.iter().map(|&v| v as u8));
        let compressed = ruzstd::encoding::compress_to_vec(
            &payload[..],
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        let path = path();
        let tmp = path.with_extension("tmp");
        let result = (|| {
            std::fs::create_dir_all(crate::paths::cache())?;
            let mut file = File::create(&tmp)?;
            file.write_all(&(key.len() as u32).to_le_bytes())?;
            file.write_all(&key)?;
            file.write_all(&compressed)?;
            drop(file);
            std::fs::rename(&tmp, &path)
        })();
        match result {
            Ok(()) => info!(
                "GI saved to {} ({} MB) in {:.1} s",
                path.display(),
                compressed.len() >> 20,
                started.elapsed().as_secs_f32()
            ),
            Err(e) => warn!("Couldn't save GI to {}: {e}", path.display()),
        }
    });
}

/// Deletes the saved bake: its inputs changed.
pub(super) fn delete() {
    let _ = std::fs::remove_file(path());
}
