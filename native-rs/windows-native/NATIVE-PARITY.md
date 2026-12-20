# Native Windows visual and settings coverage

Visual reference is TeleDrive commit `4b381a309d4921ea194fd48a2f25a483f0f2984c`.
Folio informed the Win32 architecture, not the appearance. This executable
uses HWND, native controls/dialogs and GDI rather than a browser engine.

| Original settings page | Visible and usable now | Persistence / missing behavior |
| --- | --- | --- |
| Telegram Account | Current session, existing sign-in/out, current channel info when supplied | Existing isolated client session. No multiple saved accounts, channel discovery or rebind UI. |
| Device Backup | Original categories/limitations and button to browse existing backups | No new folder watcher, schedules, exclusions editor, remote backup runner or deletion of originals. |
| Security & App Lock | Original sections and explicit native availability | No device-credential/passcode lock, inactivity watcher or privacy shield. |
| General | Windows launch-at-login state, start in tray, notifications, background-only notifications and test button when shell can accept requests | Windows startup entry is OS-owned; the other preferences are saved per profile. A submitted toast may still be suppressed by Windows. |
| Network & Proxy | Original network section with unavailable controls annotated | No native proxy profile editor, test/import/revert or route switching UI. |
| Appearance | System, light and dark preview tiles | Real native theme setting with Windows High Contrast override, saved in profile. |
| Language | All 11 original language choices and original settings labels | Saved per profile. Shared original labels use pinned translations; new native-only messages may fall back to English. |
| Storage | Live catalog counters, cloud channel ID when present, manual sync and cadence for an authenticated live profile | Interval saved and used by the native worker; offline mode never syncs. No channel migration, recovery or orphan mutation UI. |
| About | Actual version, fixed upstream links | Opens deliberate clicks in OS default browser; no native update feed or automatic update. |

The Storage footer in the Drive sidebar is a separate, opaque card with
reserved space; it is not the Settings > Storage page. Toolbar geometry and
hitboxes are shared with the native vector drawing. The original outline
paths and their licenses are listed in `ICON-SOURCES.md`. Folders and files
have distinct grouped grid/table layouts; preview wells use per-type icons
instead of fetched thumbnails.

Window motion uses the original 350 ms Drive entry, a fade plus 8-DIP rise,
in a native GDI composition below the fixed header. It honors the Windows
client-animation setting in normal use. Other original transition curves
are catalogued in `MOTION-REFERENCE.md`; the existence of a sampler does not
mean every menu, toast, drag state, or dialog is wired or identical.

The Windows CI suite uses a disposable offline profile. It does not connect
Telegram, change registry startup entries, display test desktop
notifications, capture the desktop, or exercise a physical DPI switch.
