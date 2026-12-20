# Native Settings reference (Win32)

Reference: the original TeleDrive GPL-3.0 settings at commit
`4b381a309d4921ea194fd48a2f25a483f0f2984c`, particularly
`src/pages/SettingsPage.tsx`, `src/components/settings/`, and the
`settings.json` files under `src/i18n/locales/`. This is its Settings page
layout, not Filen/Folio chrome: Settings header and back button, left icon
rail with bottom sign-out, and a separate rounded surface with cards.
Narrow windows use the original section-list/detail interaction. The theme
card uses three light/dark/system previews; the locale card follows the exact
11 choices and order from the original.

Settings deliberately uses neutral selected rail rows and outlined selector
cards instead of repeating blue fills behind icons. Header and status icons
sit directly on their surfaces; accent strokes and action text remain.
The selection outline/check and keyboard focus are distinct, and Windows
High Contrast uses system colors instead of app-selected backgrounds.
The real primary action and enabled-switch track retain the primary accent.

| Tab, in upstream order | Behavior of the native panel |
| --- | --- |
| Telegram Account | Reports the actual mode and sign-in state. A ready channel's ID is shown only when a loaded native session supplies it. Copy, sync, sign-in, and sign-out target only wired, enabled host actions. Sign-out requests confirmation; saved-account switching and changing the storage channel are unavailable here. |
| Device Backup | With the local adapter connected, shows explicitly chosen source folders, the fixed profile-local destination, the reported schedule and outcome. Add and remove sources, change the local cadence, run/cancel, and open the existing local folder only when the host enables the action. Catalog backups remain separate. No uploads, change watcher, custom exclusion rules, manifest repair, or automatic deletion. Android permission controls are absent on Windows. |
| Security & App Lock | Credential/passcode, timeout, minimize and privacy-shield settings are displayed as unavailable unless and until the host implements them. No password is requested, no fake switch is shown, and no claimed protection is activated. |
| General | The startup/tray and Windows notification groups display native reported values when supplied. Launch at login, start minimized, notification preference, background-only mode and an explicit test notification are routed only when the real Windows handler is available. A foreign/unknown startup registration is not editable. App preferences do not override Windows notification policy. |
| Network & Proxy | Follows Windows's upstream conditional section. Transport and proxy choices/profiles are visible; the current native build does not apply or test proxies from this screen. |
| Appearance | Light, Dark and System are selectable only when the host exposes actual writable preferences. Selection is drawn from the reported theme, not from the click. The app's Windows high-contrast palette still applies. |
| Language | Shows all 11 original endonyms, supports the original language codes, and uses the reported locale to indicate selection. Original localized headings/labels are used where available; native-only copy uses the existing language fallback. |
| Storage | Shows loaded catalog usage, and file/folder/trash counts if the loaded native summary supplies them. No authoritative zero is shown when loading. The live sync controls are actionable only with the real authenticated sync handler/timer and a current cadence. Historical recovery and channel remapping remain unavailable. |
| About | Reports the native build version. Project links are from the fixed settings-model allowlist and are actionable only when the host wires regular browser opening. No update check or release install is simulated. |

## Host integration

`SettingsLayout::new(client, dpi, section, scroll, snapshot, PanelCaps)`
builds a full client layout. Use its clamped `scroll`, `max_scroll`, and
`section`. `layout.hit(x, y)` and `layout.targets()` expose only enabled and
visible targets, in reading order, with the same rectangles used for GDI painting.
The host owns navigation, reset of the scroll position on section change,
window focus, dialogs, storage I/O, safe URL opening, and actor dispatch. The
optional focused target passed to `draw` is outlined using the OS focus renderer.
A pending/failed host action is not treated as saved by the panel.
A scrollable layout provides the same physical rail/thumb geometry it paints
via `layout.scrollbar()`. The host owns capture and wheel easing; it maps
pointer coordinates and the retained thumb-local grip with `offset_at`.
Rounded cards and controls use the shared native antialiasing module; opaque
rectangular fills keep their exact last row and column.

`SettingsLayout::new_with_backup(..., caps, Some(&BackupPanelStatus))`
takes an authoritative snapshot of the local adapter. Without it, local
operations are shown as unavailable; the catalog backup action is independent.
The Win32 directory picker belongs to the host, not to the painter. Removal
targets carry the stable source ID rather than an index and only change the
list of sources. `BackupOpenFolder` targets the already-existing
`profile/device_backup/objects` reported by the engine, never the Telegram
catalog. No destination picker is offered for the fixed vault.

Schedule targets use **minutes**, with 0 (off), 360, 720, and 1440.
The cadence can trigger local runs only while the application is open
(including an existing tray session); it is not a service or wakeup.
The UI displays actual previous-run status, copied/skipped/failed counts,
missing roots, and the next due time if supplied. It does not fabricate a
percentage from file counts, infer success from a click, or show a scheduled
run that the adapter did not report. A running or cancelling job prevents
new runs and changes to roots or cadence; a confirmed running job can
still be cancelled while the controller's general busy flag is set.

No requests to Telegram, operating-system settings changes, app lock, file
deletion, remote publication, or browser/WebView engine are performed by this
module. Actual Windows composition and routed action behavior must also be
checked by the integrated executable; geometry-only tests cannot prove that
an OS integration exists.
