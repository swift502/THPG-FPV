//! The game streams zones by script; we keep them all loaded, so Harbor and the
//! neighbouring bridges poke into the Washington Park bridge tunnel. Inside the
//! tunnel (the boxes in `data/tunnel.json`) they're hidden.
//!
//! In report mode, B starts a box at the camera, which then grows to wherever the camera flies;
//! B again saves it. Backspace cancels the box being drawn, or removes the last
//! saved one.

use bevy::prelude::*;

use crate::world::{DATA_DIR, ZoneMesh, ZoneName};

const HIDDEN_ZONES: [&str; 3] = ["Z_HARBOR", "Z_PB_BRIDGE", "Z_BW_BRIDGE"];

pub fn plugin(app: &mut App) {
    app.insert_resource(load())
        .init_resource::<Start>()
        .add_systems(
            Update,
            (
                edit.run_if(crate::menu::controls_active)
                    .run_if(crate::report::report_active),
                draw.run_if(crate::report::report_active),
                hide_zones,
            )
                .chain(),
        );
}

/// Tunnel boxes, each `[min, max]`.
#[derive(Resource, Default)]
struct Boxes(Vec<[Vec3; 2]>);

/// The box being drawn: grows to every place the camera visits.
#[derive(Resource, Default)]
struct Start(Option<[Vec3; 2]>);

fn path() -> std::path::PathBuf {
    std::path::Path::new(DATA_DIR).join("tunnel.json")
}

fn load() -> Boxes {
    let boxes: Vec<[[f32; 3]; 2]> = std::fs::read_to_string(path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Boxes(
        boxes
            .into_iter()
            .map(|[a, b]| [a.into(), b.into()])
            .collect(),
    )
}

fn save(boxes: &Boxes) {
    let list: Vec<String> = boxes
        .0
        .iter()
        .map(|[a, b]| {
            format!(
                "  [[{:.2}, {:.2}, {:.2}], [{:.2}, {:.2}, {:.2}]]",
                a.x, a.y, a.z, b.x, b.y, b.z
            )
        })
        .collect();
    let json = format!("[\n{}\n]\n", list.join(",\n"));
    if let Err(e) = std::fs::write(path(), json) {
        error!("saving tunnel boxes: {e}");
    }
}

fn edit(
    keys: Res<ButtonInput<KeyCode>>,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    mut start: ResMut<Start>,
    mut boxes: ResMut<Boxes>,
) {
    let pos = camera.translation();
    if let Some([a, b]) = &mut start.0 {
        *a = a.min(pos);
        *b = b.max(pos);
    }
    if keys.just_pressed(KeyCode::KeyB) {
        match start.0.take() {
            None => {
                start.0 = Some([pos, pos]);
                info!("tunnel box started at {pos}");
            }
            Some([a, b]) => {
                boxes.0.push([a, b]);
                save(&boxes);
                info!("tunnel box {} saved: {a} .. {b}", boxes.0.len());
            }
        }
    }
    if keys.just_pressed(KeyCode::Backspace) {
        if start.0.take().is_none() && boxes.0.pop().is_some() {
            save(&boxes);
            info!("tunnel box removed, {} left", boxes.0.len());
        }
    }
}

fn draw(mut gizmos: Gizmos, start: Res<Start>, boxes: Res<Boxes>) {
    let cuboid = |a: Vec3, b: Vec3| {
        Transform::from_translation((a + b) / 2.0).with_scale((b - a).max(Vec3::splat(0.01)))
    };
    for &[a, b] in &boxes.0 {
        gizmos.cube(cuboid(a, b), Color::srgb(1.0, 0.8, 0.0));
    }
    if let Some([a, b]) = start.0 {
        gizmos.cube(cuboid(a, b), Color::srgb(0.0, 1.0, 0.3));
    }
}

fn hide_zones(
    mut commands: Commands,
    camera: Single<&GlobalTransform, With<Camera3d>>,
    boxes: Res<Boxes>,
    mut roots: Query<(Entity, &ZoneName, &mut Visibility), With<ZoneMesh>>,
) {
    let pos = camera.translation();
    let inside = boxes
        .0
        .iter()
        .any(|[a, b]| pos.cmpge(*a).all() && pos.cmple(*b).all());
    let visibility = if inside {
        Visibility::Hidden
    } else {
        Visibility::Inherited
    };
    for (entity, name, mut vis) in &mut roots {
        if HIDDEN_ZONES.contains(&name.0.as_str()) && vis.set_if_neq(visibility) {
            // hidden zones don't collide either
            if inside {
                commands
                    .entity(entity)
                    .insert(avian3d::prelude::ColliderDisabled);
            } else {
                commands
                    .entity(entity)
                    .remove::<avian3d::prelude::ColliderDisabled>();
            }
        }
    }
}
