//! The hand-picked lists of the game's objects, materials and shaders the converter treats specially:
//! `data/convert/*.json`, built into the exe. Ids are the 8-digit hex checksums reports show.

use std::{
    borrow::Borrow,
    collections::{BTreeMap, HashMap, HashSet},
    sync::OnceLock,
};

use serde::{Deserialize, de::DeserializeOwned};

/// A checksum, written as hex.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Deserialize)]
#[serde(try_from = "String")]
pub struct Key(pub u32);

impl TryFrom<String> for Key {
    type Error = std::num::ParseIntError;
    fn try_from(hex: String) -> Result<Self, Self::Error> {
        u32::from_str_radix(&hex, 16).map(Key)
    }
}

impl Borrow<u32> for Key {
    fn borrow(&self) -> &u32 {
        &self.0
    }
}

pub type Keys = HashSet<Key>;
/// Zone name -> its entry.
type PerZone<T> = BTreeMap<String, T>;

/// `ignored_objects.json`: objects left out, so the drone can fly through or because they're static here.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IgnoredObjects {
    /// Scene object owners or node names that no rule catches, mostly from object reports.
    pub zones: PerZone<Keys>,
    /// Object names, in every zone.
    pub named: Vec<String>,
    /// Object names `<zone>_<name>` in every zone, `##` standing for 00 to 99.
    pub numbered: Vec<String>,
}

/// `ignored_materials.json`: what's left out by the way it's drawn.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IgnoredMaterials {
    /// Meshes with these materials, in every scene including LODs. Their objects often hold street geometry too.
    pub materials: Keys,
    /// Cards drawn only with these textures.
    pub textures: Keys,
    /// Meshes with these shaders.
    pub shaders: Keys,
    /// Whole objects with a mesh drawn with one of these textures.
    pub object_textures: Keys,
}

/// Triangles removed from an object otherwise kept, as a report names them (`object`, `material`, `triangle`).
/// Indices count in the exported primitive (the object's mesh with that material), so they hold while the converter
/// decodes that mesh the same way.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Faces {
    pub object: Key,
    pub material: Key,
    pub triangles: Vec<usize>,
}

/// An object, or part of it, shifted or swung by hand. Without `triangles` and `vertices` the whole object moves (or its mesh
/// with `material`), else those of its mesh with that material: triangles numbered as in [`Faces`], vertices as in the
/// exported primitive. A moved triangle takes its vertices along, and so any other triangle sharing them.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Move {
    pub object: Key,
    pub material: Option<Key>,
    pub triangles: Option<Vec<usize>>,
    pub vertices: Option<Vec<usize>>,
    /// Swung about a vertical axis, before the offset.
    pub turn: Option<Turn>,
    /// Metres, added to world positions.
    #[serde(default)]
    pub offset: [f64; 3],
}

/// A hinge: the vertical axis through `pivot` (x, z), and degrees about it, counter-clockwise seen from above.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    pub pivot: [f64; 2],
    pub degrees: f64,
}

/// Placing node name -> degrees added to its yaw, counter-clockwise seen from above.
pub type Doors = HashMap<Key, f64>;

/// `special_shaders.json`: shaders (and textures) exported differently, see AGENTS.md "Conversion".
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpecialShaders {
    /// Alpha is base alpha × (fresnel + 1 - the environment reflection's mask), so frames, where the mask is 0, come
    /// out opaque. Other shaders' reflection masks are specular masks.
    pub glaze: Keys,
    /// Panes of glass. Their alpha is a blend weight in the game's display space, which the app converts for its
    /// linear blending.
    pub glass: Keys,
    /// Glazing shaders whose colour layers also add their weight to alpha.
    pub solid_layers: Keys,
    /// Glazing shells drawn as cut-outs (the Slums blocks): as blends their walls draw out of order. Intact panes are
    /// solid, broken ones holes.
    pub cutout_glazing: Keys,
    /// Cut-outs whose mask samples its own, differently tiled UV set. A glTF material has one base colour texture,
    /// so the mask can't be baked in and the plain export skips them.
    pub two_uv_mask: Keys,
    /// Additive shaders exported opaque: lamp panels. Other additive shaders stay skipped.
    pub opaque_additive: Keys,
    /// The same for single materials, where the shader also draws light effects: the Monuments display cases'
    /// insides and shelves.
    pub opaque_materials: Keys,
    /// Materials drawn from both sides although the game doesn't flag them: Bridge's Tasty Fish sign, whose back only
    /// Harbor's removed copy had.
    pub two_sided_materials: Keys,
    /// Additive materials exported as flat white: lamp tubes, whose far brighter than white tint blows their
    /// gradient texture out to solid in the game.
    pub lamp_tubes: Keys,
    /// Shaders the game draws unlit, so a tint is painted-in shading. We light them, so only its hue stays.
    pub unlit: Keys,
    /// Car paint: the diffuse's alpha is the paint mask.
    pub paint: Keys,
    /// Diffuses drawn opaque although the game blends them by their alpha, which is a reflection amount over a
    /// mirror image the app doesn't draw.
    pub opaque_textures: Keys,
}

/// `cloth.json`: materials that move as cloth in the app's breeze (`export/cloth.rs`).
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cloth {
    /// Held at the low U edge of their texture, the hoist.
    pub flags: Keys,
    /// Flags hanging from a pole along their top edge, which may slant.
    pub hung_flags: Keys,
    /// Held along the top of the sheet.
    pub banners: Keys,
    /// Banners that move like the widest ones: long slow waves running sideways.
    pub billows: Keys,
    /// Factors on how far some of the above move.
    pub reach: HashMap<Key, f64>,
}

/// `rebuilt_normals.json`: objects with misaligned or scrambled normals. Props use their master checksum, so every
/// placement gets the same normals.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RebuiltNormals {
    pub objects: PerZone<Keys>,
    /// (owner, material) pairs, for objects that also hold unrelated geometry.
    pub parts: HashSet<(Key, Key)>,
}

pub struct Lists {
    pub objects: IgnoredObjects,
    pub faces: PerZone<Vec<Faces>>,
    /// `moved_objects.json`: geometry moved out of what it intersects.
    pub moves: PerZone<Vec<Move>>,
    pub materials: IgnoredMaterials,
    /// `kept_breakables.json`: breakables kept anyway, large windows the drone should not fly through.
    pub breakables: PerZone<Keys>,
    /// `opened_doors.json`: placed objects swung open so the drone can fly through.
    pub doors: PerZone<Doors>,
    pub shaders: SpecialShaders,
    pub normals: RebuiltNormals,
    pub cloth: Cloth,
}

fn parse<T: DeserializeOwned>(file: &str, json: &str) -> T {
    serde_json::from_str(json).unwrap_or_else(|e| panic!("data/convert/{file}: {e}"))
}

macro_rules! list {
    ($file:literal) => {
        parse($file, include_str!(concat!("../../data/convert/", $file)))
    };
}

pub fn get() -> &'static Lists {
    static LISTS: OnceLock<Lists> = OnceLock::new();
    LISTS.get_or_init(|| Lists {
        objects: list!("ignored_objects.json"),
        faces: list!("ignored_faces.json"),
        moves: list!("moved_objects.json"),
        materials: list!("ignored_materials.json"),
        breakables: list!("kept_breakables.json"),
        doors: list!("opened_doors.json"),
        shaders: list!("special_shaders.json"),
        normals: list!("rebuilt_normals.json"),
        cloth: list!("cloth.json"),
    })
}
