//! Materials: slot roles, the diffuse, tints and UV scales, texture files, and the plain glTF materials (the ones a
//! layer recipe doesn't draw, see `layered`). AGENTS.md "Geometry and materials".

use std::{borrow::Cow, sync::Arc};

use serde_json::json;

use super::{SceneExport, mesh::PAINT_SHADERS};
use crate::convert::{
    recipes::Fetch,
    round,
    scene::{BLEND_ADDITIVE, BLEND_ALPHA, Material, TWO_SIDED_FLAG},
    srgb_to_linear,
    textures::{self as tx, Texture},
};

/// Cut-out shaders whose mask layer samples its own, differently tiled UV set. A glTF material has one base colour
/// texture, so the mask can't be baked in; these (ground leaf overlays) are skipped. AGENTS.md "Conversion".
const TWO_UV_MASK_SHADERS: [u32; 1] = [0xE06B5BF4];
/// Cut-out shaders have a diffuse, maybe a detail layer, and the mask: at most this many real layers.
const MASK_SHADER_LAYERS: usize = 3;
/// Alpha-blended materials keep blending with an alpha test up to this reference (it only drops fully clear
/// pixels); a hard cut-out would make their soft edges (decals, stains) solid. Such materials write depth, as in the
/// game (glTF extras `depth_write`), so self-overlapping meshes (building shells) don't draw out of order.
const BLEND_TEST_MAX: u32 = 8;
/// Linear RGBA of water surfaces: a dark green-blue, slightly see-through; the look comes from reflections.
const WATER_COLOUR: [f64; 4] = [0.02, 0.045, 0.05, 0.9];
/// Shaders whose meshes are left out: puddle overlays (only normal, environment and reflection maps; drawn as opaque
/// cloud reflections, see AGENTS.md "Skipped meshes").
const SKIPPED_SHADERS: [u32; 1] = [0x7B278EF6];
/// Textures whose cards are left out (`skipped_texture`): the soft light glow cards (45e6a153), drawn additively
/// on the WP bridge's lights and alpha-blended on its floating lights, a flare card (662820b7) and the museum
/// tunnels' light shaft cards (2c794494).
const SKIPPED_TEXTURES: [u32; 3] = [0x45E6A153, 0x662820B7, 0x2C794494];
/// Materials whose meshes are left out, reported in the app as unwanted: the low-detail parked car shells (PB bridge,
/// FDR, Bell, Museums), a near-black sheet over the Harbour pools' water (852b7c25), and a card of distant birds over
/// Lansdowne (0d7c7abe), a grid of black bulb cards on a Slums wall (0b6d34cd), a black blob under a Museums tree
/// (b4c5a528) and a ceiling light card in the secret area (6be6586d). Their objects often hold street geometry too,
/// so only the meshes go.
const SKIPPED_MATERIALS: [u32; 15] = [
    0xD470E229, 0x3A7E8305, 0x1F8858F4, 0x095A4D6F, 0xC2A2F7B2, 0xCB14BB99, 0xCA0AD115, 0x01F26BC8,
    0xEFFC0AE4, 0x0C81093F, 0x852B7C25, 0x0D7C7ABE, 0x0B6D34CD, 0xB4C5A528, 0x6BE6586D,
];
/// Additive shaders drawn as glows (`glow_*` materials, unlit and additive in the app): single-texture light panels
/// such as ceiling lamps. Other additive shaders (light shafts, cones, flares) stay skipped.
const GLOW_SHADERS: [u32; 1] = [0x295D9C09];

/// A flowing water shader's constant addresses (`.x`, velocities `.xy`): two normal maps on UV 0 scrolling at
/// their velocities (UV per second), bent by the flow map (slot 2, on UV 1) times the offset scale (0x190), each
/// scaled by its bump, coloured between two colours by Fresnel.
pub struct WaterShader {
    shader: u32,
    vel1: u32,
    vel2: u32,
    bump1: u32,
    bump2: u32,
    alpha: u32,
    colour0: u32,
    colour1: u32,
}

const OFFSET_SCALE: u32 = 0x190;
/// WaterCubeRefraction (fountains, falls, harbour) and NonInteractive (puddles).
const WATER_SHADERS: [WaterShader; 2] = [
    WaterShader {
        shader: 0x2858C985,
        vel1: 0x100,
        vel2: 0x110,
        bump1: 0x170,
        bump2: 0x180,
        alpha: 0x130,
        colour0: 0x140,
        colour1: 0x150,
    },
    WaterShader {
        shader: 0x64F42BB4,
        vel1: 0x160,
        vel2: 0x180,
        bump1: 0x150,
        bump2: 0x170,
        alpha: 0x110,
        colour0: 0x120,
        colour1: 0x130,
    },
];

/// What a material exports as: its glTF material (None: the mesh has no material record) and the UV sets its
/// meshes carry.
#[derive(Clone, Copy)]
pub struct MatInfo {
    pub index: Option<usize>,
    pub uvs: MeshUvs,
}

#[derive(Clone, Copy)]
pub enum MeshUvs {
    /// The recipe's UV sets In.UV0-3 (layered materials).
    Raw,
    /// UV 0 from the diffuse's slot, scaled; UV 1 from the first of the last `world_maps` sets.
    Plain {
        diffuse_slot: usize,
        scale: f64,
        world_maps: Option<usize>,
    },
    /// In.UV0 and In.UV1 as stored (water's normal maps and flow map).
    Water,
}

impl MatInfo {
    fn plain(index: Option<usize>) -> Self {
        Self {
            index,
            uvs: MeshUvs::Plain {
                diffuse_slot: 0,
                scale: 1.0,
                world_maps: None,
            },
        }
    }
}

/// The alpha cutoff of a material drawn as a cut-out: its alpha test, except blends whose low reference only drops
/// clear pixels (BLEND_TEST_MAX) stay blends.
pub fn alpha_cutoff(blend: u32, alpha_test: u32) -> Option<f64> {
    (alpha_test != 0 && !(blend == BLEND_ALPHA && alpha_test <= BLEND_TEST_MAX))
        .then(|| round(alpha_test as f64 / 255.0, 3))
}

impl SceneExport<'_> {
    pub(super) fn tex(&self, k: u32) -> Option<Arc<Texture>> {
        self.textures.get(&k).cloned()
    }

    /// Per texture slot: W world map, N normal map, E environment map, L layer (see `scene::slot_roles`).
    pub(super) fn roles(&self, m: &Material) -> Vec<u8> {
        crate::convert::scene::slot_roles(&m.textures, &self.textures, &self.world)
    }

    /// The sampler names of a shader's texture slots, when the material library describes it.
    pub(super) fn names(&self, shader: u32) -> Option<&'static [String]> {
        self.r
            .samplers
            .get(&shader)
            .filter(|n| !n.is_empty())
            .map(Vec::as_slice)
    }

    /// Layer slots holding real textures (placeholders don't count).
    fn layer_count(&self, m: &Material, roles: &[u8]) -> usize {
        m.textures
            .iter()
            .zip(roles)
            .filter(|(k, r)| **r == b'L' && self.textures.get(k).is_some_and(|t| !t.placeholder()))
            .count()
    }

    /// The diffuse slot, or None without layers: the first layer read with a Diffuse sampler (`samplers`), even a
    /// flat placeholder (the surface is then a flat tint: metal, glass, cloth). For shaders the material library
    /// doesn't describe: the first slot when it is a layer, else the first real layer.
    pub(super) fn base_slot(&self, m: &Material, roles: &[u8]) -> Option<usize> {
        let layers: Vec<usize> = (0..roles.len())
            .filter(|&i| roles[i] == b'L' && self.textures.contains_key(&m.textures[i]))
            .collect();
        let &first = layers.first()?;
        if let Some(names) = self.names(m.shader)
            && let Some(&d) = layers
                .iter()
                .find(|&&i| names.get(i).is_some_and(|n| n.contains("Diffuse")))
        {
            return Some(d);
        }
        if first == 0 {
            return Some(0);
        }
        let real = layers
            .iter()
            .copied()
            .find(|&i| !self.textures[&m.textures[i]].placeholder());
        Some(real.unwrap_or(first))
    }

    /// The material's RGBA tint: at the address the shader's recipe reads the base tint from, else +0x110 for shaders
    /// where it is one (colour components in 0-1 in all of the shader's materials). None otherwise, and for an alpha
    /// of 0 (water and some effect shaders keep other values there).
    fn tint(&self, m: &Material) -> Option<[f64; 4]> {
        let known = self
            .r
            .recipes
            .get(&m.shader)
            .and_then(|r| r.base.tint)
            .and_then(|t| t.colour());
        let v = m.consts.get(&known.unwrap_or(0x110))?;
        if !(known.is_some() || *self.colour_shaders.get(&m.shader).unwrap_or(&false))
            || v[3] <= 0.0
        {
            return None;
        }
        Some(*v)
    }

    /// The UV scale of the diffuse in `slot`: the one its shader's recipe reads it with (base, layer or mask), else
    /// +0x120 x for shaders that keep layer scales there (shaders where some material has a component above 1, which
    /// a colour never has). 1 otherwise.
    fn uv_scale(&self, m: &Material, slot: usize) -> f64 {
        if let Some(recipe) = self.r.recipes.get(&m.shader) {
            let mut uses: Vec<Option<&Fetch>> =
                vec![Some(&recipe.base), recipe.alpha.mask.as_ref()];
            for l in &recipe.layers {
                uses.push(Some(&l.fetch));
                uses.push(l.alpha.mask.as_ref());
            }
            return match uses
                .into_iter()
                .flatten()
                .find(|u| u.slot == slot && u.uv.is_some())
            {
                Some(u) => {
                    let s: f64 = u.scale.iter().map(|r| r.value(m)).product();
                    if 0.01 < s && s < 1000.0 { s } else { 1.0 }
                }
                // the recipe doesn't read this slot with a scale; +0x120 is something else in this shader
                None => 1.0,
            };
        }
        match m.consts.get(&0x120) {
            Some(v)
                if *self.scale_shaders.get(&m.shader).unwrap_or(&false)
                    && 0.01 < v[0]
                    && v[0] < 1000.0 =>
            {
                v[0]
            }
            _ => 1.0,
        }
    }

    /// Reflects an environment map all over (glass, polished metal). Terrain shaders' WetCube reflects only where
    /// their WetMask paints wet patches: grass, roads and pavements stay matte.
    pub(super) fn reflective(&self, m: &Material, roles: &[u8]) -> bool {
        let names = self.names(m.shader);
        roles.iter().enumerate().any(|(i, &r)| {
            r == b'E' && !names.is_some_and(|n| n.get(i).is_some_and(|s| s == "WetCube"))
        })
    }

    /// A texture written as a KTX2 file with mipmaps (`textures/<key><suffix>.ktx2`, once): its uri.
    pub(super) fn ktx2_file<'c>(
        &self,
        t: &Texture,
        suffix: &str,
        kind: tx::Kind,
        rgba: impl FnOnce() -> Cow<'c, [u8]>,
    ) -> String {
        let name = format!("{:08x}{suffix}.ktx2", t.key);
        let path = self.tex_dir.join(&name);
        if !path.exists() {
            std::fs::write(&path, tx::ktx2(&rgba(), t.w, t.h, kind)).expect("writing a texture");
        }
        format!("textures/{name}")
    }

    /// glTF texture of a colour texture's KTX2 file. `clamp`: the slot's address mode (see `Gltf::texture`).
    fn colour_texture<'c>(
        &mut self,
        t: &Texture,
        suffix: &str,
        rgba: impl FnOnce() -> Cow<'c, [u8]>,
        clamp: u8,
    ) -> usize {
        let uri = self.ktx2_file(t, suffix, tx::Kind::Colour, rgba);
        self.g.texture(&uri, clamp)
    }

    /// glTF texture of a normal map's KTX2 file (`_n`).
    fn normal_texture(&mut self, t: &Texture, clamp: u8) -> usize {
        let uri = self.ktx2_file(t, "_n", tx::Kind::Normal, || Cow::Owned(tx::normal_map(t)));
        self.g.texture(&uri, clamp)
    }

    /// Mask layer of a cut-out shader: the last layer before the world-map and env slots. Only simple shaders (up
    /// to MASK_SHADER_LAYERS layers) are cut-outs; in the multi-layer terrain shaders that slot is a blend or puddle
    /// map, and baking it in cut whole roads away.
    fn cutout_mask(&self, m: &Material, roles: &[u8], base: usize) -> Option<Arc<Texture>> {
        if self.layer_count(m, roles) > MASK_SHADER_LAYERS {
            return None;
        }
        let base = base as i64;
        let mut i =
            m.textures.len() as i64 - 1 - *self.world_slots.get(&m.shader).unwrap_or(&0) as i64;
        while i > base && matches!(roles[i as usize], b'W' | b'E') {
            i -= 1;
        }
        if i <= base || roles[i as usize] != b'L' {
            return None;
        }
        self.tex(m.textures[i as usize])
            .filter(|t| t.cutout_mask().is_some())
    }

    /// A card drawn with a `SKIPPED_TEXTURES` texture: its first slot holds one and every other slot one too, or a
    /// world or environment map or a flat placeholder. Materials that only reflect one (2c794494 is also a shared
    /// cube map) are kept.
    fn skipped_texture(&self, m: &Material) -> bool {
        let roles = self.roles(m);
        m.textures
            .first()
            .is_some_and(|t| SKIPPED_TEXTURES.contains(t))
            && m.textures.iter().enumerate().all(|(i, t)| {
                SKIPPED_TEXTURES.contains(t)
                    || matches!(roles.get(i), Some(b'W' | b'E'))
                    || self.tex(*t).is_some_and(|t| t.placeholder())
            })
    }

    /// What material `key` exports as (made on first use); None: its meshes are skipped.
    pub(super) fn material(&mut self, key: u32) -> Option<MatInfo> {
        if let Some(c) = self.cache.get(&key) {
            return *c;
        }
        let r = self.new_material(key);
        self.cache.insert(key, r);
        r
    }

    fn new_material(&mut self, key: u32) -> Option<MatInfo> {
        if SKIPPED_MATERIALS.contains(&key) {
            return None;
        }
        let Some(m) = self.materials.get(&key).cloned() else {
            return Some(MatInfo::plain(None));
        };
        let additive = m.blend == BLEND_ADDITIVE;
        if additive && !GLOW_SHADERS.contains(&m.shader)
            || SKIPPED_SHADERS.contains(&m.shader)
            || self.skipped_texture(&m)
        {
            return None; // light effects (shafts, cones, flares, glows): glTF has no additive blending; puddles
        }
        if let Some(water) = WATER_SHADERS.iter().find(|w| w.shader == m.shader)
            && let Some(info) = self.flowing_water(key, &m, water)
        {
            return Some(info);
        }
        if !additive
            && let Some(recipe) = self.r.recipes.get(&m.shader)
            && let Some(layered) = self.layered_material(key, &m, recipe)
        {
            return Some(layered);
        }
        self.plain_material(key, &m, additive)
    }

    /// Water: the game's shader draws it from scrolling normal maps and reflections alone, with no diffuse. The app
    /// recognises the name and animates the normal map.
    fn water_material(&mut self, key: u32, m: &Material, normal: &Texture, slot: usize) -> MatInfo {
        let index = self.normal_texture(normal, m.address[slot]);
        let mat = json!({"name": format!("water_{key:08x}"), "doubleSided": m.flags & TWO_SIDED_FLAG != 0,
            "pbrMetallicRoughness": {"baseColorFactor": WATER_COLOUR, "metallicFactor": 0.0, "roughnessFactor": 0.05},
            "alphaMode": "BLEND", "normalTexture": {"index": index}});
        MatInfo {
            index: Some(self.g.add("materials", mat)),
            uvs: MeshUvs::Water,
        }
    }

    /// The game's flowing water shaders (fountains, falls, harbour, puddles): `water_material` plus the shader's
    /// constants in extras `water` (see `WaterShader`), with the flow map (slot 2) as a linear `_l` file.
    fn flowing_water(&mut self, key: u32, m: &Material, w: &WaterShader) -> Option<MatInfo> {
        let normal = self.tex(*m.textures.first()?).filter(|t| t.usage == 1)?;
        let c = |a: u32| m.consts.get(&a).copied().unwrap_or([0.0; 4]);
        let colour = |a: u32| {
            let v = c(a);
            [0, 1, 2].map(|i| round(srgb_to_linear(v[i].clamp(0.0, 1.0)), 4))
        };
        let (v1, v2) = (c(w.vel1), c(w.vel2));
        let flow_map = m
            .textures
            .get(2)
            .and_then(|&k| self.tex(k))
            .filter(|t| !t.placeholder() && t.usage != 1 && !self.world.contains(&t.key))
            .map(|t| self.ktx2_file(&t, "_l", tx::Kind::Linear, || Cow::Borrowed(t.rgba())));
        let alpha = m.consts.get(&w.alpha).map_or(1.0, |v| v[0]).clamp(0.0, 1.0);
        let flow = [v1[0], v1[1], v2[0], v2[1]].map(|x| round(x, 4));
        let bump = [c(w.bump1)[0], c(w.bump2)[0]].map(|x| round(x, 4));
        let extras = json!({
            "flow": flow,
            "bump": bump,
            "offset": round(c(OFFSET_SCALE)[0], 4),
            "colour0": colour(w.colour0),
            "colour1": colour(w.colour1),
            "alpha": round(alpha, 4),
            "flow_map": flow_map,
        });
        let mut info = self.water_material(key, m, &normal, 0);
        self.g.list("materials")[info.index?]["extras"] = json!({ "water": extras });
        info.uvs = MeshUvs::Water;
        Some(info)
    }

    /// A glTF material of the diffuse (tinted, its cut-out mask or car paint baked in), normal map and world map.
    /// `additive`: a glow (`glow_*`).
    fn plain_material(&mut self, key: u32, m: &Material, additive: bool) -> Option<MatInfo> {
        let roles = self.roles(m);
        let n = roles.iter().position(|&r| r == b'N');
        let normal = n.and_then(|n| self.tex(m.textures[n]));
        if let (Some(n), Some(normal)) = (n, &normal)
            && roles[0] == b'N'
            && self.layer_count(m, &roles) == 0
        {
            return Some(self.water_material(key, m, normal, n));
        }
        let name = if additive {
            format!("glow_{key:08x}")
        } else {
            format!("{key:08x}")
        };
        let mut mat = json!({"name": name, "doubleSided": m.flags & TWO_SIDED_FLAG != 0,
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.9}});
        let b = self.base_slot(m, &roles);
        let base = b.map(|b| self.textures[&m.textures[b]].clone());
        let flat = base.as_ref().is_some_and(|t| t.placeholder());
        let tint = self.tint(m).unwrap_or([1.0; 4]);
        let paint = PAINT_SHADERS.contains(&m.shader) && base.is_some() && !flat;
        // the game multiplies in gamma space; glTF factors are linear, 0-1
        let mean = base.as_ref().filter(|_| flat).map(|t| t.mean());
        let colour: [f64; 3] = if paint {
            [1.0; 3]
        } else {
            std::array::from_fn(|c| srgb_to_linear(tint[c] * mean.map_or(1.0, |m| m[c])).min(1.0))
        };
        let alpha = if m.blend == BLEND_ALPHA && !paint {
            tint[3]
        } else {
            1.0
        };
        if colour != [1.0; 3] || alpha != 1.0 {
            mat["pbrMetallicRoughness"]["baseColorFactor"] =
                json!([colour[0], colour[1], colour[2], alpha].map(|x| round(x, 4)));
        }
        // the shader's recipe reads alpha from the diffuse itself: an opaque diffuse makes the surface opaque, and the
        // last layer slot (a detail map here) isn't a cut-out
        let alpha_from_base = b.is_some_and(|b| {
            self.r.recipes.get(&m.shader).is_some_and(|r| {
                r.alpha.mask.as_ref().is_some_and(|am| am.slot == b)
                    && !(r.alpha.vc && self.vertex_alpha.contains(&key))
            })
        });
        let opaque = paint
            || alpha_from_base
                && base.as_ref().is_some_and(|t| !flat && !t.has_alpha())
                && alpha == 1.0;
        let mut alpha_test = if opaque { 0 } else { m.alpha_test };
        let mut mask = None;
        if let (Some(base), Some(b), false) = (&base, b, flat) {
            if (alpha_test != 0 || m.blend == BLEND_ALPHA) && !base.has_alpha() && !opaque {
                mask = self.cutout_mask(m, &roles, b);
                if mask.is_some() && TWO_UV_MASK_SHADERS.contains(&m.shader) {
                    return None;
                }
                if mask.is_none() && self.layer_count(m, &roles) > MASK_SHADER_LAYERS {
                    alpha_test = 0; // nothing in the exported material for the test to act on
                }
            }
            let clamp = m.address[b];
            let index = if paint {
                let suffix = format!("_p{key:08x}");
                self.colour_texture(base, &suffix, || Cow::Owned(tx::painted(base, tint)), clamp)
            } else if let Some(mask) = &mask {
                let suffix = format!("_m{:08x}", mask.key);
                let grey = mask.cutout_mask().unwrap();
                self.colour_texture(base, &suffix, || Cow::Owned(tx::masked(base, grey)), clamp)
            } else {
                self.colour_texture(base, "", || Cow::Borrowed(base.rgba()), clamp)
            };
            mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": index});
        }
        if let (Some(normal), Some(n)) = (&normal, n) {
            let index = self.normal_texture(normal, m.address[n]);
            mat["normalTexture"] = json!({"index": index});
        }
        if flat && self.reflective(m, &roles) {
            // a flat tint with an environment map: glass, polished metal; reflections carry the look
            mat["pbrMetallicRoughness"]["metallicFactor"] = json!(0.8);
            mat["pbrMetallicRoughness"]["roughnessFactor"] = json!(0.08);
        }
        let world_slots: Vec<usize> = (0..roles.len()).filter(|&i| roles[i] == b'W').collect();
        let mut world_maps = None;
        if let Some(&w0) = world_slots.first()
            && let Some(lightmap) = self.tex(m.textures[w0])
        {
            // the game's baked lighting; world maps read the last UV sets, in slot order
            world_maps = Some(world_slots.len());
            let index = self.colour_texture(
                &lightmap,
                "",
                || Cow::Borrowed(lightmap.rgba()),
                m.address[w0],
            );
            let r = json!({"index": index, "texCoord": 1});
            if (base.is_none() || flat)
                && self.layer_count(m, &roles) == 0
                && !roles.contains(&b'E')
            {
                // only placeholders: the surface's shading comes entirely from the world map (cloth, tarps), tinted
                mat["pbrMetallicRoughness"]["baseColorTexture"] = r;
            } else {
                mat["occlusionTexture"] = r;
            }
        }
        if m.blend == BLEND_ALPHA
            && !opaque
            && alpha == 1.0
            && mask.is_none()
            && base.as_ref().is_some_and(|t| !flat && !t.has_alpha())
            && !self.vertex_alpha.contains(&key)
        {
            return None; // a blended decal whose alpha comes from somewhere glTF can't express: it'd be a solid square
        }
        if let Some(cutoff) = alpha_cutoff(m.blend, alpha_test) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(cutoff);
        } else if !opaque && (m.blend == BLEND_ADDITIVE || m.blend == BLEND_ALPHA) {
            mat["alphaMode"] = json!("BLEND");
            if alpha_test != 0 {
                mat["extras"] = json!({"depth_write": true});
            }
        }
        // UV 0 carries the diffuse, scaled; meshes with a UV set per slot read the diffuse's own
        let (diffuse_slot, scale) = match b {
            Some(b) if !flat => (b, self.uv_scale(m, b)),
            _ => (0, 1.0),
        };
        Some(MatInfo {
            index: Some(self.g.add("materials", mat)),
            uvs: MeshUvs::Plain {
                diffuse_slot,
                scale,
                world_maps,
            },
        })
    }
}
