# Native Settings reference (Win32)

Reference: the original TeleDrive GPL-3.0 settings at commit
`4b381a309d4921ea194fd48a2f25a483f0f2984c`, particularly
`src/pages/SettingsPage.tsx`, `src/components/settings/`, and the
`settings.json` files under `src/i18n/locales/`. This is its Settings page
layout, not Filen/Folio chrome: Settings header and back button, left icon
rail with bottom sign-out, pale blue active pill, and a separate rounded
surface with cards. Narrow windows use the original section-list/detail
interaction. The theme card uses three little light/dark/system mock previews;
the locale card follows the exact 11 choices and order from the original.

| Tab, in upstream order | Behavior of the native panel |
| --- | --- |
| Telegram Account | Reports the actual mode and sign-in state. A ready channel's ID is shown only when a loaded native session supplies it. Copy, sync, sign-in, and sign-out target only wired, enabled host actions. Sign-out requests confirmation; saved-account switching and changing the storage channel are unavailable here. |
| Device Backup | Source/exclusion controls, schedule, run/cancel and maintenance appear in their upstream groups with honest unavailability. Existing backups can be opened from the loaded catalog when routed. The panel does not monitor local files, schedule runs, upload snapshots, repair manifests, or delete original files. Android permission controls are absent on Windows. |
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

No requests to Telegram, operating-system settings changes, app lock, file
deletion, remote publication, or browser/WebView engine are performed by this
module. Actual Windows composition and routed action behavior must also be
checked by the integrated executable; geometry-only tests cannot prove that
an OS integration exists.
