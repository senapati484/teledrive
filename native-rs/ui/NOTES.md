# TeleDrive's Rust/WASM interface

This is the opt-in native port of the webview, not a drop-in replacement for the full upstream Tauri app. All application rendering, navigation, form validation, command dispatch and file selection are implemented in Rust. The small JavaScript bootstrap only initializes wasm-bindgen's generated loader. The original `src/` and public assets are unchanged.

## Build and run

From the repository root, with stable Rust, the `wasm32-unknown-unknown` target, Trunk and a wasm-bindgen CLI matching the workspace lockfile:

```sh
rustup target add wasm32-unknown-unknown
(cd native-rs/ui && trunk build --release --locked)
cargo test --locked --manifest-path native-rs/Cargo.toml -p teledrive-ui
```

Serve the **whole** `native-rs/ui/dist/` directory using the native host's `serve --assets` command. Trunk's standalone static development server does not provide the drive API. Direct file URLs or an unrelated public server cannot access a native account. The UI uses the existing `public/teledrive.png`, copies the original light/AMOLED palette, and reuses the corresponding upstream i18n strings for the 11 distributed locales. New native-host statuses remain English. The generated bindings and bootstrap are same-origin external scripts; inline script permissions aren't needed.

## Native contract

- Loopback HTTP is preferred even in a desktop shell; its remote-origin webview needs no IPC privileges. For an internal desktop UI origin, invoke `re_ui` with `{request:{action,...}}`. In a local browser, POST the same request object directly to same-origin `/api` with `Content-Type: application/json` and `X-Re-TeleDrive: 1`. Never fall back to an external host.
- `state` returns `{auth,mode,name?,theme?,language?,usageBytes?,capabilities:[]}`. Supported auth stages are `phone`, `code`, `password`, `locked`, and `ready`; unknown states fail closed. `mode: "local"` is an offline working catalog, not a successfully connected Telegram account.
- `login_phone {phone}`, `login_code {code}`, `login_password {password}`, `unlock {passcode}`, `lock`, and `logout` return the new state. When the native host advertises `login_qr`, a user can request the real QR challenge, scan the rendered matrix with Telegram, then explicitly check/refresh it. The host holds the login token; only the bounded boolean symbol matrix is displayed. No polling or external QR image service is used. Secrets are passed only on form submit, and never logged or persisted to browser storage by this implementation.
- `list {scope,folderId,query}` returns `{items:[{id,name,kind,size?,modified?,mime?,starred?,archived?}]}`. Names, IDs and preview text are escaped for display; text previews never execute active content. A listing may replace the state capabilities after inspecting its catalog. Refresh invokes the optional native sync action before listing again. The display mounts 100 rows initially and lets the user load another page, though the host still returns a whole listing.
- The workbench exposes only mutations advertised in `capabilities`: `create_folder`, `rename`, `move`, `star`, `archive`, `restore`, `trash`, `delete`, and `set_setting` (theme/language). No optimistic persistence; changes are reloaded from the host. The host must enforce session state and validate/canonicalize IDs, paths, tree cycles, file limits, and mutation permissions independently.
- Browser uploads: `load_file` opens a standard picker; the browser POSTs the selected File as the body, not an in-memory encoded copy, to `/upload?folderId=...` with `X-Re-TeleDrive: 1` and `X-File-Name` (percent-encoded). The folder parameter is omitted at the root. Browser download: `download_url {id}` returns a single-use `{url:"/files/<opaque-token>",name}`; the browser saves this via its normal download manager, without reading the response bytes into WASM. Desktop picker commands are separately gated as `upload`, `upload_folder`, and `download`. These controls are not shown without the matching native capabilities.
- `preview {id}` receives inert text, spreadsheet cells, slide text, archive metadata, a supported native media asset URL or tokenized same-origin /media/<32 hex digits> path, or an unsupported response. The host remains responsible for authorization and size limits before sending contents. SVG, HTML, and arbitrary remote resources are not rendered as active documents.

## Parity boundaries

This is a real, usable subset, not a claim of full upstream UI parity. Working view code includes drive/recent/starred/archive/trash/backup listings and search; list/grid, type and sort controls; folder navigation; metadata/details; modal create, rename and move; deletion confirmation; conditional native uploads/downloads; text and native media preview; account, appearance, language, storage, and about views. Features vary according to the host's actual supported actions.

Missing or incomplete relative to the default application include email/bootstrap/multi-account login and automatic QR expiry/refresh; most privacy/security, backup, network/proxy and storage settings; backup configuration/version flows; drag and drop, advanced searches, browser-history integration, atomic bulk mutations, bulk/folder downloads and several shortcuts; detailed live transfer progress, multitransfer controls and offline caching; editable documents, full archive navigation/extraction, the PDF viewer and code editor interfaces. Existing production React UI remains the reference until these paths, mobile layouts, desktop packaging, accessibility and visual parity have been exercised. Do not reduce original project capabilities by replacing that entry point prematurely. An actual Telegram account has not been used as part of the UI test suite.

## Drive shortcuts and selection

Use the row checkboxes, Ctrl/Cmd-click to toggle, or Shift-click to extend a range in the current visible ordering. Ctrl/Cmd+A selects the filtered listing, including entries not yet mounted in the view; the selection count remains visible. Changing the folder, search, or filter clears the previous selection. For each allowed action, the native host still validates each ID. Move, archive/unarchive, star/unstar, trash, restore and (when advertised) permanent deletion are serialized and stop on the first unconfirmed item. The UI reports partial completion; it does not promise atomicity. The move picker filters the folders at its current level by name. Bulk Move is restricted to a single folder view to avoid unexpectedly moving both parent and descendant rows. Destructive actions require an explicit confirmation in this UI. Limits are 12 items per operation in Telegram mode and 100 in local mode.

Use F2 to rename one selected item; Ctrl/Cmd+D downloads one file using the host download capability. Use / or Ctrl/Cmd+F to focus search, ? for help, Escape to close dialogs or clear selection, g g / g l to jump to the top/bottom, and the arrow keys to switch between adjacent files while previewing. The browser acceptance suite also verifies the mobile selection controls and validates that a canceled permanent-delete confirmation does not remove files.

## Browser acceptance

With Playwright for Python and Chromium available, run `python3 native-rs/ui/tests/browser.py /path/to/re-teledrive native-rs/ui/dist`. This starts a private disposable local profile, never uses Telegram credentials, exercises the actual Rust binary, and compares the downloaded upload byte-for-byte. Add `--screens <output-folder>` for desktop/mobile evidence.
