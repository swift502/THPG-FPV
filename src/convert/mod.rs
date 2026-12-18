//! Converts THPG (PS3) level zones into the glTF assets the app loads.
//!
//! `thpg_fpv --convert --game "D:\Games\Tony Hawk's Proving Ground"` (first run; the path is remembered in
//! `game_path.txt`, see `paths`), then `thpg_fpv --convert`. `--game` may point at the game folder, PS3_GAME, USRDIR or DATA.
//! Converts every world segment (zone with a LOD shell) and the zones that are part of one, unless `--zones` is
//! given (a full conversion replaces `assets/` when done, see `setup`). Output: `assets/world.json` plus, per zone, `assets/<zone>/<zone>.glb`, `<zone>_LOD.glb`, `<zone>.col`
//! and `textures/`. See AGENTS.md "Conversion".

mod export;
mod gltf;
mod havok;
mod pak;
mod qb;
mod recipes;
mod rules;
mod scene;
mod textures;

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};

use rayon::prelude::*;
use serde_json::{Map, Value, json};

use export::{SceneExport, Textures};
use pak::{pak_files, qbkey};

pub const START_ZONE: &str = "Z_LANSDOWNE";

/// Zones without a LOD shell that are part of a world segment, in place. Z_MUSEUM_INT holds the Air and Space
/// Museum's glazed wings and interior; Z_MUSEUMS has only the stone blocks around them.
const PART_OF: [(&str, &str); 1] = [("Z_MUSEUM_INT", "Z_MUSEUMS")];

fn part_of(zone: &str) -> Option<&'static str> {
    PART_OF.iter().find(|(z, _)| *z == zone).map(|(_, p)| *p)
}

/// `x` rounded to `digits` decimals, as Python's `round`.
pub fn round(x: f64, digits: usize) -> f64 {
    format!("{x:.digits$}").parse().unwrap_or(x)
}

/// The game's DATA folder (the one holding ZONES and PAK) under any of the usual starting points.
pub fn find_data_dir(game: &Path) -> Option<PathBuf> {
    ["", "DATA", "USRDIR/DATA", "PS3_GAME/USRDIR/DATA"]
        .iter()
        .map(|sub| game.join(sub))
        .find(|d| d.join("ZONES").is_dir() && d.join("PAK").is_dir())
}

/// The open world: the segments (zones with a distant LOD shell), then the zones that are part of one.
fn world_zones(data_dir: &Path) -> Result<Vec<String>, String> {
    let zones = data_dir.join("ZONES");
    let mut segments: Vec<String> = std::fs::read_dir(&zones)
        .map_err(|e| format!("{}: {e}", zones.display()))?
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
    /// Zones to convert (default: every world segment).
    pub zones: Option<Vec<String>>,
    /// Debug: solid pink materials for shaders without a recipe.
    pub pink_unmatched: bool,
}

/// Data shared by every zone's conversion.
struct Shared {
    data_dir: PathBuf,
    out: PathBuf,
    global_tex: Textures,
    missions: Vec<u8>,
    state: HashMap<rules::Var, bool>,
    pink: bool,
}

/// Write `<out>/<zone>/<zone>.glb`, `<zone>_LOD.glb` (when the zone has one), `<zone>.col` and `textures/`. Returns
/// the world.json entry. `parent`: the world.json entry of the segment this zone belongs to (see PART_OF); the zone
/// then shares its origin and LOD switching.
fn export_zone(s: &Shared, zone: &str, parent: Option<&Value>) -> Result<Value, String> {
    let zones = s.data_dir.join("ZONES");
    let zdir = s.out.join(zone);
    let _ = std::fs::remove_dir_all(&zdir);
    let tex_dir = zdir.join("textures");
    std::fs::create_dir_all(&tex_dir).map_err(|e| format!("{}: {e}", tex_dir.display()))?;
    let pak = zones.join(format!("{zone}.PAK.PS3"));
    let files = pak_files(&pak);
    if !files.contains_key(&qbkey(".scn")) {
        return Err(format!("{zone}: no scene in {}", pak.display()));
    }
    let vram = pak_files(&zones.join(format!("{zone}_VRAM.PAK.PS3")));
    let nodes = match files.get(&qbkey(".nqb")).filter(|d| !d.is_empty()) {
        Some(nqb) => match qb::Qb::parse(nqb)?
            .globals
            .remove(&qbkey(&format!("{zone}_nodearray")))
        {
            Some(qb::Value::Array(a)) => a,
            _ => vec![],
        },
        None => vec![],
    };
    let mut entry = Map::new();
    entry.insert("spawn".into(), json!(rules::spawn_point(&nodes)));
    entry.insert("glb".into(), json!(format!("{zone}/{zone}.glb")));
    entry.insert("occluders".into(), json!(rules::occluders(&nodes)));

    let mut scene = SceneExport::new(&files, &vram, &s.global_tex, &tex_dir, s.pink)?;
    let scn = &files[&qbkey(".scn")];
    let mut removed = rules::breakables(&files, zone);
    removed.extend(rules::ambient_objects(zone));
    removed.extend(rules::chalk_objects(
        &scene::materials(scn)?,
        &scene::objects(scn),
    ));
    removed.extend(rules::trains());
    let center = parent.map(|p| serde_json::from_value::<[f64; 3]>(p["center"].clone()).unwrap());
    let (stats, center, lo, hi) = scene.export(
        &s.out.join(format!("{zone}/{zone}.glb")),
        false,
        center,
        &rules::node_instances(&nodes, &s.missions, &s.state, &removed),
        &rules::gated_objects(&nodes, &s.missions, &s.state),
        &removed,
        &rules::level_objects(&nodes),
    )?;
    drop(scene);
    let tris = havok::world_collision(files.get(&qbkey(".hkc")).map(Vec::as_slice).unwrap_or(&[]));
    if !tris.is_empty() {
        let col = format!("{zone}/{zone}.col");
        // little-endian f32, 9 per triangle, world space
        std::fs::write(s.out.join(&col), gltf::f32_bytes(tris))
            .map_err(|e| format!("{col}: {e}"))?;
        entry.insert("collision".into(), json!(col));
    }
    if let Some(parent) = parent {
        entry.insert("lod_parent".into(), json!(part_of(zone).unwrap()));
        entry.insert("center".into(), json!(center));
        entry.insert("radius".into(), parent["radius"].clone());
        entry.insert("stats".into(), json!(stats));
        return Ok(Value::Object(entry));
    }
    // horizontal half-diagonal of the full-detail bounds: the app keeps full detail within this distance (+ margin)
    entry.insert("center".into(), json!(center));
    let diag = ((hi[0] - lo[0]).powi(2) + (hi[2] - lo[2]).powi(2)).sqrt();
    entry.insert("radius".into(), json!(round(diag / 2.0, 1)));
    let lod = pak_files(&zones.join(format!("{zone}_LOD.PAK.PS3")));
    if lod.contains_key(&qbkey(".scn")) {
        let lod_glb = format!("{zone}/{zone}_LOD.glb");
        let lod_vram = pak_files(&zones.join(format!("{zone}_LOD_VRAM.PAK.PS3")));
        SceneExport::new(&lod, &lod_vram, &s.global_tex, &tex_dir, s.pink)?.export(
            &s.out.join(&lod_glb),
            true,
            Some(center),
            &[],
            &HashMap::new(),
            &Default::default(),
            &Default::default(),
        )?;
        entry.insert("lod_glb".into(), json!(lod_glb));
    }
    entry.insert("stats".into(), json!(stats));
    Ok(Value::Object(entry))
}

/// Converts the zones into `opts.out` and writes `world.json`. `progress(done, total, line)` reports each finished
/// zone (from worker threads).
pub fn convert(
    opts: &Options,
    progress: &(dyn Fn(usize, usize, &str) + Sync),
) -> Result<(), String> {
    let data_dir = find_data_dir(&opts.game).ok_or_else(|| {
        format!(
            "no THPG DATA folder (with ZONES and PAK) found under {}",
            opts.game.display()
        )
    })?;
    let start = Instant::now();
    std::fs::create_dir_all(&opts.out).map_err(|e| format!("{}: {e}", opts.out.display()))?;
    let mut zones = match &opts.zones {
        Some(z) => z.iter().map(|z| z.to_uppercase()).collect(),
        None => world_zones(&data_dir)?,
    };
    // a zone that is part of a segment needs that segment converted first
    let parents: Vec<String> = zones
        .iter()
        .filter_map(|z| part_of(z))
        .filter(|p| !zones.iter().any(|z| z == p))
        .map(String::from)
        .collect();
    zones.extend(parents);
    let (segments, parts): (Vec<String>, Vec<String>) =
        zones.into_iter().partition(|z| part_of(z).is_none());
    let total = segments.len() + parts.len();
    let shared = Shared {
        global_tex: export::global_textures(&data_dir),
        missions: rules::mission_scripts(&data_dir),
        state: rules::world_state(&data_dir)?,
        data_dir,
        out: opts.out.clone(),
        pink: opts.pink_unmatched,
    };
    let done = std::sync::atomic::AtomicUsize::new(0);
    let run = |zone: &String, parent: Option<&Value>| -> Result<Value, String> {
        let t = Instant::now();
        let entry = export_zone(&shared, zone, parent)?;
        let stats: Vec<String> = entry["stats"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| format!("{v} {}", k.replace('_', " ")))
            .collect();
        let n = done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        progress(
            n,
            total,
            &format!(
                "{zone}: {} ({:.0} s)",
                stats.join(", "),
                t.elapsed().as_secs_f64()
            ),
        );
        Ok(entry)
    };
    let mut entries: Map<String, Value> = Map::new();
    let results: Vec<Result<Value, String>> = segments.par_iter().map(|z| run(z, None)).collect();
    for (z, r) in segments.iter().zip(results) {
        entries.insert(z.clone(), r?);
    }
    for z in &parts {
        let parent = entries.get(part_of(z).unwrap()).cloned();
        let entry = run(z, parent.as_ref())?;
        entries.insert(z.clone(), entry);
    }
    let start_zone = if entries.contains_key(START_ZONE) {
        START_ZONE.to_string()
    } else {
        entries.keys().next().cloned().unwrap_or_default()
    };
    let world = json!({"format": "thpg-world/2", "units": "metres", "up": "+Y", "start_zone": start_zone,
                       "zones": entries});
    let path = opts.out.join("world.json");
    std::fs::write(&path, serde_json::to_string_pretty(&world).unwrap())
        .map_err(|e| format!("{}: {e}", path.display()))?;
    progress(
        total,
        total,
        &format!(
            "Done in {:.0} s -> {}",
            start.elapsed().as_secs_f64(),
            opts.out.display()
        ),
    );
    Ok(())
}

/// `thpg_fpv --convert [--game <folder>] [--zones <zone>...] [--out <folder>] [--pink-unmatched]`.
pub fn cli(args: &[String]) -> i32 {
    let mut game = None;
    let mut zones: Option<Vec<String>> = None;
    let mut out = None;
    let mut pink = false;
    let mut it = args.iter().peekable();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--game" => game = it.next().map(PathBuf::from),
            "--out" => out = it.next().map(PathBuf::from),
            "--pink-unmatched" => pink = true,
            "--zones" => {
                let mut z = Vec::new();
                while let Some(n) = it.next_if(|n| !n.starts_with("--")) {
                    z.push(n.clone());
                }
                zones = Some(z);
            }
            _ => {
                eprintln!("unknown argument {a}");
                return 2;
            }
        }
    }
    let game = game.or_else(|| {
        std::fs::read_to_string(crate::paths::game_path_file())
            .ok()
            .map(|s| PathBuf::from(s.trim()))
    });
    let Some(game) = game else {
        eprintln!("point --game at your THPG game folder (needed once)");
        return 2;
    };
    let Some(data_dir) = find_data_dir(&game) else {
        eprintln!(
            "no THPG DATA folder (with ZONES and PAK) found under {}",
            game.display()
        );
        return 2;
    };
    crate::setup::remember_game(&game);
    println!("Game data: {}", data_dir.display());
    let progress = |_: usize, _: usize, line: &str| println!("{line}");
    let result = match (out, zones) {
        (None, None) => crate::setup::convert_map(&game, pink, &progress),
        (out, zones) => {
            let out = out.unwrap_or_else(crate::paths::assets);
            // a partial map isn't a set-up one
            let _ = std::fs::remove_file(out.join("VERSION"));
            let opts = Options {
                game,
                out,
                zones,
                pink_unmatched: pink,
            };
            convert(&opts, &progress)
        }
    };
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("{e}");
            1
        }
    }
}
