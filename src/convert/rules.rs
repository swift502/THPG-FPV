//! Which objects exist: script bodies (LZSS), the default world state, mission sets, breakables and node-array
//! placements. See AGENTS.md "Which objects exist".

use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use memchr::memmem;

use super::{
    io_error,
    pak::{be32, le32, pak_files, qbkey},
    qb::{Qb, Struct, Value},
    round, scene,
};

/// A creation variable (`CreatedFromVariable`): a script / progress variable checksum.
pub type Var = u32;

/// A node's placement of a master object (a prop modelled around its own origin).
pub struct Instance {
    pub master: u32,
    pub pos: [f64; 3],
    /// glTF quaternion (x, y, z, w).
    pub rotation: [f64; 4],
    pub scale: [f64; 3],
    /// The creation variable, when not created at level start.
    pub var: Option<Var>,
    /// The placing node's name.
    pub node: Option<u32>,
}

/// Which of a zone's scene objects are exported (see `SceneExport::export`).
pub struct ZoneObjects {
    /// Node-array placements of hidden master objects.
    pub instances: Vec<Instance>,
    /// Object owner -> (creation variable, node count of that variable) of objects created not at level start but by
    /// a script variable (unlocked areas, game progress), see `gated_objects`.
    pub gated: HashMap<u32, (Var, usize)>,
    /// Owners left out: breakables, ambient objects, chalk markers, trains, `removed_by_hand`.
    pub removed: HashSet<u32>,
    /// LevelObject owners: modelled around their own origin and placed only through `instances`, even when created
    /// at level start.
    pub level_objects: HashSet<u32>,
    /// Faces removed by hand, see `removed_faces`.
    pub faces: &'static [Faces],
}

impl ZoneObjects {
    pub fn new(
        zone: &str,
        files: &HashMap<u32, Vec<u8>>,
        nodes: &[Value],
        world: &WorldState,
    ) -> Result<Self, String> {
        let scn = &files[&qbkey(".scn")];
        let mut removed = breakables(files, zone);
        removed.extend(ambient_objects(zone));
        removed.extend(chalk_objects(&scene::materials(scn)?, &scene::objects(scn)));
        removed.extend(trains());
        Ok(Self {
            instances: node_instances(nodes, world, &removed, opened_by_hand(zone)),
            gated: gated_objects(nodes, world),
            level_objects: level_objects(nodes),
            removed,
            faces: removed_faces(zone),
        })
    }
}

/// The zone's node array (`<zone>_nodearray` in its .nqb), empty when it has none.
pub fn node_array(files: &HashMap<u32, Vec<u8>>, zone: &str) -> Result<Vec<Value>, String> {
    let Some(nqb) = files.get(&qbkey(".nqb")).filter(|d| !d.is_empty()) else {
        return Ok(vec![]);
    };
    match Qb::parse(nqb)?
        .globals
        .remove(&qbkey(&format!("{zone}_nodearray")))
    {
        Some(Value::Array(a)) => Ok(a),
        _ => Ok(vec![]),
    }
}

fn cfv() -> u32 {
    qbkey("CreatedFromVariable")
}

/// Every match of `pat` followed by `n` more bytes, scanning left to right without overlaps (like `re.finditer`
/// on `pat(.{n})`): (match start, the `n` bytes).
fn find_all<'a>(hay: &'a [u8], pat: &[u8], n: usize) -> Vec<(usize, &'a [u8])> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= hay.len() {
        let Some(i) = memmem::find(&hay[pos..], pat) else {
            break;
        };
        let j = pos + i;
        if j + pat.len() + n > hay.len() {
            break;
        }
        out.push((j, &hay[j + pat.len()..j + pat.len() + n]));
        pos = j + pat.len() + n;
    }
    out
}

/// Decompress a script body (LZSS: 4 KiB window starting at 4078, flag byte per 8 items, LSB first). None when the
/// data runs out mid-item.
fn lzss(src: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut ring = [0u8; 4096];
    let (mut r, mut out, mut i, mut flags) = (4078usize, Vec::with_capacity(size), 0usize, 0u32);
    while out.len() < size && i < src.len() {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = src[i] as u32 | 0xFF00;
            i += 1;
        }
        if flags & 1 != 0 {
            if let Some(&c) = src.get(i) {
                out.push(c);
                ring[r] = c;
                r = (r + 1) & 4095;
            }
            i += 1;
        } else {
            let (a, b) = (*src.get(i)? as usize, *src.get(i + 1)? as usize);
            let (off, n) = (a | (b & 0xF0) << 4, (b & 0x0F) + 3);
            let run: Vec<u8> = (0..n).map(|k| ring[(off + k) & 4095]).collect();
            i += 2;
            for c in run {
                out.push(c);
                ring[r] = c;
                r = (r + 1) & 4095;
            }
        }
    }
    Some(out)
}

/// Script items (type 0x00200700) of a QB file, or of QB.PAB's concatenation, by name: decompressed bodies. The
/// first item of a name wins.
fn qb_scripts(qb: &[u8]) -> HashMap<u32, Vec<u8>> {
    let mut out = HashMap::new();
    let mut i = 0;
    loop {
        let Some(k) = memmem::find(&qb[i..], b"\x00\x20\x07\x00") else {
            return out;
        };
        i += k;
        if i + 32 > qb.len() {
            return out;
        }
        let name = be32(qb, i + 4);
        let (usize_, csize) = (be32(qb, i + 24) as usize, be32(qb, i + 28) as usize);
        if 0 < csize
            && csize <= usize_
            && usize_ < 1 << 20
            && i + 32 + csize <= qb.len()
            && !out.contains_key(&name)
        {
            let body = &qb[i + 32..i + 32 + csize];
            let data = if csize < usize_ {
                lzss(body, usize_)
            } else {
                Some(body.to_vec())
            };
            if let Some(data) = data {
                out.insert(name, data);
            }
        }
        i += 4;
    }
}

/// The global script setting every world-state variable to its initial value: `{ var = 0|1 }` structs in a row.
const WORLD_STATE_SCRIPT: u32 = 0x4C763C30;
/// `area_unlock_*` structs (QB.PAB) list per locked area the variables of its unlocked state (open gate, ramps, the
/// tunnel boat) and of its locked state (closed gate and doors).
const UNLOCKED_VARS: u32 = 0x798AF645;
const LOCKED_VARS: u32 = 0xED79286A;

/// The game-wide state deciding which creation variables' objects exist.
pub struct WorldState {
    /// Creation variable -> created?, of the world as at game start, but with every area unlocked.
    state: HashMap<Var, bool>,
    /// The scripts and node arrays of all missions (MISSIONS/*.PAK.PS3), concatenated.
    missions: Vec<u8>,
}

impl WorldState {
    pub fn load(data_dir: &Path) -> Result<Self, String> {
        Ok(Self {
            state: initial_state(data_dir)?,
            missions: mission_scripts(data_dir),
        })
    }

    /// Whether a creation variable is set by a mission: its objects are that mission's set (a competition stage),
    /// not part of the world.
    fn mission_variable(&self, var: Var) -> bool {
        memmem::find(&self.missions, &var.to_be_bytes()).is_some()
            || memmem::find(&self.missions, &var.to_le_bytes()).is_some()
    }

    /// Whether objects of a creation variable are exported: created at start (unknown variables: yes), and for one a
    /// mission sets, only when the world starts with it on (the before state of a mission's change: horror movie
    /// poster, scaffolding before the mod); off ones are mission sets and after states.
    fn in_default_world(&self, var: Var) -> bool {
        if self.mission_variable(var) {
            return self.state.get(&var) == Some(&true);
        }
        *self.state.get(&var).unwrap_or(&true)
    }
}

fn mission_scripts(data_dir: &Path) -> Vec<u8> {
    let mdir = data_dir.join("MISSIONS");
    let mut names: Vec<String> = std::fs::read_dir(&mdir)
        .map(|d| {
            d.filter_map(|e| e.ok()?.file_name().into_string().ok())
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut out = Vec::new();
    for name in names
        .iter()
        .filter(|n| n.to_uppercase().ends_with(".PAK.PS3"))
    {
        let files = pak_files(&mdir.join(name));
        for k in [qbkey(".qb"), qbkey(".nqb")] {
            if let Some(f) = files.get(&k) {
                out.extend(f);
            }
        }
    }
    out
}

fn initial_state(data_dir: &Path) -> Result<HashMap<Var, bool>, String> {
    let path = data_dir.join("PAK").join("QB.PAB.PS3");
    let pab = std::fs::read(&path).map_err(io_error(&path))?;
    let scripts = qb_scripts(&pab);
    let script = scripts
        .get(&WORLD_STATE_SCRIPT)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let mut state = HashMap::new();
    // \x03\x16(.{4})\x17(.{4})\x04
    let mut pos = 0;
    while let Some(i) = memmem::find(&script[pos..], b"\x03\x16") {
        let j = pos + i;
        if j + 12 > script.len() {
            break;
        }
        if script[j + 6] == 0x17 && script[j + 11] == 0x04 {
            state.insert(le32(script, j + 2), le32(script, j + 7) as i32 != 0);
            pos = j + 12;
        } else {
            pos = j + 1;
        }
    }
    for (key, value) in [(UNLOCKED_VARS, true), (LOCKED_VARS, false)] {
        // struct item: 008c0000 key value-offset next-offset, then the checksum array: 00010d00 count [offset] items
        let mut pat = b"\x00\x8c\x00\x00".to_vec();
        pat.extend(key.to_be_bytes());
        for (start, _) in find_all(&pab, &pat, 0) {
            let i = start + pat.len() + 8;
            if pab.get(i..i + 4) == Some(b"\x00\x01\x0d\x00") {
                let n = be32(&pab, i + 4) as usize;
                let first = i + 8 + if n > 1 { 4 } else { 0 };
                if first + 4 * n <= pab.len() {
                    for k in 0..n {
                        state.insert(be32(&pab, first + 4 * k), value);
                    }
                }
            }
        }
    }
    Ok(state)
}

fn nodes_iter(nodes: &[Value]) -> impl Iterator<Item = &Struct> {
    nodes.iter().filter_map(|n| match n {
        Value::Struct(s) => Some(s),
        _ => None,
    })
}

/// Node name -> (creation variable, node count of that variable), of nodes created by a script variable
/// (`CreatedFromVariable`) rather than at level start. Left out: variables off in the default world
/// or set by a mission (`WorldState::in_default_world`), and bare trigger volumes: nodes with only a
/// `TriggerScript` and `CollisionMode` besides the placement, which are invisible walls closing locked areas.
fn gated_objects(nodes: &[Value], world: &WorldState) -> HashMap<u32, (Var, usize)> {
    let (cfv, name, ts) = (cfv(), qbkey("name"), qbkey("TriggerScript"));
    let trigger_keys: HashSet<u32> = [
        "name",
        "pos",
        "angles",
        "class",
        "CollisionMode",
        "CreatedFromVariable",
        "TriggerScript",
    ]
    .iter()
    .map(|k| qbkey(k))
    .collect();
    let mut count: HashMap<Var, usize> = HashMap::new();
    for n in nodes_iter(nodes) {
        if let Some(v) = n.key(cfv) {
            *count.entry(v).or_default() += 1;
        }
    }
    let mut out = HashMap::new();
    for n in nodes_iter(nodes) {
        let (Some(var), Some(nm)) = (n.key(cfv), n.key(name)) else {
            continue;
        };
        let trigger =
            n.has(ts) && n.flags.is_empty() && n.items.keys().all(|k| trigger_keys.contains(k));
        if !trigger && world.in_default_world(var) {
            out.insert(nm, (var, count[&var]));
        }
    }
    out
}

/// Objects removed by hand that no rule catches: the museum's timed grate, river foam masks, and level objects
/// reported in the app (report mode, "object") as unwanted. Scene object owners or node names.
fn removed_by_hand(zone: &str) -> &'static [u32] {
    match zone {
        "Z_MUSEUM_INT" => &[0xE9E2F7DE],
        "Z_WP_BRIDGE" => &[
            0xA53D3E43, // tunnel grate
            0x6D3A8510, 0xF433D4AA, // upper elevator doors
            0xF28BE347, 0x6B82B2FD, // lower elevator doors
        ],
        "Z_BW_BRIDGE" => &[0xB0ACA0EB, 0x4BDE3BFB],
        "Z_PB_BRIDGE" => &[
            0x6BCEA4B0, 0x2E449109, 0xB74DC0B3, 0x7D1E133D, 0x0A1923AB, 0x9AA63E3A, 0x86B973BC,
            0x30412AF8, // helipad helicopter: body, rotor
            0x83FAA5C2, 0x1AF3F478, // double doors
        ],
        "Z_SECRET" => &[0xB49432C3],                // subway fence
        "Z_MONUMENTS" => &[0xBAF36E9B, 0x23FA3F21], // 425: each panel depicts two doors
        "Z_FDR" => &[
            0xAE012DC6, 0x37087C7C, 0x400F4CEA, 0xDE6BD949, 0x0B719F8F,
            0x9278CE35, // two gates
        ],
        "Z_LANSDOWNE" => &[0xE63F3A87],
        "Z_HARBOR" => &[0x70539BF7],
        _ => &[],
    }
}

/// Triangles removed from an object otherwise kept: (scene object owner, material key, triangle indices), as a report
/// names them (`object`, `material`, `triangle`). Indices count in the exported primitive (the object's mesh with
/// that material), so they hold while the converter decodes that mesh the same way.
pub type Faces = (u32, u32, &'static [usize]);

/// Placed objects swung open by hand, so the drone can fly through: (placing node name, degrees added to its yaw,
/// counter-clockwise seen from above). Each door turns inward about its own hinge.
fn opened_by_hand(zone: &str) -> &'static [(u32, f64)] {
    match zone {
        "Z_LANSDOWNE" => &[
            // Skatepark gate, swung out of the park.
            (0x6050FC2E, -90.0),
            (0xF959AD94, 90.0),
            // Tunnel entrance.
            (0x6233F889, -90.0),
            (0x5A23E2EE, 90.0),
        ],
        "Z_MONUMENTS" => &[
            // Three pairs facing the plaza.
            (0x2E9F5D71, -90.0),
            (0xB7960CCB, 90.0),
            (0xC0913C5D, -90.0),
            (0x5EF5A9FE, 90.0),
            (0x29F29968, -90.0),
            (0xB0FBC8D2, 90.0),
            // Museum hall, opposite the Z_MUSEUMS doors.
            (0x283D4B54, -90.0),
            (0xB1341AEE, 90.0),
            (0xC6332A78, -90.0),
            (0x5857BFDB, 90.0),
            (0x2F508F4D, -90.0),
            (0xB659DEF7, 90.0),
            // Union Station.
            (0x35FB8757, 90.0),
            (0xACF2D6ED, -90.0),
            (0xDBF5E67B, 90.0),
            (0x459173D8, -90.0),
            (0x3296434E, 90.0),
            (0xAB9F12F4, -90.0),
        ],
        "Z_MUSEUMS" => &[
            (0x0A5E82AA, 90.0),
            (0x7D59B23C, -90.0),
            (0x943A1709, 90.0),
            (0xE33D279F, -90.0),
            (0x0D3346B3, 90.0),
            (0x7A347625, -90.0),
        ],
        "Z_BCITY" => &[
            // Cinema, street and upper entrances.
            (0x841155EF, -90.0),
            (0x14AE487E, 90.0),
            (0x63A978E8, -90.0),
            (0xFAA02952, 90.0),
            (0x8DA719C4, -90.0),
            (0x13C38C67, 90.0),
            (0x64C4BCF1, -90.0),
            (0xFDCDED4B, 90.0),
            (0xAAAEAE62, -90.0),
            (0x34CA3BC1, 90.0),
            (0xDDA99EF4, -90.0),
            (0x44A0CF4E, 90.0),
            // 72 and the rooftop stairwell.
            (0x64EA2172, 90.0),
            (0xFDE370C8, -90.0),
            (0x13ED11E4, 90.0),
            (0x8D898447, -90.0),
            (0x443B0034, 90.0),
        ],
        "Z_BELL" => &[(0xF60B743F, -90.0), (0x6F022585, 90.0)],
        "Z_SLUMS" => &[(0xA31871C1, 90.0), (0x2417BBD7, 90.0)],
        _ => &[],
    }
}

/// Triangles removed by hand, see `Faces`.
fn removed_faces(zone: &str) -> &'static [Faces] {
    match zone {
        // a lone wall panel standing in the harbour water
        "Z_LOVE" => &[(0x85894CDC, 0x79EEF53B, &[208, 209])],
        _ => &[],
    }
}

/// Breakable objects kept anyway: large windows (glass panes and their frames) the drone should not fly through.
fn unbroken(zone: &str) -> &'static [u32] {
    match zone {
        "Z_PB_BRIDGE" => &[0x467FCD7C, 0x0A7D0B98, 0x93745A22, 0x3178FDEA],
        "Z_WP_BRIDGE" => &[0x70BBA7B8, 0x07BC972E, 0xE9B2F602],
        "Z_MONUMENTS" => &[0x771AC94B, 0x72EDA86F],
        _ => &[],
    }
}

/// Moving trains and trams (level objects driven along the tracks by their TriggerScript); static here, so left out.
fn trains() -> HashSet<u32> {
    [
        "Z_bcity_train_01",
        "Z_bcity_train_02",
        "Z_Slums_train",
        "z_slums_train2",
        "Z_WP_Bridge_Train_01",
        "Z_WP_Bridge_Train_02",
        "Z_WP_Bridge_Train_03",
        "Z_WP_Bridge_Train_04",
    ]
    .iter()
    .map(|n| qbkey(n))
    .collect()
}

/// Career pickups and ambient animals, named `<zone>_<pattern % n>`: the floating cash icons (bill and shadow) and
/// the seagull flocks that scatter when skated through. Static here, so they're left out.
fn ambient_objects(zone: &str) -> HashSet<u32> {
    let patterns = [
        ("GetCash_", "_icon"),
        ("PH_Seagulls_Scatter", ""),
        ("PH_FDR_Seagulls_Scatter", ""),
        ("PH_FDR_Seagulls_Under", ""),
        ("PH_Seagull_Under_Single", ""),
    ];
    let mut out = HashSet::new();
    for (pre, post) in patterns {
        for n in 0..100 {
            out.insert(qbkey(&format!("{zone}_{pre}{n:02}{post}")));
        }
    }
    out
}

/// Textures only the game's chalk markers use: the arrows and lines on the ground showing goal lines (Chalk_Arrow_*,
/// Chalk_Manual_*, Chalk_Height_Start, ...), in every zone. Objects with a mesh drawn with one are left out.
const CHALK_TEXTURES: [u32; 2] = [0x35D23614, 0x248FFED4];

fn chalk_objects(
    mats: &HashMap<u32, scene::Material>,
    objects: &[scene::SceneObject],
) -> HashSet<u32> {
    objects
        .iter()
        .filter(|o| {
            o.meshes.iter().any(|r| {
                mats.get(&scene::mesh_material(r))
                    .is_some_and(|m| m.textures.iter().any(|t| CHALK_TEXTURES.contains(t)))
            })
        })
        .map(|o| o.owner)
        .collect()
}

/// Names of the zone's objects a script destroys (`Kill name = X`), directly or by passing the object as `name` to a
/// script that kills `<name>` (node TriggerScripts calling a shared break script): breakable glass, crates, boards.
/// Left out so the drone can fly through, except `unbroken`; plus `removed_by_hand`.
fn breakables(files: &HashMap<u32, Vec<u8>>, zone: &str) -> HashSet<u32> {
    let mut scripts: HashMap<u32, Vec<u8>> = HashMap::new();
    for key in [qbkey(".qb"), qbkey(".nqb")] {
        if let Some(f) = files.get(&key) {
            scripts.extend(qb_scripts(f));
        }
    }
    let mut out: HashSet<u32> = removed_by_hand(zone).iter().copied().collect();
    let mut killers = HashSet::new();
    let name = qbkey("name");
    let (name_le, name_be) = (name.to_le_bytes(), name.to_be_bytes());
    let mut kill_name = vec![0x16];
    kill_name.extend(qbkey("Kill").to_le_bytes());
    kill_name.push(0x16);
    kill_name.extend(name_le);
    kill_name.push(0x07);
    let mut kill_struct = kill_name[..5].to_vec();
    kill_struct.push(0x4a);
    for (&script, body) in &scripts {
        for (start, _) in find_all(body, &kill_name, 0) {
            let end = start + kill_name.len();
            let arg = &body[end..(end + 5).min(body.len())];
            if arg.first() == Some(&0x16) && arg.len() == 5 {
                out.insert(le32(arg, 1));
            } else if arg.starts_with(b"\x2d\x16") {
                killers.insert(script);
            }
        }
        // `Kill` with a packed struct argument (0x4a): ... 008d0000 name object, both big-endian
        for (start, _) in find_all(body, &kill_struct, 0) {
            let end = start + kill_struct.len();
            let region = &body[end..(end + 40).min(body.len())];
            out.extend(
                find_all(region, &name_be, 4)
                    .into_iter()
                    .map(|(_, t)| be32(t, 0)),
            );
        }
    }
    let mut call = vec![0x16];
    call.extend(name_le);
    call.extend([0x07, 0x16]);
    for body in scripts.values() {
        for (start, t) in find_all(body, &[0x16], 4) {
            if killers.contains(&le32(t, 0)) {
                let end = start + 5;
                let args = &body[end..(end + 60).min(body.len())];
                out.extend(
                    find_all(args, &call, 4)
                        .into_iter()
                        .map(|(_, t)| le32(t, 0)),
                );
                out.extend(
                    find_all(args, &name_be, 4)
                        .into_iter()
                        .map(|(_, t)| be32(t, 0)),
                );
            }
        }
    }
    for k in unbroken(zone) {
        out.remove(k);
    }
    out
}

/// Node `angles` (radians, x y z) as a glTF quaternion (x, y, z, w).
/// Local points rotate about X, then Z, then Y: R = Ry * Rz * Rx.
fn quaternion(angles: &[f64]) -> [f64; 4] {
    let q = |axis: usize, a: f64| {
        let s = (a / 2.0).sin();
        let mut v = [0.0; 4];
        v[axis] = s;
        v[3] = (a / 2.0).cos();
        v
    };
    let mul = |a: [f64; 4], b: [f64; 4]| {
        let [ax, ay, az, aw] = a;
        let [bx, by, bz, bw] = b;
        [
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
            aw * bw - ax * bx - ay * by - az * bz,
        ]
    };
    mul(mul(q(1, angles[1]), q(2, angles[2])), q(0, angles[0]))
}

/// Placements of master objects: levelgeometry nodes with a `mastername`, and LevelObject nodes (their scene object,
/// modelled around its own origin, is the master), created at level start or by a script variable that no mission
/// sets, and not in `removed`; `opened` turns some (see `opened_by_hand`).
fn node_instances(
    nodes: &[Value],
    world: &WorldState,
    removed: &HashSet<u32>,
    opened: &[(u32, f64)],
) -> Vec<Instance> {
    let (cfv, name, class, master) = (cfv(), qbkey("name"), qbkey("class"), qbkey("mastername"));
    let mut out = Vec::new();
    for n in nodes_iter(nodes) {
        if n.key(name).is_some_and(|k| removed.contains(&k)) {
            continue;
        }
        let level_object = n.key(class) == Some(qbkey("levelobject")) && n.has(name);
        let Some(m) = (if level_object {
            n.key(name)
        } else {
            n.key(master)
        }) else {
            continue;
        };
        if !n.flags.contains(&qbkey("CreatedAtStart")) && !n.has(cfv) {
            continue;
        }
        if let Some(v) = n.key(cfv)
            && !world.in_default_world(v)
        {
            continue;
        }
        let scale = match n.get(qbkey("scale")) {
            Some(Value::Float(s)) => [*s as f64; 3],
            Some(v) => v
                .floats()
                .and_then(|f| f.try_into().ok())
                .unwrap_or([1.0; 3]),
            None => [1.0; 3],
        };
        let pos = n
            .get(qbkey("pos"))
            .and_then(Value::floats)
            .unwrap_or(vec![0.0; 3]);
        let mut angles = n
            .get(qbkey("angles"))
            .and_then(Value::floats)
            .unwrap_or(vec![0.0; 3]);
        if let Some((_, degrees)) = opened.iter().find(|(o, _)| n.key(name) == Some(*o)) {
            angles[1] += degrees.to_radians();
        }
        out.push(Instance {
            master: m,
            pos: [pos[0], pos[1], pos[2]],
            rotation: quaternion(&angles),
            scale,
            var: n.key(cfv),
            node: n.key(name),
        });
    }
    out
}

/// Names of the LevelObject nodes.
fn level_objects(nodes: &[Value]) -> HashSet<u32> {
    let (name, class) = (qbkey("name"), qbkey("class"));
    nodes_iter(nodes)
        .filter(|n| n.key(class) == Some(qbkey("levelobject")))
        .filter_map(|n| n.key(name))
        .collect()
}

/// The zone's occluder quads, placed by the level designers to hide what is behind buildings: 4 world-space corners
/// each, the two bottom ones, then the two above them.
pub fn occluders(nodes: &[Value]) -> Vec<Vec<[f64; 3]>> {
    let (class, quad) = (qbkey("class"), qbkey("quad"));
    nodes_iter(nodes)
        .filter(|n| n.key(class) == Some(qbkey("Occluder")))
        .filter_map(|n| match n.get(quad) {
            Some(Value::Array(q)) if q.len() == 4 => Some(
                q.iter()
                    .map(|p| {
                        let f = p.floats().unwrap_or(vec![0.0; 3]);
                        [0, 1, 2].map(|i| round(f[i], 3))
                    })
                    .collect(),
            ),
            _ => None,
        })
        .collect()
}

/// Position of the zone's first restart node.
pub fn spawn_point(nodes: &[Value]) -> [f64; 3] {
    let (class, pos) = (qbkey("class"), qbkey("pos"));
    nodes_iter(nodes)
        .filter(|n| n.key(class) == Some(qbkey("restart")))
        .find_map(|n| n.get(pos).and_then(Value::floats))
        .map_or([0.0; 3], |p| [p[0], p[1], p[2]])
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use super::quaternion;

    #[test]
    fn fdr_billboard_faces_out_from_the_wall() {
        // 9bbfa4d5: local +X is the top of the ad, +Z is its front.
        // The rotation takes +X to +Y and +Z to +X.
        let q = quaternion(&[FRAC_PI_2, 0.0, FRAC_PI_2]);
        assert!(q.iter().all(|v| (v - 0.5).abs() < 1e-6));
    }
}
