//! Stage only the expected first-party release UI files, not an arbitrary asset directory.
use std::{env, fs, path::PathBuf};

fn main() {
    let manifest =
        PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo manifest directory"));
    let dist = manifest.join("../../ui/dist");
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo output directory"));
    let assets_out = out.join("embedded-ui");
    fs::create_dir_all(&assets_out).expect("create Rust UI asset staging directory");

    let mut code = String::from("const UI: &[(&str, &[u8])] = &[\n");
    for (name, limit) in [
        ("index.html", 128 * 1024),
        ("boot.js", 128 * 1024),
        ("ui.css", 2 * 1024 * 1024),
        ("teledrive.png", 2 * 1024 * 1024),
        ("teledrive-ui.js", 4 * 1024 * 1024),
        ("teledrive-ui_bg.wasm", 24 * 1024 * 1024),
    ] {
        let source = dist.join(name);
        println!("cargo:rerun-if-changed={}", source.display());
        let meta = fs::symlink_metadata(&source).unwrap_or_else(|_| {
            panic!("Missing {name}. Run `trunk build --release --locked` in native-rs/ui first.")
        });
        assert!(
            meta.file_type().is_file() && (1..=limit).contains(&meta.len()),
            "Invalid UI release asset: {name}"
        );
        let bytes = fs::read(source).expect("read built release UI file");
        if name.ends_with(".wasm") {
            assert!(
                bytes.starts_with(b"\0asm"),
                "Expected a compiled WebAssembly module"
            );
        }
        fs::write(assets_out.join(name), bytes).expect("stage compiled asset");
        code.push_str(&format!(
            "({name:?}, include_bytes!(\"embedded-ui/{name}\")),\n"
        ));
    }
    code.push_str("];\n");
    fs::write(out.join("ui-assets.rs"), code).expect("write embedded UI manifest");
    tauri_build::build();
}
