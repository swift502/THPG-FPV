//! Converts THPG (PS3) level zones into the glTF assets the app loads.
//!
//! `thpg_fpv --convert --game "D:\Games\Tony Hawk's Proving Ground"` (first run; the path is remembered in
//! `config.ini`, see `config`), then `thpg_fpv --convert`. `--game` may point at the game folder, PS3_GAME, USRDIR or
//! DATA. Converts every world segment (zone with a LOD shell) and the zones that are part of one (replacing `assets/`
//! when done, see `setup`). Output: `assets/world.json` plus, per zone, `assets/<zone>/<zone>.glb`, `<zone>_LOD.glb`,
//! `<zone>.col` and `textures/`, the ambient and water loops in `assets/sounds/` and the water jets' textures
//! (`particles`). See AGENTS.md "Conversion".

mod export;
mod foliage;
mod geometry;
mod gltf;
mod havok;
mod ktx2;
mod lists;
mod models;
mod normals;
mod pak;
mod particles;
mod qb;
mod recipes;
mod rules;
mod scene;
mod scripts;
mod sounds;
mod street;
mod textures;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

use indexmap::IndexMap;
use rayon::prelude::*;
use serde::Serialize;

use export::{Props, SceneExport, Stats, Textures};
use models::Model;
use pak::Archive;
use rules::{Instance, WorldState, ZoneObjects};
use street::Street;

/// Zones without a LOD shell that are part of a world segment, in place. Z_MUSEUM_INT holds the Air and Space
/// Museum's glazed wings and interior; Z_MUSEUMS has only the stone blocks around them.
const PART_OF: [(&str, &str); 1] = [("Z_MUSEUM_INT", "Z_MUSEUMS")];

fn part_of(zone: &str) -> Option<&'static str> {
    PART_OF.iter().find(|(z, _)| *z == zone).map(|(_, p)| *p)
}

/// `x` rounded to `digits` decimals.
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// A gamma-space colour factor (the game's shaders multiply textures, tints and vertex colours as stored) as the
/// linear factor that gives the same result on linear colours; above 1 (overbright tints) by the 2.2 power.
fn srgb_to_linear(x: f64) -> f64 {
    if x <= 0.0 {
        0.0
    } else if x > 1.0 {
        x.powf(2.2)
    } else if x <= 0.04045 {
        x / 12.92
    } else {
        ((x + 0.055) / 1.055).powf(2.4)
    }
}

/// For `map_err`: an IO error prefixed with the path it concerns.
fn io_error(path: &Path) -> impl FnOnce(std::io::Error) -> String + '_ {
    move |e| format!("{}: {e}", path.display())
}

/// The game's DATA folder (the one holding ZONES and PAK) under any of the usual starting points.
pub fn find_data_dir(game: &Path) -> Option<PathBuf> {
    ["", "DATA", "USRDIR/DATA", "PS3_GAME/USRDIR/DATA"]
        .iter()
        .map(|sub| game.join(sub))
        .find(|d| d.join("ZONES").is_dir() && d.join("PAK").is_dir())
}

fn no_data_dir(game: &Path) -> String {
    format!(
        "no THPG DATA folder (with ZONES and PAK) found under {}",
        game.display()
    )
}

/// The open world: the segments (zones with a distant LOD shell), then the zones that are part of one.
fn world_zones(data_dir: &Path) -> Result<Vec<String>, String> {
    let zones = data_dir.join("ZONES");
    let mut segments: Vec<String> = std::fs::read_dir(&zones)
        .map_err(io_error(&zones))?
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.to_uppercase().ends_with("_LOD.PAK.PS3"))
        .map(|n| n[..n.len() - "_LOD.PAK.PS3".len()].to_string())
        .collect();
    segments.sort();
    let parts: Vec<String> = PART_OF
        .iter()
        .filter(|(_, p)| segments.iter().any(|s| s == p))
        .map(|(z, _)| z.to_string())
        .collect();
    segments.extend(parts);
    Ok(segments)
}

/// Conversion settings.
pub struct Options {
    /// The game folder (or PS3_GAME, USRDIR, DATA).
    pub game: PathBuf,
    pub out: PathBuf,
}

/// Data shared by every zone's conversion.
struct Shared {
    data_dir: PathBuf,
    out: PathBuf,
    global_textures: Textures,
    world: WorldState,
    street: Street,
    /// The knockable props' models, by name.
    models: HashMap<u32, Model>,
}

/// `assets/world.json`.
#[derive(Serialize)]
struct World {
    format: &'static str,
    units: &'static str,
    up: &'static str,
    zones: IndexMap<String, ZoneEntry>,
}

/// A zone in world.json.
#[derive(Serialize)]
struct ZoneEntry {
    glb: String,
    occluders: Vec<Vec<[f64; 3]>>,
    /// `<zone>.col`: little-endian f32, 9 per triangle, world space.
    #[serde(skip_serializing_if = "Option::is_none")]
    collision: Option<String>,
    /// The segment a zone without a LOD shell is part of (see PART_OF).
    #[serde(skip_serializing_if = "Option::is_none")]
    lod_parent: Option<&'static str>,
    /// The scene's origin: the centre of the segment's full-detail bounds.
    center: [f64; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    lod_glb: Option<String>,
    stats: Stats,
}

/// Write `<out>/<zone>/<zone>.glb`, `<zone>_LOD.glb` (when the zone has one), `<zone>.col` and `textures/`. Returns
/// the world.json entry. `parent`: the entry of the segment this zone is part of (see PART_OF); the zone then shares
/// its origin and LOD switching.
fn export_zone(s: &Shared, zone: &str, parent: Option<&ZoneEntry>) -> Result<ZoneEntry, String> {
    let zones = s.data_dir.join("ZONES");
    let zdir = s.out.join(zone);
    let _ = std::fs::remove_dir_all(&zdir);
    let tex_dir = zdir.join("textures");
    std::fs::create_dir_all(&tex_dir).map_err(io_error(&tex_dir))?;
    let archive = Archive::load(&zones, zone);
    if archive.file(".scn").is_none() {
        return Err(format!("{zone}: no scene in {zone}.PAK.PS3"));
    }
    let nodes = rules::node_array(&archive.files, zone)?;
    let objects = ZoneObjects::new(zone, &archive.files, &nodes, &s.world)?;

    let glb = format!("{zone}/{zone}.glb");
    let (stats, center) = SceneExport::new(&archive, &s.global_textures, &tex_dir)?
        .without_faces(zone)
        .export(
            &s.out.join(&glb),
            parent.map(|p| p.center),
            Some(&objects),
            props(s, zone, &objects),
        )?;
    let tris = havok::world_collision(archive.file(".hkc").unwrap_or(&[]));
    let collision = if tris.is_empty() {
        None
    } else {
        let col = format!("{zone}/{zone}.col");
        std::fs::write(s.out.join(&col), gltf::f32_bytes(tris))
            .map_err(|e| format!("{col}: {e}"))?;
        Some(col)
    };
    let mut entry = ZoneEntry {
        glb,
        occluders: rules::occluders(&nodes),
        collision,
        lod_parent: None,
        center,
        lod_glb: None,
        stats,
    };
    if parent.is_some() {
        entry.lod_parent = part_of(zone);
        return Ok(entry);
    }
    let lod = Archive::load(&zones, &format!("{zone}_LOD"));
    if lod.file(".scn").is_some() {
        let lod_glb = format!("{zone}/{zone}_LOD.glb");
        SceneExport::new(&lod, &s.global_textures, &tex_dir)?
            .without_faces(zone)
            .export(&s.out.join(&lod_glb), Some(center), None, Vec::new())?;
        entry.lod_glb = Some(lod_glb);
    }
    Ok(entry)
}

/// A zone's props from other archives: its traffic lights and signals, and its knockable props, a source per model in
/// the order the nodes place them.
fn props<'a>(s: &'a Shared, zone: &str, objects: &ZoneObjects) -> Vec<Props<'a>> {
    let street = s.street.placements.get(zone).into_iter().flatten();
    let mut out = vec![Props {
        archive: &s.street.archive,
        instances: street
            .filter(|i| i.node.is_none_or(|node| !objects.removed.contains(&node)))
            .cloned()
            .collect(),
        matte: true,
    }];
    let mut placed: IndexMap<u32, Vec<Instance>> = IndexMap::new();
    for i in &objects.instances {
        if let Some(model) = s.models.get(&i.master) {
            placed.entry(i.master).or_default().push(Instance {
                master: model.object,
                ..i.clone()
            });
        }
    }
    out.extend(placed.into_iter().map(|(model, instances)| Props {
        archive: &s.models[&model].archive,
        instances,
        matte: false,
    }));
    out.retain(|p| !p.instances.is_empty());
    out
}

/// Converts the zones into `opts.out` and writes `world.json`. `progress(done, total, line)` reports each finished
/// zone (from worker threads).
pub fn convert(
    opts: &Options,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> Result<(), String> {
    let data_dir = find_data_dir(&opts.game).ok_or_else(|| no_data_dir(&opts.game))?;
    let start = Instant::now();
    std::fs::create_dir_all(&opts.out).map_err(io_error(&opts.out))?;
    let zones_dir = data_dir.join("ZONES");
    let zones = world_zones(&data_dir)?;
    let models = models::load(&zones_dir, &zones);
    let total = zones.len();
    let (segments, parts): (Vec<String>, Vec<String>) =
        zones.into_iter().partition(|z| part_of(z).is_none());
    let world = WorldState::load(&data_dir)?;
    let shared = Shared {
        global_textures: export::global_textures(&data_dir),
        models,
        street: Street::load(&zones_dir, &world, &segments)?,
        world,
        data_dir,
        out: opts.out.clone(),
    };
    sounds::export(&shared.data_dir, &shared.out)?;
    particles::export(&shared.data_dir, &shared.out)?;
    let done = AtomicUsize::new(0);
    let run = |zone: &String, parent: Option<&ZoneEntry>| -> Result<ZoneEntry, String> {
        let t = Instant::now();
        let entry = export_zone(&shared, zone, parent)?;
        let stats: Vec<String> = entry
            .stats
            .iter()
            .map(|(k, v)| format!("{v} {}", k.replace('_', " ")))
            .collect();
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        let secs = t.elapsed().as_secs_f64();
        progress(
            n,
            total,
            &format!("{zone}: {} ({secs:.0} s)", stats.join(", ")),
        );
        Ok(entry)
    };
    let mut zones = IndexMap::new();
    let results: Vec<_> = segments.par_iter().map(|z| run(z, None)).collect();
    for (z, r) in segments.iter().zip(results) {
        zones.insert(z.clone(), r?);
    }
    for z in &parts {
        let entry = run(z, zones.get(part_of(z).unwrap()))?;
        zones.insert(z.clone(), entry);
    }
    let world = World {
        format: "thpg-world/2",
        units: "metres",
        up: "+Y",
        zones,
    };
    let path = opts.out.join("world.json");
    std::fs::write(&path, serde_json::to_string_pretty(&world).unwrap())
        .map_err(io_error(&path))?;
    let secs = start.elapsed().as_secs_f64();
    progress(
        total,
        total,
        &format!("Done in {secs:.0} s -> {}", opts.out.display()),
    );
    Ok(())
}

/// `thpg_fpv --convert [--game <folder>] [--out <folder>]`.
pub fn cli(args: &[String]) -> i32 {
    let mut game = None;
    let mut out = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--game" => game = it.next().map(PathBuf::from),
            "--out" => out = it.next().map(PathBuf::from),
            _ => {
                eprintln!("unknown argument {a}");
                return 2;
            }
        }
    }
    let game = game.or_else(crate::setup::remembered_game);
    let Some(game) = game else {
        eprintln!("point --game at your THPG game folder (needed once)");
        return 2;
    };
    let Some(data_dir) = find_data_dir(&game) else {
        eprintln!("{}", no_data_dir(&game));
        return 2;
    };
    crate::setup::remember_game(&game);
    println!("Game data: {}", data_dir.display());
    let progress = |_: usize, _: usize, line: &str| println!("{line}");
    let result = match out {
        None => crate::setup::convert_map(&game, &progress),
        Some(out) => convert(&Options { game, out }, &progress),
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
