//! On-screen controls help.

use bevy::prelude::*;

use crate::world::ShowLod;

pub fn plugin(app: &mut App) {
    app.add_systems(Startup, setup)
        .add_systems(Update, update.run_if(resource_changed::<ShowLod>));
}

#[derive(Component)]
struct HelpText;

fn setup(mut commands: Commands) {
    commands.spawn((
        HelpText,
        Text::default(),
        Node {
            position_type: PositionType::Absolute,
            bottom: px(10.0),
            left: px(10.0),
            ..default()
        },
    ));
}

fn update(show_lod: Res<ShowLod>, mut help: Single<&mut Text, With<HelpText>>) {
    help.0 = format!(
        "Scene: {} [L]   Sun: arrows\n\
         Fly: WASD, Q/E down/up, Shift fast, hold right mouse (or M) to look",
        if show_lod.0 { "LOD" } else { "full detail" },
    );
}
