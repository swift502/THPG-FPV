//! Which zones draw, and how, depends on the zone the camera is in.
//!
//! The world is cut into [`CELL`]-sized cells, each belonging to one world segment: `zone_cells.bin` (default in
//! `data/`, see `paths`), hand-edited. Points outside the grid belong to the nearest edge cell, so the camera is
//! always in a segment. Without a grid every zone draws in full detail.
//!
//! `zone_display.json` (also in `data/`) says, for each segment the camera is in, how every segment draws: off, its
//! LOD shell, full detail or both. Segments missing from it draw only themselves, in full detail. Zones that are part
//! of a segment (`lod_parent`) go with it. Off disables collision except at a nearby portal's destination.
//!
//! Detail changes in other visible segments are spread over successive frames.
//! Zone mode (`inspect::zones`, dev builds) edits the table and the grid.

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::{
    paths,
    world::{WorldManifest, ZoneMesh, ZoneName, portals::Portals},
};

pub fn plugin(app: &mut App) {
    let segments = Segments::new(app.world().resource::<WorldManifest>());
    app.insert_resource(ZoneCollision(vec![true; segments.names.len()]))
        .insert_resource(CellGrid(Grid::load(&segments)))
        .insert_resource(segments)
        .insert_resource(ZoneDisplay::load())
        .init_resource::<CurrentZone>()
        .add_systems(
            PostUpdate,
            (locate, apply)
                .chain()
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
}

/// Cell size, metres.
pub const CELL: f32 = 32.0;
/// The grid, in `data/`.
const GRID_FILE: &str = "zone_cells.bin";
/// Then the cell size (f32), the segment names (u32 count, each u32 length and bytes), the first cell (3 i32), the
/// size (3 u32) and the cells, x fastest, then z, then y, as runs (u32 length, u8 index into the names).
const GRID_MAGIC: &[u8; 8] = b"THPGCEL2";
/// In a grid cell: no segment.
const NONE: u8 = u8::MAX;

/// The world segments (zones with their own LOD shell), sorted by name, and the segment of every zone.
#[derive(Resource)]
pub struct Segments {
    pub names: Vec<String>,
    of_zone: HashMap<String, usize>,
}

impl Segments {
    fn new(manifest: &WorldManifest) -> Self {
        let mut names: Vec<String> = manifest
            .zones
            .iter()
            .filter(|(_, z)| z.lod_parent.is_none())
            .map(|(n, _)| n.clone())
            .collect();
        names.sort();
        let of_zone = manifest
            .zones
            .iter()
            .filter_map(|(n, z)| {
                let segment = z.lod_parent.as_deref().unwrap_or(n);
                Some((n.clone(), names.iter().position(|s| s == segment)?))
            })
            .collect();
        Self { names, of_zone }
    }

    /// The segment a zone is (part of).
    pub fn of(&self, zone: &str) -> Option<usize> {
        self.of_zone.get(zone).copied()
    }
}

/// How a segment draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoneMode {
    Off,
    Lod,
    Full,
    /// Full detail and the LOD shell together.
    Both,
}

impl ZoneMode {
    fn full(self) -> bool {
        matches!(self, ZoneMode::Full | ZoneMode::Both)
    }

    fn lod(self) -> bool {
        matches!(self, ZoneMode::Lod | ZoneMode::Both)
    }
}

/// `zone_display.json`: segment the camera is in -> segment -> how it draws.
#[derive(Resource, Serialize, Deserialize)]
pub struct ZoneDisplay(BTreeMap<String, BTreeMap<String, ZoneMode>>);

impl ZoneDisplay {
    const FILE: &str = "zone_display.json";

    fn load() -> Self {
        paths::read_json(Self::FILE, include_bytes!("../../data/zone_display.json"))
    }

    /// How `zone` draws with the camera in `here`: as listed, else only `here`, in full detail.
    pub fn mode(&self, here: &str, zone: &str) -> ZoneMode {
        match self.0.get(here).and_then(|row| row.get(zone)) {
            Some(mode) => *mode,
            None if here == zone => ZoneMode::Full,
            None => ZoneMode::Off,
        }
    }

    /// Sets one entry, writing out `here`'s whole row, and saves the table.
    #[cfg(feature = "dev")]
    pub fn set(&mut self, segments: &Segments, here: &str, zone: &str, mode: ZoneMode) {
        let row: BTreeMap<String, ZoneMode> = segments
            .names
            .iter()
            .map(|n| (n.clone(), if n == zone { mode } else { self.mode(here, n) }))
            .collect();
        self.0.insert(here.to_owned(), row);
        if let Err(e) = paths::write_json(Self::FILE, self) {
            error!("saving {}: {e}", Self::FILE);
        }
    }
}

/// The segment the camera is in (None until the grid is ready).
#[derive(Resource, Default, PartialEq)]
pub struct CurrentZone(pub Option<usize>);

/// Per segment: whether it collides, including nearby portals' destinations. Read by `drone.rs`.
#[derive(Resource, PartialEq)]
pub struct ZoneCollision(pub Vec<bool>);

/// Every cell's segment, over a box of cells.
struct Grid {
    /// The first cell, in cells.
    min: IVec3,
    dims: UVec3,
    cells: Vec<u8>,
}

impl Grid {
    fn max(&self) -> IVec3 {
        self.min + self.dims.as_ivec3() - 1
    }

    /// The segment of `cell`, or of the nearest edge cell outside the grid.
    fn get(&self, cell: IVec3) -> u8 {
        let c = (cell.clamp(self.min, self.max()) - self.min).as_uvec3();
        self.cells[((c.y * self.dims.z + c.z) * self.dims.x + c.x) as usize]
    }

    /// The segment of the cell holding `p`.
    fn at(&self, p: Vec3) -> Option<usize> {
        let s = self.get(cell_of(p));
        (s != NONE).then_some(s as usize)
    }

    /// Gives `cell` to segment `s`, growing the grid to hold it; the new cells keep the segment they had.
    #[cfg(feature = "dev")]
    fn set(&mut self, cell: IVec3, s: u8) {
        let (min, max) = (self.min.min(cell), self.max().max(cell));
        if (min, max) != (self.min, self.max()) {
            let mut cells = Vec::new();
            for y in min.y..=max.y {
                for z in min.z..=max.z {
                    for x in min.x..=max.x {
                        cells.push(self.get(IVec3::new(x, y, z)));
                    }
                }
            }
            *self = Grid {
                min,
                dims: (max - min + 1).as_uvec3(),
                cells,
            };
        }
        let c = (cell - self.min).as_uvec3();
        self.cells[((c.y * self.dims.z + c.z) * self.dims.x + c.x) as usize] = s;
    }

    /// `zone_cells.bin`; its segments are matched to ours by name.
    fn load(segments: &Segments) -> Option<Grid> {
        let bytes = paths::read_data(GRID_FILE, include_bytes!("../../data/zone_cells.bin"));
        let grid = Self::parse(&bytes, segments);
        if grid.is_none() {
            error!("{GRID_FILE}: not a zone cell grid for this cell size");
        }
        grid
    }

    fn parse(bytes: &[u8], segments: &Segments) -> Option<Grid> {
        fn take<const N: usize>(r: &mut &[u8]) -> Option<[u8; N]> {
            let (v, rest) = r.split_first_chunk::<N>()?;
            *r = rest;
            Some(*v)
        }
        fn u32_(r: &mut &[u8]) -> Option<u32> {
            take(r).map(u32::from_le_bytes)
        }
        let mut r = bytes.strip_prefix(GRID_MAGIC)?;
        if f32::from_le_bytes(take(&mut r)?) != CELL {
            return None;
        }
        let mut names = Vec::new();
        for _ in 0..u32_(&mut r)? {
            let len = u32_(&mut r)? as usize;
            let (name, rest) = r.split_at_checked(len)?;
            r = rest;
            let s = segments.names.iter().position(|n| n.as_bytes() == name);
            names.push(s.map_or(NONE, |s| s as u8));
        }
        let min = IVec3::new(
            u32_(&mut r)? as i32,
            u32_(&mut r)? as i32,
            u32_(&mut r)? as i32,
        );
        let dims = UVec3::new(u32_(&mut r)?, u32_(&mut r)?, u32_(&mut r)?);
        let len = dims.x as usize * dims.y as usize * dims.z as usize;
        let mut cells = Vec::with_capacity(len);
        while cells.len() < len {
            let n = u32_(&mut r)? as usize;
            let [s] = take(&mut r)?;
            cells.extend(std::iter::repeat_n(
                names.get(s as usize).copied().unwrap_or(NONE),
                n,
            ));
        }
        (len > 0 && cells.len() == len).then_some(Grid { min, dims, cells })
    }

    #[cfg(feature = "dev")]
    fn save(&self, segments: &Segments) {
        let mut out = GRID_MAGIC.to_vec();
        out.extend(CELL.to_le_bytes());
        out.extend((segments.names.len() as u32).to_le_bytes());
        for name in &segments.names {
            out.extend((name.len() as u32).to_le_bytes());
            out.extend(name.as_bytes());
        }
        for v in self.min.to_array() {
            out.extend(v.to_le_bytes());
        }
        for v in self.dims.to_array() {
            out.extend(v.to_le_bytes());
        }
        for run in self.cells.chunk_by(|a, b| a == b) {
            out.extend((run.len() as u32).to_le_bytes());
            out.push(run[0]);
        }
        if let Err(e) = paths::write_data(GRID_FILE, out) {
            error!("saving {GRID_FILE}: {e}");
        }
    }
}

pub fn cell_of(p: Vec3) -> IVec3 {
    (p / CELL).floor().as_ivec3()
}

#[derive(Resource)]
pub struct CellGrid(Option<Grid>);

impl CellGrid {
    /// The segment at `p`.
    pub fn at(&self, p: Vec3) -> Option<usize> {
        self.0.as_ref()?.at(p)
    }

    /// Gives `cell` to a segment and saves the grid, starting one if there is none.
    #[cfg(feature = "dev")]
    pub fn set(&mut self, cell: IVec3, segment: usize, segments: &Segments) {
        let grid = self.0.get_or_insert_with(|| Grid {
            min: cell,
            dims: UVec3::ONE,
            cells: vec![NONE],
        });
        grid.set(cell, segment as u8);
        grid.save(segments);
    }
}

/// Finds the camera's segment.
pub fn locate(
    cells: Res<CellGrid>,
    camera: Single<&Transform, With<Camera3d>>,
    mut current: ResMut<CurrentZone>,
) {
    current.set_if_neq(CurrentZone(cells.at(camera.translation)));
}

/// Shows each zone's full-detail scene or LOD shell (or neither) as the table says for the camera's segment.
#[allow(clippy::too_many_arguments)]
pub fn apply(
    current: Res<CurrentZone>,
    portals: Res<Portals>,
    camera: Single<&Transform, With<Camera3d>>,
    display: Res<ZoneDisplay>,
    segments: Res<Segments>,
    mut collision: ResMut<ZoneCollision>,
    mut shown: Local<Vec<ZoneMode>>,
    mut roots: Query<(&ZoneMesh, &ZoneName, &mut Visibility), With<WorldAssetRoot>>,
) {
    let mode = |s: usize| match current.0 {
        Some(here) => display.mode(&segments.names[here], &segments.names[s]),
        None => ZoneMode::Full,
    };
    // A segment's whole hierarchy swaps at once, so a cell boundary could put nine swaps on one frame
    let instant = display.is_changed() || shown.len() != segments.names.len();
    shown.resize(segments.names.len(), ZoneMode::Off);
    step_detail(&mut shown, current.0, current.is_changed(), instant, mode);
    for (zone, name, mut visibility) in &mut roots {
        let Some(segment) = segments.of(&name.0) else {
            continue;
        };
        let shown = if zone.lod {
            shown[segment].lod()
        } else {
            shown[segment].full()
        };
        visibility.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    // libfpv can cross between frames, so the far side is solid before the camera swaps zones
    let mut solid: Vec<_> = (0..segments.names.len())
        .map(|s| mode(s) != ZoneMode::Off)
        .collect();
    for (entry, exit, size) in portals.directions() {
        if camera.translation.distance_squared(entry.position.into()) < (size + 5.0).powi(2)
            && let Some(s) = segments.of(&exit.zone)
        {
            solid[s] = true;
        }
    }
    collision.set_if_neq(ZoneCollision(solid));
}

/// Brings `shown` to `mode`: the camera's segment, visibility and edits (`instant`) at once, the detail of distant
/// segments one per frame, starting the frame after the camera `crossed` into another.
fn step_detail(
    shown: &mut [ZoneMode],
    here: Option<usize>,
    crossed: bool,
    instant: bool,
    mode: impl Fn(usize) -> ZoneMode,
) {
    let mut busy = crossed;
    for (s, old) in shown.iter_mut().enumerate() {
        let next = mode(s);
        if *old == next {
            continue;
        }
        if !instant && Some(s) != here && *old != ZoneMode::Off && next != ZoneMode::Off {
            if busy {
                continue;
            }
            busy = true;
        }
        *old = next;
    }
}

#[cfg(test)]
mod tests {
    use super::{ZoneMode::*, step_detail};

    #[test]
    fn local_and_hidden_zones_switch_immediately_and_distant_detail_follows_the_latest_row() {
        let mut shown = [Full, Lod, Full, Off, Lod];
        let row = [Lod, Full, Off, Both, Full];
        step_detail(&mut shown, Some(1), true, false, |i| row[i]);
        assert_eq!(shown, [Full, Full, Off, Both, Lod]);
        step_detail(&mut shown, Some(1), false, false, |i| row[i]);
        assert_eq!(shown, [Lod, Full, Off, Both, Lod]);
        let back = [Full, Lod, Full, Off, Lod];
        step_detail(&mut shown, Some(0), true, false, |i| back[i]);
        assert_eq!(shown, [Full, Full, Full, Off, Lod]);
        step_detail(&mut shown, Some(0), false, false, |i| back[i]);
        assert_eq!(shown, back);
        step_detail(&mut shown, Some(0), false, true, |i| row[i]);
        assert_eq!(shown, row);
    }
}
