# Native Windows visual and settings coverage

Visual reference is TeleDrive commit `4b381a309d4921ea194fd48a2f25a483f0f2984c`.
Folio informed the Win32 architecture, not the appearance. This executable
uses HWND, native controls/dialogs and GDI rather than a browser engine.

| Original settings page | Visible and usable now | Persistence / missing behavior |
| --- | --- | --- |
| Telegram Account | Sign in/out, open another isolated profile, copy channel ID, sync and select a storage channel from a paged list, by ID or private link | Accounts open in separate windows. Only the owner's private broadcast channels are offered. Switching verifies the target catalog; it does not migrate files. |
| Device Backup | Source folders, exclusions, manual and scheduled runs, change detection, cancellation, counters, repair, optional Telegram mirror | Scheduling runs while the app is open. Local snapshots are not encrypted. Deleting verified originals bypasses the Recycle Bin and requires separate consent. |
| Security & App Lock | Windows Hello, PIN or password, change passcode, idle and minimize policies, lock now and privacy shield | Per-profile window lock, not disk encryption. Hello requires device support and enrollment; interactive verification needs a real Windows session. |
| General | Windows launch-at-login state, start in tray, notifications, background-only notifications and test button when shell can accept requests | Windows startup entry is OS-owned; the other preferences are saved per profile. A submitted toast may still be suppressed by Windows. |
| Network & Proxy | Manual entry and link import for SOCKS5, HTTP(S) and MTProto, authenticated proxies, test and save, explicit direct route, pre-login access | Credentials use per-user Windows DPAPI. Retry or reopen to apply. A failed test retains the old route unless explicitly overridden. Direct disables inheritance from `TELEDRIVE_SOCKS5`. |
| Appearance | System, light and dark preview tiles | Real native theme setting with Windows High Contrast override, saved in profile. |
| Language | All 11 original language choices and original settings labels | Saved per profile. Shared original labels use pinned translations; new native-only messages may fall back to English. |
| Storage | Catalog totals, separate recalculation with a recovery preview, sync cadence, channel switching and paged recovery of missing files | Offline mode never syncs. Read-only sessions refresh totals only. Restoring selected items requires write access and confirmation; existing files are kept. |
| About | Version, build number, project links, history and an explicit GitHub update check | Compares successful folio-native Windows workflow numbers. Local builds only show the latest number. Downloads open in the browser; no automatic installation. |

The account menu can rename or clear the current local profile label. Only
user-entered labels are stored here, in plain text. The switcher hides labels
when the profile lock is enabled or its configuration cannot be read.

The Storage footer in the Drive sidebar is a separate, opaque card with
reserved space; it is not the Settings > Storage page. Toolbar geometry and
hitboxes are shared with the native vector drawing. The original outline
paths and their licenses are listed in `ICON-SOURCES.md`. Folders and files
have distinct grouped grid/table layouts. Visible local PNG/JPEG files can display real bounded 128-pixel thumbnails; unsupported, encrypted, missing, remote and oversized files retain their type icons. No remote thumbnail prefetch is performed.

Search has the original separate focused quick-results panel (up to five matching
non-trash items from the open profile). Typing does not run a transfer or change
the view. A current result opens its folder or the existing native file preview;
Enter submits the full search. The 450 ms entrance and 150 ms stale opacity
transition use native compositing. During the asynchronous debounce, a stale
row is visible but not clickable. Native relevance is shared with full Search;
raw-name ties are not claimed to match the browser's locale-dependent sort.

Window motion uses the original 350 ms Drive entry, a fade plus 8-DIP rise,
in a native GDI composition below the fixed header. It honors the Windows
client-animation setting in normal use. Settings separately animates each mounted tab body with the original 450 ms curve, opacity, 12-DIP lift and .99→1 scale. Its sidebar and header stay fixed. Main Drive ordinary routes do not gain a fabricated full-page animation; a re-mounted empty state gets its original 350 ms effect. A newly mounted section or empty route owns its own transition even if the previous one was interrupted. See `MOTION-REFERENCE.md` for still-unwired effects.

The Windows CI suite uses a disposable offline profile. It does not connect
Telegram, change registry startup entries, display test desktop
notifications, capture the desktop, or exercise a physical DPI switch.

Network-specific tests use scripted loopback SOCKS5, HTTP and MTProto peers
without a Telegram account. They test handshakes, authentication,
rejection, time limits, configuration persistence and profile
recovery, not Telegram login, a user's proxy, home DC reachability, or
the authenticity of a gateway. The packaged GUI's offline smoke and
these synthetic network checks are separate.

## Rendering and scrolling

Windows requests Per-Monitor V2 in the executable manifest, not bitmap
stretching. The app paints with native physical integer viewport dimensions.
Text uses grayscale antialiasing when enabled in Windows rather than RGB
subpixel ClearType on the buffered surface. Icons and small rounded corners
use bounded 4×4 coverage samples, not a double-scaled full-window bitmap.
Neutral light/dark backplates appear under the selected rail rows, view mode,
filters, file wells and Settings cards. Empty folder glyphs and header/info
icons do not carry a dedicated tinted plate. Ordinary primary CTAs, glyph
colors and OS high-contrast cues remain distinct.

Drive list and grid, including all routes sharing them, and the Settings
scrollable bodies (including Device Backup) share native smooth wheel/page
motion, including high-resolution wheel deltas. Dragged scrollbar thumbs
move directly. Pointer hit testing follows the visible offset and the
Settings transition content transform. Reduced motion snaps rather than
animating. Windows-owned menus and OS dialogs retain system scrolling and
selection behavior.

CI verifies the live HWND awareness and DPI, two isolated process launches,
clicks that switch the Settings body, real wheel movement through intermediate
painted offsets, and a reduced-motion tab paint. It additionally renders
physical 96 and 144 DPI buffers on Windows without rescaling a 96-DPI image;
this is not a physical monitor change on the hosted runner.
