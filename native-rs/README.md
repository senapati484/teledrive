# RE-TeleDrive · native Rust port

**Status: opt-in development port, not a replacement release.** The reference application is [senapati484/teledrive](https://github.com/senapati484/teledrive), pinned to `4b381a309d4921ea194fd48a2f25a483f0f2984c`. The original React/Tauri application, installers, assets, notices and license have not been replaced. This directory contains the new implementation: Rust native host, authenticated Telegram transport, storage and transfer engines, content/backup services, and Rust/WASM user interface. Refer to [the parity ledger](PARITY.md) before working with live data. This is **not** an upstream release.

[Краткий запуск на Windows (RU)](START-RU.md) · [Validation results](VALIDATION.md) · [File ownership](OWNERSHIP.md)

## Run locally without a Telegram account

Requires stable Rust (tested on 1.100.1), `wasm32-unknown-unknown`, [Trunk](https://trunkrs.dev/) and a matching wasm-bindgen CLI. From the repository root:

```sh
rustup target add wasm32-unknown-unknown
cargo install --locked trunk --version 0.22.2
cargo install --locked wasm-bindgen-cli --version 0.2.130
(cd native-rs/ui && trunk build --release --locked)
cargo build --locked --manifest-path native-rs/Cargo.toml -p re-teledrive
native-rs/target/debug/re-teledrive init ./my-new-local-profile
native-rs/target/debug/re-teledrive serve --profile ./my-new-local-profile --assets ./native-rs/ui/dist
```

Open the **127.0.0.1** URL printed on startup. Do not open `index.html` from disk, put this service behind a reverse proxy, or expose the account on a LAN. Stop with Ctrl-C. The local profile is a **working, offline catalog**: folder operations, upload, download, previews, settings and trash act on a private directory you chose. It does not simulate a Telegram account or automatically sync. Keep it separate from a live profile. `init` and `import` will not replace an existing directory. Windows: append `.exe` to the executable paths and use a folder accessible only to the intended OS user. No administrator rights are required to run the portable host.

The optional native desktop wrapper is documented in [desktop/NOTES.md](desktop/NOTES.md). No unsigned prototype should replace a signed upstream client pending independent OS testing.

## Inspect or import existing metadata

```sh
re-teledrive inspect 123.txt
re-teledrive import ./new-working-copy 123.txt 124.txt
re-teledrive preview ./book.xlsx
```

Input files are individual original Telegram index messages, **not** session databases. Names for import are positive Telegram message IDs. Supply a complete snapshot only; the native host refuses missing chunks. The destination preserves the decoded source records separately from the editing copy. Snapshots carrying a synced auto-vault key are refused by offline import rather than being copied into plain JSON. Imported metadata is not a download of the actual content: import alone cannot open/export those bytes. Never share a populated profile, index, recovery JSON, session file, API hash, QR code, keys, login code or passphrase.

## Use an existing Telegram library

Supply your own Telegram application data from [my.telegram.org](https://my.telegram.org/) **only on your machine**; `TELEGRAM_API_ID` and `TELEGRAM_API_HASH` are read by the native process, not shipped in the page. Choose a new, owner-private account profile; never point at upstream app data. Close the original client while testing. Do not run two instances against the same profile. Live migration from Stronghold is **not** implemented: sign in anew. Native sessions use a local SQLite file under a restricted profile, not the upstream encrypted credential vault. On shared or untrusted machines use the original client.

```sh
re-teledrive serve --telegram --profile ./my-new-telegram-profile --assets ./native-rs/ui/dist
# After login: stop the server before using the same profile for this CLI operation.
re-teledrive fetch --profile ./my-new-telegram-profile --id ITEM_ID --output ./new-output.bin
```

The server defaults to **read-only Telegram**. Direct connections are the default; you may set an optional local `TELEDRIVE_SOCKS5=socks5://host:port` to use the SDK's standard SOCKS5 transport. HTTP and MTProxy are not supported in this port. If multiple eligible storage channels exist, select one explicitly with `TELEDRIVE_CHANNEL_ID` (signed channel dialog ID). The native client does not silently create a new drive or interpret "incomplete index" as "empty". Browsing supports bounded history inspection and manifest-referenced satellites. `fetch` uses a temporary file on the destination filesystem, checks size/segments, and never overwrites an existing target.

**Experimental remote edits:** the additional `serve --telegram --allow-remote-write` flag requires an explicitly selected existing private broadcast channel you own, with a complete supported index. Members already invited to a private channel may see its documents. Writes publish fresh copy-on-write index messages, compare the previous snapshot before posting, and verify the winning head. Telegram offers no cross-device compare-and-swap: do not edit concurrently from another device. A network interruption after upload or publication may leave an unindexed file or an uncertain result; reload before retrying. The native preview does not permanently delete remotely stored data, overwrite unknown index headers, or upload new plaintext into an encryption-configured channel. Account-specific flows are **not live-certified**; try a disposable test channel, not your only copy.

## Backup, inspect and verify

```sh
cargo run --locked --manifest-path native-rs/Cargo.toml -p re-teledrive-content --example backup -- run ./source ./new-backup
cargo run --locked --manifest-path native-rs/Cargo.toml -p re-teledrive-content --example backup -- versions ./new-backup my-file
cargo run --locked --manifest-path native-rs/Cargo.toml -p re-teledrive-content --example backup -- restore ./new-backup my-file ./new-output
cargo test --locked --manifest-path native-rs/Cargo.toml --workspace --all-targets
python3 native-rs/tests/native_e2e.py native-rs/target/debug/re-teledrive
```

See the [transfer benchmark](transfer/NOTES.md), [wire compatibility](catalog/NOTES.md), [UI coverage](ui/NOTES.md), [Telegram adapter](telegram/NOTES.md), and [backup and preview contracts](content/NOTES.md). Baseline speed/RSS figures are for controlled synthetic transfer processes on one Linux host, **not** Telegram speed, battery consumption, or whole-application memory. A fair whole-app comparison still needs the same device, media corpus and authorized test account.

## Attribution

Port of TeleDrive by its upstream contributors. This fork preserves the [upstream license](../LICENSE) and repository history. New project code uses GPL-3.0; dependencies remain under their own licenses. The exact original UI application and its original build instructions remain [one directory above](../README.md).
