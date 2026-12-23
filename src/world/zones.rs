//! Which zones draw, and how, depends on the zone the camera is in.
//!
//! The world is cut into [`CELL`]-sized cells, each belonging to one world segment: `zone_cells.bin` (default in
//! `data/`, see `paths`), hand-edited. Points outside the grid belong to the nearest edge cell, so the camera is
//! always in a segment. Without a grid every zone draws in full detail.
//!
//! `zone_display.json` (also in `data/`) says, for each segment the camera is in, how every segment draws: off, its
//! LOD shell, full detail or both. Segments missing from it draw only themselves, in full detail. Zones that are part of a
//! segment (`lod_parent`) go with it. Off disables collision except at a nearby portal’s destination.
//!
//! Detail changes in other visible segments are spread over successive frames.
//! Zone mode (dev builds; Z in free camera, the drone turns it off) shows the table's row for the segment the camera
//! is in: Up / Down pick a segment, Left / Right change how it draws, Enter gives the camera's cell to the picked
//! segment (growing the grid if the cell is outside it). Both save at once.

use std::collections::{BTreeMap, HashMap};

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::world::{WorldManifest, ZoneMesh, ZoneName};

pub fn plugin(app: &mut App) {
    let segments = Segments::new(app.world().resource::<WorldManifest>());
    let grid = Grid::load(&segments);
    app.insert_resource(ZoneCollision(vec![true; segments.names.len()]))
        .insert_resource(segments)
        .insert_resource(ZoneDisplay::load())
        .insert_resource(CellGrid(grid))
        .init_resource::<CurrentZone>()
        .add_systems(
            PostUpdate,
            (locate, apply)
                .chain()
                .before(bevy::camera::visibility::VisibilitySystems::VisibilityPropagate),
        );
    #[cfg(feature = "dev")]
    app.init_resource::<Panel>()
        .add_systems(Startup, spawn_panel)
        .add_systems(
            OnEnter(crate::fpv::drone::CamMode::Drone),
            |mut p: ResMut<Panel>| p.open = false,
        )
        .add_systems(
            PostUpdate,
            (
                edit.run_if(crate::ui::menu::controls_active)
                    .run_if(in_state(crate::fpv::drone::CamMode::Free)),
                show_panel,
            )
                .chain()
                .after(locate)
                .before(apply),
        );
}

/// Cell size, metres.
const CELL: f32 = 32.0;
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
    #[cfg(feature = "dev")]
    const ALL: [ZoneMode; 4] = [ZoneMode::Off, ZoneMode::Lod, ZoneMode::Full, ZoneMode::Both];

    #[cfg(feature = "dev")]
    fn label(self) -> &'static str {
        match self {
            ZoneMode::Off => "Off",
            ZoneMode::Lod => "LOD",
            ZoneMode::Full => "Full",
            ZoneMode::Both => "Both",
        }
    }
}

/// `zone_display.json`: segment the camera is in -> segment -> how it draws.
#[derive(Resource, Default)]
pub struct ZoneDisplay(BTreeMap<String, BTreeMap<String, ZoneMode>>);

impl ZoneDisplay {
    fn load() -> Self {
        let text = crate::paths::read_data(
            "zone_display.json",
            include_str!("../../data/zone_display.json"),
        );
        match serde_json::from_str(&text) {
            Ok(table) => Self(table),
            Err(e) => {
                error!("zone_display.json: {e}");
                Self::default()
            }
        }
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
    fn set(&mut self, segments: &Segments, here: &str, zone: &str, mode: ZoneMode) {
        let row: BTreeMap<String, ZoneMode> = segments
            .names
            .iter()
            .map(|n| (n.clone(), if n == zone { mode } else { self.mode(here, n) }))
            .collect();
        self.0.insert(here.to_owned(), row);
        let json = serde_json::to_string_pretty(&self.0).unwrap_or_default() + "\n";
        if let Err(e) = crate::paths::write_data("zone_display.json", &json) {
            error!("saving zone_display.json: {e}");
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
        let bytes =
            crate::paths::read_data_bytes(GRID_FILE, include_bytes!("../../data/zone_cells.bin"));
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
        if let Err(e) = crate::paths::write_data(GRID_FILE, out) {
            error!("saving {GRID_FILE}: {e}");
        }
    }
}

fn cell_of(p: Vec3) -> IVec3 {
    (p / CELL).floor().as_ivec3()
}

#[derive(Resource)]
struct CellGrid(Option<Grid>);

/// Look up the zone at the edited portal, which can be across a cell boundary from the camera.
#[cfg(feature = "dev")]
#[derive(bevy::ecs::system::SystemParam)]
pub(crate) struct ZoneLookup<'w> {
    grid: Res<'w, CellGrid>,
    segments: Res<'w, Segments>,
}

#[cfg(feature = "dev")]
impl ZoneLookup<'_> {
    pub fn at(&self, position: Vec3) -> Option<&str> {
        let index = self.grid.0.as_ref()?.at(position)?;
        Some(&self.segments.names[index])
    }
}

/// Finds the camera's segment.
fn locate(
    cells: Res<CellGrid>,
    camera: Single<&Transform, With<Camera3d>>,
    mut current: ResMut<CurrentZone>,
) {
    let zone = cells.0.as_ref().and_then(|g| g.at(camera.translation));
    current.set_if_neq(CurrentZone(zone));
}

/// Shows each zone's full-detail scene or LOD shell (or neither) as the table says for the camera's segment.
fn apply(
    current: Res<CurrentZone>,
    portals: Res<super::portals::Portals>,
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
    // Swap each segment's whole hierarchy together. A single cell boundary
    // can otherwise put nine full-detail/LOD swaps on the same frame.
    let instant = display.is_changed() || shown.len() != segments.names.len();
    shown.resize(segments.names.len(), ZoneMode::Off);
    step_detail(&mut shown, current.0, current.is_changed(), instant, mode);
    for (zone, name, mut visibility) in &mut roots {
        let Some(segment) = segments.of(&name.0) else {
            continue;
        };
        let shown = match shown[segment] {
            ZoneMode::Full => !zone.lod,
            ZoneMode::Lod => zone.lod,
            ZoneMode::Off => false,
            ZoneMode::Both => true,
        };
        visibility.set_if_neq(if shown {
            Visibility::Inherited
        } else {
            Visibility::Hidden
        });
    }
    // libfpv can cross between frames. Make the far side solid before the camera swaps zones.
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

/// Change the local zone, visibility and manual edits immediately. Distant zones
/// keep their previous detail until their turn, one per following frame.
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

// --- zone mode: the table's and the grid's editor

/// Z: zone mode, a panel showing (and editing) the current segment's row.
#[cfg(feature = "dev")]
#[derive(Resource, Default)]
struct Panel {
    open: bool,
    selected: usize,
}

/// The panel's parts.
#[cfg(feature = "dev")]
#[derive(Component)]
enum PanelPart {
    Root,
    Header,
    /// A segment's row.
    Row(usize),
    /// A segment's name.
    Name(usize),
    /// A segment's box for one mode, and its label.
    Cell(usize, ZoneMode),
    Label(usize, ZoneMode),
}

#[cfg(feature = "dev")]
const PANEL_TEXT: Color = Color::srgb(1.0, 1.0, 0.6);
#[cfg(feature = "dev")]
const PANEL_DIM: Color = Color::srgba(1.0, 1.0, 1.0, 0.25);

#[cfg(feature = "dev")]
impl ZoneMode {
    /// Its box's colour when it's the zone's mode.
    fn colour(self) -> Color {
        match self {
            ZoneMode::Off => Color::srgb(0.35, 0.35, 0.38),
            ZoneMode::Lod => Color::srgb(0.15, 0.4, 0.85),
            ZoneMode::Full => Color::srgb(0.15, 0.6, 0.25),
            ZoneMode::Both => Color::srgb(0.6, 0.3, 0.75),
        }
    }
}

/// A grid: a row per segment, its name and a box per mode, the zone's mode filled in.
#[cfg(feature = "dev")]
fn spawn_panel(mut commands: Commands, segments: Res<Segments>) {
    let font = |size: f32| TextFont {
        font_size: bevy::text::FontSize::Px(size),
        ..default()
    };
    commands
        .spawn((
            PanelPart::Root,
            Visibility::Hidden,
            BackgroundColor(Color::srgba(0.0, 0.0, 0.0, 0.7)),
            Node {
                position_type: PositionType::Absolute,
                top: px(10.0),
                right: px(10.0),
                width: px(360.0),
                padding: UiRect::all(px(8.0)),
                flex_direction: FlexDirection::Column,
                row_gap: px(2.0),
                ..default()
            },
        ))
        .with_children(|panel| {
            panel.spawn((
                PanelPart::Header,
                Text::default(),
                font(15.0),
                TextColor(PANEL_TEXT),
                Node {
                    margin: UiRect::bottom(px(6.0)),
                    ..default()
                },
            ));
            for (i, name) in segments.names.iter().enumerate() {
                panel
                    .spawn((
                        PanelPart::Row(i),
                        BackgroundColor(Color::NONE),
                        Node {
                            align_items: AlignItems::Center,
                            column_gap: px(4.0),
                            padding: UiRect::axes(px(4.0), px(1.0)),
                            ..default()
                        },
                    ))
                    .with_children(|row| {
                        row.spawn((
                            PanelPart::Name(i),
                            Text::new(name.trim_start_matches("Z_")),
                            font(15.0),
                            TextColor(PANEL_TEXT),
                            Node {
                                width: px(120.0),
                                ..default()
                            },
                        ));
                        for mode in ZoneMode::ALL {
                            row.spawn((
                                PanelPart::Cell(i, mode),
                                BackgroundColor(Color::NONE),
                                Node {
                                    width: px(46.0),
                                    justify_content: JustifyContent::Center,
                                    padding: UiRect::vertical(px(1.0)),
                                    border_radius: BorderRadius::all(px(4.0)),
                                    ..default()
                                },
                            ))
                            .with_child((
                                PanelPart::Label(i, mode),
                                Text::new(mode.label()),
                                font(13.0),
                                TextColor(PANEL_DIM),
                            ));
                        }
                    });
            }
        });
}

/// Z: zone mode on / off. Up / Down: pick a segment. Left / Right: how it draws from the camera's segment. Enter: give
/// the camera's cell to it.
#[cfg(feature = "dev")]
fn edit(
    keys: Res<ButtonInput<KeyCode>>,
    mut panel: ResMut<Panel>,
    mut current: ResMut<CurrentZone>,
    segments: Res<Segments>,
    mut display: ResMut<ZoneDisplay>,
    mut grid: ResMut<CellGrid>,
    camera: Single<&Transform, With<Camera3d>>,
) {
    if keys.just_pressed(KeyCode::KeyZ) {
        panel.open = !panel.open;
    }
    if !panel.open {
        return;
    }
    let count = segments.names.len();
    if keys.just_pressed(KeyCode::ArrowDown) {
        panel.selected = (panel.selected + 1) % count;
    }
    if keys.just_pressed(KeyCode::ArrowUp) {
        panel.selected = (panel.selected + count - 1) % count;
    }
    if keys.just_pressed(KeyCode::Enter) {
        let (cell, s) = (cell_of(camera.translation), panel.selected as u8);
        let grid = grid.0.get_or_insert_with(|| Grid {
            min: cell,
            dims: UVec3::ONE,
            cells: vec![s],
        });
        grid.set(cell, s);
        grid.save(&segments);
        current.0 = Some(panel.selected);
    }
    let step = match (
        keys.just_pressed(KeyCode::ArrowLeft),
        keys.just_pressed(KeyCode::ArrowRight),
    ) {
        (true, false) => ZoneMode::ALL.len() - 1,
        (false, true) => 1,
        _ => return,
    };
    let Some(here) = current.0 else { return };
    let (here, zone) = (&segments.names[here], &segments.names[panel.selected]);
    let now = display.mode(here, zone);
    let i = ZoneMode::ALL.iter().position(|m| *m == now).unwrap_or(0);
    let mode = ZoneMode::ALL[(i + step) % ZoneMode::ALL.len()];
    display.set(&segments, here, zone, mode);
}

#[cfg(feature = "dev")]
#[allow(clippy::type_complexity)]
fn show_panel(
    panel: Res<Panel>,
    current: Res<CurrentZone>,
    segments: Res<Segments>,
    display: Res<ZoneDisplay>,
    camera: Single<&Transform, With<Camera3d>>,
    mut gizmos: Gizmos,
    mut parts: Query<(
        &PanelPart,
        Option<&mut Visibility>,
        Option<&mut Text>,
        Option<&mut TextColor>,
        Option<&mut BackgroundColor>,
    )>,
) {
    let open = panel.open;
    let cell = cell_of(camera.translation);
    if open {
        gizmos.aabb_3d(
            bevy::shape::Aabb3d::new((cell.as_vec3() + 0.5) * CELL, Vec3::splat(CELL / 2.0)),
            Transform::IDENTITY,
            Color::WHITE,
        );
    }
    let picked = segments.names[panel.selected].trim_start_matches("Z_");
    let here = current.0.map(|h| &segments.names[h]);
    let mode = |s: usize| here.map(|h| display.mode(h, &segments.names[s]));
    let mut header = match here {
        None => format!("ZONES  no cell grid\nEnter: cell to {picked}  Z close"),
        Some(here) => {
            let count = |m| {
                (0..segments.names.len())
                    .filter(|&s| {
                        mode(s) == Some(m)
                            || (mode(s) == Some(ZoneMode::Both) && m != ZoneMode::Off)
                    })
                    .count()
            };
            format!(
                "ZONES  in {}\n{} off  {} LOD  {} full\ncell {} {} {}\nUp/Down zone  Left/Right mode  Z close\nEnter: cell to {picked}",
                here.trim_start_matches("Z_"),
                count(ZoneMode::Off),
                count(ZoneMode::Lod),
                count(ZoneMode::Full),
                cell.x,
                cell.y,
                cell.z,
            )
        }
    };
    for (part, visibility, text, colour, background) in &mut parts {
        match *part {
            PanelPart::Root => {
                if let Some(mut v) = visibility {
                    v.set_if_neq(if open {
                        Visibility::Inherited
                    } else {
                        Visibility::Hidden
                    });
                }
            }
            PanelPart::Header => {
                if let Some(mut text) = text
                    && text.0 != header
                {
                    text.0 = std::mem::take(&mut header);
                }
            }
            PanelPart::Row(s) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if s == panel.selected {
                        Color::srgba(1.0, 1.0, 1.0, 0.15)
                    } else {
                        Color::NONE
                    }));
                }
            }
            PanelPart::Name(s) => {
                if let Some(mut c) = colour {
                    let own = current.0 == Some(s);
                    c.set_if_neq(TextColor(if own { Color::WHITE } else { PANEL_TEXT }));
                }
            }
            PanelPart::Cell(s, m) => {
                if let Some(mut bg) = background {
                    bg.set_if_neq(BackgroundColor(if mode(s) == Some(m) {
                        m.colour()
                    } else {
                        Color::NONE
                    }));
                }
            }
            PanelPart::Label(s, m) => {
                if let Some(mut c) = colour {
                    c.set_if_neq(TextColor(if mode(s) == Some(m) {
                        Color::WHITE
                    } else {
                        PANEL_DIM
                    }));
                }
            }
        }
    }
}
