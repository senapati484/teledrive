fn main() {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" {
        println!("cargo:rustc-link-lib=framework=LocalAuthentication");
        cc::Build::new()
            .file("src/biometrics_macos.m")
            .flag("-fobjc-arc")
            .flag("-Wno-unused-parameter")
            .compile("teledrive_biometrics_macos");
    } else if target_os == "ios" {
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=UIKit");
        println!("cargo:rustc-link-lib=framework=PhotosUI");
        println!("cargo:rustc-link-lib=framework=UniformTypeIdentifiers");
        cc::Build::new()
            .file("src/lazy_picker_ios.m")
            .flag("-fobjc-arc")
            .flag("-Wno-unused-parameter")
            .compile("teledrive_lazy_picker_ios");
    }
    tauri_build::build();
}
