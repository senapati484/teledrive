# Native catalog

A local Rust library port of the TeleDrive data model and pure drive operations from senapati484/teledrive at `4b381a309d4921ea194fd48a2f25a483f0f2984c`, based on `src/lib/storage/{indexFormat,metadataStore,folderIdentity}.ts`, `src/lib/files/{folderOperations,pathUtils,segmentHelpers}.ts`, `src/lib/search/searchEngine.ts`, and the catalog portions of `useFileActions.ts`. The upstream project license is retained.

## Reading an existing library

1. For each message **in the same storage channel**, call `decode_chunk(&message_text)`. Pass successful results as `IndexMessage { msg_id, edited_at, chunk }`; times are Unix **milliseconds**, not seconds.
2. Fetch the messages referenced in chunk 0's manifest before deciding that a save is incomplete. `select_snapshot` returns a coherent set in logical index order, or `None`. Never replace a library with an empty list merely because no complete set was found.
3. A genuine empty library is a complete chunk 0 with `files: []`. A manifest pins IDs and ordinals, including untouched chunks retained from earlier saves. An incomplete named manifest is not recombined with unrelated chunks to fabricate a valid index.
4. The chunk header, the file record, nested segments and vault metadata preserve unknown JSON fields. File records without a nonempty string ID are ignored on import as in the upstream reader. Virtual folder paths are NFC-normalized; they are **not** filesystem paths. The reader handles legacy uncompressed JSON and the v3 `teledrive_index gz:` + base64(gzip(JSON)) format.
5. For a new save, `pack_chunks(files, previous_layout, extra_header_bytes)` reserves space for a manifest and prefers stable previous buckets. `IndexChunk::new` builds a v3 header. When re-saving an existing library, carry the previous header's `extra` and vault `e2ee` rather than constructing a blank vault. Use `encode_chunk` to check the final message, including actual manifest IDs, against 4,096 ASCII characters. Do not publish a partial replacement over a known-good index. Concurrent edits, Telegram history fetch, I/O retries, pinning and local cache persistence are owned by the transport/application layer, not this crate.

## Drive operations

- Normalize paths, generate stable folder IDs, create folders, rename or move whole subtrees; protect the read-only backup namespace in move/rename.
- Star, trash, restore, archive and unarchive the appropriate selected files/subtrees without changing their IDs or segment references. `partition_delete` only separates metadata: it does **not** delete Telegram messages or bypass a durable index commit.
- Reconstruct missing ancestors; address duplicate messages, content-hash/retry pairs, and duplicate folder records explicitly. Never infer identical content from matching name and size alone.
- Rank fuzzy search by whole name, prefix, fragments, trigrams, path and MIME, with multiword, date and size filters and a limit of 50. Callers choose visible records before search. Equal-score name ties use Rust string order rather than browser/OS locale collation.
- Preserve primary and split-message references in download order. Vault and encrypted-file properties are only recorded as metadata here; no encryption/decryption or key changes are performed.

## Verification and limits

`cargo test -p re-teledrive-catalog` runs synthetic, local tests. The pinned cross-language gzip fixture in `tests/compat.rs` uses the upstream `makeFile` shape and the actual fflate 0.8.4 npm release verified against upstream `package-lock.json`; the gzip timestamp is zero for deterministic test data. Raw gzip bytes need not be identical across compatible deflaters. Readers use a 4 MiB inflated JSON bound and reject malformed compressed data. Writers reject oversized single records and ambiguous duplicate IDs rather than silently dropping them or posting an invalid message.

No Telegram credentials, live Telegram account or real message data are used by these tests. Passing them establishes wire and operation behavior for the covered fixtures, not migration or speed of every production deployment.

## Optimistic copy-on-write publication

`commit_catalog(&mut IndexStore, expected_snapshot, proposed_files, now_ms)` does not initialize storage channels. A real empty catalog is accepted if its zero-file snapshot was explicitly read; an absent, partial, unknown-version or ambiguous catalog is refused. `decode_chunk_strict` is the write adapter's decoder. The adapter is scoped to one authenticated channel; its reads must return all candidates and referenced IDs relevant to that channel. A history limit or a corrupt index-looking message must result in an error, not an empty result.

Before issuing a mutation, compare against a fresh complete baseline. Preserve root/slot extras and vault metadata; reject removal of an opaque header during repartition. Reuse untouched satellites when an explicit manifest can name them, post new satellites first, re-read the entire baseline and staged messages, and only then append a new commit marker. If a manifest cannot fit, do not reuse historical satellites for the unmanifested epoch. Verify the winning new epoch before pinning. This path never deletes or edits older data, automatically unpins, or runs orphan collection. It intentionally may leave orphan satellites after interruption.

Telegram has no compare-and-swap for channel messages: there remains a race between the final read, posting the marker, verification, and pinning. A concurrent winner can supersede this commit, including after a successful return. A lost reply to publishing is **publication uncertain**, not proof of rollback; reload before retrying. Pin failures return a warning along with an already verified snapshot and should not trigger a blind second commit. Serialize same-process writers; do not claim globally serializable remote writes. The pure `prepare_commit` API is available for previewing a plan.

## Validated browser views and atomic metadata batches

`list_view` accepts a scope, virtual parent path, search string, date/size
ranges, optional file category, and sort. It applies the scope **before** fuzzy
ranking or result limits so Trash, Archive and Backups cannot leak into general
search. The active Backups root is a separate view. The predicate and ranges are
ported from `FileBrowser.tsx`, `searchEngine.ts` and `fileUtils.ts` at the same
upstream revision. Search holds at most 50 ranked records and reuses the query
trigrams. Category selection is applied after the fuzzy cap, matching upstream.

Name sort is numeric and case/diacritic-insensitive with folders before files,
but uses deterministic Unicode comparisons, not an OS/browser-locale ICU
collation. Date filters use the greater of opened/uploaded timestamps; explicit
date sorting uses opened time if present, matching the upstream distinction.
The catalog view borrows persisted records. It does not synthesize missing
virtual backup folders at read time: `reconstruct` is available for a separate
recovery pass. Duplicate-record healing is likewise explicit, not actual deletion
during a read.

`apply_bulk_action` validates every selected ID, includes matching subtrees,
and rejects ambiguous or read-only targets before manipulating a flag. A caller
must persist the result once as a unit. `set_star` affects just one record, while
the explicit bulk star includes applicable descendants. `move_items` validates
stale selections and reserved namespaces before updating paths. Successful
no-op batches may return zero without requiring a save.

`partition_trashed` rejects any explicitly selected or inherited active row
instead of silently deleting it. `partition_empty_trash` only plans removal of
already-trashed non-backup records. Preparation never deletes a disk file or a
Telegram message; the host is responsible for authorization, confirmation,
commit ordering and post-commit cleanup.
