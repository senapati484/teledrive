# RE-TeleDrive

A work-in-progress Rust rewrite of [TeleDrive](https://github.com/senapati484/teledrive), a personal drive backed by your own private Telegram channel. The new code is on [the rust-port branch](https://github.com/saymonpolicity/RE-TeleDrive/tree/rust-port). The original React/Tauri app remains in the repository for comparison and compatibility.

## Try the preview

- Run the native Rust host and Rust/WASM UI using a local profile. Browse, search and organize files, or upload and download without Telegram in offline mode.
- A separate Telegram profile supports standard sign-in, drive discovery and guarded transfers. Windows native automatically checks ownership and catalog compatibility before enabling writes. The local web server still requires explicit opt-in. Test against nonessential data after backing up your catalog.
- Use the optional WebView wrapper on desktop or open the same UI in a browser.

[Setup](https://github.com/saymonpolicity/RE-TeleDrive/blob/rust-port/native-rs/README.md) · [Быстрый старт](https://github.com/saymonpolicity/RE-TeleDrive/blob/rust-port/native-rs/START-RU.md) · [Feature and migration ledger](https://github.com/saymonpolicity/RE-TeleDrive/blob/rust-port/native-rs/PARITY.md)

## Builds and limits

[GitHub Actions](https://github.com/saymonpolicity/RE-TeleDrive/actions) shows actual job status and downloadable artifacts from successful jobs. Desktop jobs on Windows x64, Linux x64 and macOS Intel/Apple Silicon prepare portable, unsigned development previews. The base Android and iOS jobs compile reusable core crates only. A separate [Android debug APK workflow](https://github.com/saymonpolicity/RE-TeleDrive/actions/workflows/re-teledrive-android.yml) packages the experimental offline Rust preview for Android ARM64; use an APK artifact only from a successful run. There is no iOS IPA. Upstream installers are not RE-TeleDrive.

Feature and visual parity are not complete. Keep the upstream client for production vaults and remote automatic backup. [Validation](https://github.com/saymonpolicity/RE-TeleDrive/blob/rust-port/native-rs/VALIDATION.md) distinguishes verified features and synthetic transfer benchmarks from unmeasured real Telegram throughput and whole-app memory.

## Credit and license

Based on **TeleDrive** by [senapati484 and contributors](https://github.com/senapati484/teledrive/graphs/contributors). The original [README](https://github.com/senapati484/teledrive/blob/main/README.md), history and notices remain available. Distributed under [GNU GPL v3](LICENSE). Not affiliated with Telegram.
