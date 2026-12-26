//! Environmental sounds -> `sounds/<group>/<name>.mp3`, from the game's banks (FMOD FSB3 holding
//! MPEG layer III): the streams (`STREAMS/STREAMALL.FSB.PS3`) and the effects
//! (`ZONES/GLOBAL_SFX_VRAM.PAK.PS3`, one bank per effect). Music and voices are left out. Every
//! candidate is written until the ones in use are settled. Which `ambience` loop a segment plays
//! goes into world.json; `world/ambience.rs` plays it.

use std::{collections::HashSet, path::Path};

use super::io_error;

/// Each world segment's loop, by the start of its name in the bank (which cuts names at 29
/// characters). Picked by name; the game's own assignment isn't read.
const AMBIENCE: [(&str, &str); 13] = [
    ("Z_BCITY", "sk9_bg_bmore_city"),
    ("Z_BELL", "sk9_bg_philly_city"),
    ("Z_BW_BRIDGE", "sk9_bg_bridge_dc_philly"),
    ("Z_FDR", "sk9_bg_philly_fdr_underbridge"),
    ("Z_HARBOR", "sk9_bg_bmore_harbor"),
    ("Z_LANSDOWNE", "sk9_bg_bmore_lansdowne"),
    ("Z_LOVE", "sk9_bg_philly_city"),
    ("Z_MONUMENTS", "sk9_bg_dc_city"),
    ("Z_MUSEUMS", "sk9_bg_bmore_lansdowne"),
    ("Z_PB_BRIDGE", "sk9_bg_pb_bridge"),
    ("Z_SECRET", "sk9_bg_bmore_underground"),
    ("Z_SLUMS", "sk9_bg_philly_slums"),
    // the tunnel loop
    ("Z_WP_BRIDGE", "sk9_bg_bridge_philly_bmore_tun"),
];

/// The asset path of a segment's loop.
pub fn ambience(zone: &str) -> Option<String> {
    let (_, name) = AMBIENCE.iter().find(|(z, _)| *z == zone)?;
    Some(format!("sounds/ambience/{name}.mp3"))
}

/// The folder a sound goes to; `None`: not an environmental sound.
fn group(name: &str) -> Option<&'static str> {
    let has = |parts: &[&str]| parts.iter().any(|p| name.contains(p));
    let one_shot = has(&["1shot", "oneshot"]);
    Some(
        if (name.starts_with("sk9_bg_") && !one_shot) || name == "sk9_city_default" {
            "ambience"
        } else if has(&["water_loop"]) {
            "water"
        } else if has(&["windloop", "rain_"]) {
            "wind_rain"
        } else if has(&["gull", "crow_caw", "dog"]) {
            "animals"
        } else if has(&[
            "large_fan",
            "slums_rumble",
            "train_loop",
            "tram",
            "crane",
            "globe",
            "helicopter_loop",
            "pipe_sfx",
            "revolving",
        ]) {
            "machines"
        } else if one_shot || has(&["shipyard", "carby", "bell_toll"]) {
            "city_oneshots"
        } else {
            return None;
        },
    )
}

/// Writes the environmental sounds of both banks to `out/sounds`.
pub fn export(data_dir: &Path, out: &Path) -> Result<(), String> {
    let mut written = HashSet::new();
    for file in ["STREAMS/STREAMALL.FSB.PS3", "ZONES/GLOBAL_SFX_VRAM.PAK.PS3"] {
        let path = data_dir.join(file);
        let data = std::fs::read(&path).map_err(io_error(&path))?;
        for bank in memchr::memmem::find_iter(&data, b"FSB3") {
            let samples = samples(&data[bank..])
                .ok_or_else(|| format!("{}: broken bank at {bank:#x}", path.display()))?;
            for (name, sample) in samples {
                // the stored name keeps (part of) its extension
                let name = name.split('.').next().unwrap_or_default();
                let Some(group) = group(name) else {
                    continue;
                };
                // cut-off names repeat: number those after the first
                let mut file = format!("{group}/{name}");
                let mut n = 1;
                while !written.insert(file.clone()) {
                    n += 1;
                    file = format!("{group}/{name}_{n}");
                }
                let dir = out.join("sounds").join(group);
                std::fs::create_dir_all(&dir).map_err(io_error(&dir))?;
                let file = out.join("sounds").join(format!("{file}.mp3"));
                std::fs::write(&file, mp3_frames(sample)).map_err(io_error(&file))?;
            }
        }
    }
    match AMBIENCE
        .iter()
        .find(|(_, name)| !written.contains(&format!("ambience/{name}")))
    {
        Some((_, name)) => Err(format!("the game has no sound {name}")),
        None => Ok(()),
    }
}

/// Name and data of every sample of a bank. Header (24 bytes, little-endian): magic, sample count,
/// size of the sample headers, size of the data, version, flags. Then the sample headers (u16 size,
/// 30-byte name, u32 length in samples, u32 size in bytes, ...), then the data in the same order.
fn samples(bank: &[u8]) -> Option<Vec<(String, &[u8])>> {
    let le32 = |o: usize| Some(u32::from_le_bytes(bank.get(o..o + 4)?.try_into().ok()?) as usize);
    let (count, headers) = (le32(4)?, le32(8)?);
    let (mut header, mut data) = (24, 24 + headers);
    let mut out = Vec::new();
    for _ in 0..count {
        let size = u16::from_le_bytes(bank.get(header..header + 2)?.try_into().ok()?) as usize;
        let name = bank.get(header + 2..header + 32)?;
        let name = String::from_utf8_lossy(name.split(|&b| b == 0).next()?).into_owned();
        let bytes = le32(header + 36)?;
        out.push((name, bank.get(data..data + bytes)?));
        header += size;
        data += bytes;
    }
    Some(out)
}

/// The MPEG layer III frames of `data` alone: the bank pads between them, which not every decoder
/// skips.
fn mp3_frames(data: &[u8]) -> Vec<u8> {
    // kbit/s by bitrate index, MPEG 1 and MPEG 2 / 2.5
    const V1: [usize; 15] = [
        0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
    ];
    const V2: [usize; 15] = [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160];
    let mut out = Vec::with_capacity(data.len());
    let mut at = 0;
    while at + 4 <= data.len() {
        let h = u32::from_be_bytes(data[at..at + 4].try_into().unwrap());
        let version = (h >> 19) & 3;
        let layer = (h >> 17) & 3;
        let bitrate = ((h >> 12) & 15) as usize;
        let rate = ((h >> 10) & 3) as usize;
        if h >> 21 != 0x7FF || version == 1 || layer != 1 || bitrate % 15 == 0 || rate == 3 {
            at += 1;
            continue;
        }
        let hz = [44100, 48000, 32000][rate]
            / match version {
                3 => 1,
                2 => 2,
                _ => 4,
            };
        let (slots, kbit) = if version == 3 {
            (144, V1[bitrate])
        } else {
            (72, V2[bitrate])
        };
        let len = slots * kbit * 1000 / hz + ((h >> 9) & 1) as usize;
        let end = (at + len).min(data.len());
        out.extend_from_slice(&data[at..end]);
        at = end;
    }
    out
}
