//! Materials: slot roles, the diffuse, tints and UV scales, texture files, and the plain glTF materials (the ones a
//! layer recipe doesn't draw, see `layered`). AGENTS.md "Geometry and materials".

use std::{borrow::Cow, sync::Arc};

use serde_json::{Value, json};

use super::SceneExport;
use crate::convert::{
    lists,
    recipes::Fetch,
    round,
    scene::{BLEND_ADDITIVE, BLEND_ALPHA, Material, TWO_SIDED_FLAG, slot_roles},
    srgb_to_linear,
    textures::{self as tx, Texture},
};

/// Cut-out shaders have a diffuse, maybe a detail layer, and the mask: at most this many real layers.
const MASK_SHADER_LAYERS: usize = 3;
/// Alpha-blended materials keep blending with an alpha test up to this reference (it only drops fully clear
/// pixels); a hard cut-out would make their soft edges (decals, stains) solid. Such materials write depth, as in the
/// game (glTF extras `depth_write`), so self-overlapping meshes (building shells) don't draw out of order.
const BLEND_TEST_MAX: u32 = 8;
/// Linear RGBA of water surfaces: a dark green-blue, slightly see-through; the look comes from reflections.
const WATER_COLOUR: [f64; 4] = [0.02, 0.045, 0.05, 0.9];
/// Linear RGBA of lamp tubes: the hue of the game's tint. Emissive materials glow in their base colour.
const TUBE_COLOUR: [f64; 4] = [1.0, 1.0, 0.87, 1.0];

/// Roughness of everything that isn't glossy.
pub(super) const MATTE: f64 = 0.9;

/// A flowing water shader's constant addresses (`.x`, velocities `.xy`): two normal maps on UV 0 scrolling at
/// their velocities (UV per second), bent by the flow map (slot 2, on UV 1) times `OFFSET_SCALE`, each
/// scaled by its bump, coloured between two colours by Fresnel.
struct WaterShader {
    shader: u32,
    vel1: u32,
    vel2: u32,
    bump1: u32,
    bump2: u32,
    alpha: u32,
    colour0: u32,
    colour1: u32,
}

/// The flow map's offset scale, in both water shaders.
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

/// The mask of a flat tint cut out by one (see `flat_cutout`).
struct FlatCutout {
    texture: Arc<Texture>,
    slot: usize,
    channel: usize,
    /// The recipe input (In.UVk) it is read on.
    input: usize,
    scale: f64,
}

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
    /// UV 0 from the diffuse's slot (`input`: from that recipe input instead), scaled; UV 1 from the first of the
    /// last `world_maps` sets.
    Plain {
        diffuse_slot: usize,
        input: Option<usize>,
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
                input: None,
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
        slot_roles(&m.textures, &self.textures, &self.world)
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
                    let s = u.scale(m);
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
    /// map, and baking it in cut whole roads away. None either where the shader's recipe reads alpha without a mask:
    /// that slot is something else (a shine map, which punched holes in the barrels).
    fn cutout_mask(&self, m: &Material, roles: &[u8], base: usize) -> Option<Arc<Texture>> {
        let recipe = self.r.recipes.get(&m.shader);
        if self.layer_count(m, roles) > MASK_SHADER_LAYERS
            || recipe.is_some_and(|r| r.alpha.mask.is_none())
        {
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

    /// A card drawn with an ignored texture: its first slot holds one and every other slot one too, or a
    /// world or environment map or a flat placeholder. Materials that only reflect one (2c794494 is also a shared
    /// cube map) are kept.
    fn skipped_texture(&self, m: &Material) -> bool {
        let roles = self.roles(m);
        m.textures
            .first()
            .is_some_and(|t| lists::get().materials.textures.contains(t))
            && m.textures.iter().enumerate().all(|(i, t)| {
                lists::get().materials.textures.contains(t)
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
        if lists::get().shaders.two_sided_materials.contains(&key)
            && let Some(index) = r.and_then(|r| r.index)
        {
            self.g.list("materials")[index]["doubleSided"] = json!(true);
        }
        if self.matte
            && let Some(index) = r.and_then(|r| r.index)
        {
            let material = &mut self.g.list("materials")[index];
            material["pbrMetallicRoughness"]["roughnessFactor"] = json!(MATTE);
        }
        if let Some(index) = r.and_then(|r| r.index)
            && self.unlit(key)
        {
            let material = &mut self.g.list("materials")[index];
            for tint in [
                "/extras/thpg_layers/base/tint",
                "/pbrMetallicRoughness/baseColorFactor",
            ] {
                if let Some(tint) = material.pointer_mut(tint) {
                    keep_hue(tint);
                }
            }
        }
        self.cache.insert(key, r);
        r
    }

    fn new_material(&mut self, key: u32) -> Option<MatInfo> {
        if lists::get().materials.materials.contains(&key) {
            return None;
        }
        let Some(m) = self.materials.get(&key).cloned() else {
            return Some(MatInfo::plain(None));
        };
        let additive = m.blend == BLEND_ADDITIVE;
        let shaders = &lists::get().shaders;
        if shaders.lamp_tubes.contains(&key) {
            let mat = json!({"name": format!("{key:08x}"),
                "pbrMetallicRoughness": {"baseColorFactor": TUBE_COLOUR, "metallicFactor": 0.0,
                    "roughnessFactor": 0.4}});
            return Some(MatInfo::plain(Some(self.g.add("materials", mat))));
        }
        if additive
            && !shaders.opaque_additive.contains(&m.shader)
            && !shaders.opaque_materials.contains(&key)
            || lists::get().materials.shaders.contains(&m.shader)
            || self.skipped_texture(&m)
        {
            return None; // light effects (shafts, cones, flares): glTF has no additive blending; puddles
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
        self.plain_material(key, &m)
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
        let info = self.water_material(key, m, &normal, 0);
        self.g.list("materials")[info.index?]["extras"] = json!({ "water": extras });
        Some(info)
    }

    /// The mask of a flat tint cut out by one on a UV set of its own (white railings).
    /// The layered material can't draw these: its prepass lacks UV sets 2 and 3, so they'd cast no shadow.
    fn flat_cutout(&self, m: &Material, base: usize) -> Option<FlatCutout> {
        let recipe = self.r.recipes.get(&m.shader)?;
        let mask = recipe.alpha.mask.as_ref()?;
        let uv = mask.uv.filter(|&u| u <= 3)?;
        if recipe.base.slot != base || alpha_cutoff(m.blend, m.alpha_test).is_none() {
            return None;
        }
        let t = self.tex(*m.textures.get(mask.slot)?);
        let t = t.filter(|t| !t.placeholder())?;
        Some(FlatCutout {
            texture: t,
            slot: mask.slot,
            channel: mask.channel(),
            input: uv,
            scale: mask.scale(m),
        })
    }

    /// A glTF material of the diffuse (tinted, its cut-out mask or car paint baked in), normal map and world map.
    fn plain_material(&mut self, key: u32, m: &Material) -> Option<MatInfo> {
        let roles = self.roles(m);
        let n = roles.iter().position(|&r| r == b'N');
        let normal = n.and_then(|n| self.tex(m.textures[n]));
        if let (Some(n), Some(normal)) = (n, &normal)
            && roles[0] == b'N'
            && self.layer_count(m, &roles) == 0
        {
            return Some(self.water_material(key, m, normal, n));
        }
        // additive panels are flagged two-sided, for the glow; opaque, only their front is wanted
        let two_sided = m.flags & TWO_SIDED_FLAG != 0 && m.blend != BLEND_ADDITIVE;
        let mut mat = json!({"name": format!("{key:08x}"), "doubleSided": two_sided,
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": MATTE}});
        let b = self.base_slot(m, &roles);
        let base = b.map(|b| self.textures[&m.textures[b]].clone());
        let flat = base.as_ref().is_some_and(|t| t.placeholder());
        let tint = self.tint(m).unwrap_or([1.0; 4]);
        let paint = lists::get().shaders.paint.contains(&m.shader) && base.is_some() && !flat;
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
        // additive materials that get here are in the opaque lists
        let opaque = m.blend == BLEND_ADDITIVE
            || paint
            || alpha_from_base
                && base.as_ref().is_some_and(|t| !flat && !t.has_alpha())
                && alpha == 1.0;
        let mut alpha_test = if opaque { 0 } else { m.alpha_test };
        let mut mask = None;
        let cutout = b.filter(|_| flat).and_then(|b| self.flat_cutout(m, b));
        if let Some(c) = &cutout {
            // white, so the factor keeps the tint; alpha from the mask
            let white = || {
                let mut px = c.texture.rgba().to_vec();
                for p in px.as_chunks_mut::<4>().0 {
                    *p = [255, 255, 255, p[c.channel]];
                }
                Cow::Owned(px)
            };
            let suffix = format!("_a{}", c.channel);
            let index = self.colour_texture(&c.texture, &suffix, white, m.address[c.slot]);
            mat["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": index});
        }
        if let (Some(base), Some(b), false) = (&base, b, flat) {
            if (alpha_test != 0 || m.blend == BLEND_ALPHA) && !base.has_alpha() && !opaque {
                mask = self.cutout_mask(m, &roles, b);
                if mask.is_some() && lists::get().shaders.two_uv_mask.contains(&m.shader) {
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
        // a flat see-through tint (glass) passes its test everywhere, so it blends; as a cut-out it would be solid
        let pane = flat && alpha < 1.0 && alpha * 255.0 >= alpha_test as f64;
        if let Some(cutoff) = alpha_cutoff(m.blend, alpha_test).filter(|_| !pane) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(cutoff);
        } else if !opaque && m.blend == BLEND_ALPHA {
            mat["alphaMode"] = json!("BLEND");
            if alpha_test != 0 {
                mat["extras"] = json!({"depth_write": true});
            }
        }
        // UV 0 carries the diffuse, scaled; meshes with a UV set per slot read the diffuse's own
        let (diffuse_slot, input, scale) = match (b, cutout) {
            (_, Some(c)) => (0, Some(c.input), c.scale),
            (Some(b), None) if !flat => (b, None, self.uv_scale(m, b)),
            _ => (0, None, 1.0),
        };
        Some(MatInfo {
            index: Some(self.g.add("materials", mat)),
            uvs: MeshUvs::Plain {
                diffuse_slot,
                input,
                scale,
                world_maps,
            },
        })
    }
}

/// Undoes a tint's painted shading, keeping its hue: brightened until a channel reaches 1, at most twice in the
/// game's gamma space, where 0.5 is neutral. Brighter tints and alpha stay.
fn keep_hue(colour: &mut Value) {
    let Some(channels) = colour.as_array_mut() else {
        return;
    };
    let rgb = channels.iter().take(3).filter_map(Value::as_f64);
    let max = rgb.fold(srgb_to_linear(0.5), f64::max).min(1.0);
    for c in channels.iter_mut().take(3) {
        *c = json!(c.as_f64().unwrap_or(0.0) / max);
    }
}
