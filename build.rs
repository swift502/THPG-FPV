//! Copies NVIDIA's DLSS runtime DLLs from the DLSS SDK next to the built
//! executable, where the DLSS runtime looks for them. `nvngx_dlssd.dll` is
//! DLSS Ray Reconstruction, which Solari's denoiser uses.

use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=DLSS_SDK");
    let Ok(sdk) = env::var("DLSS_SDK") else {
        return;
    };
    // OUT_DIR is inside target/<profile>/build/
    let out = PathBuf::from(env::var("OUT_DIR").unwrap());
    let profile_dir = out
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(|build| build.parent())
        .unwrap();
    for dll in ["nvngx_dlss.dll", "nvngx_dlssd.dll"] {
        let source = PathBuf::from(&sdk).join("lib/Windows_x86_64/rel").join(dll);
        println!("cargo:rerun-if-changed={}", source.display());
        if source.exists() {
            fs::copy(&source, profile_dir.join(dll)).unwrap();
        }
    }
}
