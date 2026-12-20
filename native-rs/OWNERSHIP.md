# Port ownership

One orchestrator and five parallel contributors worked on mutually exclusive **files**, not shared source globs. No worker was assigned the root Cargo lock, host wiring or another worker's file. The final map is listed below (paths are relative to this directory). Supporting code was integrated via explicit interfaces and verified against the application entry point.

| Contributor | Exclusive files |
| --- | --- |
| Orchestrator | `Cargo.toml`, `Cargo.lock`, `.gitignore`, `README.md`, `START-RU.md`, `PARITY.md`, `VALIDATION.md`, `OWNERSHIP.md`, `app/Cargo.toml`, `app/src/{main,host,storage,remote,commit,blobs,media}.rs`, `tests/native_e2e.py`, top-level README notice and native CI workflow |
| Catalog / desktop wrapper | `catalog/{Cargo.toml,NOTES.md}`, `catalog/src/{lib,model,wire,drive,commit}.rs`, `catalog/tests/compat.rs`; `desktop/{Cargo.toml,Cargo.lock,build.rs,tauri.conf.json,NOTES.md}`, `desktop/src/main.rs`, `desktop/tests/launch.rs` |
| Telegram | `telegram/{Cargo.toml,NOTES.md}`, `telegram/src/{lib,session,channel,files}.rs`, `telegram/tests/contracts.rs`, `app/src/qr.rs` |
| Transfer / vault | `transfer/{Cargo.toml,NOTES.md}`, `transfer/src/{lib,pipeline,checkpoint,stream,async_stream,tde1}.rs`, `transfer/tests/{transfer,tde1}.rs`, `transfer/examples/{benchmark.rs,benchmark-upstream.mjs,vault_file.rs}` |
| UI | `ui/{Cargo.toml,Trunk.toml,index.html,ui.css,boot.js,NOTES.md}`, `ui/src/{main,layout,auth,drive,settings,preview,bridge}.rs`, `ui/tests/browser.py`; generated `ui/dist/` is not a second source of truth |
| Backup / previews | `content/{Cargo.toml,NOTES.md}`, `content/src/{lib,backup,schedule,preview,archive}.rs`, `content/tests/fixtures.rs`, `content/examples/backup.rs` |
