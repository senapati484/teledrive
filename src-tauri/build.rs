fn main() {
    // Enable DELAYLOAD linking for WinFsp on Windows targets so the app can
    // start cleanly and report an actionable error when WinFsp is not installed
    // or is outside the default DLL search path.
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp::build::winfsp_link_delayload();
    }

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
