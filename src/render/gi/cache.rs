//! The finished bake on disk, `cache\lighting.bin` in the home folder, so a launch with the same map, sun and GI
//! settings loads it instead of baking again. A change to the bake's inputs deletes it; the next full bake writes
//! it again. Uninstalling removes it with the map.
//!
//! The file starts with its key (format, map, bake inputs, probe layout), then the volume's probes, zstd-compressed.
//! A file whose key doesn't match is ignored and replaced by the next full bake.
//! F reports keep a separate copy per key under `reports/lighting/`.

use std::{
    fs::File,
    io::{BufReader, Read, Write},
    path::{Path, PathBuf},
};

use bevy::prelude::*;

/// Bump when the bake's output changes, so older caches are ignored.
const FORMAT: &[u8] = b"THPG lighting 2";

pub(super) fn path() -> PathBuf {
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

fn open(path: &Path, prefix: &[u8]) -> Option<(BufReader<File>, usize)> {
    let mut file = BufReader::new(File::open(path).ok()?);
    let mut len = [0; 4];
    file.read_exact(&mut len).ok()?;
    let remaining = (u32::from_le_bytes(len) as usize).checked_sub(prefix.len())?;
    let mut saved = vec![0; prefix.len()];
    file.read_exact(&mut saved).ok()?;
    (saved == prefix).then_some((file, remaining))
}

fn matching(path: &Path, key: &[u8]) -> Option<BufReader<File>> {
    let (file, remaining) = open(path, key)?;
    (remaining == 0).then_some(file)
}

/// Version 1 has the same layout. Only explicit report replay may use its old lighting.
#[cfg(feature = "dev")]
fn old_report_key(key: &[u8]) -> Vec<u8> {
    [b"THPG lighting 1", &key[FORMAT.len()..]].concat()
}

#[cfg(feature = "dev")]
pub(super) fn load_report(path: &Path, key: &[u8]) -> Option<(Vec<u8>, Vec<bool>)> {
    load(path, key).or_else(|| load(path, &old_report_key(key)))
}

/// Read the bake inputs after the map key. Loading still checks the full key including the layout.
#[cfg(feature = "dev")]
pub(super) fn inputs<const N: usize>(path: &Path) -> Option<[[u8; 4]; N]> {
    let prefix = key(&[]);
    let (mut file, remaining) =
        open(path, &prefix).or_else(|| open(path, &old_report_key(&prefix)))?;
    let mut words = [[0; 4]; N];
    if remaining < words.as_flattened().len() {
        return None;
    }
    file.read_exact(words.as_flattened_mut()).ok()?;
    Some(words)
}

/// The probes saved under `key`: the volume's data and its probes' validity; `None` without a matching file.
pub(super) fn load(path: &Path, key: &[u8]) -> Option<(Vec<u8>, Vec<bool>)> {
    let mut file = matching(path, key)?;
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

/// Copy the verified file handle so a concurrent cache replacement can't change the source.
#[cfg(feature = "dev")]
pub(super) fn archive(source: &Path, reports: &Path, key: &[u8]) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Seek;

    let hash: String = Sha256::digest(key)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let relative = format!("lighting/{hash}.bin");
    let dest = reports.join(&relative);
    if matching(&dest, key).is_none() {
        let mut file = matching(source, key)
            .ok_or_else(|| std::io::Error::other("no matching lighting cache"))?;
        file.rewind()?;
        std::fs::create_dir_all(reports.join("lighting"))?;
        let tmp = dest.with_extension("tmp");
        std::io::copy(&mut file, &mut File::create(&tmp)?)?;
        std::fs::rename(tmp, dest)?;
    }
    Ok(relative)
}

/// Writes the probes under `key`, on a background thread.
pub(super) fn save(key: Vec<u8>, data: Vec<u8>, valid: Vec<bool>) -> std::thread::JoinHandle<()> {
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
    })
}

/// Deletes the saved bake: its inputs changed.
pub(super) fn delete() {
    let _ = std::fs::remove_file(path());
}

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;

    #[test]
    fn reports_share_a_bake_and_keep_it_after_the_live_cache_changes() {
        let dir =
            std::env::temp_dir().join(format!("thpg-report-{}", bevy::asset::uuid::Uuid::new_v4()));
        std::fs::create_dir(&dir).unwrap();
        let live = dir.join("lighting.bin");
        let bake = |key: &[u8]| {
            let mut file = File::create(&live).unwrap();
            file.write_all(&(key.len() as u32).to_le_bytes()).unwrap();
            file.write_all(key).unwrap();
            file.write_all(b"probes").unwrap();
        };
        bake(b"sun1");
        let first = archive(&live, &dir, b"sun1").unwrap();
        assert!(archive(&live, &dir, b"sun2").is_err());
        bake(b"sun2");
        let second = archive(&live, &dir, b"sun2").unwrap();
        assert_ne!(first, second);
        assert_eq!(archive(&live, &dir, b"sun1").unwrap(), first);
        assert!(matching(&dir.join(&first), b"sun1").is_some());
        assert!(matching(&dir.join(&first), b"sun2").is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
