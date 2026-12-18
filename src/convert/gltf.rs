//! Minimal glTF 2.0 binary (.glb) writer.

use std::{collections::HashMap, path::Path};

use serde_json::{Map, Value, json};

pub const FLOAT: u32 = 5126;
pub const USHORT: u32 = 5123;
pub const ARRAY_BUFFER: u32 = 34962;
pub const ELEMENT_ARRAY_BUFFER: u32 = 34963;
const REPEAT: u32 = 10497;
const CLAMP_TO_EDGE: u32 = 33071;
const LINEAR: u32 = 9729;
const LINEAR_MIPMAP_LINEAR: u32 = 9987;

pub struct Gltf {
    pub j: Map<String, Value>,
    bin: Vec<u8>,
    images: HashMap<String, usize>,
    textures: HashMap<(String, u8), usize>,
}

impl Gltf {
    pub fn new(generator: &str) -> Self {
        // sampler k: bit 0 clamps S (U), bit 1 T (V)
        let samplers: Vec<Value> = (0..4)
            .map(|k| {
                json!({
                    "wrapS": if k & 1 != 0 { CLAMP_TO_EDGE } else { REPEAT },
                    "wrapT": if k & 2 != 0 { CLAMP_TO_EDGE } else { REPEAT },
                    "magFilter": LINEAR, "minFilter": LINEAR_MIPMAP_LINEAR,
                })
            })
            .collect();
        let j = json!({
            "asset": {"version": "2.0", "generator": generator}, "scene": 0, "scenes": [{"nodes": []}],
            "nodes": [], "meshes": [], "materials": [], "textures": [], "images": [],
            "samplers": samplers, "accessors": [], "bufferViews": [], "buffers": [{"byteLength": 0}],
        });
        let Value::Object(j) = j else { unreachable!() };
        Self {
            j,
            bin: Vec::new(),
            images: HashMap::new(),
            textures: HashMap::new(),
        }
    }

    pub fn list(&mut self, key: &str) -> &mut Vec<Value> {
        self.j[key].as_array_mut().unwrap()
    }

    /// Append a buffer view + accessor; `components` > 0 also records min / max (required for POSITION).
    pub fn accessor(
        &mut self,
        data: &[u8],
        ctype: u32,
        count: usize,
        typ: &str,
        target: u32,
        components: usize,
    ) -> usize {
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        let view = json!({"buffer": 0, "byteOffset": self.bin.len(), "byteLength": data.len(), "target": target});
        self.list("bufferViews").push(view);
        self.bin.extend_from_slice(data);
        let mut a = json!({
            "bufferView": self.list("bufferViews").len() - 1, "componentType": ctype, "count": count, "type": typ,
        });
        if components > 0 {
            let v: Vec<f64> = data
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes(c.try_into().unwrap()) as f64)
                .collect();
            let min: Vec<f64> = (0..components)
                .map(|k| {
                    v[k..]
                        .iter()
                        .step_by(components)
                        .copied()
                        .fold(f64::INFINITY, f64::min)
                })
                .collect();
            let max: Vec<f64> = (0..components)
                .map(|k| {
                    v[k..]
                        .iter()
                        .step_by(components)
                        .copied()
                        .fold(f64::NEG_INFINITY, f64::max)
                })
                .collect();
            a["min"] = json!(min);
            a["max"] = json!(max);
        }
        self.add("accessors", a)
    }

    pub fn texture(&mut self, uri: &str, clamp: u8) -> usize {
        if !self.images.contains_key(uri) {
            let i = self.add("images", json!({"uri": uri}));
            self.images.insert(uri.to_string(), i);
        }
        let key = (uri.to_string(), clamp);
        if !self.textures.contains_key(&key) {
            let source = self.images[uri];
            let i = self.add("textures", json!({"source": source, "sampler": clamp}));
            self.textures.insert(key.clone(), i);
        }
        self.textures[&key]
    }

    pub fn add(&mut self, key: &str, item: Value) -> usize {
        let list = self.list(key);
        list.push(item);
        list.len() - 1
    }

    /// Drop textures no material references (some are registered on paths that end up not using them), and
    /// their images: Bevy's glTF loader loads every texture, as sRGB unless a material uses it as a normal map, so
    /// an orphaned normal map could win the load of a path another file uses as linear data.
    fn prune_textures(&mut self) {
        const SLOTS: [(Option<&str>, &str); 5] = [
            (Some("pbrMetallicRoughness"), "baseColorTexture"),
            (Some("pbrMetallicRoughness"), "metallicRoughnessTexture"),
            (None, "normalTexture"),
            (None, "occlusionTexture"),
            (None, "emissiveTexture"),
        ];
        let mut keep = std::collections::BTreeSet::new();
        for m in self.j["materials"].as_array().unwrap() {
            for (parent, slot) in SLOTS {
                let holder = match parent {
                    Some(p) => m.get(p),
                    None => Some(m),
                };
                if let Some(t) = holder.and_then(|h| h.get(slot)) {
                    keep.insert(t["index"].as_u64().unwrap() as usize);
                }
            }
        }
        let tex_map: HashMap<usize, usize> = keep
            .iter()
            .enumerate()
            .map(|(new, &old)| (old, new))
            .collect();
        let textures = self.j["textures"].as_array().unwrap().clone();
        let imgs: std::collections::BTreeSet<usize> = keep
            .iter()
            .map(|&i| textures[i]["source"].as_u64().unwrap() as usize)
            .collect();
        let img_map: HashMap<usize, usize> = imgs
            .iter()
            .enumerate()
            .map(|(new, &old)| (old, new))
            .collect();
        let new_textures: Vec<Value> = keep
            .iter()
            .map(|&i| {
                let mut t = textures[i].clone();
                t["source"] = json!(img_map[&(t["source"].as_u64().unwrap() as usize)]);
                t
            })
            .collect();
        let images = self.j["images"].as_array().unwrap().clone();
        self.j["images"] = Value::Array(imgs.iter().map(|&i| images[i].clone()).collect());
        self.j["textures"] = Value::Array(new_textures);
        for m in self.list("materials") {
            for (parent, slot) in SLOTS {
                let holder = match parent {
                    Some(p) => m.get_mut(p),
                    None => Some(&mut *m),
                };
                if let Some(t) = holder.and_then(|h| h.get_mut(slot)) {
                    let old = t["index"].as_u64().unwrap() as usize;
                    t["index"] = json!(tex_map[&old]);
                }
            }
        }
        self.images.clear();
        self.textures.clear();
    }

    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        self.prune_textures();
        while self.bin.len() % 4 != 0 {
            self.bin.push(0);
        }
        self.j["buffers"][0]["byteLength"] = json!(self.bin.len());
        let out: Map<String, Value> = self
            .j
            .iter()
            .filter(|(_, v)| v.as_array().is_none_or(|a| !a.is_empty()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let mut js = serde_json::to_vec(&out).unwrap();
        while js.len() % 4 != 0 {
            js.push(b' ');
        }
        let mut f = Vec::with_capacity(28 + js.len() + self.bin.len());
        f.extend(0x46546C67u32.to_le_bytes());
        f.extend(2u32.to_le_bytes());
        f.extend(((12 + 8 + js.len() + 8 + self.bin.len()) as u32).to_le_bytes());
        f.extend((js.len() as u32).to_le_bytes());
        f.extend(0x4E4F534Au32.to_le_bytes());
        f.extend(&js);
        f.extend((self.bin.len() as u32).to_le_bytes());
        f.extend(0x004E4942u32.to_le_bytes());
        f.extend(&self.bin);
        std::fs::write(path, f)
    }
}

/// Little-endian bytes of f32 values.
pub fn f32_bytes(v: impl IntoIterator<Item = f32>) -> Vec<u8> {
    v.into_iter().flat_map(f32::to_le_bytes).collect()
}
