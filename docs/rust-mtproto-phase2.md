# Phase 2 Architecture Plan: Native Rust MTProto Engine (`grammers-client`)

**Status:** Design / Roadmap (follows PR #314 cold-boot & memory fixes, PR #315 Rust I/O/proxy/LTO pass, and PR #316 native streaming ZIP32/ZIP64 writer).  
**Goal:** Move Telegram MTProto networking, transfer pipelining, and session management out of WebView JavaScript (`telegram` GramJS + `vite-plugin-node-polyfills`) into native Rust (`src-tauri/src/mtproto/`), eliminating ~`1.55 MB` of eager JS and removing all chunk-level JS↔Rust IPC copying.

---

## 1. Why Phase 2 Matters (Remaining Ceiling After Phase 1)

| Layer | Today (after PR #314–#316) | After Phase 2 (`grammers-client`) |
|---|---|---|
| Cold-boot `index-*.js` | `~2.48 MB` raw (`764 KB` gzip) — `873 KB` GramJS + `678 KB` Node polyfills | `~0.93 MB` raw (`~280 KB` gzip) (**−62% further**) |
| Download chunk path | Telegram TCP → Rust proxy → IPC Channel → JS GramJS → JS E2EE → IPC `write_file_chunk_raw` → disk | Telegram TCP → Rust `grammers` → Rust AES-256-GCM → disk / WebDAV / loopback `206` (**zero JS chunks**) |
| Upload chunk path | disk → IPC `read_file_chunk` → JS E2EE → JS GramJS → IPC `proxy_socket_write` → Rust proxy → Telegram TCP | disk → Rust `BufReader` → Rust AES-256-GCM → Rust `grammers` → Telegram TCP (**zero JS chunks**) |
| WebDAV / Media streaming | Bridges back to WebView JS (suspends when WebView throttled/hidden) | **100% native Rust daemon** — keeps working even if WebView is minimized, sleeping, or suspended |
| GC & mobile memory | JS allocates 512 KiB `Uint8Array` / `Buffer` objects per RPC part | Bounded Rust `tokio` ring buffers (~`2–4 MiB` total per active transfer) |

---

## 2. Target Architecture

```mermaid
flowchart LR
  UI["React WebView UI\n(routes, state, metadata)"]
  IPC["Tauri Commands & Events\n(metadata + progress ticks only)"]
  CORE["Rust MTProto Core\nsrc-tauri/src/mtproto/"]
  PROXY["Existing proxy.rs\n(Direct / SOCKS5 / HTTP / MTProxy Fake-TLS)"]
  E2EE["Rust TDE1 AES-256-GCM\n(aes-gcm + sha2)"]
  DISK["Disk / Offline / Sync / ZIP64"]
  WDAV["webdav.rs & media_stream.rs\n(direct Rust async pull)"]

  UI <--> IPC
  IPC <--> CORE
  CORE <--> PROXY
  CORE <--> E2EE
  CORE <--> DISK
  CORE <--> WDAV
```

- **WebView (`src/`)** remains a thin UI shell for Desktop/iOS/Android.
- **Browser-only web build (`teledrive.space` web app)** keeps GramJS behind the existing `TransportBackend` interface so web mode stays supported if needed.

---

## 3. Crate Selection & Constraints

| Crate | Purpose | Notes |
|---|---|---|
| `grammers-client` | High-level MTProto client, DC routing, auth, RPC retry, updates | Pin exact version; audit `FLOOD_WAIT` threshold (`flood_sleep_threshold = 0` to match PR #309 behavior) |
| `grammers-session` | Persistent auth key & DC session storage | Implement custom `TeleDriveSession` backed by vault/Stronghold + GramJS `StringSession` importer |
| `grammers-tl-types` | Typed TL schema structs (zero 230 KB JS TL literal) | Compiled into binary; zero runtime parse cost |
| `grammers-mtsender` | Custom transport hook | Wire directly to `proxy.rs` (`Direct`, `SOCKS5`, `HTTP CONNECT`, `MTProxy Fake-TLS`) |
| `aes-gcm` | Native Rust `TDE1` AES-256-GCM streaming | Bit-for-bit compatible with `src/lib/secure/e2ee.ts` (`32 B` header, `512 KiB` blocks, `SHA-256(salt \|\| idx)[0..12]` nonce, AAD `"TDE1" \|\| idx \|\| plainLen`) |
| `flate2` | Native gzip/gunzip for Schema v3 index chunks & archive inspection | Replaces `fflate` in Tauri runtime |

---

## 4. Zero-Relogin Session Migration (Critical Requirement)

Existing users hold a GramJS `StringSession` string (`1` version byte + `dc_id` + IPv4/IPv6 + `port` + `256-byte auth_key`).

1. Write a pure-Rust parser `decode_gramjs_string_session(s: &str) -> Result<ImportedSession, String>` covering version `1`, IPv4 (4 B) and IPv6 (16 B), big-endian `u16` port, and exact `256 B` MTProto auth key.
2. Seed `grammers_session::MemorySession` / custom vault session with `(dc_id, addr, port, auth_key)` **without re-running phone/QR login**.
3. Cross-validate round-trip auth key extraction against real test vectors generated from `telegram`'s `StringSession` before enabling migration.
4. Keep the original GramJS session string intact in vault until M4 completes (lossless rollback).

---

## 5. Phased Milestones & Feature-Flag Rollout

Gate behind Cargo feature / runtime setting `mtproto_backend = "gramjs" | "rust"` (default `"gramjs"` through M2, flip to `"rust"` once parity & soak tests pass).

### M0 — Spike & Session Importer (1–2 days)
- Add `grammers-*` behind optional Cargo feature `native-mtproto` so CI stays fast and green.
- Implement `decode_gramjs_string_session`, `proxy.rs` transport adapter (`AsyncRead + AsyncWrite`), and headless `help.GetConfig` + `users.GetFullUser` smoke test.
- **Exit gate:** Existing saved session connects natively through Direct, SOCKS5, and Fake-TLS MTProxy with zero re-login.

### M1 — Read Path, Thumbnails & Zero-JS Streaming (3–5 days)
- Implement Rust `download_to_path`, `download_prefix`, `fetch_thumbnail_batch`, and `zip_download_entries` (feeding `zip_writer.rs` directly without chunk IPC!).
- Connect `media_stream.rs` and `webdav.rs` directly to `mtproto::stream_range(...)` so video scrubbing and Finder/Explorer mounts bypass WebView completely (surviving background/sleep throttling).
- Port `TDE1` AES-256-GCM decryptor (`aes-gcm`) and verify byte-identical output vs `src/lib/secure/e2ee.ts`.
- **Exit gate:** Byte-exact parity test on plain, multi-segment, and E2EE downloads + 1080p seek test with WebView dev tools showing zero chunk IPC.

### M2 — Upload Pool, Backup Runner & Index Queue (5–7 days)
- Implement Rust `UploadWorkerPool` with primary/secondary `FLOOD_WAIT` cooldown gating (preserving PR #309/#310 non-blocking abort contracts).
- Move `TDE1` AES-256-GCM encryptor + SHA-256 streaming hasher + part checkpoint persistence (`teledrive_upload_checkpoints_v1` JSON schema compatible) into Rust.
- Move `backup/runner.ts` upload loop + `indexQueue.ts` chunk packing/CoW commit + `flate2` gzip directly onto `tokio` background tasks so scheduled backups continue reliably even with the window hidden in tray.
- **Exit gate:** 200-file batch upload + 2 GB multi-segment E2EE resume + simulated `FLOOD_WAIT` retry parity tests passing.

### M3 — Auth, QR Login, Multi-Account & Realtime Updates (3–5 days)
- Implement phone/code/2FA/QR login commands and multi-account session switching inside `src-tauri/src/mtproto/auth.rs`.
- Forward GramJS-equivalent channel delta events (`teledrive-remote-update`) from `grammers` update stream to `RemoteSyncOrchestrator`.
- Flip default backend to `"rust"` in nightly/testing builds (`0.2.0-beta`).

### M4 — Remove GramJS & Node Polyfills (1–2 days)
- Remove `telegram`, `vite-plugin-node-polyfills`, `buffer`, `big-integer`, `node-localstorage`, and `socks` from the Tauri build (or isolate into an optional web-only build target if `teledrive.space` web app continues).
- Remove `src/lib/telegram/proxySocket.ts` bridge (no longer needed once `grammers` speaks directly to `proxy.rs`).
- **Exit gate:** `index-*.js` raw size < `1 MB`; cold-start RSS & peak 2 GB transfer RSS benchmarked lower on macOS, Windows, Linux, Android, and iOS.

---

## 6. Key Risks & Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| Mobile cross-compilation (`android`/`ios` targets) | Build breaks on CI runners | Compile `native-mtproto` across all 5 CI targets in M0 before moving features |
| TL Layer mismatch (`grammers` Layer 233 vs GramJS Layer 198) | Running both engines on the same `auth_key` upgrades it to Layer 233 and breaks GramJS (`message#7600b9d3` / ID `1979759059`) on index saves & `getMessages` | Keep hybrid mode disabled (`HYBRID_RUST_BLOCKED_BY_LAYER_MISMATCH = true` in PR #327); cut over **all** RPCs together in M4 (including `indexQueue` & `bootstrap`) so only one TL Layer ever touches the `auth_key` |
| Subtle `grammers` vs GramJS `FLOOD_WAIT` / DC-migrate behavior | Stuck transfers or bans | Configure `flood_sleep_threshold = 0`, centralize cooldown gate, port PR #309/#310 regression suite to Rust |
| `TDE1` E2EE incompatibility | Unreadable existing encrypted files | Golden-vector cross-test: encrypt in JS → decrypt in Rust, encrypt in Rust → decrypt in JS |
| Session corruption during migration | Users logged out | Read-only import from GramJS `StringSession` in M0–M3; keep backup key until M4 |
| Binary size growth from `grammers-tl-types` | Larger installers | Keep `lto = "thin"`, `codegen-units = 1`, `strip = true`, and measure installer delta in M0 |

---

## 7. Success Metrics (Measure in M0 & M4)

- Cold-boot JS bundle: `2.48 MB` → **< `1.0 MB` raw**
- Idle RSS (desktop, 1,000-file drive): measure before/after via Activity Monitor / `/usr/bin/time -l`
- Peak RSS during 1 GB upload / download / ZIP export: bounded to **< 120 MB** native overhead (flat regardless of file size)
- Background WebDAV & scheduled backup reliability: zero stalls when window is hidden/minimized
