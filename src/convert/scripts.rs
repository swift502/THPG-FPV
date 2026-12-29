//! Script bodies of QB files (LZSS-compressed), and finding byte patterns in them.

use std::collections::HashMap;

use memchr::memmem;

use super::pak::be32;

/// Every match of `pat` followed by `n` more bytes, scanning left to right without overlaps: (match start, the `n`
/// bytes).
pub fn find_all<'a>(hay: &'a [u8], pat: &[u8], n: usize) -> Vec<(usize, &'a [u8])> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= hay.len() {
        let Some(i) = memmem::find(&hay[pos..], pat) else {
            break;
        };
        let j = pos + i;
        if j + pat.len() + n > hay.len() {
            break;
        }
        out.push((j, &hay[j + pat.len()..j + pat.len() + n]));
        pos = j + pat.len() + n;
    }
    out
}

/// Decompress a script body (LZSS: 4 KiB window starting at 4078, flag byte per 8 items, LSB first). None when the
/// data runs out mid-item.
fn lzss(src: &[u8], size: usize) -> Option<Vec<u8>> {
    let mut ring = [0u8; 4096];
    let (mut r, mut out, mut i, mut flags) = (4078usize, Vec::with_capacity(size), 0usize, 0u32);
    while out.len() < size && i < src.len() {
        flags >>= 1;
        if flags & 0x100 == 0 {
            flags = src[i] as u32 | 0xFF00;
            i += 1;
        }
        if flags & 1 != 0 {
            if let Some(&c) = src.get(i) {
                out.push(c);
                ring[r] = c;
                r = (r + 1) & 4095;
            }
            i += 1;
        } else {
            let (a, b) = (*src.get(i)? as usize, *src.get(i + 1)? as usize);
            let (off, n) = (a | (b & 0xF0) << 4, (b & 0x0F) + 3);
            let run: Vec<u8> = (0..n).map(|k| ring[(off + k) & 4095]).collect();
            i += 2;
            for c in run {
                out.push(c);
                ring[r] = c;
                r = (r + 1) & 4095;
            }
        }
    }
    Some(out)
}

/// Script items (type 0x00200700) of a QB file, or of QB.PAB's concatenation, by name: decompressed bodies. The
/// first item of a name wins.
pub fn qb_scripts(qb: &[u8]) -> HashMap<u32, Vec<u8>> {
    let mut out = HashMap::new();
    let mut i = 0;
    loop {
        let Some(k) = memmem::find(&qb[i..], b"\x00\x20\x07\x00") else {
            return out;
        };
        i += k;
        if i + 32 > qb.len() {
            return out;
        }
        let name = be32(qb, i + 4);
        let (size, csize) = (be32(qb, i + 24) as usize, be32(qb, i + 28) as usize);
        if 0 < csize
            && csize <= size
            && size < 1 << 20
            && i + 32 + csize <= qb.len()
            && !out.contains_key(&name)
        {
            let body = &qb[i + 32..i + 32 + csize];
            let data = if csize < size {
                lzss(body, size)
            } else {
                Some(body.to_vec())
            };
            if let Some(data) = data {
                out.insert(name, data);
            }
        }
        i += 4;
    }
}
