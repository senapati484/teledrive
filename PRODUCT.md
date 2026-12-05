# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

## Users

Privacy-conscious individuals and everyday Telegram users across desktop (macOS, Windows, Linux) and mobile (Android, iOS), including users in restricted network environments who rely on MTProto, SOCKS5, or HTTP proxies to reach Telegram.

## Product Purpose

TeleDrive transforms a user's private Telegram channel into an unlimited, zero-relay personal cloud drive with familiar folder organization, instant fuzzy search, rich media/document previews, automated folder backups, and seamless cross-device sync.

## Positioning

Unlike cloud drives that store files on third-party servers or require paid tiers, TeleDrive communicates directly over Telegram MTProto from the user's own device — zero backend servers, zero subscriptions, encrypted transport, and full ownership in the user's private Telegram channel.

## Operating Context

- Desktop (Tauri v2 macOS, Windows, Linux) and mobile (Android APK, iOS IPA) sharing one responsive React 19 UI with OS-native capabilities (biometric lock, system share/storage access, startup tray launch, native TCP/proxy sockets).
- Channel metadata lives in compressed, multi-chunk `teledrive_index` messages inside the bound private channel, backed by IndexedDB local snapshots, orphan file recovery, and background index queues that respect Telegram `FLOOD_WAIT` limits.
- Users in censored regions frequently receive `tg://proxy` / `t.me/proxy` links or manual server/port/secret credentials before signing in, so proxy configuration must be reachable directly from login/startup as well as Settings.

## Capabilities and Constraints

- 11 supported UI languages (`en`, `de`, `es`, `fr`, `hi`, `id`, `ja`, `pt-BR`, `ru`, `zh-CN`, `zh-TW`) managed via i18next JSON bundles (`auth`, `drive`, `files`, `messages`, `settings`, `support`).
- Built-in Rust TCP transport engine (`src-tauri/src/proxy.rs`) supporting `Direct` MTProto TCP, `MTProxy` (standard, `dd` padded, and `ee` Fake-TLS SNI), `SOCKS5`, and `HTTP CONNECT` over Tauri binary IPC channels on desktop and mobile.
- Single-file upload limits match Telegram limits (~2 GB standard, ~4 GB Premium); zero-byte files are handled explicitly; channel writes remain gated until index discovery verifies readiness or explicitly falls back on an empty drive.

## Brand Commitments

- Name: **TeleDrive** (`TeleDrive Storage` private channel convention).
- Independent open-source client (`GPL-3.0-or-later`), transparent about not being affiliated with Telegram FZ-LLC.
- Calm, Google Drive-inspired task focus with clear error explanations and zero unrequested visual noise.

## Product Principles

1. **Zero data loss:** Never silently overwrite partial indexes, duplicate storage channels, or lose pending optimistic mutations across crashes or re-logins.
2. **Operate with clarity:** Surface real system states (index health, queue retry timers, proxy route latency, channel ID) calmly and clearly without developer jargon.
3. **Censorship & failure resilience:** Automatic transport fallback paired with first-class, accessible manual/link MTProto proxy controls before login and in Settings.
4. **Adaptive reachability:** Every core flow works comfortably with keyboard navigation on desktop and thumb-reachable 44px+ targets on mobile.

## Accessibility & Inclusion

- WCAG 2.2 AA contrast and focus-visible keyboard navigation across interactive controls, dialogs, and radiogroups.
- Touch targets sized for reliable mobile interaction (minimum 44x44px hit targets on mobile controls) across all 11 supported locales.
