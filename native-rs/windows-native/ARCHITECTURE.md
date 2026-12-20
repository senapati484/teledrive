# Native Windows path

The independent Windows target lives on the `folio-native` branch. Rust still
owns storage and transfers; Windows draws the actual interface with Win32, not
with an embedded browser. The existing WASM/desktop preview and Android
workflow remain separately usable.

## Reference and boundaries

The architectural reference is [Folio](https://github.com/saymonpolicity/folio)
at [4d83dc1](https://github.com/saymonpolicity/folio/tree/4d83dc1e3faf326c4378816a40a4ebf1d763989a)
(MIT). Its source is a dependency-free native Win32 application: a UI-thread
message loop, GDI drawing/bitmaps and double buffering, Win32 controls,
DWM-owned non-client behavior and short-lived messages for background work.
Folio is not a WebView application and its renderer is not a Direct2D/DirectWrite
pipeline. Only the architecture is the reference. This client keeps
RE-TeleDrive's navigation, colors, view labels and style; it does not import
Folio's design, bundled fonts or resources.

## Layer boundaries

- The GUI owns its window state and paint resources on one Win32 UI thread.
- A controller sends bounded work to a background Rust runtime. Display state
  is returned to the UI; storage, authentication and transfers do not run in
  paint or input callbacks.
- The core is called in-process and directly. No HTTP listener, localhost UI,
  JavaScript runtime, WebView2, Wry or Tauri belongs in the Windows target.
- The native Windows app uses a separate per-user profile by default. It does
  not silently import the old portable app's data or Telegram authorization.
- Native Windows build verification must check the locked dependency graph,
  inspect actual PE imports, and launch a disposable Windows smoke profile.
  Don't claim exact visual parity or live Telegram behavior from source builds.
