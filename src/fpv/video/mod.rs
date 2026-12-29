//! libfpv's video feed and Betaflight OSD over the drone's camera, a port of libfpv's
//! `fpv_video_gl3.h`: the fisheye lens always, and with the effects on (libfpv's F8 > Camera) the
//! analog link's noise, the camera's resolution and aspect with black bars, digital breakup.
//!
//! After tonemapping and sharpening, `render` draws the signal into a ping-pong texture only when a
//! new field (analog) or frame (digital) arrives, so the feed runs at the link's rate, then scales it
//! onto the screen (`video.wesl`). Lens-only video bypasses the signal and draws straight to the view.
//! An analog OSD goes into the signal, built on the CPU (`osd`) from the OSD grid and libfpv's OSD
//! font as the OSD chip would; otherwise libfpv's OSD draw data is drawn over the picture on the
//! overlay camera, under the F8 overlay.
//!
//! The pause menu's Video effect picks the look: Off (lens and OSD only), TRYP Digital (the
//! goggles of the game TRYP, `fs_tryp`, with libfpv's OSD rasterised on the CPU and baked in) or
//! libfpv (its own effects, set in F8). F8's camera effects apply only in libfpv mode.

mod osd;
mod render;

use std::sync::Arc;

use bevy::{prelude::*, window::PrimaryWindow};

use crate::{
    fpv::{
        self, DrawAssets, DrawLayer, OsdLayer, VIDEO_DIGITAL, VIDEO_FEED_OSD_IN_SIGNAL, VIDEO_PAL,
        VideoFeed,
        drone::{CamMode, Sim},
    },
    ui::{capture::Capture, menu::MenuState},
};
use osd::{ChipCache, OsdChip, OsdImage, OsdImageCache};

pub fn plugin(app: &mut App) {
    app.init_resource::<VideoInput>()
        .init_resource::<VideoEffect>()
        .add_systems(PostUpdate, update.before(super::draw::overlay_camera))
        .add_plugins(render::plugin);
}

/// The drone camera's look, chosen in the menu. Every one keeps libfpv's fisheye lens (F8 >
/// Camera), which the camera's field of view is widened for.
#[derive(Resource, Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum VideoEffect {
    /// The lens, the OSD over the picture.
    Off,
    /// Digital goggles (`fs_tryp`): smear, over-sharpening, colour fringes, grain, round
    /// vignette, with the OSD inside the picture.
    #[default]
    Tryp,
    /// libfpv's own video feed (F8 > Camera effects).
    Libfpv,
}

/// What the render world needs of this frame; `frame` is `None` outside drone mode.
#[derive(Resource, Clone, Default)]
struct VideoInput {
    frame: Option<VideoFrame>,
}

#[derive(Clone)]
struct VideoFrame {
    feed: VideoFeed,
    /// The lens: distortion k1, k2 and zoom.
    k: Vec2,
    zoom: f32,
    /// The OSD chip's picture, when the OSD goes into the signal.
    chip: Option<Arc<OsdChip>>,
    /// TRYP Digital: the OSD at half the window's size, and the time for the grain.
    tryp: Option<(Arc<OsdImage>, f32)>,
}

fn active_lines(feed: &VideoFeed) -> u32 {
    if feed.system == VIDEO_PAL { 288 } else { 240 }
}

/// The OSD chip's rows: NTSC's 240 field lines show 13 when Betaflight's video system is NTSC,
/// else all 16 (scaled to fit); PAL shows 16.
fn osd_rows(feed: &VideoFeed) -> u32 {
    match feed.osd_rows {
        0 if active_lines(feed) >= 288 => 16,
        0 => 13,
        n if n < 16 => 13,
        _ => 16,
    }
}

fn osd_in_signal(feed: &VideoFeed) -> bool {
    feed.flags != 0 && feed.system != VIDEO_DIGITAL && feed.flags & VIDEO_FEED_OSD_IN_SIGNAL != 0
}

/// Fills [`VideoInput`] from the drone's frame and draws the OSD over the picture when it isn't
/// in the signal.
fn update(
    sim: Option<Res<Sim>>,
    mode: Res<State<CamMode>>,
    menu: Res<State<MenuState>>,
    mut input: ResMut<VideoInput>,
    screenshot: Res<Capture>,
    effect: Res<VideoEffect>,
    time: Res<Time<Real>>,
    mut chips: Local<ChipCache>,
    mut osd_images: Local<OsdImageCache>,
    mut assets: DrawAssets,
    window: Single<&Window, With<PrimaryWindow>>,
    layer: Single<(&mut DrawLayer, &mut Visibility), With<OsdLayer>>,
) {
    let (mut layer, mut visibility) = layer.into_inner();
    let frame = sim
        .as_deref()
        .filter(|_| *mode.get() == CamMode::Drone)
        .and_then(Sim::view);
    let (Some(frame), Some(api)) = (frame, fpv::api()) else {
        input.frame = None;
        visibility.set_if_neq(Visibility::Hidden);
        return;
    };
    let mut feed = frame.video_feed;
    if *effect != VideoEffect::Libfpv {
        feed.flags = 0;
    }
    let chip = osd_in_signal(&feed)
        .then(|| chips.get(api, &frame.osd, osd_rows(&feed)))
        .flatten();
    let style = match *effect {
        VideoEffect::Libfpv if feed.flags == 0 => 0,
        _ => feed.osd_style,
    };
    let tryp = (*effect == VideoEffect::Tryp).then(|| {
        let size = (window.physical_size() / 2).max(UVec2::ONE);
        (
            osd_images.get(api, frame, size, style),
            time.elapsed_secs_wrapped(),
        )
    });

    // the OSD over the picture: digital (the goggles draw it) or effects off; not over the menu, which a screenshot
    // hides
    let uncovered = *menu.get() == MenuState::Closed || screenshot.active();
    let data = if chip.is_none() && tryp.is_none() && uncovered {
        let size = window.size();
        // SAFETY: the draw data stays valid until the next call
        unsafe { (api.osd_draw_data)(frame, size.x, size.y, style as i32).as_ref() }
    } else {
        None
    };
    assets.draw(api, data, window.size(), &mut layer, visibility);

    input.frame = Some(VideoFrame {
        feed,
        k: Vec2::new(frame.camera.distortion_k1, frame.camera.distortion_k2),
        zoom: frame.camera.distortion_zoom,
        chip,
        tryp,
    });
}
