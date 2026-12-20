# Native content services

Rust port of the local backup manifest, incremental planning/scheduling rules and rich preview logic in [TeleDrive](https://github.com/senapati484/teledrive), upstream commit `4b381a309d4921ea194fd48a2f25a483f0f2984c`. The upstream GPL-3.0 license applies. The new implementation does not execute JavaScript or open a Telegram account.

## Backup contract

- `ManifestStore::new(app_data_root)` addresses the original `backup_manifests/<clean-channel>-<DefaultHasher>.json` and `.journal.jsonl` paths. Close the legacy desktop client before sharing its profile: its in-process lock does not participate in this implementation's OS file locks. Reading an empty/new profile may create the directory and its lock file.
- V2 preserves camelCase field names, message and segment IDs, previous versions, pending garbage, device root, and unmapped top-level/entry JSON fields. Marked channel IDs can adopt their corresponding positive-ID V2 profile without deleting it. V1 vault data can only be imported through an explicit live-ID verifier; the source vault is never mutated. Corrupt/foreign base data is **not** overwritten or silently reset.
- `append` writes and syncs only a server-confirmed result. Journals can be replayed without a base; stale-generation and malformed/torn records are ignored. A new append after a torn last record begins on a fresh line. `save` atomically persists a same-directory temporary snapshot, then retires the journal; existing generation or journal-length conflicts reject stale snapshots. Re-load before saving separately appended metadata. Interrupted compaction never invalidates already saved old-generation data.
- `run_incremental` is a blocking driver over an **already scoped** platform walk. Provide an `IncrementalBackend` for local hashing and acknowledged uploads, an accurate completeness flag, missing roots, a clock and cancellation. Use a blocking worker rather than the GUI thread. The host must ensure an entry is still a regular file inside an authorized root at open/upload time and handle changes during transfer. A per-channel OS lease prevents duplicate concurrent runs from this implementation.
- Ordinary scans use stat metadata. Watcher paths force affected files/subtrees back through verification, including Windows case normalization. Equal SHA-256 content updates stats instead of uploading. Up to 5 old versions remain; superseded primary and segment IDs are returned as retirement metadata only. A partial walk never marks unseen files missing; a fully observed missing source is marked without deleting its remote copy.
- `is_due` accepts schedule configuration (`None` disabled; `Some(0)` means on-change/6-hour catch-up). Failed/cancelled runs have a 30-minute cooldown; a partial run with failed files may retry after one hour. `WatchQueue` debounces for three seconds and merges edits during backoff (1/5/15/60 minutes). The app owns OS watchers, timers, account lifecycle and pause state.
- The existing desktop integration is still responsible for recovery by remote index, move/relink matching, verified user-requested source cleanup, garbage collection, permissions, device scoping and notification/history UI. No source bytes or Telegram messages are ever deleted by this crate.

## Previews

`preview::preview(filename, bytes)` returns structured plain text, escaped generated document HTML, sheet rows, slide text/notes or archive metadata. The caller must render plain text and sheet/slide cells as text, not HTML. CSV/TSV use a real quoted-field parser. UTF-8/UTF-16 BOMs are understood. DOCX/ODT/EPUB text and basic formatting, RTF text, XLSX/ODS tables, PPTX/ODP slides and PPTX notes are supported. There is no macro evaluation, office formula execution, remote fetch, embedded media rendering or HTML passthrough. Visual fidelity to a full Office/PDF/browser engine is not claimed. RTF is a text subset (legacy codepage typography, rich layout and some supplementary Unicode characters are not preserved).

`archive::list` indexes ZIP metadata without inflating all ZIP files. TAR/TGZ are sequential, GZip size uses bounded streaming. `archive::member` returns **one** file's bytes, never unpacks to disk. Paths with parent traversal, control characters or drive/absolute syntax fail; symlink/device entries are not exposed. Encrypted archive members, RAR, 7z and ISO are not decoded. ZIP supports stored/deflate (other methods return errors on read). The input byte buffer still belongs to the caller; this is not a streaming file picker or video player.

Limits: 80 MiB incoming/decompressed archive budget; 10,000 archive entries; 8 MiB per decoded XML/text part; 150,000 parsed XML nodes per part and 64 nesting levels, no DTD; max 20,000 rows/256 columns, 512 sheets and bounded constructed preview output. A file too large or unsupported produces a real error; never silently claims success.

## Checking locally

Run `cargo test -p re-teledrive-content` from the native workspace. Tests use private temporary profiles, generated documents and in-memory recording backends (no network, real user data, or external applications). Coverage includes restart/torn journal recovery, corruption and generation conflicts, raw-ID migration, verified V1 migration, version limits, incremental runs across hash-only changes and failed transfers, scheduling/backoff, Office/EPUB, RTF, CSV, UTF encodings, archive path checks and synthetic TAR/TGZ/ZIP extraction. No end-to-end Telegram throughput benchmark or platform watcher/GUI certification is implied.


## Working local backup and restore example

From the native workspace (no Telegram or network configuration):

```sh
cargo run -p re-teledrive-content --example backup -- run /absolute/source /different/location/new-vault
cargo run -p re-teledrive-content --example backup -- run /absolute/source /different/location/new-vault --verify-all
cargo run -p re-teledrive-content --example backup -- versions /different/location/new-vault relative/file.txt
cargo run -p re-teledrive-content --example backup -- restore /different/location/new-vault relative/file.txt /another/new-file.txt
# For a historical version append the numeric messageId from 'versions' as the last argument.
```

First run requires a **new** destination beneath an existing directory. Future runs require the existing marker bound to exactly the same canonical source. Source and vault cannot contain one another. The source is read relative to a capability-scoped directory. Symlinks, devices and nonregular files are not backed up. If enumeration is incomplete or fails, no absent files are marked. An app-owned lock rejects concurrent writes. Source-only metadata shortcuts are the default; use `--verify-all` to detect size/mtime-preserving changes. A first backup hashes newly discovered files while copying them (one source pass); full verification hashes existing entries regardless of size.

The local adapter writes immutable plaintext blobs addressed by SHA-256 and verifies any existing blob before reuse. File handles are checked before and after streaming; a changed source is retried on a future run. Owner-controlled directories are required: do not share a writeable vault with other users or a hostile process. Only a new, explicitly requested output outside both source and vault can be restored; bytes are verified against the manifest and atomically published without replacing a file. Neither source files nor old blobs are pruned/deleted. Five past versions are exposed per file; unreferenced blobs remain until a future separately audited cleanup tool. **This is a local-disk adapter, not a Telegram backup or encryption claim.** It does not import user credentials or use the original app's settings.

Run all fixtures including CLI happy/error paths with `cargo test -p re-teledrive-content --all-targets`.

## Formatted markup and bounded text editing

- `render_markup(name, bytes)` opts into a formatted `.html/.htm/.xhtml/.md/.markdown/.mdown/.mkd` preview. The default `preview` still returns plain source for its supported markup extensions. The renderer uses [pulldown-cmark](https://github.com/pulldown-cmark/pulldown-cmark) for CommonMark/GFM-style tables and an explicit allowlist using [Ammonia](https://github.com/rust-ammonia/ammonia) for HTML5 fragments. Links retain only their label, images/fonts/embedded objects, styles, forms, scripts, all attributes, and remote resources are removed. Markdown's raw HTML is shown literally, never interpreted. Output is a fragment (not a replica of an arbitrary HTML page) and should be displayed in a sandboxed document frame with no-network CSP. Limit: 1 MiB input, 4 MiB output, 75,000 possible tag opens. Files exceeding the formatting limit can still be shown as plain source by the host.
- `editable_text(name, mime, complete_bytes)` returns text, encoding and byte revision for files up to 1 MiB. It rejects binary formats, lossy encodings and NUL/unexpected control characters. `replacement_text(..., expected_revision, new_text)` prepares replacement bytes only if the original bytes still match that revision, preserving the UTF-8 BOM or UTF-16 byte order. This does **not** write changes: the host must check file identity/current commit, ACLs, complete rather than truncated payloads and optimistic concurrency around upload/index commit. Only the explicitly bounded plain-text editor path is supported; rich Office editors and PDF rendering remain out of scope.
- `cargo run -p re-teledrive-content --example backup -- verify /different/location/new-vault` hashes every unique current/retained blob and checks its recorded size. It returns nonzero if records or blobs are missing, corrupt, or invalid. This is a check, not a repair; it never rewrites or removes a blob. It complements `run --verify-all`, which verifies the **source** for changes.
