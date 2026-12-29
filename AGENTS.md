# THPG FPV: agent guide

FPV drone simulator set in the map of Tony Hawk's Proving Ground (PS3), built with Bevy 0.20.1. The drone (physics, sound, radio input) is [libfpv](https://github.com/hammerill/libfpv): real Betaflight firmware, a C library loaded at runtime.
The map is converted from the user's own copy of the game by the app's converter (`thpg_fpv --convert`, `src/convert/`). No game data is committed.
`README.md` is the user's own, human-facing file: don't edit it unless asked.

## Packaging

The release is one exe on GitHub Releases, built from main and published by the Publish release workflow (`.github/workflows/release.yml`, run by hand with a version like `v0.1.0`). Run without arguments it opens the launcher (`src/setup/launcher.rs`): pick the game folder, then one button: Build (downloads the pinned libfpv and converts the map, only whichever isn't ready, each from scratch) until setup is complete, then Fly (checks setup again, then starts the exe again with `--play`; a missing piece shows an error and brings back Build). `--play` goes straight into the game, or to the launcher while setup is incomplete.
- It is a Windows GUI program (no console window); from a terminal it writes to the terminal's console (`attach_console` in `src/main.rs`).
- Everything it writes is in the **home folder** `thpg_fpv\` next to the exe (`src/paths.rs`); deleting it uninstalls. It holds `assets\` (the map and sounds), `libfpv\`, `cache\` (`lighting.bin`, the finished GI bake, loaded on a launch with the same map, sun, GI settings and lamps, deleted when they change, removed by Uninstall; `src/render/gi/cache.rs`, bump its `FORMAT` when the bake's output changes; `dlss\`, the DLSS runtime, `src/setup/dlss.rs`), `screenshots\` (F12, `src/ui/capture.rs`) and `config.ini` (game folder and menu settings, `src/config.rs`); dev builds add `reports\`.
- `data\` is embedded in the exe (`paths::DataFile` for what the app reads, `src/convert/lists.rs` and `recipes.rs` for the converter's); the shaders are `embedded_asset!`. Don't add loose runtime files.
- Setup builds `assets.tmp` / `libfpv.tmp` and swaps them in when complete. `assets\VERSION` holds `setup::MAP_VERSION`: **bump it when converter output changes**, so existing installs read as outdated. `libfpv\VERSION` holds the libfpv release.
- **Don't introduce migration code unless explicitly asked.** When a format changes, change the code and update the user's own files to match. No migration, compatibility or auto-wipe code.
- **The `dev` feature** (default) only sets the constant `DEV` (`src/main.rs`); the release workflow builds with `--no-default-features`. The published exe holds the same code, but nothing there turns on an inspection mode (Tab, X, C, Z and `THPG_REPORT` do nothing), it uses the built-in `data\` copies and accepts only the pinned libfpv. Gate a dev tool with `crate::DEV` where it is turned on, not with `#[cfg]`. Other code asks `menu::Typing` whether a report note has the keyboard.
- A dev build in the repo (exe in `target\<profile>\`) uses the repo's `thpg_fpv\` as its home and saves edited JSON into `data\`, however it's started (scripts, shortcuts, Fly).

## Ground rules

- **Don't commit or push** unless the user asks. Don't leave processes running when you're done.
- **Line endings are LF** everywhere (`.gitattributes`). Write files as UTF-8 without BOM and `\n` only. Windows PowerShell's `Set-Content -Encoding utf8` adds a BOM; editing through Python (`open(p, 'w', encoding='utf-8', newline='\n')`) is the safe route.
- **The user tests visuals and feel** by running the app (Run button / `scripts\run.ps1`; Run launcher for the launcher). Validate your changes with `cargo check`, and with a `--screenshot` run where an image proves something; then hand over for testing.
- **Never set `CARGO_TARGET_DIR`** to a fresh folder: that rebuilds all of Bevy (6+ minutes). If `target\release\thpg_fpv.exe` is locked because the app is running, ask the user to close it.
- **The drone rates are the user's own** (RC rate 1.1, super rate 0.8, expo 0). They live in Betaflight now (F8 overlay or Configurator); don't change them.
- **No flight model of our own.** libfpv flies the drone; we feed it collision and draw its camera, overlay and sound.
- UI style: panels and see-through boxes have round corners; tabs, buttons, option boxes and gauges are sharp. Alphas are Bevy's, blended in linear light (a browser needs different ones for the same look). The Tab debug menu follows this style; the editors' own readouts and panels (`src/inspect/`) stay as plain as they are.
- Comments and docs are terse and factual. Module docs (`//!`) explain each file; keep them current when behaviour changes.

## Commands

Windows x64 builds use Bevy's DLSS feature. Set `DLSS_SDK` to NVIDIA/DLSS v310.9.1, `VULKAN_SDK` to the Vulkan SDK and `LIBCLANG_PATH` to LLVM's bin directory. The release workflow supplies these. Fly extracts the embedded Super Resolution DLL and notices into `cache\dlss`, also for existing installs. No SDK is needed at runtime.

All are PowerShell, from the repository root. `scripts\cargo.ps1` defines `Get-Cargo` (cargo on PATH, else rustup's default location); dot-source it first.

```powershell
. .\scripts\cargo.ps1; & (Get-Cargo) fmt; & (Get-Cargo) check --release   # validate Rust changes (release: shares the build cache)
.\scripts\build.ps1                                                # cargo build --release
.\scripts\install-libfpv.ps1                                       # pinned libfpv release into thpg_fpv\libfpv\ (--install-libfpv; -Force reinstalls, -Latest tries the newest)
.\scripts\run.ps1                                                  # build if needed and run the game (--play)
.\scripts\run.ps1 --screenshot shot.png                            # save a screenshot once the map has settled, then exit
.\scripts\run-launcher.ps1                                         # build if needed and run the launcher
.\scripts\convert.ps1                                             # full map conversion into thpg_fpv\assets\ (--convert, ~10 s)
```

- Use `--release` for check, build and run alike; dev builds don't share the release cache.
- The game path is remembered in `thpg_fpv\config.ini` (set once with `--game`, or in the launcher).
- A screenshot run (GI off and UI hidden, as in reports; `--gi <file>` after the path shows a saved bake) takes about 4 s and is killed after 20 s (`WATCHDOG_SECS` in `src/screenshot.rs`). A minimised window stops rendering, and the run then only ends by the watchdog.
- **Performance:** compare `THPG_FPS_LOG` runs. For detail, build with `cargo build --release --features bevy/trace_chrome` and run from a scratch folder: it writes a `trace-*.json` (hundreds of MB) to the working directory.
- **libfpv** goes in `thpg_fpv\libfpv\`: `libfpv.dll`, `libfpv.h` (the API reference), `libfpv-server.exe` and its data. The app is pinned to one release (`setup::LIBFPV_VERSION`, with both downloads' SHA-256); Build and `--install-libfpv` install exactly that, and a release build won't play with another version. **Upgrading is manual:** `.\scripts\install-libfpv.ps1 -Latest` (dev builds take any installed version) prints the new files' hashes; test it, then update the version and hashes. Its first start takes several seconds; its settings and Betaflight EEPROMs are in `%APPDATA%\libfpv`.

### Environment variables

Read through `src/env.rs`. Switches (`=1`) are off when unset, empty or 0.

| Variable | Effect |
| --- | --- |
| `THPG_CAM="x,y,z,tx,ty,tz"` | start view (eye, target), in free camera |
| `THPG_AA=DLSS`, `THPG_DLSS_MODE=Balanced` | AA and DLSS mode by menu label, including screenshot runs. Defaults are DLSS (SMAA where unsupported) and Balanced. DLSS requires Bevy's runtime support flag. |
| `THPG_DLSS_SHARPNESS=0.5` | Contrast adaptive sharpening after DLSS and before video effects, 0 to 1 (default 0.8, 0 off). |
| `THPG_EV=1.5` | absolute exposure compensation (default -1.8). The menu shows offsets from -1.8 for Exposure and from -3.5 for Darkness exposure, with positive offsets lowering the metering floor. |
| `THPG_SUN="azimuth,elevation"` | sun direction in radians (default 40°, 30°: 0.698,0.524) |
| `THPG_UNLIT=1` | start in the unlit view |
| `THPG_REPORT=1` | start in report mode (in free camera; dev builds) |
| `THPG_HOME=<dir>` | home folder (default `thpg_fpv\` next to the exe, the repo's in a dev build) |
| `THPG_DATA=<dir>` | where the editable data files (see `data/` in Layout) are read and saved, dev builds only (default the repo's `data\`, else the home folder, else the embedded copies) |
| `THPG_LIBFPV=<path>` | libfpv DLL to load (default `libfpv\libfpv.dll` in the home folder) |
| `THPG_OVERLAY=1` | start with libfpv's overlay open (for screenshots of it) |
| `THPG_FPS_LOG=<seconds>` | log the frame rate every second, quit after that long |
| `THPG_PROFILE=1` | log Bevy's render pass timings |
| `THPG_NO_GI=1`, `THPG_FPS_CAP=<n>` (0: none), `THPG_CASCADES=<n>` | benchmarking overrides |

## Layout

```
src/                  Bevy app
  main.rs             command line (launcher, --play, --convert, --install-libfpv), app setup; each directory's `mod.rs` adds its own plugins
  paths.rs            the home folder and paths in it, the data files (`DataFile`, `Data`): built in, read and saved on disk in dev builds
  env.rs              the THPG_* variables: switches, numbers, lists of numbers
  config.rs           config.ini: [launcher] game folder, [settings] menu settings, [spawn] last spawn point
  screenshot.rs       --screenshot
  setup/              mod.rs: setup steps: map conversion and swap, libfpv download and install, readiness
    launcher.rs       the launcher window (pause menu style, own title bar, DWM rounded corners): checklist (game folder, libfpv, map), Build / Fly, a ... menu (desktop shortcut, Uninstall: deletes assets\, libfpv\, cache\ and unfinished setups)
    dlss.rs           the embedded DLSS runtime -> cache\dlss
  world/              mod.rs: loads assets/world.json, spawns zones and gives their meshes the final materials (`MapSurface`, `MapMaterials`), lists placed meshes (`SceneMeshes`), occluders, unlit view (`THPG_UNLIT`)
    wind.rs           no sway: tags those meshes so the breeze leaves them
    casters.rs        no shadow: those meshes cast no sun shadow
    water_sounds.rs   water loops at points, panned and faded by distance (data/world/water_sounds.json)
    ambience.rs       the ambient loop where the camera is, crossfaded: a sound box's (data/world/sound_boxes.json), else its segment's (data/world/ambience.json)
    tags.rs           material tags, `Tagged<T>`: no collision, wire, emissive, no GI occlusion, no sway, no shadow (data/tags/*.json)
    portals.rs        paired portals, upright or flat (data/world/portals.json) and free camera travel, see Portals
    spawns.rs         each segment's spawn point and selection view (data/world/spawns.json)
    lights.rs         hand-placed lamps (data/world/lights.json), which exist only in the baked lightmap
    zones.rs          which zone the camera is in (32 m cell grid, data/world/zone_cells.bin, hand-edited) and how every zone draws from there (data/world/zone_display.json: off / LOD / full / both; off also stops collision, except behind a nearby portal)
  render/             rendering
    layers.rs         the game's layered materials (extension of StandardMaterial, bindless)
    particles.rs      water jets (data/world/water_jets.json, see Water jets)
    water.rs          still water (waves, Fresnel, refracted bed fading with depth, screen-space reflections) and sloped water
    puddles.rs        puddles: shallow level water lit by the lightmap (data/world/puddles.json)
    sky.rs            atmosphere, sun; shadows.rs: the sun's cascades, cached while they still cover the view
    camera.rs         free camera, auto exposure (its floor is the menu's Darkness exposure), tonemapping, bloom (sun and glints only, threshold 60 000), motion blur (shutter angle slider), display settings (exclusive fullscreen, always on top only while focused, so another focused app draws over it; frame cap, anti-aliasing: FXAA / SMAA at High or DLSS Super Resolution, no MSAA; no TAA; anisotropic filtering is `world::Anisotropy`); depth prepass and screen-space transmission for water
    latency.rs        frame pacing: when input, libfpv's pose and presentation happen
    warmup.rs         prepares the pipelines of hidden zones; samplers.rs: shares identical samplers (bindless limit); batches.rs: draw counts with `THPG_PROFILE`
    gi/               baked GI, a GPU path-traced lightmap; mod.rs says what each file does
  shaders/            every shader, embedded by mod.rs (consts there): WESL for Bevy's pipelines, plain WGSL for the lightmapper's own
    lightmap.wgsl     path tracing and denoising; lightmap_rt.wgsl / lightmap_bvh.wgsl: ray queries, or a BVH without them
    layers.wesl       layered materials; layers_prepass.wesl: their cut-out in prepass / shadows
    water.wesl        still water; water_flow.wesl: sloped water; particles.wesl: water jets
    video.wesl        the video feed and the TRYP Digital look
  fpv/                mod.rs: libfpv loading and init; ffi.rs: bindings (loaded with libloading); input.rs: keyboard / mouse forwarding; draw.rs: its overlay and OSD drawn as 2D meshes
    drone.rs          drone mode: world collision for libfpv, launch, respawn, camera from libfpv's frame
    video.rs          libfpv's video feed (lens, analog / digital link effects, OSD in the signal), a port of its fpv_video_gl3.h; the TRYP Digital look
    audio.rs          libfpv's sound as an endless Bevy audio source
  ui/                 mod.rs: theme colours, fonts, icons and shared widgets (buttons, keycaps, gauges; menu, launcher, HUD), the hand cursor
    spawn.rs          spawn selection, the start screen
    capture.rs        screenshots without our UI: F12, and the reports'
    hud.rs            FPS readout, free camera label and key guide, GI bake progress
    window_icon.rs    window icon (title bar, taskbar) from the exe's icon resource
    menu/             Esc pause menu (tabs Display, Graphics, Audio, World, System); settings.rs: each setting's key, override and control; controls.rs: segmented choices and toggles, sliders
  inspect/            surface inspection in free camera (dev builds): crosshair, target, outlines. One mode at a time (`Mode`): report.rs: surface and view reports (X, `THPG_REPORT=1`); menu.rs: the debug menu (Tab); tagging.rs: tagging mode (C) and rebuilt normals; portals.rs: portal editor; lights.rs: light editor; zones.rs: zone mode (Z); sounds.rs: sound box editor; water.rs: water sound editor; spawns.rs: spawn editor; select.rs: what the editors share
  convert/            map converter (--convert, runs without the Bevy app): game files -> assets/
    mod.rs            entry point, zone list, world.json; zones convert in parallel
    geometry.rs       vectors, bounds and grouping shared by the mesh code
    pak.rs            PAK archives, QB checksums
    qb.rs             QB reader (node arrays)
    textures.rs       .tex / .tvx, DXT decoding, KTX2 writing (mip chain, zstd)
    scene.rs          .scn materials and scene objects, .scv meshes
    sounds.rs         ambient and water loops from the game's banks -> sounds/<group>/*.mp3
    havok.rs          static Havok collision (.hkc) -> <zone>.col (written, not used by the app yet)
    gltf.rs           .glb writer
    lists.rs          the hand-picked lists (data/convert/*.json, see Which objects exist)
    recipes.rs        the layered material recipes (data/convert/shader_recipes.json, embedded at build time)
    rules.rs          which objects exist: world state, mission sets, breakables, placed props
    street.rs         traffic lights and pedestrian signals, from the game's vehicle archive
    models.rs         the knockable props' models
    export/           zone -> glTF export: mod.rs (objects, nodes, props), material.rs (plain materials), layered.rs (recipe materials), mesh.rs (meshes), bulbs.rs (lamp lightbulbs), cloth.rs (flags and banners: their motion in the breeze)
    particles.rs      the water jets' textures
    foliage.rs        foliage normals and wind sway: each plant's cards get an ellipsoid's normals and a sway distance
    normals.rs        rebuilds normals with 60° smoothing for the objects in data/convert/rebuilt_normals.json
data/                 committed data, embedded in the exe
  tags/               material tags, edited in the app: no_collision, wires, emissive, emissive_low, no_gi_occlusion, no_sway, no_shadow (.json)
  world/              what the app places in the map. Edited in the app: portals, lights, sound_boxes, water_sounds, spawns, zone_display (.json), zone_cells.bin. By hand: ambience.json, water_jets.json, puddles.json
  occluders/          <zone>.glb: our invisible surfaces that block sun shadows and GI, without collision (listed in world/mod.rs; not the game's `Occluder` nodes)
  convert/            the converter's lists, edited by hand: ignored_objects, ignored_materials, ignored_faces, kept_breakables, moved_objects, opened_doors, special_shaders, rebuilt_normals, cloth (.json), lightbulb.glb. Generated: shader_recipes.json
  icon.ico            the app icon, linked into the exe as a resource by build.rs (no resource compiler needed)
  dlss-notices.txt    installed next to the DLSS runtime
tools/                Python: shader recipe extraction from the game's material library and RPCS3 shader logs -> data/convert/shader_recipes.json
patches/              vendored crates, see Patched crates
scripts/              convert / build / run / run-launcher / install-libfpv (run and run-launcher are also the Copilot app's buttons, .github/github-app.yml)
thpg_fpv/             dev home folder (ignored): assets/ (converter output), libfpv/, cache/, screenshots/, reports/, config.ini
```

Settings live in resources, defaults in each resource's `Default`. The menu saves them to `config.ini` (`[settings]`) half a second after a change and loads them at startup; `THPG_*` overrides win, and screenshot runs skip both.

## Runtime

### Controls

| Key | Action |
| --- | --- |
| Space | switch drone / free camera |
| R | respawn the drone at its launch point; from the free camera, back to the drone there |
| M | spawn selection, from the drone or the free camera |
| Left, Right | spawn selection: previous / next segment |
| Space | spawn selection: spawn |
| F12 | anywhere: screenshot without our UI (libfpv's stays) into `screenshots\` in the home folder |
| Tab | free camera, dev builds: the debug menu, which lists the modes (reports, tagging, rebuilt normals, portal editor, light editor, zone mode, sound boxes, water sounds, spawn points). A click turns a mode on; in a mode, Tab closes it; the drone and spawn selection turn it off |
| X, C, Z | free camera, dev builds: toggle report mode, tagging mode, zone mode |
| F8 | libfpv's overlay: radio setup, quad, rates, camera and sound settings. Captures input while it wants it |
| W A S D, Q / E, Shift | free camera: fly, down / up, faster |
| Mouse, mouse wheel | free camera: look around, speed up / slow down |
| Esc | pause menu; pauses the simulation, other bindings are off (`menu::controls_active`) |

These are all; the menu's footer buttons show F8, Space and R, and the free camera's key guide its own. Everything else (exposure, sun, window mode) is in the menu. Report mode (X in free camera; `THPG_REPORT=1` starts in it, in free camera) has its own keys, see Reports; so do tagging mode (C), see Drone, the light editor, see Lights, zone mode, see Zone mode, and the spawn editor, see Spawns.

### Spawns

The app starts in spawn selection (`ui/spawn.rs`, `CamMode::Spawn`): the camera shows a segment from its view point, with a card at the bottom (previous / next segment, its name, a mark per segment, Spawn). Spawn (or Space) flies the drone from the segment's spawn point; R respawns there. M returns to it. Only segments with both a spawn point and a view are offered, in `spawns.json`'s order (the editor adds new ones at the end). The one last shown is saved in `config.ini` (`[spawn]`) and shown at the next launch, else the first; with none, an error is logged and the free camera opens at 0, 0, 0. There is no built-in fallback position. `THPG_CAM` / report mode start in the free camera.

They're saved to `data/world/spawns.json` (per segment: `spawn` position and yaw, `view` position, yaw and pitch; degrees). The spawn editor (Tab menu; `inspect/spawns.rs`), for the segment the camera is in: 1 places the spawn point just above the surface under the crosshair, facing the camera's way, 2 saves the camera as the view, 3 removes both.

### Drone

libfpv runs Betaflight on a simulated quad (its own physics thread at 1000 Hz). Radio, gamepad and keyboard input, the quad preset, rates, camera FOV and uptilt are libfpv's, set in its F8 overlay; F8 also offers installing its runtime.

- `fpv/ffi.rs` declares the C structs with size and offset asserts against `libfpv.h` (ABI 1). Coordinates use libfpv's preset 0 (X right, Y up, -Z forward), the same as Bevy, so poses and rotations pass straight through.
- World collision is libfpv's static surfaces: the render meshes per zone, minus materials tagged no collision (foliage, grass) and, with the menu's Wire collision off (the default), wires (hard to see, unfair to hit), loaded on a thread a second after the zones settle. Tagging mode (C) toggles the targeted material's tags and draws tagged materials in their colour: 1 no collision (red), 2 wire (green), 3 steps through high emissive (blue, `emissive.json`), low emissive (cyan, `emissive_low.json`) and neither, 4 no GI occlusion (yellow), 5 no sway (orange, live), 6 no sun shadow (pink, live; `world/casters.rs`, window glass; the GI bake is unchanged); each emissive level has its own strength (`render/gi/mod.rs`); both levels look as bright as the low one, the level only changes what goes into the lightmap. Collision reloads on a change of the first two, the lightmap on the others. Each world segment is its own material (segment index + 1), switched to no-collision while `world/zones.rs` has it off.
- `drone::tick` calls `fpv_drone_tick` with real time each frame and puts the camera at the frame's camera pose. The simulation pauses in free camera and in the menu.
- Our key bindings (Esc, Space, R, M) aren't forwarded to libfpv; other keys are, and everything while its overlay wants input. Esc closes the overlay before it opens our menu.
- The OSD and video feed are libfpv's (`fpv/video.rs`); the menu's Video effect picks Off, TRYP Digital (default) or libfpv; F8's camera effects apply only in libfpv mode, its OSD style in all.

### Rendering

- **GI** (`render/gi/`): one lightmap atlas for the whole map (8192 wide, 2 texels per metre) with indirect light in RGB and sky visibility in A; the sun's direct light stays live. Two seconds after the last zone loads, the placed meshes are cut into charts (curves unfolded flat, up to 40° between neighbouring faces), packed, and given lightmap UVs. The GPU path traces it in 128-texel tiles (sun, sky, emissive materials, placed lamps, 2 bounces; Vulkan ray queries, or a compute BVH), shading each texel with its interpolated vertex normal (the face's where a caster's leans away from it; smooth-shaded charts have texel centres on their corners), draws each texel's rays from a seed by its position (so faces that meet agree), denoises within each chart (smooth-shaded ones only across opposite neighbours, which keeps their gradients), and the result is read back once and cached. LOD shells receive light but don't block it. A change of the sun, the GI settings or the lamps rebakes and keeps the old image meanwhile; an emissive or no-GI-occlusion tag also lays the atlas out again. Turning GI off, or 4 in report mode, hides the lightmap and pauses the bake. The HUD shows a progress bar (its last block never lights) while it runs, or just the title "Loading lighting" while a saved bake is being read, and "Saving lighting cache" while a new one is written (menu: Show GI status).
  - `Inputs` and `Key` (`inputs.rs`) are what the cache is keyed by; `Key`'s layout is in every saved bake. `Settings` (`bake.rs`), `GpuLight` (`inputs.rs`), `TILE` (`atlas.rs`) and `emitter` (`geometry.rs`) are mirrored in `lightmap.wgsl`.
  - To check that a change keeps the output, run the two ignored tests in `bake.rs` before and after (`cargo test --release -- --ignored --nocapture --test-threads=1`, about 15 s): the benchmark prints a CRC per preset.
- **Video feed** (`fpv/video.rs`, `shaders/video.wesl`): post process after tonemapping, ported from libfpv's `fpv_video_gl3.h`. The signal is drawn into a ping-pong texture only on a new field / frame, then presented each frame. An analog OSD is built on the CPU into the signal; otherwise libfpv's OSD draw data goes on the overlay camera (hidden under the pause menu). TRYP Digital (`fs_tryp`, digital goggles after the game TRYP: smear, oversharpening, colour split, grain, round vignette) is a further pass after the lens, with libfpv's OSD rasterised by `fpv_osd_render_rgba` at half window size and baked in. The HUD still draws over the video. In WGSL, index arrays dynamically only as `var<private>`, not `const`.
- **Layered materials:** see Conversion. Their textures (`*_l.ktx2`, `*_ln.ktx2`) are loaded linear by `render/layers.rs`. They must never be glTF textures: Bevy's glTF loader loads every glTF texture as sRGB (normal maps aside), and a path loaded twice keeps whichever settings came first.

### Patched crates

`Cargo.toml` `[patch.crates-io]` vendors three crates; changes are marked "THPG patch". Drop them when Bevy moves on. `patches\<crate>-<version>.diff` holds each one's changes against the crates.io release (`src\` only), to reapply on a newer version (`git apply --3way` in a fresh copy); regenerate it after changing a patch.
- `patches/wgpu-core` (30.0.2): dedupes bind group merge / init per pass in `src/command/pass.rs`. Worth ~20% FPS; without it the render thread is the bottleneck.
- `patches/bevy_pbr` (0.20.1): one lightmap for every plain and layered map mesh, on its own UVs (`MAP_LIGHT_UV`, `MapLightmap`), without splitting batches (`src/render/mesh.rs`, `mesh_view_bindings.*`, `pbr_fragment.wesl`), whose sky visibility also occludes environment-map reflections and whose light also is what passes through a transmissive surface (`src/render/pbr_functions.wesl`); meshes with the `SWAY` attribute (foliage, flags, banners) move in a breeze (`src/render/sway.wesl`, see Conversion); cached shadow views skip their culling jobs (`src/render/gpu_preprocess.rs`); depth prepass and forward pass agree on alpha-tested geometry; `StandardMaterial` draws both faces in directional shadow passes, without its depth bias (`src/pbr_material.rs`).
- `patches/bevy_post_process` (0.20.1): bloom applies its threshold per sample before the first downsample's firefly (Karis) average (`src/bloom/bloom.wesl`); otherwise the average caps the sun near the sky's brightness and no threshold separates them. The first downsample also clamps to 0, not Bevy's 0.0001 floor, which added a haze to the whole image whatever the threshold, visible in dark scenes.

The DLSS viewport also applies to the transmission pass (`bevy_pbr/src/transmission/node.rs`). Motion blur scales its depth and velocity lookups to that viewport after upscaling (`bevy_post_process/src/motion_blur/`).

## Sound

The drone's sound is libfpv's (`fpv/audio.rs`). Each world segment also has an ambient loop (`world/ambience.rs`), picked by name in `data/world/ambience.json` (edited by hand), crossfaded (over 0.1 s in spawn selection); the game's own assignment isn't read. Sound boxes override it: the sound box editor (Tab menu; `inspect/sounds.rs`) draws them (1 at each of two opposite corners), 2 gives the box the next loop in `sounds\ambience`, 3 deletes it; saved to `data/world/sound_boxes.json`, the first box around the camera wins. The converter writes the ambient and water loops to `assets\sounds\ambience\` and `water\` from `STREAMS/STREAMALL.FSB.PS3` and `ZONES/GLOBAL_SFX_VRAM.PAK.PS3` (FSB3 holding MP3; names are cut at 30 characters). Nothing in either bank is named for leaves. The menu's Overall volume scales Drone volume and Environment volume.

Water sounds (`world/water_sounds.rs`) are points with a loop from `sounds\water` and a radius: stereo, panned by the direction from the camera, fading to silence at the radius, no Doppler, under Environment volume. In the water sound editor (Tab menu; `inspect/water.rs`): 1 places one at the camera, 2 gives it the next loop, 3 deletes it, 4 types its radius; saved to `data/world/water_sounds.json`. The bank's water loops decode two MP3 frames longer than their sound (the ambient loops decode exactly), so the app cuts the loop out of the middle and blends the seam.

## Reports

The user flags problems in the app: in report mode (dev builds only; X in free camera, or `THPG_REPORT=1`), 1 (texture / material) or 2 (object) report the surface under the crosshair and 3 the view, each with a typed description; GI is hidden on entering and 4 shows or hides it, so a report archives the (large) bake only when asked to. Each report appends a line to `thpg_fpv\reports\reports.jsonl` (camera, EV, sun, unlit, whether GI was shown; surface reports add zone, object node checksum, material key, point, UV, LOD) and saves `reports\<id>.png` (UI and outlines hidden). With `gi` false, `--screenshot` (also without GI) reproduces it; with `gi` true, `lighting_cache` is a copy of the bake in `reports\lighting\`, for `--screenshot out.png --gi <lighting_cache>` (it needs the same `lights.json`). The shot itself is F12's (`src/ui/capture.rs`). Tagging (C) and rebuilt normals share the crosshair and readout (`src/inspect/mod.rs`).

When asked to look at reports, read the latest lines and their screenshots. To reproduce one, run `--screenshot` with its lighting: `THPG_CAM` from `camera`, `THPG_EV` from `ev` (comma to dot), `THPG_SUN` from `sun`, `THPG_UNLIT=1` if `unlit`. Compare before and after a fix.

## Portals

A pair (`data/world/portals.json`: `size`, `one_way`, two `ends` with zone, position, yaw and `flat`) is two invisible squares in open space, upright or flat (facing up). `world/portals.rs` is all of the logic, for the drone and the free camera alike (the menu's Free camera can teleport turns off the latter's); libfpv isn't told of them. What enters the front of one end leaves the front of the other at its centre, its velocity and attitude turned by one rotation (`Crossing::turn`), whichever way the ends face. `drone::pass_portal` resets libfpv's drone to the exit. A zone set to off keeps its collision behind a nearby portal.

In the portal editor (Tab menu; `src/inspect/portals.rs`) the nearest end is selected: 1 moves it, 2 rotates it (A / D turn, W / S upright or flat), 3 resizes the pair, 4 places the entrance and then the exit, 5 toggles one-way, 6 deletes the pair. Shift is fine.

## Lights

In the light editor (Tab menu; `src/inspect/lights.rs`): 1 places a point light just off the surface under the crosshair (2 m ahead if there is none), 2 gives the selected one the next type, 3 moves it (the portal editor's keys), 4 deletes it; the nearest is selected. The types (`Kind` in `world/lights.rs`): `point` (yellowish), `spot_down` and `spot_up` (white), `white_point` (white, 30% of a point's strength). They're saved to `data/world/lights.json` and are not drawn or lit in real time: only the lightmap has them, rebaked when the editor closes. The bake adds their direct light, with ray-traced shadows, after denoising, and their bounce light in the path tracer. A lamp is a sphere (`LIGHT_RADIUS`) for soft shadows: each texel looks for 32 fixed points on it, leaving out those hidden from the lamp's centre, so a lamp against a wall isn't half dark; a spot's cone and bounce light use the centre. A grid (`render/gi/lamps.rs`) lists the lamps within range of each 8 m cell, so far lamps cost almost nothing. The point and spot intensities, the lamps' size and the spot's angle are constants in `render/gi/mod.rs`, like the emissive strengths and denoising passes; the range is a constant in `shaders/lightmap.wgsl`; each type's colour and brightness are in `world/lights.rs`. Shadows are as sharp as the lightmap (2 texels per metre).

## Zone mode

Zone mode (Z, or the Tab menu; `src/inspect/zones.rs`) is an inspection mode like the others: a panel with the row of `data/world/zone_display.json` for the zone the camera is in. Up / Down pick a zone, Left / Right set it off / LOD / full / both (full detail and the LOD shell together; LOD materials carry a depth bias, `LOD_DEPTH_BIAS` in `world/mod.rs`, so full detail wins where they overlap). Enter gives the camera's cell (outlined) to the picked zone, growing the grid if needed (saved to `data/world/zone_cells.bin`).

**Finding objects:** zones overlap spatially, so the object at a reported spot may belong to a neighbouring zone (the Monuments subway entrance also holds Washington Park bridge objects). Search scene objects and node arrays across the zones around the point. To inspect a zone in Python, `tools/thpg_files.py` reads PAKs and material records (slots, constants); the converted textures are in `thpg_fpv\assets\<zone>\textures` (`<key>.ktx2`, `<key>_l.ktx2`: RGBA8, zstd per level, largest level first once decompressed), the materials and nodes in the glb's JSON. A contact sheet of a material's slot textures is the quickest way to see what a shader does.

## Conversion

Per zone the converter writes `assets\<zone>\<zone>.glb` (objects that exist at level start), `<zone>_LOD.glb` (the distant LOD shell), `<zone>.col` (Havok collision) and `textures\*.ktx2`, and lists them in `assets\world.json` with the zone's origin and statistics. Every world segment (zone with a `_LOD` pack, 13) is converted, plus `Z_MUSEUM_INT`.

### Which objects exist

Scene objects without the created flag (`+8 & 0x40000`) are either props placed by nodes (`mastername`, see Placed props) or objects created later. Nearly all of the latter have a `CreatedFromVariable` (a script / progress variable): unlockable boats, trees, banners, event sets.
- They're exported when on in the default world: global script `4c763c30` (`PAK/QB.PAB.PS3`, LZSS-compressed like all script bodies) sets every such variable to its initial 0 or 1, which picks the default state of modifiable props (straight banner, upright billboard).
- Areas count as unlocked: the `area_unlock_*` structs list each area's unlocked-state variables (on) and locked-state ones (off).
- Variables referenced by a mission's scripts or nodes (`MISSIONS/*.PAK.PS3`) are mission sets (competition stages) and are left out unless on at start.
- `resolve_alternates` keeps, per group of alternate states (same bounds, different variable), the variable with the most nodes, and drops gated objects that duplicate one created at start.
- Bare trigger volumes (invisible walls closing locked areas, zone loaders) are left out.

The hand-picked lists are JSON in `data/convert/`, loaded by `src/convert/lists.rs` and built into the exe. Ids are the 8-digit hex checksums reports show. An edit that changes the output needs a `MAP_VERSION` bump.

Removed so the drone can fly freely (filtered before export, not hidden in the app):
- **Breakables** (`breakables()` in `rules.rs`): objects a zone script destroys with `Kill name = X`, directly or via a shared break script that kills `<name>`. About 280 objects: boarded-up holes, hatches, glass. `kept_breakables.json` keeps specific ones per zone (large windows the user wants solid).
- `ignored_objects.json`: `zones` holds objects no rule catches, mostly from the user's object reports (add report object checksums here); `named` the moving trains and trams; `numbered` the cash pickups and seagull flocks.
- `ignored_faces.json`: single triangles of objects otherwise kept, per zone (LOD shells' objects too), from a report's `object`, `material`, `triangle`. The indices are the game's: its triangle strips unrolled in order, degenerate joins skipped, as the glb keeps them. The Tasty Fish sign is in both Harbor and Bridge, painted differently, which flickered; only Bridge's is kept.
- `moved_objects.json`: offsets (metres, world axes) for geometry that intersects something or leaves a gap: a whole object, or `material` + `triangles` of one (numbered as in `ignored_faces.json`; shared vertices drag their neighbours along) or + `vertices` (the glb primitive's indices). `turn` swings it about a vertical hinge (`pivot` x, z; `degrees` counter-clockwise from above), for doors that are not placed props. Not LOD shells. A placed object moves in its master's own axes (world axes when unrotated), in all its placements.
- `opened_doors.json`: degrees added to a placing node's yaw. Hinged LevelObject doors turn 90° inward, the Lansdowne skatepark gate outward. Check the interior side at each entrance.
- `ignored_materials.json`: `materials` are reported meshes, left out in every scene including LODs (only the meshes go: their objects often hold street geometry too); `object_textures` (chalk goal markers) take the whole object. `textures` and `shaders`: see Skipped meshes.
- `special_shaders.json`: the shaders and textures exported differently (glazing, lamp panels, car paint, two-UV masks, opaque bases).

### Geometry and materials

- **LOD switching:** each zone has one LOD shell. Both scenes are written under a root node at the zone centre (the centre of the full-detail bounds), with vertices relative to it, so every mesh's origin is the zone centre. The app doesn't switch by distance: `world/zones.rs` reads which segment every 32 m cell of the world belongs to from `data/world/zone_cells.bin` (outside the grid the nearest edge cell's, so every point has a zone). The grid is static and hand-edited in zone mode; it was seeded from each 8 m cell's full-detail surface area per segment, then merged into 32 m cells by majority, and nothing regenerates it. Its run-length format is documented at `GRID_MAGIC`. Spawn selection draws every segment in full detail. Otherwise `data/world/zone_display.json` says, per segment the camera is in, whether each segment is off, its LOD shell, full detail or both (missing: only the own segment, in full). Without a grid everything draws in full detail.
- **Occluders:** the converter also lists each zone's `Occluder` nodes in `world.json` (`occluders`: quads the level designers placed inside buildings, 4 corners each, bottom two first). The app doesn't use them.
- **Zones that are part of a segment** (`PART_OF` in `src/convert/mod.rs`) have no LOD of their own. They are written around their segment's centre and listed with `lod_parent`, so they draw as part of that segment. `Z_MUSEUM_INT` holds the Air and Space Museum's glazed wings and interior. `Z_MUSEUMS` only has the stone blocks between them, so without it the building has open holes.

- **Textures are KTX2** (`textures::ktx2`): RGBA8 with a full mip chain, each level zstd-compressed, which Bevy loads as is (features `ktx2`, `zstd_rust`). Mips are 2×2 box filtered: colour in linear light, normal maps renormalised, cut-out alpha remapped per level to keep its level 0 coverage (else foliage thins out with distance): passing texels go to 0.75 or above, failing to 0.25 or below, so any cut-off between holds; a 4×4 ordered dither breaks ties where the pattern averages out (distant fences, else solid). `layers.wesl` samples with each UV set's own gradients (`textureSampleGrad`), and so does its prepass, so both pick the same mip. Samplers are trilinear with `Anisotropy` (menu, default 16x): `DefaultGltfImageSampler` for glTF textures, `world::sampler` for the layered ones; a change updates loaded textures in place.
- **Geometry** is world-space metres with Y up, the same as glTF (offset by the zone root). There is one node per scene object (named by its node checksum) and one primitive per mesh, with vertex colours in `COLOR_0` (byte / 255). The game's shaders multiply the diffuse by them; most are 0xFF, the rest paint shading and colour into surfaces.
- **Culling:** materials are one-sided unless flagged two-sided (`+0xCC & 0x8`: foliage, cables, light cards) or listed in `two_sided_materials` (`special_shaders.json`). The layered material culls back faces except in the sun's shadow pass, which draws both faces, so one-sided shells (roofless buildings) still cast shadows. Plain materials do the same through the `bevy_pbr` patch.
- **Textures** come from the zone `.tex` / `.tvx` and the shared packs `DATA\PAK\GLOBAL_ENV_TEX(_VRAM).PAK.PS3` and `GLOBAL_AD_TEX(_VRAM).PAK.PS3` (billboard and poster ads). Many zone materials use the shared packs and render untextured without them.
- **Material slot roles:**
  - W: world map, the zone's baked lighting atlas, 1024 px or larger. It reads the last UV sets and is exported as the occlusion texture on `TEXCOORD_1`. The app drops it again.
  - N: normal map (usage 1, DXT5nm, z rebuilt on export).
  - E: environment map (usage 4, unused).
  - L: layer. The diffuse comes first, then detail, blend and mask layers.
- **Blend modes** (`+0xD8`):
  - 0: opaque. Flag `+0xCC & 0x40`; vertex alpha blends between layers here, so it is not transparency.
  - 1: additive. Exported as alpha blend with alpha = brightness.
  - 3: alpha blend.
  - A non-zero alpha-test reference (top byte of `+0xE8`) becomes glTF MASK. Except flat see-through tints (the glass of the Monuments display cases): their uniform alpha passes the test everywhere, so they blend.
  - Alpha blends with a low reference (up to `BLEND_TEST_MAX`) stay BLEND but write depth, as in the game: the test drops clear pixels, so a self-overlapping blended mesh (the Slums brick shells over glass) still draws in order. The converter marks them with the glTF extras `depth_write`; the app's blend wrapper (`Unbindless`) turns depth writes on, and the layered shader discards clear pixels.
- **Rebuilt normals** (`normals.rs`): `data/convert/rebuilt_normals.json` lists affected prop masters and static (owner, material) pairs. The converter rebuilds their normals in local space, weighting by corner angle and smoothing across shared edges up to 60° (including UV and material seams). It splits vertices at creases and preserves triangle order. Foliage keeps its crown normals. Rebuilt normals mode (Tab menu) highlights the marked primitives (`extras.rebuilt_normals`) in purple.
- **Texture addressing:** `+0xEA` holds one byte per texture slot (up to the slot count, zero after): bit 0 clamps U, bit 1 clamps V, bit 2 is probably W; 0 wraps. Decals (USA on the museum plane) clamp; road paint and crosswalks wrap, sometimes on one axis only. Plain materials get matching glTF samplers; the layered shader clamps half a texel inside the edge, since its samplers repeat. Neither the GCM texture header nor `MATERIALLIBRARY.BIN.PS3`'s per-shader sampler states carry this (the library's states clamp only a few units, unrelated to the decals).
- **Cut-out masks:** many alpha-test and alpha-blend shaders take alpha from a separate greyscale layer, not from the diffuse.
  - The mask is the last layer before the world-map and env slots. Materials without a world map keep the slot filled, usually with a 32×32 white texture, so the per-shader world-slot count comes from the zone's other materials.
  - This was verified across all zones. Examples: `97aca7e4` LL+W → slot 1, `10ad1a74` LLL+W → slot 2, `e06b5bf4` LNLL+W → slot 3.
  - The mask is baked into the diffuse alpha (nearest sample, same UVs).
  - Not where the shader's recipe reads alpha without a mask: that slot is something else (the barrels' shine map).
  - A flat tint cut out by a mask on a UV set of its own (white railings; a recipe with no other layers) becomes a white texture with the mask as alpha, on the mask's UV set, so it casts shadows (the layered prepass lacks UV sets 2 and 3).
  - Except where the shader's recipe reads alpha from the diffuse itself: a diffuse without alpha then makes the plain export opaque (the last layer is a detail map, e.g. `7afef488`, a Boston City ledge).
  - `opaque_textures` (`special_shaders.json`) lists diffuses whose alpha isn't transparency (the Air and Space Museum's marble floor, which shares its glass shader `6c12d228` with the windows).
- **Lightbulbs** (`export/bulbs.rs`): `data/convert/lightbulb.glb` (its first mesh; origin at the mount, +Y out; the node's transform is ignored) is added to every wall lamp object, one per socket base, facing its cage (base / cage materials `cb149c55` / `65a53196` in Washington Park bridge, `8f7f45bf` / `86c90994` in the Secret zone). Its material `c4a10000` is ours, warm white, listed in `emissive.json`. The game drew these lamps with a lens flare instead.
- **Placed props** (benches, lamp posts, trees, bushes, planters): hidden "master" objects modelled around their own origin, placed by `levelgeometry` nodes with a `mastername`, `pos`, `angles` (pitch X, then roll Z, then yaw Y: `Ry * Rz * Rx`) and `scale`. Every placement created at start (or by a variable, see Which objects exist) becomes a glTF node sharing the master's mesh (`instances` in the stats). `levelobject` nodes (such as the harbour fountain globe) work the same way: their scene object of the same name is modelled around its own origin, even when flagged created, and is placed by the node. Placements are named by their node's name checksum (what object reports and `ignored_objects.json` use).
- **Traffic lights and pedestrian signals** (`street.rs`) are in no zone: `ZONES\Z_VEHICLES.PAK.PS3` holds their master objects and the `levelgeometry` nodes placing them all over the map. Each placement goes to the segment with the nearest level geometry (the pole or arm it hangs on) and is exported into its glb like a placed prop, named by its node checksum. Their materials are made matte: the game blends them and they have an environment map, as glass does, but they are opaque.
- **Knockable props** (`models.rs`: chairs, tables, cones, trash cans, boxes) are `gameobject` nodes whose `type` names a model: a scene of its own (`.mdl`, `.tex`, and vertices `.mdv` in the VRAM pak; the main pak's `.mdv` is not them) in a zone's pak or `ZONES\GLOBAL` (data in its `.PAB`), taken from the first archive holding its vertices. They are exported as placed props, fixed: the game's physics isn't copied. Models whose longest side is under `MIN_SIZE` (0.5 m: cans, bottles, cups, litter) are left out. Three placed types have no model in the game files. Each model's materials are cached on their own, as models reuse material names for different textures.
- **Car paint** (`paint` in `special_shaders.json`, shader `c03a5953`): the diffuse's alpha is the paint mask, not transparency. The plain export bakes `lerp(tint, texture, alpha)` into an opaque `<tex>_p<material>.ktx2` and drops the vertex colours (not a multiplier in this shader).
- **Material constants** (`+0x100` up to the texture keys, f32×4): in most shaders `+0x110` is an RGBA tint and `+0x120` holds per-layer UV scales, the diffuse's first. The converter applies the tint as the base colour factor and scales UV0 by the diffuse scale, but only for shaders whose materials show that pattern (tints all within 0-1, some scales above 1).
- **Diffuse slot:** the slot the material library names `Pass0Diffuse` (the shader's sampler order, `samplers` in `data/convert/shader_recipes.json`), even a flat placeholder (the surface is then a flat tint, e.g. metal, cloth; with an environment map it's exported glossy, as glass or polished metal; not a terrain shader's `WetCube`, which reflects only where its `WetMask` paints wet patches). Shaders the library doesn't describe use the first layer slot, or the first real layer after normal maps. Meshes with one UV set per slot read the diffuse's own set.
- **Layered materials** (`data/convert/shader_recipes.json`, read by `src/convert/recipes.rs`): most terrain and many other shaders compose their diffuse from a base texture and up to three layers, each lerped over it by `layer alpha × tint alpha × mask × vertex alpha`, then multiplied by the vertex colour. Every layer and mask has its own UV set, scale and tint from the material constants (base tint `+0x110`, base scales `+0x120`, layer *i* tint `+0x140 + 0x20·i`, then its scales: x colour, y mask). Leaf overlays cut out by `leaf alpha × a mask on another UV set`, which is what makes leaves lie in patches. The converter writes the recipe into the glTF material extras (`thpg_layers`, textures as linear `*_l.ktx2` and `*_ln.ktx2` files the glTF doesn't list: Bevy's glTF loader loads every glTF texture, as sRGB unless a material uses it as a normal map, and a path loaded twice keeps whichever settings came first) and the mesh's raw UV sets 0-3 (UV sets 2 and 3 in `TANGENT`); the normal map (`Pass0Normal`) goes along on its own fetch's UV set and tiling, decoded like the layers (often `m_psPass0Tiling.y` or `m_psNormalTiling`, not the diffuse's), with a tangent frame from screen-space derivatives (`TANGENT` carries UV sets; the game's maps are +x along +u, +y along +v, which its stored vertex tangents confirm); the app draws them with `src/shaders/layers.wesl`, an extension of the standard PBR material. It is bindless, like the standard material, so the many layered materials still batch; a recipe only blends where it can fade (alpha below 1, vertex alpha, soft texture alpha or a soft mask: blob shadows, stains), else it is a cut-out, and blended draws can't batch.
  - Recipes are checked per material, falling back to the plain export when they don't fit: the base must be the material's diffuse slot (not a normal map) and, for opaque materials, not far blurrier on its UV set than on UV 0; layer slots the material fills with something else are dropped, and so are colour layers on world-map-coarse UV sets (over `WORLD_UV_METRES`), which would paint one flat colour. Layers masked on UV sets the mesh doesn't carry (above 3) are dropped too, unless the mask is a white placeholder (then no mask). A flat placeholder base (a tint) stays layered when detail layers or a blended decal's mask shape it (painted quarter pipes, blob shadows); otherwise, and with an environment map (glass, metal), the plain export draws it.
  - The table is generated by `tools/shader_recipes.py` from the game's own fragment programs. The game's material library (`DATA/FXFILES/MATERIALLIBRARY.BIN.PS3`, parsed by `tools/material_library.py`) holds every shader's fragment program with named uniforms and their material addresses. RPCS3 logs the programs it runs as GLSL with "Log shader programs" (config.yml, Video) and caches the raw RSX ucode; with the constants zeroed, the library program finds its logged GLSL; texture units map to material slots by the program's sampler declaration order, and colour chains read through a specular sampler are redirected to the diffuse texture whose alpha masks them, (preferring colour-writing compiles, `_MRT_BUFFERS_COUNT` > 0, and the one whose destination registers follow the ucode). `tools/fpsym.py` evaluates the GLSL symbolically into the recipe, and each constant it reads becomes the material address the library names for it. Each fetch's UV set is then traced through both programs' ucode (`tools/uv_routes.py`): vertex programs don't always pass In.UV2N on to tcN.xy. A recipe reading an input past the fourth is renumbered to the inputs it uses, which the mesh's four UV sets then carry. Shaders without a recipe keep the plain export.
  - The colour output is RPCS3's `#define col0` register (`h0` or `r0`; programs writing `r0` use `h0` as a temporary). Environment cube maps are bound to the last texture unit wherever their slot is in the material, so units from the env slot on map to the next slot. Glazing shaders sum per-layer alphas; the base's own term (texture × tint × vertex alpha) is its alpha. Glazing shaders (`glaze`: `f4e6db51`: the Washington Park bridge dome, Love Park grates; `6c12d228`: the Slums glass shells) compute alpha as base alpha × (fresnel + 1 − the environment reflection's mask): the mask goes out as a `glaze` layer, and `layers.wesl` scales alpha by (2 − mask), so frames are opaque and panes keep the base alpha; panes (where the base alpha is below 1: opaque walls use these shaders too) also reflect more than clear glass. In `solid_layers` shaders (`6c12d228`) colour layers also add their weight to alpha (`solid`) and draw matte (a brick wall over the glass). Other shaders' reflection masks are specular masks. The Slums blocks' glazing shells (`cutout_glazing`) are drawn as cut-outs instead: as blends their walls drew out of order. Intact panes are solid, broken ones holes onto the interior. Glass shaders (`glass` in `special_shaders.json`) blend in the game's display space: `layers.wesl` converts their alpha (^2.2) for linear blending, else panes look opaque. Lit layer chains may lerp the base with its environment reflection under the specular term; that reflection counts as a layer without mesh UVs. A base outside any lerp takes its tint from the constants it is multiplied by. The plain export reads the same base tint and UV scale as the recipe. The game draws `unlit` shaders (`special_shaders.json`, `295d9c09`) without lighting, so their darkening tints are painted-in shading: the converter brightens them (hue kept, at most twice in gamma space), since the app lights them. Their vertex colours are painted shading too: where tint × vertex colour is darker than half (linear), the converter lifts the vertex colour to it. That ignores the texture, so foliage on these shaders is then evened out: each material's vertex colours are scaled to bring its mean diffuse × tint × vertex colour towards one linear luminance (`BRIGHTNESS` 0.04, `STRENGTH` 0.75 in `even_foliage`, `export/mesh.rs`).
- **Water:** shaders with only normal maps and an environment map. Exported as a dark glossy blend with the game's normal map, tiled every 4 m. The app draws level water (rise under 5% of its width) with `water.wesl` (procedural waves flowing along long water, the bed through it, screen-space reflections); sloped water (fountains, falls) is drawn by `water_flow.wesl`. Sloped water is in the lightmap (it receives, but doesn't block), so it doesn't reflect the sky under a roof: below 60% sky visibility the lightmap's light fades in instead. Water shaders `2858c985` / `64f42bb4` carry their constants in the extras `water` (flow: two normal maps' UV velocities, bump scales, colours, alpha, flow map `*_l.ktx2`): the two normal maps scroll by them (each its sign picked per surface so the pattern runs downhill; level parts take the sign of most of their mesh's slopes), bent by the flow map, over the refracted scene behind (transmissive), tinted as clear shallow water; the game's colours and alpha are unused. Shaders `e2d4e7a3` (layered sheets: falls, fountain curtains) and `d825b71c` (LED signs, tickers) scroll and wobble their base UVs by `thpg_layers.wibble` (velocity, amplitude, frequency, phase per axis). The sheets' alpha is scaled to 20% (`WIBBLE_ALPHA`), so the white foam stays see-through.
- **Puddles** (`render/puddles.rs`): shallow level water that should look good up close and needs GI. `data/world/puddles.json`, edited by hand and read when the app starts, lists their material names per zone, as reports show them (`water_...`). They are drawn by `water.wesl` with a pool's slow waves, like other level water, but are clear (a faint tint, no colour with depth) and in the lightmap: under a roof its light is reflected instead of the sky. Not for large water (rivers, the harbour), which would fill the atlas. A see-through sheet over one (the two museum pools had them) goes into `ignored_materials.json`.
- **Foliage:** no-collision materials (`data/tags/no_collision.json`) with a cut-out are foliage (extras `foliage`). Per object, cards are grouped into plants by nearness (k-means splits rows of trees) and get the normals of an ellipsoid around their plant (`foliage.rs`), so crowns shade as volumes; the app draws them matte, both faces alike, with some light through from behind (from the lightmap where there is one, `bevy_pbr` patch); they receive the sun's shadows on that side too (`TransmittedShadowReceiver`), or it shines through leaves indoors. Direct sun ignores which way their normal faces (`bevy_pbr` patch, told apart by that flag): it falls as if head on, on a gentle ramp from the sun's side to the far one, since Lambert cuts each plant in two along N.L = 0. In the bake, foliage receives light but neither blocks nor bounces it. A surface that doesn't block (foliage, LOD shells) sends its rays out through the back of what covers it, or card ends buried in soil bake black and bleed up the card; it also never faces down in the bake, or a plant's lower half looks into the void under the soil.
- **Wind:** foliage, flags and banners carry a four-float vertex attribute `_SWAY`, loaded as `bevy::pbr::SWAY`. Foliage: how far the vertex may move, from its plant (`foliage.rs`: none at the foot, most at the top). Flags and banners (`data/convert/cloth.json`, `export/cloth.rs`): each vertex of the game's mesh gets its reach along the sheet's normal and the wave over the sheet; flags are held at their texture's low U edge (`hung_flags` along their slanted top), banners along their top, the tall ones swinging as one piece instead of rippling; `billows` ones move like the widest banners and `reach` scales how far single materials move. Rigid and indoor signs aren't listed. `sway.wesl` (`bevy_pbr` patch) is the breeze; the forward and prepass vertex shaders and `layers.wesl` move only where a vertex lands on screen (and the motion vectors), so the lightmap stays at rest; cloth also tilts its normal with the wave. Shadows stay still (the sun's cascades are cached), as do collision and GI. Cloth still collides at rest. Materials tagged no sway get `MeshTag` 1 (`world/wind.rs`) and stand still.
- **Skipped meshes** (counted as `unsupported` in the stats):
  - **Blended decals without a usable alpha:** alpha-blended layers whose alpha comes from neither the texture, a mask nor vertex alpha would draw as solid squares.
  - **Puddle overlays** (`shaders` in `ignored_materials.json`, shader `7b278ef6`): only normal, environment and reflection maps; they drew as opaque patches of sky.
  - **Light effects:** additive materials (light shafts, cones, flares, glows), in every zone, which showed as solid blobs. Except `opaque_additive` shaders (`295d9c09`, lamp panels) and `opaque_materials` (the Monuments display cases' insides and shelves, `73729ebd` / `daecabf1`), exported as plain opaque one-sided materials. `lamp_tubes` (the strips inside the Boston City hanging lamps, `3ba3656f`) become flat white, in `emissive_low.json`. Also `textures` in `ignored_materials.json`: the soft glow cards, a flare card and the museum tunnels' light shaft cards: materials drawn only with them (2c794494 is also a shared reflection cube map, which stays).
  - **Shader `e06b5bf4` cut-outs** (`two_uv_mask`) when no layer recipe covers them: the leaf overlays' mask is on its own UV set, which a plain glTF material can't express. With the recipe table they're drawn as layered materials.

## Water jets

`data/world/water_jets.json`, edited by hand and read when the app starts (no map conversion; a dev build only needs a restart, a release exe a rebuild): `jets` places each jet (zone, kind, the position of its foot), `kinds` says what each kind is made of. All of it is in the JSON: no jet is added or left out in code. `render/particles.rs` documents the fields; a jet whose kind doesn't exist is logged and not drawn.

A kind is a stack of emitters, `height` metres above the foot: a narrow column (spread 1°, no gravity, `spray`), a wide spray puff at its top (`spray`) and falling `drops`. The values were read from the game's `ParticleObject` nodes (in a zone pak's further `.nqb` entries), which nothing reads any more. The two textures are standalone images (`.imv`, square DXT5) in `ZONES\GLOBAL_VRAM.PAK.PS3`, written to `assets\particles\` by the converter (`convert/particles.rs`).

The app (`render/particles.rs`, `particles.wesl`) draws one quad per particle, all state computed from the time in the vertex shader, alpha blended (`Blend`), lit like a white surface of the scene, by the sky (the atmosphere's environment map, unoccluded, GI or not) and by the sun, dimmed by the atmosphere and its shadows (`SUN`); columns are upright cards. Alpha is scaled by `OPACITY` (blending in linear light makes the stacked sprites read denser than in the game). A jet shows with its zone's full detail; no collision, no lightmap.

## Format notes

- **Node arrays:** unnamed struct items are flags (`CreatedAtStart`, `TrickObject`, ...). The QB reader keeps them as a set (`qb::Struct::flags`); a node can have several.
- **Recipe alpha mismatch:** when a recipe's alpha mask slot holds an environment or normal map in a material (e.g. lamp bases, 79c365f2 on 8fdebe0d), that program variant writes something else to alpha. The base texture's alpha is used as the cut-out instead.
- **Vertex colour** bytes are 0-255 with 0xFF = 1.0 (not 0x80). The game multiplies by them, and by tints, in gamma space; the converter exports both linear so the result matches.
- **RSX fragment ucode** (RPCS3's `shaders_cache\raw\*.fp`): 16-byte instructions, each word halfword-swapped. Opcode `(w0 >> 24) & 0x3F`, texture unit `(w0 >> 17) & 0xF`, last instruction `w0 & 1`. Texture fetches: 0x17 TEX, 0x18 TXP, 0x19 TXD, 0x2E TXL, 0x30 TXB. An operand of type 2 (`w & 3`) reads an inline constant: the next 16 bytes, four floats in the same halfword-swapped layout. Units 12-15 are the engine's noise and shadow maps.
- **RPCS3 GLSL logs** use `tcN` for texture coordinate registers (UV set `2N` in `.xy`, `2N+1` in `.zw`) and `tc7` / `diff_color` for the vertex colour. Most vertex programs pass the inputs straight through (`tcN.xy` is `In.UV2N`, `.zw` is `In.UV2N+1`), but not all (see Layered materials). Meshes store only the `In.UVk` their vertex program reads, packed (`uv_inputs`, from the library's vertex program parameters); the converter unpacks them, so recipes index inputs, not stored sets.

## Known issues and ideas

- **Shaders without recipes:** 5 of 86, drawn with the plain export: `00000000` (not in the material library), `35a9b5d3` and `42ae8545` (program never logged), `8d27dfba` and `fa20ef2c` (several logged programs fit and decode differently).
- **Rejected recipes:** roads (`739ee1f9`, `a45c7090`, `a699384e`) decode with a cloud-noise detail texture as the base, so the guards reject them and road markings are missing. The diffuse there is probably a product (`diffuse × detail`), which `fpsym.describe_colour` doesn't accept yet (it wants one texture per colour). Supporting multiplied detail layers in the recipe and in `layers.wesl` would fix these and likely other surfaces.
- **Vertex programs** aren't decoded beyond their UV inputs. Overlay shaders whose base UV set is far coarser than the texture (leaves) fall back to UV 0.
- **Glass and reflections:** only the sky reflects (atmosphere environment map, occluded by the lightmap's sky visibility; level water other than puddles isn't in the lightmap). Screen-space reflections or a reflection probe would help glass, water and polished floors.
- **Layered cut-outs on UV sets 2-3** cast no shadows: the prepass carries only UV sets 0 and 1 (`layers_prepass.wesl`).
- **Performance:** tree shadows cost about 1.5 ms, water filling the screen about 1 ms (its 32-step reflection march, off at Low water quality).
- **Additive light shafts** are skipped. Drawing them needs an additive material in the app.
- **Scrolling textures:** waterfall sheets, fountain water and signs are animated (rotating signs, constant `0x180` of `d825b71c`, aren't), and the Harbor fountain globe turns (`world::SPINNING`); river foam is still static.
