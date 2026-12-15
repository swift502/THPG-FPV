# THPG Drone

A drone demo over the open world of Tony Hawk's Proving Ground (PS3), built with [Bevy](https://bevyengine.org).
The map is converted from your own copy of the game. No game data is included in this repository.

## Requirements

- Tony Hawk's Proving Ground (PS3), extracted, for example an RPCS3 game folder
- [Python 3](https://www.python.org/downloads/) (standard library only)
- [Rust](https://rustup.rs)
- For DLSS (renders on Vulkan; NVIDIA RTX GPU): the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home) (`VULKAN_SDK`), [LLVM](https://github.com/llvm/llvm-project/releases) (`LIBCLANG_PATH` = its `bin` folder), and the [NVIDIA DLSS SDK v310.9.1](https://github.com/NVIDIA/DLSS/tree/v310.9.1), cloned with its license accepted (`DLSS_SDK` = its folder). The build copies the DLSS DLLs next to the executable. Without an RTX GPU the app renders at full resolution.

## Usage

```powershell
.\scripts\convert.ps1 -Game "C:\path\to\Tony Hawk's Proving Ground"   # once; the path is remembered
.\scripts\build.ps1
.\scripts\run.ps1
```

- **convert** writes the map into `assets\`. `-Game` can point at the game folder, `PS3_GAME`, `USRDIR` or `DATA`. It is stored in `.game-path`, so later runs need no arguments. By default every world segment (each zone with a `_LOD` pack, 13 in total) is converted, plus `Z_MUSEUM_INT` (see Conversion); `-Zones` picks others. The camera starts in Lansdowne.
- **build** compiles the app (release).
- **run** builds if needed and starts the app. `run.ps1 --screenshot shot.png` saves a screenshot once the map has loaded (auto exposure adapts faster in this mode), then exits. `THPG_CAM="x,y,z,tx,ty,tz"` sets the start view, `THPG_EV=1.5` the start exposure compensation (default -1), `THPG_SUN="azimuth,elevation"` the sun direction in radians (default 0.6,0.6). The frame rate is shown top right; `THPG_FPS_LOG=<seconds>` logs it every second and quits after that long, `THPG_PROFILE=1` logs Bevy's render pass timings.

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
| F, then 1 or 2 | report the surface under the crosshair (outlined: object bounds cyan, its mesh yellow, the hit triangle red; Tab steps to the next surface behind it, including through transparent ones): 1 texture / material, 2 object, then type a description (Enter saves, Esc cancels). Appends to `reports\reports.jsonl` (zone, object, material key, point, UV, camera, EV, sun, unlit) and saves `reports\<id>.png` |
| Space | switch free camera / drone |
| Esc | pause menu: Display (v-sync, FPS cap, DLSS and its mode), Drone (camera FOV / uptilt, Betaflight rates), Physics (mass, thrust to weight, gravity, motor and rate response lag, drag area, vertical drag) and Debug (EV, sun, LOD, unlit, HUD). Pauses the simulation while open |

### Drone

ACRO mode, flown with a transmitter plugged in over USB as a joystick (Betaflight rates: RC rate 1.1, super rate 0.8, expo 0). In drone mode, left / right arrows set the camera FOV (default 120°) and up / down the camera uptilt (default 60°). Channels default to AETR; `THPG_RC="0,1,2,3"` remaps roll, pitch, throttle, yaw (channel numbers from 0, a leading `-` inverts).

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
- **Occluders:** the converter also lists each zone's `Occluder` nodes in `world.json` (`occluders`: quads the level designers placed inside buildings, 4 corners each, bottom two first). The app doesn't use them.
- **Zones that are part of a segment** (`PART_OF` in `export.py`) have no LOD of their own. They are written around their segment's centre and listed with `lod_parent`, so they fade out with the segment's full detail. `Z_MUSEUM_INT` holds the Air and Space Museum's glazed wings and interior. `Z_MUSEUMS` only has the stone blocks between them, so without it the building has open holes.

- **Geometry** is world-space metres with Y up, the same as glTF (offset by the zone root). There is one node per scene object (named by its node checksum) and one primitive per mesh, with vertex colours in `COLOR_0` (byte / 255). The game's shaders multiply the diffuse by them; most are 0xFF, the rest paint shading and colour into surfaces.
- **Culling:** materials are one-sided unless flagged two-sided (`+0xCC & 0x8`: foliage, cables, light cards). The layered material culls back faces in the main pass only; its shadow pass draws both faces, so one-sided shells (roofless buildings) still cast shadows. Plain materials stay two-sided, since `StandardMaterial` culls both passes alike.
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
  - A non-zero alpha-test reference (top byte of `+0xE8`) becomes glTF MASK.
- **Turned normals:** some objects (billboards, ad panels, posters, lamp posts, news boxes, a few trees; about 80 map-wide) store every vertex normal turned a quarter about the vertical, so a billboard lies dark in full sun. Per object, the converter scores how well the stored normals agree with the faces, as stored and turned 90° either way, and applies the turn when only it fits (`normal_turn`).
- **Sideways normals:** some meshes (billboards, ad panels, gates; about 160 map-wide) store vertex normals lying in their faces' plane, which darkens a panel while the wall around it is in the sun. When most of a mesh's triangles have such normals, the converter rebuilds them from the faces; normals pointing straight up (foliage-style) are kept.
- **Texture addressing:** `+0xEA` holds one byte per texture slot (up to the slot count, zero after): bit 0 clamps U, bit 1 clamps V, bit 2 is probably W; 0 wraps. Decals (USA on the museum plane) clamp; road paint and crosswalks wrap, sometimes on one axis only. Plain materials get matching glTF samplers; the layered shader clamps half a texel inside the edge, since its samplers repeat. Neither the GCM texture header nor `MATERIALLIBRARY.BIN.PS3`'s per-shader sampler states carry this (the library's states clamp only a few units, unrelated to the decals).
- **Cut-out masks:** many alpha-test and alpha-blend shaders take alpha from a separate greyscale layer, not from the diffuse.
  - The mask is the last layer before the world-map and env slots. Materials without a world map keep the slot filled, usually with a 32×32 white texture, so the per-shader world-slot count comes from the zone's other materials.
  - This was verified across all zones. Examples: `97aca7e4` LL+W → slot 1, `10ad1a74` LLL+W → slot 2, `e06b5bf4` LNLL+W → slot 3.
  - The mask is baked into the diffuse alpha (nearest sample, same UVs).
- **Placed props** (benches, lamp posts, trees, bushes, planters): hidden "master" objects modelled around their own origin, placed by `levelgeometry` nodes with a `mastername`, `pos`, `angles` (yaw Y, pitch X, roll Z) and `scale`. Every placement created at start (or by a variable, see Scene objects) becomes a glTF node sharing the master's mesh (`instances` in the stats). `levelobject` nodes (such as the harbour fountain globe) work the same way: their scene object of the same name is modelled around its own origin, even when flagged created, and is placed by the node.
- **Material constants** (`+0x100` up to the texture keys, f32×4): in most shaders `+0x110` is an RGBA tint and `+0x120` holds per-layer UV scales, the diffuse's first. The converter applies the tint as the base colour factor and scales UV0 by the diffuse scale, but only for shaders whose materials show that pattern (tints all within 0-1, some scales above 1).
- **Diffuse slot:** the slot the material library names `Pass0Diffuse` (the shader's sampler order, `SAMPLERS` in `shader_recipes.py`), even a flat placeholder (the surface is then a flat tint, e.g. metal, cloth; with an environment map it's exported glossy, as glass or polished metal; not a terrain shader's `WetCube`, which reflects only where its `WetMask` paints wet patches). Shaders the library doesn't describe use the first layer slot, or the first real layer after normal maps. Meshes with one UV set per slot read the diffuse's own set.
- **Layered materials** (`shader_recipes.py`): most terrain and many other shaders compose their diffuse from a base texture and up to three layers, each lerped over it by `layer alpha × tint alpha × mask × vertex alpha`, then multiplied by the vertex colour. Every layer and mask has its own UV set, scale and tint from the material constants (base tint `+0x110`, base scales `+0x120`, layer *i* tint `+0x140 + 0x20·i`, then its scales: x colour, y mask). Leaf overlays cut out by `leaf alpha × a mask on another UV set`, which is what makes leaves lie in patches. The converter writes the recipe into the glTF material extras (`thpg_layers`, textures as linear `*_l.png` and `*_ln.png` files the glTF doesn't list: Bevy's glTF loader loads every glTF texture, as sRGB unless a material uses it as a normal map, and a path loaded twice keeps whichever settings came first) and the mesh's raw UV sets 0-3 (UV sets 2 and 3 in `TANGENT`); the normal map (`Pass0Normal`) goes along on its own fetch's UV set and tiling, decoded like the layers (often `m_psPass0Tiling.y` or `m_psNormalTiling`, not the diffuse's), with a tangent frame from screen-space derivatives (`TANGENT` carries UV sets; the game's maps are +x along +u, +y along +v, which its stored vertex tangents confirm); the app draws them with `src/layers.wesl`, an extension of the standard PBR material. It is bindless, like the standard material, so the many layered materials still batch; a recipe only blends where it can fade (alpha below 1, vertex alpha, a decal's soft mask), else it is a cut-out, and blended draws can't batch.
  - Recipes are checked per material, falling back to the plain export when they don't fit: the base must be the material's diffuse slot (not a normal map) and, for opaque materials, not far blurrier on its UV set than on UV 0; layer slots the material fills with something else are dropped, and so are colour layers on world-map-coarse UV sets (over `WORLD_UV_METRES`), which would paint one flat colour. A flat placeholder base (a tint) stays layered when detail layers or a blended decal's mask shape it (painted quarter pipes, blob shadows); otherwise, and with an environment map (glass, metal), the plain export draws it.
  - The table is generated by `tools/shader_recipes.py` from the game's own fragment programs. The game's material library (`DATA/FXFILES/MATERIALLIBRARY.BIN.PS3`, parsed by `tools/material_library.py`) holds every shader's fragment program with named uniforms and their material addresses. RPCS3 logs the programs it runs as GLSL with "Log shader programs" (config.yml, Video) and caches the raw RSX ucode; with the constants zeroed, the library program finds its logged GLSL; texture units map to material slots by the program's sampler declaration order, and colour chains read through a specular sampler are redirected to the diffuse texture whose alpha masks them, (preferring colour-writing compiles, `_MRT_BUFFERS_COUNT` > 0, and the one whose destination registers follow the ucode). `tools/fpsym.py` evaluates the GLSL symbolically into the recipe, and each constant it reads becomes the material address the library names for it. Shaders without a recipe keep the plain export.
  - The colour output is RPCS3's `#define col0` register (`h0` or `r0`; programs writing `r0` use `h0` as a temporary). Environment cube maps are bound to the last texture unit wherever their slot is in the material, so units from the env slot on map to the next slot. Glazing shaders sum per-layer alphas; the base's own term (texture × tint × vertex alpha) is its alpha. Lit layer chains may lerp the base with its environment reflection under the specular term; that reflection counts as a layer without mesh UVs. A base outside any lerp takes its tint from the constants it is multiplied by. The plain export reads the same base tint and UV scale as the recipe.
- **Water:** shaders with only normal maps and an environment map. Exported as a dark glossy blend with the game's normal map, tiled every 4 m; the app scrolls it.
- **Skipped meshes** (counted as `unsupported` in the stats):
  - **Blended decals without a usable alpha:** alpha-blended layers whose alpha comes from neither the texture, a mask nor vertex alpha would draw as solid squares.
  - **Puddle overlays** (`SKIPPED_SHADERS`, shader `7b278ef6`): only normal, environment and reflection maps; they drew as opaque patches of sky.
  - **Light effects:** all additive materials (light shafts, cones, flares, glows), in every zone. glTF has no additive blending, so they showed as solid blobs. Also `SKIPPED_TEXTURES`: the soft glow cards, wherever they're used.
  - **Shader `e06b5bf4` cut-outs** (`TWO_UV_MASK_SHADERS`) when no layer recipe covers them: the leaf overlays' mask is on its own UV set, which a plain glTF material can't express. With the recipe table they're drawn as layered materials.

## Development notes

### Workflow

- **Checking textures:** report bad surfaces in the app (F), then reproduce each from its saved `camera`, `ev` and `sun` with `THPG_CAM`, `THPG_EV`, `THPG_SUN` and `--screenshot` (lit, or `THPG_UNLIT=1`) after a fix. A screenshot run takes about 4 s and is killed after 10 s (`WATCHDOG_SECS` in `src/screenshot.rs`). Don't minimise the window: a minimised window stops rendering, and the run then only ends by the watchdog.
- **Inspecting materials:** `SceneExport(files, vram, global_textures(data_dir), tmp_dir)` from `converter/thpg/export.py` gives the materials (`.materials`, with slots, roles, constants) and textures of a zone; `S.objects(e.scn)` and `S.decode_mesh` give the meshes. Dumping a material's slot textures side by side (contact sheet) is the quickest way to see what a shader does.
- **Performance:** compare `THPG_FPS_LOG` runs. For detail, build with `cargo build --release --features bevy/trace_chrome` and run from a scratch folder: it writes a `trace-*.json` (hundreds of MB) to the working directory.
- **Line endings:** everything is LF (`.gitattributes`). When editing through PowerShell, write files as UTF-8 without BOM and with `\n` only; Windows PowerShell's `Set-Content -Encoding utf8` adds a BOM.

### Data format notes

- The THPG-Mods repository (the THPG model swap project, `..\THPG-Mods\README.md` next to this checkout) documents the scene, skin, `.tex` and node-array formats in more depth. Its `cache\names_pg.json` maps checksums to names (node keys, node flags, classes), which makes node arrays readable.
- **Node arrays:** unnamed struct items are flags (`CreatedAtStart`, `TrickObject`, ...). The QB reader keeps them as a set under `qb.FLAGS`; a node can have several.
- **Scene objects** without the created flag (`+8 & 0x40000`) are either props placed by nodes (`mastername`, see Placed props) or objects created later. Nearly all of the latter have a `CreatedFromVariable` (a script/progress variable; most are named by no zone script): unlockable boats, trees, banners, event sets. They're exported when on in the default world: global script `4c763c30` (`PAK/QB.PAB.PS3`, LZSS-compressed like all script bodies) sets every such variable to its initial 0 or 1, which picks the default state of modifiable props (straight banner, upright billboard). Variables a mission sets are mission sets (competition stages) or after-states of a mission's change; only those the world starts with on are kept (the horror movie poster on the theatre marquee, scaffolding before its mod). Areas count as unlocked: the `area_unlock_*` structs list each area's unlocked-state variables (`798af645`: open Lansdowne gate with barriers moved aside, the tunnel boat) and locked-state ones (`ed79286a`: closed gate, museum doors), which are on and off respectively. Also left out are bare trigger volumes (only `TriggerScript` and `CollisionMode` besides the placement: invisible walls closing locked areas, like the Slums blockers and the BW bridge zone loaders), and variables referenced by a mission's scripts or nodes (`MISSIONS/*.PAK.PS3`): those are mission sets, such as the Monuments vert competition stage, and aren't exported unless on at start. Some variables are alternate states of the same props (same bounds, different variable): `resolve_alternates` keeps the variable with the most nodes per linked group, and drops gated objects that duplicate one created at start. Breakables are left out so the drone can fly through: objects a zone script destroys with `Kill name = X`, either directly or by passing the object as `name` to a script that kills `<name>` (node TriggerScripts calling a shared break script). That covers boarded-up holes, hatches and similar, about 280 objects. `REMOVED` in `export.py` lists objects no rule catches: the museum's timed grate and two river foam masks. `AMBIENT_NAMES` drops career pickups and ambient animals by node name in every zone: the floating cash icons (bill and shadow) and the seagull flocks, about 150 objects. `TRAINS` drops the moving trains and trams. `CHALK_TEXTURES` drops the chalk goal markers (arrows and lines on the ground) by the two textures only they use.
- **Recipe alpha mismatch:** when a recipe's alpha mask slot holds an environment or normal map in a material (e.g. lamp bases, 79c365f2 on 8fdebe0d), that program variant writes something else to alpha. The base texture's alpha is used as the cut-out instead.
- **Vertex colour** bytes are 0-255 with 0xFF = 1.0 (not 0x80). The game multiplies by them, and by tints, in gamma space; the converter exports both linear so the result matches.
- **RSX fragment ucode** (RPCS3's `shaders_cache\raw\*.fp`): 16-byte instructions, each word halfword-swapped. Opcode `(w0 >> 24) & 0x3F`, texture unit `(w0 >> 17) & 0xF`, last instruction `w0 & 1`. Texture fetches: 0x17 TEX, 0x18 TXP, 0x19 TXD, 0x2E TXL, 0x30 TXB. An operand of type 2 (`w & 3`) reads an inline constant: the next 16 bytes, four floats in the same halfword-swapped layout. Units 12-15 are the engine's noise and shadow maps.
- **RPCS3 GLSL logs** use `tcN` for texture coordinate registers (UV set `2N` in `.xy`, `2N+1` in `.zw`) and `tc7` / `diff_color` for the vertex colour. The logged vertex programs pass the inputs straight through: `tcN.xy` is `In.UV2N`, `.zw` is `In.UV2N+1`. Meshes store only the `In.UVk` their vertex program reads, packed (`UV_INPUTS`, from the library's vertex program parameters); the converter unpacks them, so recipes index inputs, not stored sets.

### Known issues and ideas

- **Shaders without recipes:** 5 of 86, drawn with the plain export (`convert.py --pink-unmatched` draws them solid pink to find them): `00000000` (not in the material library), `35a9b5d3` and `42ae8545` (program never logged), `8d27dfba` and `fa20ef2c` (several logged programs fit and decode differently).
- **Rejected recipes:** roads (`739ee1f9`, `a45c7090`, `a699384e`) decode with a cloud-noise detail texture as the base, so the guards reject them and road markings are missing. The diffuse there is probably a product (`diffuse × detail`), which `fpsym.describe_colour` doesn't accept yet (it wants one texture per colour). Supporting multiplied detail layers in the recipe and in `layers.wesl` would fix these and likely other surfaces.
- **Vertex programs** aren't decoded beyond their UV inputs. Overlay shaders whose base UV set is far coarser than the texture (leaves) fall back to UV 0.
- **Mipmaps:** the converter writes only the base level, and Bevy doesn't generate mipmaps, so distant tiled surfaces shimmer and sample slowly. The `.tvx` data likely holds the game's mip levels.
- **Glass and reflections:** only the sky reflects (atmosphere environment map). Screen-space reflections or a reflection probe would help glass, water and polished floors.
- **Lighting:** the game's baked lighting (world maps) is dropped; without GI, shaded areas are flat. Using the world maps as lightmaps, or adding GI, would bring back much of the game's look.
- **Cut-out layered materials** cast no shadows, since the shadow pass draws the base material without the cut-out. A prepass shader for `layers.wesl` would fix it.
- **Additive light shafts** are skipped. They need an additive material.
- **Scrolling textures** (waterfall sheets, fountain water, the fountain globe, river foam) are exported static: the game scrolls or rotates them.
