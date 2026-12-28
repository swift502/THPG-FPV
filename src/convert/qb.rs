//! Minimal reader for THPG QB files: global values (structs, arrays, vectors, keys), enough to walk node arrays.
//! Scripts are skipped.

use std::collections::{HashMap, HashSet};

use indexmap::IndexMap;

use super::pak::be32;

const T_INT: u32 = 0x01;
const T_FLOAT: u32 = 0x02;
const T_STR: u32 = 0x03;
const T_WSTR: u32 = 0x04;
const T_VEC2: u32 = 0x05;
const T_VEC3: u32 = 0x06;
const T_SCRIPT: u32 = 0x07;
const T_STRUCT: u32 = 0x0A;
const T_ARRAY: u32 = 0x0C;
const T_KEY: u32 = 0x0D;
const T_KEYSTR: u32 = 0x1A;
const T_STRPTR: u32 = 0x1B;
const T_QS: u32 = 0x1C;

fn inline(vt: u32) -> bool {
    matches!(vt, T_INT | T_FLOAT | T_KEY | T_KEYSTR | T_STRPTR | T_QS)
}

#[derive(Clone, Debug)]
pub enum Value {
    Int(i32),
    Float(f32),
    /// A string (its text isn't needed).
    Str,
    Vec(Vec<f32>),
    /// A checksum (as opposed to a plain integer).
    Key(u32),
    Struct(Struct),
    Array(Vec<Value>),
}

/// A struct's named items, in order, and its unnamed checksum flags (`CreatedAtStart`, `TrickObject`, ...).
#[derive(Clone, Debug, Default)]
pub struct Struct {
    pub items: IndexMap<u32, Value>,
    pub flags: HashSet<u32>,
}

impl Value {
    /// The value as a checksum or integer key (Python compares both as ints).
    pub fn key(&self) -> Option<u32> {
        match *self {
            Value::Key(k) => Some(k),
            Value::Int(i) => Some(i as u32),
            _ => None,
        }
    }

    pub fn floats(&self) -> Option<Vec<f64>> {
        match self {
            Value::Vec(v) => Some(v.iter().map(|&x| x as f64).collect()),
            _ => None,
        }
    }
}

impl Struct {
    pub fn get(&self, key: u32) -> Option<&Value> {
        self.items.get(&key)
    }

    pub fn has(&self, key: u32) -> bool {
        self.items.contains_key(&key)
    }

    pub fn key(&self, key: u32) -> Option<u32> {
        self.get(key).and_then(Value::key)
    }
}

pub struct Qb {
    /// Name key -> value.
    pub globals: HashMap<u32, Value>,
}

impl Qb {
    /// The global struct `name` out of an archive of many QB files (`QB.PAB`), found by its header. A file's offsets
    /// count from its start, 0x1C before its first global.
    pub fn archived_struct(archive: &[u8], name: u32) -> Option<Struct> {
        let header = (u64::from(0x0020_0A00_u32) << 32 | u64::from(name)).to_be_bytes();
        let file = &archive[memchr::memmem::find(archive, &header)?.checked_sub(0x1C)?..];
        let p = be32(file, 0x1C + 12) as usize;
        match (Reader { d: file }).value(T_STRUCT, p).ok()? {
            (Value::Struct(s), _) => Some(s),
            _ => None,
        }
    }

    pub fn parse(data: &[u8]) -> Result<Self, String> {
        let r = Reader { d: data };
        let mut globals = HashMap::new();
        let mut o = 0x1C;
        while o < data.len() {
            let (t, name) = (be32(data, o), be32(data, o + 4));
            let vt = (t >> 8) & 0xFF;
            if vt == T_SCRIPT {
                let p = be32(data, o + 12) as usize;
                o = (p + 12 + be32(data, p + 8) as usize + 3) & !3;
                continue;
            }
            let val;
            if inline(vt) {
                val = Reader::inline(vt, be32(data, o + 12));
                o += 20;
            } else {
                (val, o) = r.value(vt, be32(data, o + 12) as usize)?;
            }
            globals.insert(name, val);
        }
        Ok(Self { globals })
    }
}

struct Reader<'a> {
    d: &'a [u8],
}

impl Reader<'_> {
    fn inline(vt: u32, raw: u32) -> Value {
        match vt {
            T_INT => Value::Int(raw as i32),
            T_FLOAT => Value::Float(f32::from_bits(raw)),
            _ => Value::Key(raw),
        }
    }

    /// (value, end of its contiguous block)
    fn value(&self, vt: u32, p: usize) -> Result<(Value, usize), String> {
        let d = self.d;
        match vt {
            T_STR | T_WSTR => {
                let term: &[u8] = if vt == T_WSTR { b"\0\0" } else { b"\0" };
                let e = p + memchr::memmem::find(&d[p..], term).ok_or("unterminated QB string")?;
                Ok((Value::Str, (e + term.len() + 3) & !3))
            }
            T_VEC2 | T_VEC3 => {
                let n = if vt == T_VEC2 { 2 } else { 3 };
                let v = (0..n)
                    .map(|i| f32::from_bits(be32(d, p + 4 + 4 * i)))
                    .collect();
                Ok((Value::Vec(v), p + 4 + 4 * n))
            }
            T_STRUCT => self.structure(p),
            T_ARRAY => self.array(p),
            _ => Err(format!("unknown QB value type {vt:x} at {p:x}")),
        }
    }

    fn structure(&self, p: usize) -> Result<(Value, usize), String> {
        let d = self.d;
        let mut s = Struct::default();
        let mut end = p + 8;
        let mut q = be32(d, p + 4) as usize;
        while q != 0 {
            let (t, name, val, next) =
                (be32(d, q), be32(d, q + 4), be32(d, q + 8), be32(d, q + 12));
            let vt = (t >> 16) & 0x7F;
            end = end.max(q + 16);
            if inline(vt) {
                let v = Self::inline(vt, val);
                match v {
                    Value::Key(k) if name == 0 => {
                        s.flags.insert(k);
                    }
                    _ => {
                        s.items.insert(name, v);
                    }
                }
            } else {
                let (v, e) = self.value(vt, val as usize)?;
                s.items.insert(name, v);
                end = end.max(e);
            }
            q = next as usize;
        }
        Ok((Value::Struct(s), end))
    }

    fn array(&self, p: usize) -> Result<(Value, usize), String> {
        let d = self.d;
        let (et, cnt) = ((be32(d, p) >> 8) & 0xFF, be32(d, p + 4) as usize);
        if cnt == 0 {
            let end = if be32(d, p + 8) == 0 { p + 12 } else { p + 8 };
            return Ok((Value::Array(vec![]), end));
        }
        let ptr = be32(d, p + 8);
        let mut end = p + 12;
        let words: Vec<u32> = if cnt == 1 {
            vec![ptr]
        } else {
            end = end.max(ptr as usize + 4 * cnt);
            (0..cnt).map(|i| be32(d, ptr as usize + 4 * i)).collect()
        };
        if inline(et) {
            return Ok((
                Value::Array(words.iter().map(|&w| Self::inline(et, w)).collect()),
                end,
            ));
        }
        let mut items = Vec::with_capacity(words.len());
        for q in words {
            let (v, e) = self.value(et, q as usize)?;
            items.push(v);
            end = end.max(e);
        }
        Ok((Value::Array(items), end))
    }
}
