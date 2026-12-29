//! The portal editor. The nearest end is selected. 1–3 edit, 4 places each end, 5 toggles one-way travel and 6 deletes
//! the pair.

use bevy::{light::NotShadowCaster, prelude::*};

use super::{Inspect, Mode, Readout, select};
use crate::world::{
    portals::{End, Facing, Link, Portals},
    zones::{CellGrid, Segments},
};

const NEW_SIZE: f32 = 4.0;
const COLOURS: [Color; 2] = [Color::srgb(0.1, 0.9, 1.0), Color::srgb(1.0, 0.45, 0.9)];

#[derive(Default)]
pub(super) struct Editor {
    /// Ends are numbered pair * 2 + side.
    selected: Option<usize>,
    tool: Option<Tool>,
    entrance: Option<End>,
}

impl Editor {
    pub fn active(&self) -> bool {
        self.tool.is_some()
    }

    /// The selected pair and side.
    fn target(&self) -> Option<(usize, usize)> {
        self.selected.map(|end| (end / 2, end % 2))
    }

    /// Only a completed pair changes the world or triggers a save.
    fn place(&mut self, end: End) -> Option<Link> {
        self.tool = None;
        if let Some(entrance) = self.entrance.take() {
            self.selected = None;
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

/// Four metres along the crosshair, facing the camera.
fn placement(camera: &Transform) -> Transform {
    let right = camera.right();
    let yaw = (-right.z).atan2(right.x) + std::f32::consts::PI;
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
    zones: Res<CellGrid>,
    segments: Res<Segments>,
) {
    let editor = &mut inspect.portals;
    if keys.just_pressed(KeyCode::Digit4) {
        let pose = placement(&camera);
        let Some(zone) = zones.at(pose.translation) else {
            inspect.status = "Aim inside a mapped zone".into();
            return;
        };
        let end = End {
            zone: segments.names[zone].clone(),
            position: pose.translation.to_array(),
            yaw: pose.rotation.to_euler(EulerRot::YXZ).0.to_degrees(),
            facing: Facing::Upright,
        };
        if editor
            .entrance
            .as_ref()
            .is_some_and(|a| pose.translation.distance(Vec3::from(a.position)) < 0.1)
        {
            inspect.status = "Move away from the entrance before placing the exit".into();
            return;
        }
        if let Some(pair) = editor.place(end) {
            portals.0.push(pair);
        }
        inspect.status.clear();
        return;
    }
    if editor.entrance.is_some() {
        return;
    }
    if !editor.active() {
        let ends = portals.0.iter().flat_map(|link| &link.ends);
        let positions = ends.map(|end| end.position.into());
        editor.selected = select::nearest(positions, camera.translation);
    }
    let Some((index, _)) = editor.target() else {
        return;
    };
    if keys.just_pressed(KeyCode::Digit6) {
        portals.0.remove(index);
        editor.selected = None;
        editor.tool = None;
        return;
    }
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
            Self::Move => select::move_by(&mut end.position, camera, input, dt),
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
    zones: Res<CellGrid>,
    segments: Res<Segments>,
) {
    let editor = &inspect.portals;
    if let Some(a) = &editor.entrance {
        text.0 = format!(
            "PORTALS   Entrance placed in {}   Fly to the exit   4 Place exit   Tab Cancel\n{}",
            a.zone, inspect.status
        );
        return;
    }
    let Some((index, side)) = editor.target() else {
        text.0 = Mode::Portals.readout("4 Place entrance 4 m ahead", &inspect.status);
        return;
    };
    if editor.tool == Some(Tool::Rotate) {
        for (key, step) in [
            (KeyCode::KeyW, Facing::next as fn(Facing) -> Facing),
            (KeyCode::KeyS, Facing::previous),
        ] {
            if keys.just_pressed(key) {
                let facing = &mut portals.0[index].ends[side].facing;
                *facing = step(*facing);
            }
        }
    }
    if let Some(tool) = editor.tool {
        let mut input = select::axes(&keys);
        match tool {
            Tool::Move => {}
            Tool::Rotate => input = Vec3::X * input.x,
            Tool::Resize => input = Vec3::Z * input.z,
        }
        if input != Vec3::ZERO {
            tool.apply(
                &mut portals.0[index],
                side,
                &camera,
                input,
                select::step(&keys, &time),
            );
            if tool == Tool::Move {
                let end = &mut portals.0[index].ends[side];
                if let Some(zone) = zones.at(end.position.into()) {
                    end.zone.clone_from(&segments.names[zone]);
                }
            }
        }
    }
    let link = &portals.0[index];
    let end = &link.ends[side];
    let help = match editor.tool {
        None => "Free camera   4 Place entrance 4 m ahead",
        Some(Tool::Move) => "MOVE   W/S forward/back   A/D left/right   Q/E down/up   1 release",
        Some(Tool::Rotate) => "ROTATE   A/D turn   W/S upright/floor/ceiling   2 release",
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
    let mut line = format!(
        "Pair {}   {direction}   A {}   B {}   Selected {role}   {:.3} m square   {}\nXYZ  {x:.3}  {y:.3}  {z:.3}     Yaw {:.2}°\n{help}",
        index + 1,
        link.ends[0].zone,
        link.ends[1].zone,
        link.size,
        end.facing.label(),
        end.yaw,
    );
    if editor.active() {
        line.push_str("   Shift fine");
    }
    text.0 = Mode::Portals.readout(&line, &inspect.status);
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
    let editor = &inspect.portals;
    let draft = editor
        .entrance
        .as_ref()
        .map(|a| ([a.pose(), placement(&camera)], NEW_SIZE));
    let pairs = portals
        .0
        .iter()
        .map(|link| (link.ends.each_ref().map(End::pose), link.size));
    let shown = 2 * (portals.0.len() + usize::from(draft.is_some()));
    let kept = shown.min(previews.entities.len());
    for entity in previews.entities.drain(kept..) {
        commands.entity(entity).despawn();
    }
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
            if index == portals.0.len()
                || (draft.is_none() && editor.target() == Some((index, side)))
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
