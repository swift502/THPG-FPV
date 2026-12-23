//! B selects the nearest end. Tab cycles, 1–3 edit, 4 places each end and 5 toggles one-way travel.

use bevy::{light::NotShadowCaster, prelude::*};

use super::{Inspect, Mode, Readout};
use crate::{
    paths,
    world::{
        portals::{End, Link, Portals},
        zones::ZoneLookup,
    },
};

const NEW_SIZE: f32 = 4.0;
const COLOURS: [Color; 2] = [Color::srgb(0.1, 0.9, 1.0), Color::srgb(1.0, 0.45, 0.9)];

#[derive(Default)]
pub(super) struct Editor {
    target: Option<(usize, usize)>,
    pinned: bool,
    tool: Option<Tool>,
    entrance: Option<End>,
}

impl Editor {
    pub fn active(&self) -> bool {
        self.tool.is_some()
    }

    /// Only a completed pair changes the world or triggers a save.
    fn place(&mut self, end: End, index: usize) -> Option<Link> {
        self.tool = None;
        if let Some(entrance) = self.entrance.take() {
            self.target = Some((index, 1));
            self.pinned = true;
            Some(Link {
                size: NEW_SIZE,
                one_way: false,
                ends: [entrance, end],
            })
        } else {
            self.entrance = Some(end);
            None
        }
    }
}

/// Aim four metres along the crosshair. Fly into A and out of B along the viewing direction.
fn placement(camera: &Transform, exit: bool) -> Transform {
    let right = camera.right();
    let yaw = (-right.z).atan2(right.x) + if exit { 0.0 } else { std::f32::consts::PI };
    Transform::from_translation(camera.translation + camera.forward() * 4.0)
        .with_rotation(Quat::from_rotation_y(yaw))
}

#[derive(Clone, Copy, PartialEq)]
enum Tool {
    Move,
    Rotate,
    Resize,
}

/// Pick before the free camera controller reads the same keys.
pub(super) fn select(
    mut inspect: ResMut<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&Transform, With<Camera3d>>,
    mut portals: ResMut<Portals>,
    zones: ZoneLookup,
) {
    let editor = &mut inspect.editor;
    if keys.just_pressed(KeyCode::Digit4) {
        let pose = placement(&camera, editor.entrance.is_some());
        let Some(zone) = zones.at(pose.translation) else {
            inspect.status = "Aim inside a mapped zone".into();
            return;
        };
        let end = End {
            zone: zone.to_owned(),
            position: pose.translation.to_array(),
            yaw: pose.rotation.to_euler(EulerRot::YXZ).0.to_degrees(),
        };
        if editor
            .entrance
            .as_ref()
            .is_some_and(|a| pose.translation.distance(Vec3::from(a.position)) < 0.1)
        {
            inspect.status = "Move away from the entrance before placing the exit".into();
            return;
        }
        if let Some(pair) = editor.place(end, portals.0.len()) {
            portals.0.push(pair);
        }
        inspect.status.clear();
        return;
    }
    if editor.entrance.is_some() {
        return;
    }
    let cycle = keys.just_pressed(KeyCode::Tab);
    if !editor.active() || cycle {
        let mut nearby = Vec::new();
        for (index, link) in portals.0.iter().enumerate() {
            for (side, end) in link.ends.iter().enumerate() {
                nearby.push((
                    camera.translation.distance_squared(end.position.into()),
                    (index, side),
                ));
            }
        }
        nearby.sort_by(|(a, _), (b, _)| a.total_cmp(b));
        let current = nearby
            .iter()
            .position(|&(_, target)| Some(target) == editor.target);
        if cycle && let Some(i) = current {
            editor.target = Some(nearby[(i + 1) % nearby.len()].1);
            editor.pinned = true;
        } else if !editor.active() && (!editor.pinned || current.is_none()) {
            editor.target = nearby.first().map(|&(_, target)| target);
            editor.pinned = false;
        }
    }
    let Some((index, _)) = editor.target else {
        return;
    };
    if keys.just_pressed(KeyCode::Digit5) {
        let link = &mut portals.0[index];
        link.one_way = !link.one_way;
    }
    for (key, tool) in [
        (KeyCode::Digit1, Tool::Move),
        (KeyCode::Digit2, Tool::Rotate),
        (KeyCode::Digit3, Tool::Resize),
    ] {
        if keys.just_pressed(key) {
            editor.tool = (editor.tool != Some(tool)).then_some(tool);
        }
    }
}

impl Tool {
    fn apply(self, link: &mut Link, side: usize, camera: &Transform, input: Vec3, dt: f32) {
        let end = &mut link.ends[side];
        match self {
            Self::Move => {
                // Camera-relative on the horizontal plane. Only Q/E change height.
                let right = *camera.right();
                let forward = Vec3::Y.cross(right);
                let delta = input.x * right + input.y * Vec3::Y + input.z * forward;
                end.position = (Vec3::from(end.position) + delta * (1.5 * dt)).to_array();
            }
            Self::Rotate => {
                end.yaw -= input.x * 30.0 * dt;
            }
            Self::Resize => link.size = (link.size + input.z * dt).max(0.1),
        }
    }
}

pub(super) fn edit(
    inspect: Res<Inspect>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    camera: Single<&Transform, With<Camera3d>>,
    mut portals: ResMut<Portals>,
    mut text: Single<&mut Text, With<Readout>>,
    zones: ZoneLookup,
) {
    use KeyCode::*;
    let header = Mode::Portals.header();
    let editor = &inspect.editor;
    if let Some(a) = &editor.entrance {
        text.0 = format!(
            "PORTALS   Entrance placed in {}   Fly to the exit   4 Place exit   B Cancel\n{}",
            a.zone, inspect.status
        );
        return;
    }
    let Some((index, side)) = editor.target else {
        text.0 = format!("{header}\n4 Place entrance 4 m ahead\n{}", inspect.status);
        return;
    };
    if let Some(tool) = editor.tool {
        let axis = |plus, minus| f32::from(keys.pressed(plus)) - f32::from(keys.pressed(minus));
        let mut input = Vec3::new(axis(KeyD, KeyA), axis(KeyE, KeyQ), axis(KeyW, KeyS));
        match tool {
            Tool::Move => {}
            Tool::Rotate => input = Vec3::X * input.x,
            Tool::Resize => input = Vec3::Z * input.z,
        }
        if input != Vec3::ZERO {
            let speed = if keys.any_pressed([ShiftLeft, ShiftRight]) {
                0.1
            } else {
                1.0
            };
            tool.apply(
                &mut portals.0[index],
                side,
                &camera,
                input,
                time.delta_secs() * speed,
            );
            if tool == Tool::Move {
                let end = &mut portals.0[index].ends[side];
                if let Some(zone) = zones.at(end.position.into())
                    && end.zone != zone
                {
                    end.zone = zone.to_owned();
                }
            }
        }
    }
    let link = &portals.0[index];
    let end = &link.ends[side];
    let help = match editor.tool {
        None => "Free camera   4 Place entrance 4 m ahead",
        Some(Tool::Move) => "MOVE   W/S forward/back   A/D left/right   Q/E down/up   1 release",
        Some(Tool::Rotate) => "YAW   A/D turn   2 release",
        Some(Tool::Resize) => "RESIZE PAIR   W/S larger/smaller   3 release",
    };
    let [x, y, z] = end.position;
    let direction = if link.one_way { "One-way" } else { "Two-way" };
    let role = match (link.one_way, side) {
        (true, 0) => "A entrance",
        (true, _) => "B exit only",
        (false, 0) => "A",
        (false, _) => "B",
    };
    text.0 = format!(
        "{header}\nPair {}   {direction}   A {}   B {}   Selected {role}   {:.3} m square\nXYZ  {x:.3}  {y:.3}  {z:.3}     Yaw {:.2}°\n{help}",
        index + 1,
        link.ends[0].zone,
        link.ends[1].zone,
        link.size,
        end.yaw,
    );
    if editor.active() {
        text.0.push_str("   Shift fine");
    }
    if !inspect.status.is_empty() {
        text.0.push_str(&format!("\n{}", inspect.status));
    }
}

/// Share one two-sided quad and two translucent materials across all editor previews.
pub(super) struct Previews {
    mesh: Handle<Mesh>,
    colours: [Handle<StandardMaterial>; 2],
    entities: Vec<Entity>,
}

impl FromWorld for Previews {
    fn from_world(world: &mut World) -> Self {
        let mesh = world
            .resource_mut::<Assets<Mesh>>()
            .add(Rectangle::new(1., 1.));
        let mut materials = world.resource_mut::<Assets<StandardMaterial>>();
        let colours = COLOURS.map(|colour| {
            materials.add(StandardMaterial {
                base_color: colour.with_alpha(0.5),
                alpha_mode: AlphaMode::Blend,
                cull_mode: None,
                unlit: true,
                ..default()
            })
        });
        Self {
            mesh,
            colours,
            entities: Vec::new(),
        }
    }
}

/// Use normal scene depth for both the fills and the selection marks.
pub(super) fn draw(
    inspect: Res<Inspect>,
    portals: Res<Portals>,
    camera: Single<&Transform, With<Camera3d>>,
    mut previews: Local<Previews>,
    mut commands: Commands,
    mut gizmos: Gizmos,
) {
    if inspect.mode != Some(Mode::Portals) {
        for entity in previews.entities.drain(..) {
            commands.entity(entity).despawn();
        }
        return;
    }
    let editor = &inspect.editor;
    let draft = editor
        .entrance
        .as_ref()
        .map(|a| ([a.pose(), placement(&camera, true)], NEW_SIZE));
    let pairs = portals
        .0
        .iter()
        .map(|link| (link.ends.each_ref().map(End::pose), link.size));
    for (index, (ends, size)) in pairs.chain(draft).enumerate() {
        for (side, pose) in ends.into_iter().enumerate() {
            let slot = 2 * index + side;
            let transform = pose.with_scale(Vec3::new(size, size, 1.));
            if let Some(&entity) = previews.entities.get(slot) {
                if portals.is_changed() || index == portals.0.len() {
                    commands.entity(entity).insert(transform);
                }
            } else {
                let entity = commands
                    .spawn((
                        Mesh3d(previews.mesh.clone()),
                        MeshMaterial3d(previews.colours[side].clone()),
                        transform,
                        NotShadowCaster,
                        Pickable::IGNORE,
                    ))
                    .id();
                previews.entities.push(entity);
            }
            if index == portals.0.len() || (draft.is_none() && editor.target == Some((index, side)))
            {
                let colour = if editor.active() {
                    Color::srgb(1., 0.8, 0.1)
                } else {
                    COLOURS[side]
                };
                outline(&mut gizmos, pose, size, colour);
            }
        }
    }
}

fn outline(gizmos: &mut Gizmos, pose: Transform, size: f32, colour: Color) {
    gizmos.rect(
        Isometry3d::new(pose.translation, pose.rotation),
        Vec2::splat(size),
        colour,
    );
    gizmos.arrow(
        pose.translation,
        pose.translation + pose.forward() * (0.25 * size),
        colour,
    );
}

/// One write per adjustment, including when leaving the editor or quitting mid-move.
pub(super) fn save(
    portals: Res<Portals>,
    mut dirty: Local<bool>,
    exit: MessageReader<AppExit>,
    mut inspect: ResMut<Inspect>,
) {
    let changed = portals.is_changed() && !portals.is_added();
    *dirty |= changed;
    if !*dirty || (changed && exit.is_empty()) {
        return;
    }
    *dirty = false;
    let json = serde_json::to_string_pretty(&*portals).unwrap() + "\n";
    inspect.status = match paths::write_data(Portals::FILE, json) {
        Ok(()) => String::new(),
        Err(e) => {
            error!("saving portals.json: {e}");
            format!("Could not save portals.json: {e}")
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_is_upright_and_saves_only_complete_pairs() {
        let camera = Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, 0.6, 0.9, 0.));
        let a = placement(&camera, false);
        let b = placement(&camera, true);
        assert!(a.up().dot(Vec3::Y) > 0.99999);
        assert!(a.forward().dot(*b.forward()) < -0.99999);
        assert!(b.forward().dot(*camera.forward()) > 0.);
        let mut editor = Editor {
            tool: Some(Tool::Rotate),
            ..default()
        };
        let end = |x| End {
            zone: "Z_SECRET".into(),
            position: [x, 0., 0.],
            yaw: 0.,
        };
        assert!(editor.place(end(1.), 0).is_none());
        assert!(!editor.active());
        let mut pair = editor.place(end(10.), 0).unwrap();
        assert_eq!(editor.target, Some((0, 1)));
        assert!(!pair.one_way);
        Tool::Rotate.apply(&mut pair, 1, &camera, Vec3::Z, 1.);
        assert_eq!(pair.ends[1].yaw, 0.);
        Tool::Rotate.apply(&mut pair, 1, &camera, Vec3::X, 1.);
        assert_eq!(pair.ends[1].yaw, -30.);
        pair.one_way = true;
        let json = serde_json::to_string(&Portals(vec![pair])).unwrap();
        assert!(!json.contains("pitch"));
        let saved: Portals = serde_json::from_str(&json).unwrap();
        assert!(saved.0[0].one_way);
        assert_eq!(saved.0[0].ends[0].position[0], 1.);
        assert_eq!(saved.0[0].ends[1].position[0], 10.);
    }
}
