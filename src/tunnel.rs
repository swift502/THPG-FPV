//! The game streams zones by script; we keep them all loaded, so Harbor and the
//! neighbouring bridges poke into the Washington Park bridge tunnel. Inside the
//! tunnel (the boxes in `tunnel.json`, default in `data/`, see `paths`) they're hidden.
//!
//! In report mode (dev builds), B starts a box at the camera, which then grows to wherever the camera flies;
//! B again saves it. Backspace cancels the box being drawn, or removes the last
//! saved one.

use bevy::prelude::*;

use crate::world::{ZoneMesh, ZoneName};

pub const HIDDEN_ZONES: [&str; 3] = ["Z_HARBOR", "Z_PB_BRIDGE", "Z_BW_BRIDGE"];

pub fn plugin(app: &mut App) {
    app.insert_resource(load()).add_systems(Update, hide_zones);
    #[cfg(feature = "dev")]
    app.init_resource::<Start>().add_systems(
        Update,
        (
            edit.run_if(crate::menu::controls_active)
                .run_if(crate::report::report_active),
            draw.run_if(crate::report::report_active),
        )
            .chain()
            .before(hide_zones),
    );
}

/// Tunnel boxes, each `[min, max]`.
#[derive(Resource, Default)]
struct Boxes(Vec<[Vec3; 2]>);

/// The box being drawn: grows to every place the camera visits.
#[cfg(feature = "dev")]
#[derive(Resource, Default)]
struct Start(Option<[Vec3; 2]>);

fn load() -> Boxes {
    let boxes: Vec<[[f32; 3]; 2]> = serde_json::from_str(&crate::paths::read_data(
        "tunnel.json",
        include_str!("../data/tunnel.json"),
    ))
    .unwrap_or_default();
    Boxes(
        boxes
            .into_iter()
            .map(|[a, b]| [a.into(), b.into()])
            .collect(),
    )
}

#[cfg(feature = "dev")]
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
    if let Err(e) = crate::paths::write_data("tunnel.json", &json) {
        error!("saving tunnel boxes: {e}");
    }
}

#[cfg(feature = "dev")]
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

#[cfg(feature = "dev")]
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

/// Hidden zones don't collide either (`drone.rs`).
fn hide_zones(
    camera: Single<&GlobalTransform, With<Camera3d>>,
    boxes: Res<Boxes>,
    mut collision: ResMut<crate::drone::Collision>,
    mut roots: Query<(&ZoneName, &mut Visibility), With<ZoneMesh>>,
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
    for (name, mut vis) in &mut roots {
        if HIDDEN_ZONES.contains(&name.0.as_str()) {
            vis.set_if_neq(visibility);
        }
    }
    if collision.tunnel_hidden != inside {
        collision.tunnel_hidden = inside;
    }
}
