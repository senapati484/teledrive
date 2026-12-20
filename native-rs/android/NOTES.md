# RE-TeleDrive Android offline preview

The Android front end uses the same Rust/WASM interface and native content store as the desktop preview. There is no Telegram login, account token, background service or remote sync in this APK. Its Android profile has a new application ID (`com.reteledrive.app`) and does not open the previous TeleDrive installation or its data.

## Build the debug APK

The reproducible starting point is the repository workflow [RE-TeleDrive Android debug APK](../../.github/workflows/re-teledrive-android.yml). It builds and verifies ARM64 or a universal APK. A debug signing key is not a release/Play Store signing key. Do not add a private keystore to this repository.

From the repository root, after installing the workflow's pinned JDK, Android SDK/NDK, Rust target and Trunk tooling, run:

```sh
(cd native-rs/ui && trunk build --release --locked)
cd native-rs/android
npm ci --ignore-scripts
npm exec --offline -- tauri android init --ci --skip-targets-install
python3 ci/stage_android.py src-tauri/gen/android
npm exec --offline -- tauri android build --apk --ci --debug --target aarch64 -- --locked
find src-tauri/gen/android/app/build/outputs/apk -name '*.apk' -type f
```

Use the emitted APK path to verify the APK before distribution:

```sh
python3 ci/verify_apk.py /path/to/arm64-debug.apk --abis arm64-v8a --debug-keystore "$HOME/.android/debug.keystore"
```

The generated Android source, npm dependencies and local signed artifacts are deliberately ignored. The pinned official Tauri CLI regenerates the Android project; the checked-in staging script applies the required manifest and network hardening. Do not distribute an APK built from the unmodified generated manifest. For x86_64 emulator use, build the universal profile or target x86_64 rather than installing the ARM64 APK.

## Local-only architecture

- The Rust Android crate embeds the six expected first-party release UI files, refusing absent, symlinked, malformed or oversize content during the build. It stages read-only copies in a fresh, app-private cache directory for the native HTTP server. The persistent offline profile is separate, in Android's application-private data directory.
- The native host binds an ephemeral `127.0.0.1` port and grants the launcher a one-time bootstrap; the WebView subsequently uses a same-origin session. The launch URL is not logged or shared. No server outlives the application process.
- Tauri global API, asset protocol, all IPC capabilities and privileged app commands are disabled. The sole WebView disallows navigation outside the exact listener origin, rejects popups and web permission requests, and starts with devtools disabled. The Android manifest allows Internet permission for localhost; its network security configuration disallows cleartext outside the loopback. HTTP host authentication and content security policy cover the API and app assets; the cleartext exception by itself does not rate-limit or authenticate local clients.
- The initial Tauri window is built after the native host starts. On Android, Tauri 2.13 binds it to the first awaiting Activity. This app does not keep an Android foreground service when the last Activity closes; restarting the app creates a fresh local host and bootstrap rather than sharing or reusing the URL.
- Verify actual Android System WebView startup, picker behavior, download handling, lifecycle after force-stop/relaunch and screen sizing on a device or emulator. A successful APK build and signature check, alone, do not verify those behaviors or demonstrate upstream Android/Telegram parity.
