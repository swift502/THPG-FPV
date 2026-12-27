//! Layered materials: a material composed like the game's shader (`recipes`), drawn by the app's layered material
//! (`src/render/layers.rs`). The recipe goes into the glTF material's extras (`thpg_layers`) with its textures as linear
//! files of their own (`*_l.ktx2`, `*_ln.ktx2`) the glTF doesn't list. AGENTS.md "Layered materials".

use std::{borrow::Cow, sync::Arc};

use serde::Serialize;
use serde_json::json;

use super::{
    SceneExport,
    material::{MatInfo, MeshUvs, alpha_cutoff},
};
use crate::convert::{
    lists,
    recipes::{self, Recipe, Ref},
    round,
    scene::{BLEND_ALPHA, Material, TWO_SIDED_FLAG},
    srgb_to_linear,
    textures::{self as tx, Texture},
};

/// A layer recipe whose base would be this many times blurrier on its UV set than on UV 0 is rejected.
const BLURRY: f64 = 4.0;
/// UV sets this coarse (metres per UV unit) are world-map coordinates (zone-wide atlases: 190-860 m), not a layer's.
const WORLD_UV_METRES: f64 = 150.0;
/// Shaders whose vertex program moves the base's UVs by `vel·t + amp·sin(freq·t + phase)` per axis (constants
/// 0x100-0x170, `.x`), wrapped, while the mask stays put: running water sheets (fountain and harbour falls) and
/// scrolling signs (LED boards, tickers).
const WIBBLE_SHADERS: [u32; 2] = [WATER_SHEET_SHADER, 0xD825B71C];
const WATER_SHEET_SHADER: u32 = 0xE2D4E7A3;
/// WATER_SHEET_SHADER's foam sheets draw at this share of the game's alpha, so the white foam stays faint.
const WIBBLE_ALPHA: f64 = 0.2;
/// `cutout_glazing`: below the faintest intact pane's alpha (0.23), above a broken one's (0).
const CUTOUT_GLAZING_CUTOFF: f64 = 0.1;

/// `thpg_layers`: the base, up to 3 layers lerped over it, the alpha factors and the normal map.
#[derive(Serialize)]
struct Layers {
    base: Base,
    alpha: Alpha,
    layers: Vec<Layer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    normal: Option<Normal>,
    /// A WIBBLE_SHADERS base UV animation: [velU, ampU, freqU, phaseU, velV, ampV, freqV, phaseV].
    #[serde(skip_serializing_if = "Option::is_none")]
    wibble: Option<[f64; 8]>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    glass: bool,
}

#[derive(Serialize)]
struct Base {
    tex: String,
    uv: usize,
    scale: f64,
    tint: [f64; 3],
    clamp: u8,
}

/// Alpha: the texture's alpha (`tex`), vertex alpha (`vc`), a constant and a mask, multiplied.
#[derive(Serialize)]
struct Alpha {
    tex: bool,
    vc: bool,
    value: f64,
    mask: Option<Mask>,
}

impl Alpha {
    /// The base texture's alpha alone.
    const BASE_TEXTURE: Self = Self {
        tex: true,
        vc: false,
        value: 1.0,
        mask: None,
    };
}

#[derive(Serialize)]
struct Mask {
    #[serde(skip)]
    slot: usize,
    tex: String,
    uv: Option<usize>,
    scale: f64,
    channel: usize,
    clamp: u8,
}

/// A colour layer, or a glazing shader's glass mask (`glaze`: the game's alpha is base alpha × (2 - mask)).
#[derive(Serialize)]
struct Layer {
    tex: String,
    uv: usize,
    scale: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    tint: Option<[f64; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    clamp: Option<u8>,
    /// Glazing shaders' colour layers: they add their weight to alpha.
    #[serde(skip_serializing_if = "Option::is_none")]
    solid: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    glaze: Option<bool>,
    alpha: Alpha,
}

#[derive(Serialize)]
struct Normal {
    tex: String,
    uv: usize,
    scale: f64,
}

fn value(m: &Material, r: Option<Ref>) -> f64 {
    r.map_or(1.0, |r| r.value(m))
}

fn scale(m: &Material, refs: &[Ref]) -> f64 {
    round(refs.iter().map(|r| r.value(m)).product(), 5)
}

/// A linear RGB tint: a whole constant, or one value as grey.
fn tint(m: &Material, r: Option<Ref>) -> [f64; 3] {
    if let Some(addr) = r.and_then(|r| r.colour()) {
        let v = m.consts.get(&addr).copied().unwrap_or([1.0; 4]);
        return std::array::from_fn(|c| round(srgb_to_linear(v[c]), 4));
    }
    [round(srgb_to_linear(value(m, r)), 4); 3]
}

impl SceneExport<'_> {
    /// A material drawn by the app's layered material. None when the recipe doesn't fit (missing textures, a
    /// decoding mistake), so the plain export applies.
    pub(super) fn layered_material(
        &mut self,
        key: u32,
        m: &Material,
        recipe: &Recipe,
    ) -> Option<MatInfo> {
        let roles = self.roles(m);
        let (layers, base) = self.compose(key, m, recipe, &roles)?;
        let flat = base.placeholder();
        let mut mat = json!({"name": format!("{key:08x}"), "doubleSided": m.flags & TWO_SIDED_FLAG != 0,
            "extras": {"thpg_layers": layers},
            "pbrMetallicRoughness": {"metallicFactor": 0.0, "roughnessFactor": 0.9}});
        if self.reflective(m, &roles) && (flat || m.blend == BLEND_ALPHA) {
            mat["pbrMetallicRoughness"]["roughnessFactor"] = json!(0.1); // glass: the game reflects its environment map
        }
        // Transparent draws can't batch, so blending is kept only where the recipe can really fade: an alpha below 1
        // or vertex alpha, or soft texture alpha or masks. Hard ones are cut-outs (as in most of the game's blended
        // layers).
        let alpha = &layers.alpha;
        let base_alpha = alpha.tex && base.has_alpha();
        let cutout = base_alpha || alpha.mask.is_some();
        // blob shadows and stains fade by their mask's soft edges, not a cut-out of it
        let soft_mask = m.blend == BLEND_ALPHA
            && alpha
                .mask
                .as_ref()
                .is_some_and(|mk| self.textures[&m.textures[mk.slot]].soft_alpha(mk.channel));
        let fades = alpha.value < 0.999
            || alpha.vc && self.vertex_alpha.contains(&key)
            || base_alpha && base.soft_alpha(3)
            || soft_mask;
        if lists::get().shaders.cutout_glazing.contains(&key) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(CUTOUT_GLAZING_CUTOFF);
        } else if let Some(cutoff) = alpha_cutoff(m.blend, m.alpha_test) {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(cutoff);
        } else if m.blend == BLEND_ALPHA && fades {
            mat["alphaMode"] = json!("BLEND");
            if m.alpha_test != 0 {
                mat["extras"]["depth_write"] = json!(true);
            }
        } else if m.blend == BLEND_ALPHA && cutout {
            mat["alphaMode"] = json!("MASK");
            mat["alphaCutoff"] = json!(0.5);
        }
        Some(MatInfo {
            index: Some(self.g.add("materials", mat)),
            uvs: MeshUvs::Raw,
        })
    }

    /// The recipe applied to the material, and its base texture. Writes the texture files as it goes.
    fn compose(
        &self,
        key: u32,
        m: &Material,
        recipe: &Recipe,
        roles: &[u8],
    ) -> Option<(Layers, Arc<Texture>)> {
        // Guards: a recipe that doesn't fit this material (a decoding mistake, or a program variant the log never
        // showed) falls back to the plain export, which handles flat tints, glass and normal-map-first shaders.
        let b = &recipe.base;
        let base_uv = b.uv.filter(|&u| u <= 3)?;
        if roles.get(b.slot) != Some(&b'L') || Some(b.slot) != self.base_slot(m, roles) {
            return None; // the recipe's base isn't the diffuse (e.g. a spec map read as the base)
        }
        let base_t = self.tex(m.textures[b.slot])?;
        let flat = base_t.placeholder();
        // A flat tint: the plain export handles plain ones (glass, metal, cloth); the layered material takes blended
        // decals shaped by a mask (blob shadows, stains), which the plain export can't cut out, and flat bases with
        // detail layers (painted kerbs, trims, curtains behind window glass).
        let decal = flat
            && m.blend == BLEND_ALPHA
            && recipe.alpha.mask.as_ref().is_some_and(|am| {
                roles.get(am.slot) == Some(&b'L')
                    && self
                        .tex(m.textures[am.slot])
                        .is_some_and(|t| !t.placeholder())
            });
        let density = self.uv_density.get(&key).copied();
        let overlay = m.alpha_test != 0 || m.blend == BLEND_ALPHA;
        if let Some(d) = density
            && base_uv != 0
            && !overlay
        {
            // UV 0, or the finest set when the mesh stores no UV 0 (its shader's vertex program doesn't read it)
            let reference = if d[0] > 0.0 {
                d[0]
            } else {
                let finest = d
                    .iter()
                    .copied()
                    .filter(|&x| x > 0.0)
                    .fold(f64::INFINITY, f64::min);
                if finest.is_finite() { finest } else { 0.0 }
            };
            if d[base_uv] > BLURRY * reference {
                return None; // an opaque base far blurrier on its UV set than the mesh's texture UVs
            }
        }
        let base_tex = self.layer_file(m, b.slot)?;
        let opaque = lists::get().shaders.opaque_textures.contains(&base_t.key);
        let mut alpha = Alpha {
            tex: recipe.alpha.tex && !opaque,
            vc: recipe.alpha.vc,
            value: round(
                value(m, recipe.alpha.constant).min(1.0)
                    * if m.shader == WATER_SHEET_SHADER {
                        WIBBLE_ALPHA
                    } else {
                        1.0
                    },
                4,
            ),
            mask: self.mask(m, &recipe.alpha),
        };
        if recipe
            .alpha
            .mask
            .as_ref()
            .is_some_and(|am| roles.get(am.slot) != Some(&b'L'))
        {
            // the recipe's alpha reads an environment / normal map here: that program variant writes something else
            // to alpha (the log never showed this material's); its cut-out is the base texture's alpha
            alpha = Alpha::BASE_TEXTURE;
        }
        let base_scale = scale(m, &b.scale);
        let base = Base {
            tex: base_tex,
            uv: base_uv,
            scale: base_scale,
            tint: tint(m, b.tint),
            clamp: m.address[b.slot],
        };
        let normal = self.normal(m, recipe, roles, base_uv, base_scale);
        // a colour layer on UV coordinates as coarse as a world map's (repeating less than every WORLD_UV_METRES) is
        // one flat colour over the mesh: the vertex program feeds that layer other coordinates. Masks on coarse sets
        // are leaf patches, as in the game.
        let density = density.unwrap_or([1.0; 4]);
        let mut detail = false; // a layer adding texture detail
        let layers = recipe
            .layers
            .iter()
            .filter_map(|l| {
                let (layer, adds_detail) = self.layer(m, l, roles, density)?;
                detail |= adds_detail;
                Some(layer)
            })
            .collect();
        if alpha
            .mask
            .as_ref()
            .is_some_and(|mk| mk.uv.is_some_and(|u| u > 3))
        {
            return None; // masked on a UV set the mesh doesn't carry
        }
        if flat && !decal && !detail {
            return None; // only the flat tint: the plain export draws it
        }
        let layers = Layers {
            base,
            alpha,
            layers,
            normal,
            // a cut-out pane doesn't blend, so its alpha stays as the game's
            glass: lists::get().shaders.glass.contains(&m.shader)
                && !lists::get().shaders.cutout_glazing.contains(&key),
            wibble: WIBBLE_SHADERS.contains(&m.shader).then(|| {
                std::array::from_fn(|i| {
                    let v = m
                        .consts
                        .get(&(0x100 + 0x10 * i as u32))
                        .map_or(0.0, |v| v[0]);
                    round(v, 4)
                })
            }),
        };
        Some((layers, base_t))
    }

    /// The texture in `slot` as a layer file (`_l`, linear), unless it's a normal or world map.
    fn layer_file(&self, m: &Material, slot: usize) -> Option<String> {
        let t = self.tex(*m.textures.get(slot)?)?;
        if t.usage == 1 || self.world.contains(&t.key) {
            return None;
        }
        Some(self.ktx2_file(&t, "_l", tx::Kind::Linear, || Cow::Borrowed(t.rgba())))
    }

    fn mask(&self, m: &Material, a: &recipes::Alpha) -> Option<Mask> {
        let mk = a.mask.as_ref()?;
        let channel = "xyzw".find(mk.ch.as_deref().unwrap_or("x")).unwrap_or(0);
        if mk.uv.is_some_and(|u| u > 3)
            && self
                .tex(*m.textures.get(mk.slot)?)
                .is_some_and(|t| t.placeholder() && t.rgba()[channel] >= 232)
        {
            return None; // a white placeholder on a UV set the mesh doesn't carry: no mask
        }
        Some(Mask {
            slot: mk.slot,
            tex: self.layer_file(m, mk.slot)?,
            uv: mk.uv,
            scale: scale(m, &mk.scale),
            channel,
            clamp: m.address[mk.slot],
        })
    }

    /// The normal map: its own fetch (UV set and tiling, often not the diffuse's: m_psPass0Tiling.y,
    /// m_psNormalTiling); recipes without one (kept from older logs) use the Pass0Normal slot on the base's.
    fn normal(
        &self,
        m: &Material,
        recipe: &Recipe,
        roles: &[u8],
        base_uv: usize,
        base_scale: f64,
    ) -> Option<Normal> {
        let names = self.names(m.shader);
        let rn = recipe.normal.as_ref();
        let n = match rn {
            Some(rn) if roles.get(rn.slot) == Some(&b'N') => rn.slot,
            _ => (0..roles.len())
                .find(|&i| {
                    roles[i] == b'N'
                        && names.is_none_or(|n| n.get(i).is_some_and(|s| s == "Pass0Normal"))
                })
                .or_else(|| roles.iter().position(|&r| r == b'N'))?,
        };
        let normal = self.tex(m.textures[n]).filter(|t| !t.placeholder())?;
        let (uv, scale) = match rn {
            Some(rn) if rn.slot == n && rn.uv.is_some_and(|u| u <= 3) => {
                (rn.uv.unwrap(), scale(m, &rn.scale))
            }
            _ => (base_uv, base_scale),
        };
        let tex = self.ktx2_file(&normal, "_ln", tx::Kind::Normal, || {
            Cow::Owned(tx::normal_map(&normal))
        });
        Some(Normal { tex, uv, scale })
    }

    /// A recipe layer as applied to the material, and whether it adds texture detail; None when unused here.
    fn layer(
        &self,
        m: &Material,
        l: &recipes::Layer,
        roles: &[u8],
        density: [f64; 4],
    ) -> Option<(Layer, bool)> {
        let (f, a) = (&l.fetch, &l.alpha);
        // a glazing shader's environment reflection: no colour here, but its mask marks the glass
        if lists::get().shaders.glaze.contains(&m.shader)
            && f.uv.is_none()
            && roles.get(f.slot) == Some(&b'E')
            && let Some(mk) = &a.mask
            && roles.get(mk.slot) == Some(&b'L')
            && mk.uv.is_some_and(|u| u <= 3)
            && let Some(mask) = self.mask(m, a)
        {
            let layer = Layer {
                tex: mask.tex.clone(),
                uv: mk.uv.unwrap(),
                scale: mask.scale,
                tint: None,
                clamp: None,
                solid: None,
                glaze: Some(true),
                alpha: Alpha {
                    tex: false,
                    vc: false,
                    value: 1.0,
                    mask: Some(mask),
                },
            };
            return Some((layer, false));
        }
        if roles.get(f.slot) != Some(&b'L') {
            return None; // the material fills this layer's slot with something else (a world map): unused
        }
        if self
            .names(m.shader)
            .is_some_and(|n| !n.get(f.slot).is_some_and(|s| s.contains("Diffuse")))
        {
            return None; // a spec or mask map decoded as a colour layer
        }
        if f.uv.is_some_and(|u| u <= 3 && density[u] > WORLD_UV_METRES) {
            return None;
        }
        let tex = self.layer_file(m, f.slot);
        let weight = value(m, a.constant);
        let (Some(tex), Some(uv)) = (tex, f.uv.filter(|&u| u <= 3)) else {
            return None;
        };
        if weight <= 0.0 {
            return None;
        }
        let mask = self.mask(m, a);
        if mask.as_ref().is_some_and(|mk| mk.uv.is_some_and(|u| u > 3)) {
            return None; // masked on a UV set the mesh doesn't carry
        }
        let placeholder = self.textures[&m.textures[f.slot]].placeholder();
        if placeholder && a.mask.is_none() {
            return None; // an unused layer slot
        }
        let detail = !placeholder
            || a.mask.as_ref().is_some_and(|mk| {
                m.textures
                    .get(mk.slot)
                    .and_then(|k| self.textures.get(k))
                    .is_some_and(|t| !t.placeholder())
            });
        let layer = Layer {
            tex,
            uv,
            scale: scale(m, &f.scale),
            tint: Some(tint(m, f.tint)),
            clamp: Some(m.address[f.slot]),
            solid: Some(lists::get().shaders.solid_layers.contains(&m.shader)),
            glaze: None,
            alpha: Alpha {
                tex: a.tex,
                vc: a.vc,
                value: round(weight, 4),
                mask,
            },
        };
        Some((layer, detail))
    }
}
