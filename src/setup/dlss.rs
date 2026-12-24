//! The release DLSS runtime travels in the exe. Refresh it on Play, including for existing installs.

use std::{fs, io, path::Path};

const DLL: &[u8] = include_bytes!(concat!(
    env!("DLSS_SDK"),
    "/lib/Windows_x86_64/rel/nvngx_dlss.dll"
));
const LICENSE: &[u8] = include_bytes!(concat!(env!("DLSS_SDK"), "/LICENSE.txt"));
const NOTICES: &[u8] = include_bytes!("../../data/dlss-notices.txt");

pub fn install() -> io::Result<()> {
    // dlss_wgpu looks for release binaries in this layout under DLSS_SDK.
    let root = crate::paths::cache().join("dlss");
    let dir = root.join("lib/Windows_x86_64/rel");
    fs::create_dir_all(&dir)?;
    refresh(&root.join("LICENSE.txt"), LICENSE)?;
    refresh(&root.join("NOTICES.txt"), NOTICES)?;
    refresh(&dir.join("nvngx_dlss.dll"), DLL)?;
    // SAFETY: Windows permits process environment changes while other threads are running.
    unsafe { std::env::set_var("DLSS_SDK", root) };
    Ok(())
}

fn refresh(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::read(path).is_ok_and(|existing| existing == bytes) {
        return Ok(());
    }
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(tmp, path)
}
