//! The water jets' particle textures -> `particles/<key>.ktx2`. The jets themselves are `data/world/water_jets.json`
//! (`render::particles`).

use std::path::Path;

use super::{
    io_error, ktx2,
    pak::{pak_entries, qbkey},
    textures as tx,
};

/// Spray and drops.
const TEXTURES: [u32; 2] = [0xB093_B8CA, 0x798F_1135];

pub fn export(data_dir: &Path, out: &Path) -> Result<(), String> {
    // standalone images: square DXT5, the top level only
    let images = pak_entries(
        &data_dir.join("ZONES").join("GLOBAL_VRAM.PAK.PS3"),
        qbkey(".imv"),
    );
    let dir = out.join("particles");
    std::fs::create_dir_all(&dir).map_err(io_error(&dir))?;
    for key in TEXTURES {
        let (_, data) = images
            .iter()
            .find(|(name, data)| *name == key && data.len() == data.len().isqrt().pow(2))
            .ok_or_else(|| format!("particle texture {key:08x} isn't in GLOBAL_VRAM.PAK"))?;
        let side = data.len().isqrt();
        let rgba = tx::dxt_decode(data, side, side, true);
        let path = dir.join(format!("{key:08x}.ktx2"));
        std::fs::write(&path, ktx2::encode(&rgba, side, side, ktx2::Kind::Soft))
            .map_err(io_error(&path))?;
    }
    Ok(())
}
