# THPG Drone

A drone demo in Lansdowne from Tony Hawk's Proving Ground (PS3), built with [Bevy](https://bevyengine.org).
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

- **convert** writes the map into `assets\`. `-Game` can point at the game folder, `PS3_GAME`, `USRDIR` or `DATA`. It is stored in `.game-path`, so later runs need no arguments. `-Zones` picks other zones (default `Z_LANSDOWNE`).
- **build** compiles the app (release).
- **run** builds if needed and starts the app. `run.ps1 --screenshot shot.png` saves a screenshot once the map has loaded, then exits. `THPG_CAM="x,y,z,tx,ty,tz"` sets the start view.

In the GitHub Copilot app, the Run button calls `run.ps1`; Build and Convert map are also available (`.github/github-app.yml`).

### Controls

| Key | Action |
| --- | --- |
| W A S D, Q / E | fly, down / up |
| Shift | fly faster |
| Right mouse (hold) or M | look around |
| Arrow keys | move the sun |
| L | toggle the distant LOD shell |

## Layout

```
converter/            Python converter (stdlib only)
  convert.py          entry point
  thpg/pak.py         PAK archives, QB checksums
  thpg/qb.py          QB reader (node arrays, for the spawn point)
  thpg/textures.py    .tex / .tvx, DXT decoding, PNG writing
  thpg/scene.py       .scn materials and scene objects, .scv meshes
  thpg/gltf.py        .glb writer
  thpg/export.py      zone -> glTF export and material rules
src/                  Bevy app: world loading, sky and sun, camera, HUD, screenshot
scripts/              convert / build / run
assets/               converter output (generated, not committed)
```

## Conversion

Per zone the converter writes `assets\<zone>\<zone>.glb` (objects that exist at level start), `<zone>_LOD.glb` (the distant LOD shell) and `textures\*.png`, and lists them in `assets\world.json` with the zone's spawn point.

- **Geometry** is already world-space metres with Y up, the same as glTF. There is one node per scene object (named by its node checksum) and one primitive per mesh, with vertex colours in `COLOR_0` (0x80 = 1.0).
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
- **Skipped meshes** (counted as `unsupported` in the stats):
  - **Light shafts and beams:** additive materials with flag `+0xCC & 0x20`, in every zone. glTF has no additive blending, so they showed as solid blobs.
  - **Shader `e06b5bf4` cut-outs** (`TWO_UV_MASK_SHADERS`), for example Lansdowne's ground leaf overlay `df57bfda` (leaves `f5677828` × mask `89c2a687`).
    - The mask samples UV set 1, tiled 2–2.5× relative to the diffuse's UV set 0. Vertex alpha only fades the mesh edges.
    - In the game the two tilings interfere, so leaves appear in patches. Baked onto UV0 they repeat uniformly over the whole ground.
    - Restoring them needs a custom material (diffuse on UV0 × mask on UV1, for example a Bevy `ExtendedMaterial`) with the mask exported as its own texture.
