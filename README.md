# THPG Drone

A drone demo over the open world of Tony Hawk's Proving Ground (PS3), built with [Bevy](https://bevyengine.org).
The map is converted from your own copy of the game. No game data is included in this repository.

## Requirements

- Tony Hawk's Proving Ground (PS3), extracted, for example an RPCS3 game folder
- [Python 3](https://www.python.org/downloads/) (standard library only)
- [Rust](https://rustup.rs)

## Usage

```powershell
.\scripts\convert.ps1 -Game "C:\path\to\Tony Hawk's Proving Ground"   # once; the path is remembered
.\scripts\build.ps1
.\scripts\run.ps1
```

- **convert** writes the map into `assets\`. `-Game` can point at the game folder, `PS3_GAME`, `USRDIR` or `DATA`. It is stored in `.game-path`, so later runs need no arguments. By default every world segment (each zone with a `_LOD` pack, 13 in total) is converted, plus `Z_MUSEUM_INT` (see Conversion); `-Zones` picks others. The camera starts in Lansdowne.
- **build** compiles the app (release).
- **run** builds if needed and starts the app. `run.ps1 --screenshot shot.png` saves a screenshot once the map has loaded (auto exposure adapts faster in this mode), then exits. `THPG_CAM="x,y,z,tx,ty,tz"` sets the start view, `THPG_EV=1.5` the start exposure compensation (default -1). The frame rate is shown top right; `THPG_FPS_LOG=<seconds>` logs it every second and quits after that long, `THPG_PROFILE=1` logs Bevy's render pass timings.

In the GitHub Copilot app, the Run button calls `run.ps1`; Build and Convert map are also available (`.github/github-app.yml`).

### Controls

| Key | Action |
| --- | --- |
| W A S D, Q / E | fly, down / up |
| Shift | fly faster |
| Right mouse (hold) or M | look around |
| Arrow keys | move the sun |
| L | LOD mode: auto / full detail / LOD shells |
| + / - (or numpad) | exposure compensation, 0.5 EV steps |
| U | unlit view, for checking textures (`THPG_UNLIT=1` starts in it) |
| F, then 1 or 2 | report the surface under the crosshair: 1 texture / material, 2 object, then type a description (Enter saves, Esc cancels). Appends to `reports\reports.jsonl` (zone, object, material key, point, UV, camera) and saves `reports\<id>.png` |

## Layout

```
converter/            Python converter (stdlib only)
  convert.py          entry point
  thpg/pak.py         PAK archives, QB checksums
  thpg/qb.py          QB reader (node arrays: spawn point, prop placements)
  thpg/textures.py    .tex / .tvx, DXT decoding, PNG writing
  thpg/scene.py       .scn materials and scene objects, .scv meshes
  thpg/gltf.py        .glb writer
  thpg/export.py      zone -> glTF export and material rules
  thpg/shader_recipes.py  generated: layered material recipes per shader
src/                  Bevy app: world loading and LOD switching, layered materials, sky and sun, camera, HUD,
                      screenshot, report tool
tools/                shader recipe extraction from RPCS3 shader logs (not needed to convert)
scripts/              convert / build / run
assets/               converter output (generated, not committed)
```

## Conversion

Per zone the converter writes `assets\<zone>\<zone>.glb` (objects that exist at level start), `<zone>_LOD.glb` (the distant LOD shell) and `textures\*.png`, and lists them in `assets\world.json` with the zone's spawn point, centre and radius.

- **LOD switching:** each zone has one LOD shell. Both scenes are written under a root node at the zone centre (the centre of the full-detail bounds), with vertices relative to it, so every mesh's origin is the zone centre. The app gives each mesh a Bevy `VisibilityRange`: full detail within `radius` (horizontal half-diagonal) + 150 m of the centre, then a 40 m dithered crossfade to the LOD shell.
- **Zones that are part of a segment** (`PART_OF` in `export.py`) have no LOD of their own. They are written around their segment's centre and listed with `lod_parent`, so they fade out with the segment's full detail. `Z_MUSEUM_INT` holds the Air and Space Museum's glazed wings and interior. `Z_MUSEUMS` only has the stone blocks between them, so without it the building has open holes.

- **Geometry** is world-space metres with Y up, the same as glTF (offset by the zone root). There is one node per scene object (named by its node checksum) and one primitive per mesh, with vertex colours in `COLOR_0` (byte / 255). The game's shaders multiply the diffuse by them; most are 0xFF, the rest paint shading and colour into surfaces.
- **Textures** come from the zone `.tex` / `.tvx` and the shared `DATA\PAK\GLOBAL_ENV_TEX(_VRAM).PAK.PS3`. Many zone materials use the shared pack and render untextured without it.
- **Material slot roles:**
  - W: world map, the zone's baked lighting atlas, 1024 px or larger. It reads the last UV sets and is exported as the occlusion texture on `TEXCOORD_1`. The app drops it again.
  - N: normal map (usage 1, DXT5nm, z rebuilt on export).
  - E: environment map (usage 4, unused).
  - L: layer. The diffuse comes first, then detail, blend and mask layers.
- **Blend modes** (`+0xD8`):
  - 0: opaque. Flag `+0xCC & 0x40`; vertex alpha blends between layers here, so it is not transparency.
  - 1: additive. Exported as alpha blend with alpha = brightness.
  - 3: alpha blend.
  - A non-zero alpha-test reference (top byte of `+0xE8`) becomes glTF MASK.
- **Cut-out masks:** many alpha-test and alpha-blend shaders take alpha from a separate greyscale layer, not from the diffuse.
  - The mask is the last layer before the world-map and env slots. Materials without a world map keep the slot filled, usually with a 32×32 white texture, so the per-shader world-slot count comes from the zone's other materials.
  - This was verified across all zones. Examples: `97aca7e4` LL+W → slot 1, `10ad1a74` LLL+W → slot 2, `e06b5bf4` LNLL+W → slot 3.
  - The mask is baked into the diffuse alpha (nearest sample, same UVs).
- **Placed props** (benches, lamp posts, trees, bushes, planters): hidden "master" objects modelled around their own origin, placed by `levelgeometry` nodes with a `mastername`, `pos`, `angles` (yaw Y, pitch X, roll Z) and `scale`. Every placement created at start becomes a glTF node sharing the master's mesh (`instances` in the stats).
- **Material constants** (`+0x100` up to the texture keys, f32×4): in most shaders `+0x110` is an RGBA tint and `+0x120` holds per-layer UV scales, the diffuse's first. The converter applies the tint as the base colour factor and scales UV0 by the diffuse scale, but only for shaders whose materials show that pattern (tints all within 0-1, some scales above 1).
- **Diffuse slot:** the first slot when it is a layer, even a flat placeholder (the surface is then a flat tint, e.g. metal, cloth; with an environment map it's exported glossy, as glass or polished metal). Shaders starting with normal maps use their first real layer. Some normal maps lack the usage byte and are recognised by their colours. Meshes with one UV set per slot read the diffuse's own set.
- **Layered materials** (`shader_recipes.py`): most terrain and many other shaders compose their diffuse from a base texture and up to three layers, each lerped over it by `layer alpha × tint alpha × mask × vertex alpha`, then multiplied by the vertex colour. Every layer and mask has its own UV set, scale and tint from the material constants (base tint `+0x110`, base scales `+0x120`, layer *i* tint `+0x140 + 0x20·i`, then its scales: x colour, y mask). Leaf overlays cut out by `leaf alpha × a mask on another UV set`, which is what makes leaves lie in patches. The converter writes the recipe into the glTF material extras (`thpg_layers`, textures as linear `*_l.png`) and the mesh's raw UV sets 0-3 (UV sets 2 and 3 in `TANGENT`); the app draws them with `src/layers.wesl`, an extension of the standard PBR material. It is bindless, like the standard material, so the many layered materials still batch; a recipe only blends where it can fade (alpha below 1, vertex alpha), else it is a cut-out, and blended draws can't batch.
  - Recipes are checked per material, falling back to the plain export when they don't fit: the base must be the material's diffuse slot (not a normal map or flat placeholder) and, for opaque materials, not far blurrier on its UV set than on UV 0; layer slots the material fills with something else are dropped. Layers whose texture or mask has a transparent or black border are decals and drawn once instead of tiled (as the game's clamped samplers do).
  - The table is generated by `tools/shader_recipes.py` from the game's own fragment programs: RPCS3 logs them as GLSL with "Log shader programs" (config.yml, Video) and caches the raw RSX ucode, whose inline constants identify the material each was first drawn with. `tools/fpsym.py` evaluates the GLSL symbolically into the recipe. Shaders that never showed up in the log keep the plain export.
- **Water:** shaders with only normal maps and an environment map. Exported as a dark glossy blend with the game's normal map, tiled every 4 m; the app scrolls it.
- **Skipped meshes** (counted as `unsupported` in the stats):
  - **Blended decals without a usable alpha:** alpha-blended layers whose alpha comes from neither the texture, a mask nor vertex alpha would draw as solid squares.
  - **Scrolling-texture shaders** (`SKIPPED_SHADERS`: waterfalls and fountains).
  - **Light shafts and beams:** additive materials with flag `+0xCC & 0x20`, in every zone. glTF has no additive blending, so they showed as solid blobs.
  - **Shader `e06b5bf4` cut-outs** (`TWO_UV_MASK_SHADERS`) when no layer recipe covers them: the leaf overlays' mask is on its own UV set, which a plain glTF material can't express. With the recipe table they're drawn as layered materials.

## Development notes

### Workflow

- **Checking textures:** report bad surfaces in the app (F), then reproduce each from its saved `camera` with `THPG_CAM` and `--screenshot` (lit, or `THPG_UNLIT=1`) after a fix. A screenshot run takes about 4 s and is killed after 10 s (`WATCHDOG_SECS` in `src/screenshot.rs`). Don't minimise the window: a minimised window stops rendering, and the run then only ends by the watchdog.
- **Inspecting materials:** `SceneExport(files, vram, global_textures(data_dir), tmp_dir)` from `converter/thpg/export.py` gives the materials (`.materials`, with slots, roles, constants) and textures of a zone; `S.objects(e.scn)` and `S.decode_mesh` give the meshes. Dumping a material's slot textures side by side (contact sheet) is the quickest way to see what a shader does.
- **Performance:** compare `THPG_FPS_LOG` runs. For detail, build with `cargo build --release --features bevy/trace_chrome` and run from a scratch folder: it writes a `trace-*.json` (hundreds of MB) to the working directory.
- **Line endings:** everything is LF (`.gitattributes`). When editing through PowerShell, write files as UTF-8 without BOM and with `\n` only; Windows PowerShell's `Set-Content -Encoding utf8` adds a BOM.

### Data format notes

- The THPG-Mods repository (the THPG model swap project, `..\THPG-Mods\README.md` next to this checkout) documents the scene, skin, `.tex` and node-array formats in more depth. Its `cache\names_pg.json` maps checksums to names (node keys, node flags, classes), which makes node arrays readable.
- **Node arrays:** unnamed struct items are flags (`CreatedAtStart`, `TrickObject`, ...). The QB reader keeps them as a set under `qb.FLAGS`; a node can have several.
- **Scene objects** without the created flag (`+8 & 0x40000`) are either props placed by nodes (`mastername`, see Placed props) or objects created later by scripts. Only the former are exported.
- **Vertex colour** bytes are 0-255 with 0xFF = 1.0 (not 0x80).
- **RSX fragment ucode** (RPCS3's `shaders_cache\raw\*.fp`): 16-byte instructions, each word halfword-swapped. Opcode `(w0 >> 24) & 0x3F`, texture unit `(w0 >> 17) & 0xF`, last instruction `w0 & 1`. Texture fetches: 0x17 TEX, 0x18 TXP, 0x19 TXD, 0x2E TXL, 0x30 TXB. An operand of type 2 (`w & 3`) reads an inline constant: the next 16 bytes, four floats in the same halfword-swapped layout. Units 12-15 are the engine's noise and shadow maps.
- **RPCS3 GLSL logs** use `tcN` for texture coordinate registers (UV set `2N` in `.xy`, `2N+1` in `.zw`) and `tc7` / `diff_color` for the vertex colour. They don't include the vertex program, so a recipe assumes `tcN` carries the raw UV sets.

### Known issues and ideas

- **Shaders without recipes:** 24 of 86 shaders never appeared in the shader log (for example `954bf282`, two of whose Museums materials are mis-mapped). A longer RPCS3 session with logging on, covering more of the map (interiors, bridges, Harbor), then re-running `tools/shader_recipes.py`, would cover more. Clear the game's shader cache first, or nothing new gets logged.
- **Rejected recipes:** roads (`739ee1f9`, `a45c7090`, `a699384e`) decode with a cloud-noise detail texture as the base, so the guards reject them and road markings are missing. The diffuse there is probably a product (`diffuse × detail`), which `fpsym.describe_colour` doesn't accept yet (it wants one texture per colour). Supporting multiplied detail layers in the recipe and in `layers.wesl` would fix these and likely other surfaces.
- **Vertex programs** aren't decoded. A shader whose vertex program moves or scales UV sets gets wrong coordinates; the blurry-base guard catches some of these.
- **Texture addressing:** the game's per-texture wrap and clamp states aren't known. Decals are guessed from transparent or black texture and mask borders.
- **Mipmaps:** the converter writes only the base level, and Bevy doesn't generate mipmaps, so distant tiled surfaces shimmer and sample slowly. The `.tvx` data likely holds the game's mip levels.
- **Glass and reflections:** only the sky reflects (atmosphere environment map). Screen-space reflections or a reflection probe would help glass, water and polished floors.
- **Lighting:** the game's baked lighting (world maps) is dropped; without GI, shaded areas are flat. Using the world maps as lightmaps, or adding GI, would bring back much of the game's look.
- **Missing objects:** some trees (Monuments, around (-22, 6, 229)) don't appear yet. Check their nodes' flags and `mastername`.
- **Cut-out layered materials** cast no shadows, since the shadow pass draws the base material without the cut-out. A prepass shader for `layers.wesl` would fix it.
- **Additive light shafts and waterfalls** are skipped. They need an additive or scrolling material.
