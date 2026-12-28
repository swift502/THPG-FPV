//! The water jets' particle emitters -> `particles.json` and `particles/<key>.ktx2`.
//!
//! A zone's emitters are `ParticleObject` nodes in the further node arrays of its pak (every `.nqb` entry). Kept:
//! those created at start, shooting upwards, drawn with one of the water textures and not named (by node) in
//! `ignored_objects.json`. Stacks of them make one jet (a
//! narrow column, the spray at its top, falling drops). See AGENTS.md "Water jets".

use std::{borrow::Cow, collections::BTreeSet, path::Path};

use serde::Serialize;

use super::{
    io_error, lists,
    pak::{pak_entries, qbkey},
    qb::{Qb, Struct, Value},
    round, srgb_to_linear, textures as tx,
};

/// Water, spray and drops, images in `GLOBAL_VRAM.PAK`.
const WATER_TEXTURES: [u32; 3] = [0xB093_B8CA, 0x798F_1135, 0x7E3C_120A];
// names not known
const GRAVITY: u32 = 0x6897_7CD7;
const COLOUR_TIMES: u32 = 0xC0AE_24F3;
const TEXTURE: u32 = 0x1312_0E30;
const MATERIAL: u32 = 0xFDE3_48D3;
/// Names a node's shared settings in `QB.PAB`.
const PRESET: u32 = 0xE9C8_53C5;

#[derive(Serialize)]
struct Emitter {
    /// The zone it draws with.
    zone: String,
    position: [f32; 3],
    /// Size of the box particles start in.
    area: [f32; 3],
    direction: [f32; 3],
    /// Full angle of the cone around `direction`, degrees.
    spread: f32,
    /// Metres per second, seconds: particles pick between the two.
    speed: [f32; 2],
    life: [f32; 2],
    gravity: [f32; 3],
    /// Particles per second.
    rate: f32,
    /// Width and height in metres, at birth and at death.
    size: [[f32; 2]; 2],
    /// Radians per second, between the two.
    spin: [f32; 2],
    /// Linear RGB and alpha at birth, at `times[0]`, at `times[1]` and at `times[2]` (shares of the life).
    colours: [[f32; 4]; 4],
    times: [f32; 3],
    texture: String,
}

fn floats<const N: usize>(s: &Struct, key: u32) -> Option<[f32; N]> {
    match s.get(key)? {
        Value::Vec(v) => v.get(..N)?.try_into().ok(),
        _ => None,
    }
}

fn float(v: &Value) -> Option<f32> {
    match *v {
        Value::Float(f) => Some(f),
        Value::Int(i) => Some(i as f32),
        _ => None,
    }
}

fn number(s: &Struct, name: &str) -> Option<f32> {
    s.get(qbkey(name)).and_then(float)
}

fn pair(s: &Struct, name: &str) -> Option<[f32; 2]> {
    let [a, b] = floats(s, qbkey(name))?;
    Some([a.min(b), a.max(b)])
}

/// `ParticleColor` (0xRRGGBBAA, two per key, a range: its middle is used) and the times of the keys after the
/// first. Three or four keys; three are padded with the last one.
fn colours(s: &Struct) -> Option<([[f32; 4]; 4], [f32; 3])> {
    let (Value::Array(words), Value::Array(times)) =
        (s.get(qbkey("ParticleColor"))?, s.get(COLOUR_TIMES)?)
    else {
        return None;
    };
    let words: Vec<u32> = words.iter().filter_map(Value::key).collect();
    let times: Vec<f32> = times.iter().filter_map(float).collect();
    let keys = words.len() / 2;
    if !(2..=4).contains(&keys) || times.len() != keys - 1 {
        return None;
    }
    let colours = std::array::from_fn(|k| {
        let k = k.min(keys - 1);
        let channel = |c: usize| {
            let byte = |w: u32| w.to_be_bytes()[c] as f64 / 255.0;
            (byte(words[2 * k]) + byte(words[2 * k + 1])) / 2.0
        };
        std::array::from_fn(|c| {
            let v = if c < 3 {
                srgb_to_linear(channel(c))
            } else {
                channel(c)
            };
            round(v, 4) as f32
        })
    });
    Some((colours, std::array::from_fn(|i| times[i.min(keys - 2)])))
}

/// The node's emitter and texture key, when it's part of a water jet.
fn emitter(zone: &str, node: &Struct) -> Option<(Emitter, u32)> {
    if node.key(qbkey("Class"))? != qbkey("ParticleObject")
        || !node.flags.contains(&qbkey("CreatedAtStart"))
    {
        return None;
    }
    let Value::Struct(material) = node.get(MATERIAL)? else {
        return None;
    };
    let texture = material.key(TEXTURE)?;
    let direction: [f32; 3] = floats(node, qbkey("Emit_Target"))?;
    if !WATER_TEXTURES.contains(&texture) || direction[1] <= 0.8 {
        return None;
    }
    let Value::Array(sizes) = node.get(qbkey("SizeRange"))? else {
        return None;
    };
    let size = |i: usize| match sizes.get(i)? {
        Value::Vec(v) => Some([*v.first()?, *v.get(1)?]),
        _ => None,
    };
    let (colours, times) = colours(node)?;
    let emitter = Emitter {
        zone: zone.into(),
        position: floats(node, qbkey("Pos"))?,
        area: floats(node, qbkey("EmitRangeDims"))?,
        direction,
        spread: number(node, "AngleSpread")?,
        speed: pair(node, "SpeedRange")?,
        life: pair(node, "LifeRange")?,
        gravity: floats(node, GRAVITY).unwrap_or_default(),
        rate: number(node, "Emit_Rate")?,
        size: [size(0)?, size(1)?],
        spin: pair(node, "RotVel").unwrap_or_default(),
        colours,
        times,
        texture: format!("particles/{texture:08x}.ktx2"),
    };
    Some((emitter, texture))
}

/// The node, its preset's settings filled in under its own.
fn with_preset<'a>(node: &'a Struct, presets: &[u8]) -> Cow<'a, Struct> {
    let Some(mut all) = node
        .key(PRESET)
        .and_then(|name| Qb::archived_struct(presets, name))
    else {
        return Cow::Borrowed(node);
    };
    for (&key, value) in &node.items {
        all.items.insert(key, value.clone());
    }
    all.flags.clone_from(&node.flags);
    Cow::Owned(all)
}

/// Writes the jets of `zones` into `out`.
pub fn export(data_dir: &Path, out: &Path, zones: &[String]) -> Result<(), String> {
    let mut emitters = Vec::new();
    let mut used = BTreeSet::new();
    let path = data_dir.join("PAK").join("QB.PAB.PS3");
    let presets = std::fs::read(&path).map_err(io_error(&path))?;
    for zone in zones {
        let ignored = lists::get().objects.zones.get(zone);
        let pak = data_dir.join("ZONES").join(format!("{zone}.PAK.PS3"));
        for (_, nqb) in pak_entries(&pak, qbkey(".nqb")) {
            // some entries aren't node arrays
            let Ok(qb) = Qb::parse(&nqb) else { continue };
            let mut names: Vec<_> = qb.globals.keys().copied().collect();
            names.sort_unstable();
            for name in names {
                let Value::Array(nodes) = &qb.globals[&name] else {
                    continue;
                };
                for node in nodes {
                    let Value::Struct(node) = node else {
                        continue;
                    };
                    if node
                        .key(qbkey("Name"))
                        .is_some_and(|name| ignored.is_some_and(|list| list.contains(&name)))
                    {
                        continue;
                    }
                    let node = with_preset(node, &presets);
                    if let Some((emitter, texture)) = emitter(zone, &node) {
                        used.insert(texture);
                        emitters.push(emitter);
                    }
                }
            }
        }
    }

    // standalone images: square DXT5, the top level only
    let images = pak_entries(
        &data_dir.join("ZONES").join("GLOBAL_VRAM.PAK.PS3"),
        qbkey(".imv"),
    );
    let dir = out.join("particles");
    std::fs::create_dir_all(&dir).map_err(io_error(&dir))?;
    for key in used {
        let (_, data) = images
            .iter()
            .find(|(name, data)| *name == key && data.len() == data.len().isqrt().pow(2))
            .ok_or_else(|| format!("particle texture {key:08x} isn't in GLOBAL_VRAM.PAK"))?;
        let side = data.len().isqrt();
        let rgba = tx::dxt_decode(data, side, side, true);
        let path = dir.join(format!("{key:08x}.ktx2"));
        std::fs::write(&path, tx::ktx2(&rgba, side, side, tx::Kind::Soft))
            .map_err(io_error(&path))?;
    }
    let path = out.join("particles.json");
    std::fs::write(&path, serde_json::to_string_pretty(&emitters).unwrap()).map_err(io_error(&path))
}
