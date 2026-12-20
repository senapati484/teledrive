# Native Telegram transport

This crate uses Grammers (authenticated user MTProto SDK) and Tokio. It does
not implement cryptography, impersonate an official client, import session
credentials from another program, or contact Telegram from the test suite.
Set up your own Telegram API application through [my.telegram.org](https://my.telegram.org).
Never supply user login codes, passwords, QR URLs, application hashes, or
session databases to an issue, chat, crash report, or telemetry endpoint.

- Start one instance per account using `Telegram::open` in a Tokio runtime.
  Use a different private application-data directory for every account, never a
  shared or synced drive. Unix directories/files must be private; Windows
  requires a private user-profile AppData directory with inherited owner ACLs.
  The SDK database contains an authorization credential, **not an encrypted
  backup**. Protect the device and don't export the DB. The account must approve
  a new native session once; remote files and catalog messages need no reupload.
- Phone/code/optional 2FA and QR/optional 2FA use Telegram's official flow.
  Display the short-lived QR URL locally. Recheck on scan/expiry; never push
  secrets to a QR service. Direct and optional SOCKS5 transport are available.
- Automatic storage discovery scans main **and archived** dialogs, scores
  matching private storage candidates by existing index/file markers, and
  refuses creation if discovery failed. Custom targets are separate: resolve a
  specific joined, writable channel/group explicitly with `select_channel`.
  A shared group or public channel exposes posted files to its audience.
- A private drive may be created only by a separately confirmed
  `prepare_private_drive` → `create_private_drive` flow. Preview shows only
  the signed-in account's name, username/ID, and the fixed channel title.
  The opaque preview is single-use and expires after two minutes; signing in
  or out invalidates it. Confirmation rechecks both dialog folders and never
  creates a duplicate when an owned private TeleDrive channel is visible.
  Existing channels are only reported, never automatically bound. No members
  are added, links created, or files/indices posted by channel creation.
  An ambiguous or cancelled create locks out retries in this app session;
  check Telegram itself before reopening the app. Separate devices creating
  at exactly the same time cannot share this in-process guard.
- History (bounded pages), pinned-message list, post/edit/pin/delete, and
  uploads return actual Telegram message IDs. Pass the existing wire-compatible
  index/captions unmodified or obtain them from the catalog crate.
- Upload sends an exact-size, basename-only stream as a **document**, without
  whole-file allocation or media transcoding. Segmentation/optional content
  encryption happen above this layer before calling `upload_stream`.
- Download fetches the message once and uses the same authenticated connection
  pool for ordered, bounded SDK range requests through `re-teledrive-transfer`.
  Four 512 KiB requests is the default. A changed source ID or size is rejected
  after file-reference expiry. The native queue may pass a shared
  `DownloadControl` for cancellation/pause. Fatal permission errors are not
  retried; Telegram waits are preserved, not shortened. Only commit the
  destination staging file after every requested byte has been written.
- `cargo test -p re-teledrive-telegram` tests pure contracts; the shared
  transfer crate tests byte ordering, retry, cancellation and bounded queues.
  No cloud-account, cross-platform, real-network throughput, or complete
  legacy UI parity claim follows from these tests. No real login was performed.

The public SDK does not implement upstream's HTTP and MTProxy modes, persistent
resumption of half-uploaded Telegram file handles, or import of GramJS session
blobs. Reauthentication is intentional. User-facing ZIP, multi-segment
assembly/encryption, queue persistence and index recovery belong to the app
and companion crates. Client API reference: [Grammers](https://docs.rs/grammers-client/0.8.1/grammers_client/);
[Telegram QR authentication](https://core.telegram.org/api/qr-login).
