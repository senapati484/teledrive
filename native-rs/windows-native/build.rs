mod win_icon_res;
mod win_version_res;

fn main() {
    println!("cargo:rerun-if-changed=re-teledrive.manifest");
    println!("cargo:rerun-if-changed=assets/app-icon/re-teledrive.ico");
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
        let ico = include_bytes!("assets/app-icon/re-teledrive.ico");
        let mut resources = win_icon_res::from_ico(ico).expect("invalid bundled application ICO");
        let version = win_version_res::payload(
            env!("CARGO_PKG_VERSION_MAJOR")
                .parse()
                .expect("numeric major version"),
            env!("CARGO_PKG_VERSION_MINOR")
                .parse()
                .expect("numeric minor version"),
            env!("CARGO_PKG_VERSION_PATCH")
                .parse()
                .expect("numeric patch version"),
        );
        win_icon_res::append_resource(&mut resources, 16, 1, 0x0409, &version); // RT_VERSION
        let output = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap())
            .join("re-teledrive-icon.res");
        std::fs::write(&output, resources).expect("write Windows application icon resource");
        println!(
            "cargo:rustc-link-arg-bin=re-teledrive-native={}",
            output.display()
        );
    }
}
