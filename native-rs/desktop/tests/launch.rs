#![cfg(target_os = "linux")]
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::{Command, Output},
    time::{SystemTime, UNIX_EPOCH},
};
struct TestDir(PathBuf);
impl TestDir {
    fn new(label: &str) -> Self {
        let d = std::env::temp_dir().join(format!(
            "reteledrive-{label}-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&d).unwrap();
        Self(d)
    }
}
impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
const HOST: &str = r#"#!/bin/sh
set -eu
case "$1" in
  init)
    mkdir -m 700 "$2"
    printf '[]' > "$2/catalog.json"
    ;;
  serve)
    shift
    stop=no
    while [ "$#" -gt 0 ]; do
      case "$1" in
        --profile) profile=$2; [ -f "$profile/catalog.json" ]; shift 2 ;;
        --assets) [ -f "$2/index.html" ]; shift 2 ;;
        --port) [ "$2" = 0 ]; shift 2 ;;
        --stop-on-stdin-eof) stop=yes; shift ;;
        *) exit 99 ;;
      esac
    done
    [ "$stop" = yes ]
    printf '%s\n' "Open http://127.0.0.1:47218/ in a local browser. Press Ctrl-C to stop."
    # The wrapper owns and closes the write-end. Do not read any credentials.
    if read -r ignored; then exit 98; fi
    : > "$profile/clean-stop"
    ;;
  *) exit 97 ;;
esac
"#;
fn attempt(d: &TestDir, src: &str) -> Output {
    let host = d.0.join("signed-build-fixture");
    fs::write(&host, src).unwrap();
    fs::set_permissions(&host, fs::Permissions::from_mode(0o700)).unwrap();
    let assets = d.0.join("assets");
    fs::create_dir(&assets).unwrap();
    fs::write(assets.join("index.html"), "<h1>fixture</h1>").unwrap();
    Command::new(env!("CARGO_BIN_EXE_re-teledrive-desktop"))
        .args(["--offline", "--check-launch", "--profile", "test-profile"])
        .arg("--assets")
        .arg(assets)
        .arg("--host")
        .arg(host)
        .env("XDG_DATA_HOME", d.0.join("user-data"))
        .output()
        .unwrap()
}
#[test]
fn real_cli_initializes_separate_profile_and_waits_for_eof() {
    let d = TestDir::new("lifecycle");
    let r = attempt(&d, HOST);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    assert!(String::from_utf8_lossy(&r.stdout).contains("closed"));
    let app = d.0.join("user-data/re-teledrive");
    let p = app.join("offline/test-profile");
    assert!(p.join("clean-stop").is_file());
    assert_eq!(
        fs::metadata(&p).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert!(!app.join("telegram").exists());
}
#[test]
fn unsafe_startup_output_causes_early_cleanup_without_gui() {
    let d = TestDir::new("origin");
    let bad = HOST.replace("127.0.0.1", "remote.example");
    let r = attempt(&d, &bad);
    assert!(!r.status.success());
    assert!(String::from_utf8_lossy(&r.stderr).contains("loopback origin"));
    assert!(
        d.0.join("user-data/re-teledrive/offline/test-profile/clean-stop")
            .is_file()
    );
}
