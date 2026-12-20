# RE-TeleDrive Desktop shell

Optional, developer-run Tauri 2 WebView shell for the existing native Rust host and Rust/WASM UI. It neither alters the original TeleDrive app nor ships an installer, an updater or system-wide integration.

## Run

1. Build the host from the repository root with `cargo build --release --manifest-path native-rs/Cargo.toml -p re-teledrive`. Build the UI according to `native-rs/ui/NOTES.md`.
2. Install the official [Tauri prerequisites for your OS](https://v2.tauri.app/start/prerequisites/). Linux requires the GTK 3 and WebKitGTK 4.1 development libraries plus a desktop display; Windows requires the MSVC tools and WebView2; macOS requires Xcode command-line tools and the system WebKit.
3. Use binaries and assets built from this checkout; the WebView treats the local UI as trusted code. From the repo root, on Linux/macOS:
   ```sh
   cargo run --release --manifest-path native-rs/desktop/Cargo.toml --locked -- \
     --host native-rs/target/release/re-teledrive \
     --assets /absolute/path/to/built-wasm-ui --offline
   ```
   On Windows use `re-teledrive.exe` and quote complete Windows paths if they contain spaces. If the two installed binaries are side by side, `--host` is optional. Browser/web operating mode can still be used without this shell.
4. Choose `--telegram --profile personal` instead of `--offline` when you want to authenticate. The shell doesn't access existing TeleDrive credentials, doesn't pass your credentials as CLI arguments, and doesn't opt into remote changes. Live mode uses whatever standard login configuration the native host documents. Add `--allow-remote-write` and set `TELEDRIVE_CHANNEL_ID` only if you actually want the host's guarded writes on an explicitly selected existing channel.

The wrapper always uses separate `offline/<name>` and `telegram/<name>` storage below its own RE-TeleDrive OS per-user local app-data directory. Typical base directories: Linux `$XDG_DATA_HOME/re-teledrive` (defaults to `~/.local/share/re-teledrive`), Windows `%LOCALAPPDATA%\RETeleDrive\RE-TeleDrive\data`, and macOS `~/Library/Application Support/io.RETeleDrive.RE-TeleDrive`. Use distinct names for separate Telegram profiles. Unix profile directories are mode 0700; on Windows use your normal per-user LocalAppData permissions. The native browser storage is transient and does not provide Telegram authentication itself.

The wrapper owns the child process. It obtains a newly bound IPv4 loopback port from the exact child startup banner, allows document navigation only to that origin, denies popup/new-window requests, and grants no Tauri IPC capabilities, commands, plugins or asset protocol. The host's own CSP and request validation protect the HTTP surface. The wrapper cannot be used to browse websites; third-party assets and HTML must not be substituted. Closing the shell drops child stdin, requests normal shutdown, and waits; if necessary it then terminates and reaps the owned child. On shell crash, pipe EOF still reaches the host. Keep the application on a trusted local machine; OS users/processes with access to that user's workspace remain outside its protection.

## Verify without a GUI

```sh
cargo test --manifest-path native-rs/desktop/Cargo.toml --locked --no-default-features
cargo run --manifest-path native-rs/desktop/Cargo.toml --locked --no-default-features -- \
  --host native-rs/target/release/re-teledrive \
  --assets /absolute/path/to/built-wasm-ui --offline --profile smoke --check-launch
```

Tests cover flags, profiles, exact origin policy, and the CLI/child contract with a synthetic host on Linux. `--check-launch` starts and stops your real offline host without showing any window and without Telegram access. Browser/WebView compatibility (including login, downloads and platform behavior) must be verified separately; this source-only scaffold is not a claim of production parity or packaging support on any of the three platforms.

Verified on Debian 13: all six `--no-default-features` tests passed. A separate smoke run started the real Rust host with the built Rust/WASM UI, saw the expected loopback startup, and confirmed the host's normal exit on pipe EOF, with only an offline profile created.
