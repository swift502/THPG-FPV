//! Embeds `data/icon.ico` as the exe's icon (Explorer, desktop, taskbar) on Windows/MSVC. The icon is written as a
//! compiled resource file (`.res`), which link.exe takes directly, so no resource compiler is needed. Its group id
//! is 1 (`ui::window_icon::ICON_ID`).

use std::path::PathBuf;

const ICON: &str = "data/icon.ico";

fn main() {
    println!("cargo:rerun-if-changed={ICON}");
    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows-msvc") {
        return;
    }
    let ico = std::fs::read(ICON).expect("read data/icon.ico");
    let res = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");
    std::fs::write(&res, icon_res(&ico)).expect("write icon.res");
    println!("cargo:rustc-link-arg-bins={}", res.display());
}

/// An `.ico` file as a `.res`: one RT_ICON per image (ids 1..n) and an RT_GROUP_ICON (id 1) listing them.
fn icon_res(ico: &[u8]) -> Vec<u8> {
    let u16_at = |o: usize| u16::from_le_bytes([ico[o], ico[o + 1]]);
    let u32_at = |o: usize| u32::from_le_bytes(ico[o..o + 4].try_into().unwrap());
    assert!(u16_at(0) == 0 && u16_at(2) == 1, "not an icon file");
    let count = u16_at(4) as usize;

    let mut res = Vec::new();
    // a .res file starts with an empty entry
    entry(&mut res, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend_from_slice(&[0, 0, 1, 0]);
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + i * 16;
        let size = u32_at(e + 8) as usize;
        let offset = u32_at(e + 12) as usize;
        let id = i as u16 + 1;
        entry(&mut res, 3, id, &ico[offset..offset + size]);
        // GRPICONDIRENTRY: the ICONDIRENTRY's first 12 bytes, then the resource id instead of the offset
        group.extend_from_slice(&ico[e..e + 12]);
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, 14, 1, &group);
    res
}

/// One resource with a numeric type and name, language neutral.
fn entry(res: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    res.extend_from_slice(&(data.len() as u32).to_le_bytes());
    res.extend_from_slice(&32u32.to_le_bytes()); // header size
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&kind.to_le_bytes());
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&name.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // data version
    let flags: u16 = if kind == 0 { 0 } else { 0x1030 }; // moveable, pure, discardable
    res.extend_from_slice(&flags.to_le_bytes());
    res.extend_from_slice(&0u16.to_le_bytes()); // language
    res.extend_from_slice(&0u32.to_le_bytes()); // version
    res.extend_from_slice(&0u32.to_le_bytes()); // characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}
