fn main() {
    // Enable DELAYLOAD linking for WinFsp on Windows targets.
    // Without this, winfsp-x64.dll is loaded at process startup (hard link),
    // causing a crash if WinFsp is not in the DLL search path.
    // With DELAYLOAD, the DLL is only loaded when a WinFsp function is first called,
    // allowing the app to start and show a proper error if WinFsp is missing.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winfsp::build::winfsp_link_delayload();
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-link-lib=framework=LocalAuthentication");
        cc::Build::new()
            .file("src/biometrics_macos.m")
            .flag("-Wno-unused-parameter")
            .compile("teledrive_biometrics_macos");
    }
    tauri_build::build();
}
