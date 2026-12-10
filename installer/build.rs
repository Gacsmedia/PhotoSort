//! Packs PhotoSort (the files in ../dist, or in %PHOTOSORT_DIST%) into the setup program.
//!
//! payload.bin: "PSPK", file count (u32), then per file: name length (u16), name,
//! size (u64), packed size (u64), deflate data. All numbers little-endian.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let here = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let dist = env::var_os("PHOTOSORT_DIST").map(PathBuf::from).unwrap_or_else(|| here.join("../dist"));
    println!("cargo:rerun-if-env-changed=PHOTOSORT_DIST");
    let files = [
        ("photosort.exe", dist.join("photosort.exe")),
        ("LICENSE.txt", here.join("../LICENSE")),
        ("mpv/mpv.exe", dist.join("mpv/mpv.exe")),
        ("mpv/d3dcompiler_43.dll", dist.join("mpv/d3dcompiler_43.dll")),
        ("mpv/LICENSE.txt", here.join("mpv-license.txt")),
    ];
    let mut out = b"PSPK".to_vec();
    out.extend((files.len() as u32).to_le_bytes());
    for (name, path) in files {
        println!("cargo:rerun-if-changed={}", path.display());
        let data = fs::read(&path)
            .unwrap_or_else(|e| panic!("{}: {e}\nBuild PhotoSort into dist first: see build-installer.ps1", path.display()));
        let packed = miniz_oxide::deflate::compress_to_vec(&data, 9);
        out.extend((name.len() as u16).to_le_bytes());
        out.extend(name.as_bytes());
        out.extend((data.len() as u64).to_le_bytes());
        out.extend((packed.len() as u64).to_le_bytes());
        out.extend(packed);
    }
    fs::write(Path::new(&env::var("OUT_DIR").unwrap()).join("payload.bin"), out).unwrap();

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let icon = here.join("../assets/icon.res");
        println!("cargo:rerun-if-changed={}", icon.display());
        println!("cargo:rustc-link-arg-bins={}", icon.display());
    }
}
