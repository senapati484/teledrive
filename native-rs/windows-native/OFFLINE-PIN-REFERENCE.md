# Telegram files available offline: native Windows feasibility

Reference upstream: `4b381a309d4921ea194fd48a2f25a483f0f2984c`.
Native baseline audited: `557836f7d22500c44c71d1b2bcadd7e3e55cce6a`.
This is a source audit, not an implemented feature or a live test.

## Upstream action and current native behavior

- `src/hooks/useFileActions.ts::toggleOffline` is an explicit single-file
  action. It downloads content first (segments and, where supported by the
  original client, vault handling), or removes its local cache; then it
  updates the distributed `offline` flag via the optimistic index queue.
- `src/lib/storage/offlineStorage.ts` keys its local path by file ID under
  the app-wide `offline_files` directory. Presence checks can set the flag
  and a synced flag may trigger background downloads. File browser / preview
  read cached bytes when available. This is not a native profile boundary:
  the flag says nothing about the current machine, account, content revision,
  successful download, or integrity. Do not automatically adopt this
  directory, background-download flags, or copy the whole index.
- The native file menu in `windows-native/src/window.rs` has a deliberately
  disabled `Available offline` row. There is no native action, separate pin
  capability, pinned item projection, or Telegram pin store. The already
  implemented local drive is a different profile: the normal launch defaults
  to a separate Offline directory and creates/reads its own `catalog.json`.
  The live profile deliberately refuses a directory with that file
  (`app/src/host.rs::dedicated_live_profile`). Local-drive objects, local
  device backups and Telegram offline pins serve different purposes.
- `App::open_native_configured` takes the profile lock before opening the
  selected Telegram route. A failed transport/configuration or timed-out
  authorization keeps the lock, marks auth unavailable, and exposes an
  empty recovery shell, not a cached Telegram catalog. `Session::command`
  denies every action except state there; download/preview additionally
  rely on `App::check_ready` and `native_file`. A definitive
  `is_authorized() == false` is a login screen, not a network failure.
- `app/src/storage.rs::lock` is exclusive process ownership, not a user
  unlock or a Windows ACL audit. `private_dir` checks Unix mode but on
  Windows mainly checks the type of the immediate path. The native app lock
  and screen-capture shield are not implemented
  (`windows-native/src/settings_model.rs`). The default per-user
  LocalAppData location is not evidence that an arbitrary `--profile`
  path or its descendants are access-controlled.
- Native logout (in `app/src/host.rs`, `app.run`) delegates to the SDK,
  then clears in-memory files, channel, snapshot and tickets. It cannot
  currently revoke any persisted offline access. `Telegram::account_identity`
  (`telegram/src/session.rs`) already provides a read-only, server-verified
  self ID, also used by native drive creation; no identity proof is currently
  retained by the native `Session` for recovery. The existence of the
  SQLite session, Windows username, Telegram username/phone or application
  API ID is not a substitute for that proof.

## Recommendation

1. **First increment: explicit single-file local pins during a verified
   Telegram session.** Under the locked live profile, require a resolved
   account ID from `Telegram::account_identity()` and a loaded storage
   channel; no Telegram writable-mode grant is needed for a local copy.
   Stream the selected supported object using existing
   `App::native_copy` / `remote::stream_item` (validated ordered segments,
   bounded reads, SDK authorization, exact byte checks). Keep a dedicated
   cache separate from local catalog objects and backups. Do not call the
   remote index mutation path or represent a pin as a Telegram message pin.
   Unpin removes only this verified owner's local copy. Local bytes may be
   used without the network while the same authorized identity stays bound
   to the running session. Do not label this increment as offline **reopen**.
2. **Bind each committed item** to the protected profile instance/Windows
   user, Telegram numeric owner ID, resolved channel ID and stable catalog
   item plus content revision. Use minimal sanitized display metadata and
   an app-generated object name, not the remote name, ID, path, session
   artifact, or arbitrary additional `TeleFile` fields. A revision must
   distinguish changed segment/document identity, not just a name or a
   length. Revalidate on successful reconnect; quarantine unconfirmed or
   changed revisions instead of treating old bytes as current. Reject
   folders, vault/encrypted files, invalid metadata and unsupported storage
   unless a separately verified implementation exists.
3. **Commit only complete bounded content.** Stream to an app-owned stage
   in the same verified private store. Validate exact length and integrity,
   flush and commit the payload, then atomically publish an owner-bound
   manifest/logical record. A crash in between may leave an invisible
   orphan; never show a pin until the committed record and the correct blob
   both exist. Unpin revokes visibility before local reclamation. Add resource
   and scratch quotas, cancellation, path containment, no-follow and
   hardlink/reparse checks through file/directory handles, and verified
   per-user Windows protections. Reuse proven transfer and platform
   primitives; the current local helper `ordinary_native_file` (type/length
   checks) is not by itself authorization or secure cache traversal.
4. **Cold restart requires a separate explicit contract.** Enroll while the
   previously verified Telegram owner is present and actionable, with clear
   opt-in for persistence and a real Windows-local unlock for that owner.
   Protect the cached grant, manifest and payload at rest with established
   per-user platform facilities and restrict them to the exact profile
   instance. Do not trust caller-supplied identity, a path alias, an
   unprotected marker or the current broad recovery state. After actual
   offline detection and local unlock, use a separate pinned-only
   read/export capability, not Auth::Ready, Telegram mode mutation,
   normal sync, or a fallback transport. Do not assume that any current
   `Auth::Unavailable` is a retryable outage: it conflates missing/bad
   config, I/O and authorization failures. Explicit unauthenticated, denied
   or revoked states and owner/channel mismatches must refuse the cache.
   Never surface the entire cached catalog, unpinned file names, thumbnails,
   transfer/admin actions, or credentials before unlock.
5. **Revoke before changing ownership.** Durably deny the cached grant
   before logout/account change makes any remote request that could invalidate
   the session. Hide rows and close any cached preview; also revoke if
   cancellation, process exit or a remote failure leaves the ownership
   transition uncertain. Open/preview/download should re-check the same
   grant and current generation, not assume that a rendered menu grants
   access. On reconnect, verify both owner and channel before restoring
   ordinary capabilities. Unpin/log out cannot recall files already
   explicitly exported. Remote revocation cannot be discovered while
   disconnected; document this limitation rather than claiming continuous
   online authorization.

## Verification without a real account

- Existing local actor fixture proves local upload/preview/download and
  exclusive profile reopening; it is not a Telegram fixture. The
  `configured_failure_retains_exclusive_lock_and_only_state` test is a
  useful negative recovery contract. Keep it passing for non-enrolled,
  invalid, or non-network-failure profiles.
- Transfer mocks already cover ordered exact bytes, retry/rate bounds and
  interrupted/resumed stages (`transfer/tests/transfer.rs`); they do not
  prove pin identity, isolation or actor behavior. The production App owns
  a concrete Telegram client. Introduce an injected synthetic metadata/self
  identity + exact stream seam at the pin boundary to exercise the actual
  common commit/read paths with zero Telegram requests, rather than
  duplicating those algorithms in a mock app.
- Cover successful pin/read/export after disconnect; no remote write, or
  adoption of upstream offline flags; short/incomplete/replaced/app-crash
  content; zero-length and multipart data; quota/full disk; corrupt manifest
  and blobs; stale content; duplicate file IDs across accounts/channels;
  scope switch or logout during a pin; failed logout/restart; wrong
  Windows user/profile/route/owner/channel; symlinks, junctions and hardlinks;
  bad credentials and unavailable local unlock; unpinned open refused while
  offline. Verify unpin leaves the original, unrelated local cache and
  downloads untouched.
- For the cold-reopen increment, restart a real packaged Windows process
  against a temporary enrolled profile with no outbound network and a
  synthetic fixture/transport. Assert the pinned view is empty before
  successful local unlock, only the correct committed file reads
  byte-for-byte after it, none of the remote actions become available,
  and there are zero file-source requests. Simulate logout/power failure and
  reconnect to a different verified owner to verify fail-closed behavior.

**Conclusion:** true Telegram offline caching is feasible, but not by
changing permissions or enabling the menu row. A defensible cold reopen
requires storage, ownership/reauthorization, revocation and actor wiring not
present in this baseline. Leave the row unavailable if only a placeholder
can be delivered.
