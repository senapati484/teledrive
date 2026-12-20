# Native Windows build and verification

The **RE-TeleDrive native Windows x64** workflow watches the `folio-native` branch
only. It uses `windows-2022`, pins the Rust MSVC host at 1.100.1, and builds
`re-teledrive-native` for `x86_64-pc-windows-msvc` with its own Cargo manifest and
lock. It does not build the old Tauri or web front end. Relevant workspace and
source changes trigger the build; no releases, installers, secrets, account
sessions or user data are created or published by this workflow. The previous
platform builds can coexist on `rust-port`.

## Gates

1. Resolve target-filtered locked Cargo metadata, follow **only** the native
   binary's normal and build dependency graph, and reject known browser-shell
   packages/aliases (Tauri, Wry, WebView2/WebView, Electron, Chromium, CEF and
   WebKit). Reject HTML, JavaScript, WASM and other listed web asset paths inside
   this crate. Windows GUI/native crates may still link standard Windows DLLs.
2. Run Windows unit tests and build the release-profile executable with MSVC.
3. Inspect the executable as a real AMD64 PE32+ GUI image. Check the Win32 GUI
   import and reject blocked ordinary **or delay-load** DLL imports, malformed
   tables, a CLR image, and raw embedded HTML document markers. See Microsoft’s
   [PE format reference](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format).
4. Stage exactly three files: `re-teledrive-native.exe`, `LICENSE` and
   `START-RU.md`. The quickstart points to the exact matching fork commit.
5. Launch the **staged executable** outside the repository with
   `--smoke-test --profile <absolute disposable directory>`, without Telegram
   credentials or account connection. The app’s smoke path is expected to create
   and paint the Win32 window, request close, and exit successfully. A runner
   sample must capture the app's own visible window. It inspects loaded modules
   and walks the smoke process's descendant chain, ignoring unrelated processes,
   and enforces a 30-second deadline. The job uploads the three files only after
   every gate passes; find the ZIP in that run’s **Artifacts**, not **Releases**.

The checks catch accidental reintroduction of known web shells; they do not
prove arbitrary native code never dynamically loads an unknown component or
that opaque compressed content is absent. They do not validate every GUI feature,
live Telegram behavior, binary reputation/signing, Visual C++ redistributable requirements, or the user's Windows PC.
The artifact is a portable preview, not a signed installer.

## Run locally on Windows

Use the [Windows runner toolchain list](https://github.com/actions/runner-images/blob/main/images/windows/Windows2022-Readme.md)
as a reference when installing Rust and MSVC. In PowerShell, from the repository root:

```powershell
rustup toolchain install 1.100.1-x86_64-pc-windows-msvc --profile minimal
$env:RUSTUP_TOOLCHAIN = '1.100.1-x86_64-pc-windows-msvc'
$env:CARGO_TARGET_DIR = Join-Path $env:TEMP 're-teledrive-native-build'
$manifest = 'native-rs/windows-native/Cargo.toml'
$target = 'x86_64-pc-windows-msvc'
$meta = Join-Path $env:TEMP 're-teledrive-native-metadata.json'

python -B native-rs/windows-native/ci/audit.py selftest
cargo metadata --manifest-path $manifest --format-version 1 --locked --filter-platform $target |
    Set-Content -LiteralPath $meta -Encoding utf8NoBOM
python -B native-rs/windows-native/ci/audit.py cargo $meta $manifest
cargo test --locked --manifest-path $manifest -p re-teledrive-native --target $target
cargo build --locked --release --manifest-path $manifest -p re-teledrive-native --bin re-teledrive-native --target $target

$exe = Join-Path $env:CARGO_TARGET_DIR "$target/release/re-teledrive-native.exe"
python -B native-rs/windows-native/ci/audit.py pe $exe
$profile = Join-Path $env:TEMP ('retd-smoke-' + [guid]::NewGuid())
New-Item -ItemType Directory -Path $profile | Out-Null
$p = Start-Process -FilePath $exe -WorkingDirectory $profile -ArgumentList @('--smoke-test', '--profile', ('"' + $profile + '"')) -Wait -PassThru
if ($p.ExitCode -ne 0) { throw "Native GUI smoke failed: $($p.ExitCode)" }
```

A manual dispatch is additionally branch-gated. GitHub may require the workflow
to exist on the default branch before allowing manual dispatch; the intended
initial run is the branch-scoped `push` event. See GitHub’s
[workflow dispatch event reference](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows#workflow_dispatch).
