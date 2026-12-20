fn main() {
    println!("cargo:rerun-if-changed=re-teledrive.manifest");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
    {
        let file = std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap())
            .join("re-teledrive.manifest");
        println!("cargo:rustc-link-arg-bin=re-teledrive-native=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=re-teledrive-native=/MANIFESTINPUT:{}",
            file.display()
        );
    }
}
