# Native Windows icon sources

## Pinned visual reference

The visual reference is TeleDrive upstream commit
[`4b381a309d4921ea194fd48a2f25a483f0f2984c`](https://github.com/senapati484/teledrive/tree/4b381a309d4921ea194fd48a2f25a483f0f2984c).
Its own `package-lock.json` pins `lucide-react@1.90.0`; Rust contours were generated
from the 24-unit icon-node data of the [exact npm package](https://www.npmjs.com/package/lucide-react/v/1.90.0)
after matching that lock entry's archive integrity. No JavaScript from the package
was executed or copied into the Windows target. Its public
[versioned source/license](https://github.com/lucide-icons/lucide/blob/1.90.0/LICENSE)
and the npm-distributed license declare Lucide ISC plus the Feather-derived
MIT exception. Both notices are preserved below.

The FileBrowser uses `Grid`, which the locked runtime actually exports from
`grid-3x3.mjs`, **not** the four-tile `LayoutGrid` or `Grid2x2`. Its desktop
`Grid`/`List` controls use 16-unit icons (18 on the wider mobile icon controls).
`RefreshCw` consists of two curved arrows; no Unicode refresh, list, or grid
glyph is needed. Other relevant aliases include:
`FileVideo → file-play`, `CheckCircle → circle-check-big`, `CheckCircle2 →
circle-check`, `AlertTriangle → triangle-exclamation-point`, `Edit2 → pen`,
`Trash2 → trash`, `Home → house`, `Loader2 → loader-circle`,
`MoreHorizontal → ellipsis`, and `MoreVertical → ellipsis-vertical`.
`FolderGlyph` is the distinct **filled** 24-unit shape from TeleDrive's
`src/components/files/FolderIcon.tsx` (upstream GPL-3.0); the Lucide outline
`Folder` remains available for actions. App branding in the native startup, drive, settings, window and tray uses
the fork author's original `assets/app-icon/re-teledrive.ico` (PE icon #101).
Cloud and other Lucide shapes still represent functional controls, not the
application logo.

The selected file-category chip uses the exact
[Lucide 1.90.0 Check](https://github.com/lucide-icons/lucide/blob/1.90.0/icons/check.svg)
contour (`M20 6 9 17l-5-5`, 24×24 view box, stroke 2, round caps and joins).
The pinned TeleDrive chip renders it at 14 DIP, before the label at a 6 DIP
gap, and does not allocate an icon in an inactive category. The native
coverage mask preserves the original nominal stroke without widening it
to a whole physical pixel. The version-matched Lucide/Feather notices
remain applicable.

## Where the shapes belong

| Surface | Upstream component(s) | Native vector mapping |
| --- | --- | --- |
| Shell, sidebar, breadcrumbs | `layout/DriveLayout.tsx`, `DriveSidebar.tsx`; `files/FileBrowser.tsx` | Cloud, HardDrive, Clock, Star, Archive, Trash2, Shield, Settings; Home/ChevronRight; FolderUp, Menu, ChevronLeft, Sun/Moon, Lock |
| New and search | `layout/NewActionButton.tsx`, `SearchBar.tsx` | Plus, FolderPlus, Upload, Folder; Search and X |
| File toolbar and selection | `files/FileBrowser.tsx` | Grid, List, RefreshCw, ArrowUpDown, Calendar, MoreHorizontal, Check/X, Download, Eye, FolderInput and state/action icons |
| File rows/cards and empties | `files/FileIcon.tsx`, `FolderIcon.tsx`, `EmptyState.tsx` | Filled FolderGlyph; outline Folder/FolderOpen; File/FileText/FileImage/FileVideo/FileAudio/FileCode/FileArchive/FileSpreadsheet/FileCheck; existing upstream status shapes for empty states |
| File actions and metadata | `files/FileActionsMenu.tsx`, `FileContextMenu.tsx`, `FileInfoDialog.tsx`, `MoveToDialog.tsx` | MoreVertical, Eye, Download, Edit2/Pencil, FolderInput, Star, Trash2, RotateCcw, Archive/ArchiveRestore, CheckCircle/Check, ExternalLink, Info |
| Transfer / backup status | `upload/UploadProgressPanel.tsx`, `backup/BackupProgressOverlay.tsx`, `files/BackupVersionList.tsx` | Upload, Download, Cloud, History, Pause/Play, RefreshCw, ChevronUp/Down, Loader2, X/XCircle, CheckCircle2, AlertCircle/AlertTriangle |
| Settings navigation | `pages/SettingsPage.tsx` | ArrowLeft, ChevronRight, Smartphone, Eye, HardDrive, Info, Shield, Languages, Lock, SlidersHorizontal, Globe |
| Settings sub-panels | `components/settings/*Section.tsx`, `network/ProxySettingsPanel.tsx` | Sun/Moon/Laptop/Check, account and vault controls, badge/state icons and direct equivalents for the wired headings |

This table inventories the relevant upstream visual sources, not a statement that
every declaration or dialog has been wired into the native interface. The toolkit
ports the first set of shapes. Specialized authentication keypad, preview/PDF,
updater, and about/support flows still have icons or actions outside this set;
see the import inventory below. A glyph existing here does not grant or implement
its UI action.

## Rendering

`icons::draw(HDC, Icon, RECT, size_dip, dpi, COLORREF)` centers the original
24-unit outline in the provided client pixel slot; use the same layout rectangle
that owns the control, or its icon sub-slot when the text shares that control.
`draw_with_stroke` supports the original thin file-card strokes (1.75 units).
The GDI geometric pen uses round caps/joins; the device stroke width snaps to a
whole pixel at the measured DPI. SVG curves/arcs were converted offline to
fixed-point Bézier commands; there is no SVG parser, browser, font substitution
or extra runtime file. The caller supplies the active theme color. GDI's aliased
raster differs from browser antialiasing at the physical-pixel level; the vector
contours, family, proportion and author sizing are the reference.

Keep both Lucide and Feather notices with any distributed Windows binary that
contains these compiled shapes, for example in its packaged license/notices file
or in a separately included copy of this document.

## Upstream import audit

The last column lists imported shapes without a variant (some names are aliases;
imports without a variant are not required until their native surfaces are wired).

| Pinned source under `src/` | Distinct imports | Not in the first native set |
| --- | ---: | --- |
| `App.tsx` | 1 | — |
| `components/ErrorBoundary.tsx` | 2 | — |
| `components/auth/LockScreen.tsx` | 7 | — |
| `components/auth/PinKeypad.tsx` | 2 | Delete |
| `components/backup/BackupProgressOverlay.tsx` | 7 | — |
| `components/files/BackupVersionList.tsx` | 2 | — |
| `components/files/EmptyState.tsx` | 10 | — |
| `components/files/FileActionsMenu.tsx` | 14 | — |
| `components/files/FileBrowser.tsx` | 24 | — |
| `components/files/FileContextMenu.tsx` | 14 | — |
| `components/files/FileIcon.tsx` | 8 | — |
| `components/files/FileInfoDialog.tsx` | 8 | MapPin |
| `components/files/MoveToDialog.tsx` | 9 | — |
| `components/files/UnlockEncryptionDialog.tsx` | 4 | — |
| `components/layout/DriveLayout.tsx` | 17 | — |
| `components/layout/DriveSidebar.tsx` | 2 | — |
| `components/layout/NewActionButton.tsx` | 3 | — |
| `components/layout/SearchBar.tsx` | 2 | — |
| `components/network/ProxySettingsPanel.tsx` | 9 | — |
| `components/preview/ArchiveExplorer.tsx` | 7 | FolderArchive |
| `components/preview/CodeEditor.tsx` | 1 | — |
| `components/preview/CsvTableViewer.tsx` | 2 | — |
| `components/preview/FilePreviewModal.tsx` | 38 | Save, FileCode2, Image, Film, Music, ZoomIn, ZoomOut, RotateCw, Grid3X3, Volume2, VolumeX, Maximize, Minimize, SkipForward, SkipBack, Code, WrapText, FolderArchive, FileJson, Type |
| `components/preview/PdfViewer.tsx` | 11 | RotateCw, Maximize2, Printer, Minus |
| `components/preview/RichDocumentSheet.tsx` | 1 | Presentation |
| `components/settings/AboutSection.tsx` | 7 | — |
| `components/settings/AppearanceSection.tsx` | 4 | — |
| `components/settings/BackupSection.tsx` | 22 | FileX2, ArrowRight, Camera, Image, Music, Film |
| `components/settings/ChangePasscodeDialog.tsx` | 2 | — |
| `components/settings/GeneralSection.tsx` | 9 | — |
| `components/settings/LanguageSection.tsx` | 2 | — |
| `components/settings/NetworkSection.tsx` | 1 | — |
| `components/settings/RecoveryDialog.tsx` | 3 | — |
| `components/settings/SecuritySection.tsx` | 6 | — |
| `components/settings/StorageSection.tsx` | 12 | — |
| `components/settings/TelegramAccountSection.tsx` | 15 | — |
| `components/support/StarPromptDialog.tsx` | 2 | — |
| `components/support/UpdateAvailableDialog.tsx` | 5 | ArrowUpCircle |
| `components/support/WhatsNewDialog.tsx` | 12 | FileCode2, FolderSync, Layers, MousePointerClick, Zap |
| `components/ui/context-menu.tsx` | 2 | — |
| `components/ui/dialog.tsx` | 1 | — |
| `components/ui/dropdown-menu.tsx` | 2 | — |
| `components/ui/sheet.tsx` | 1 | — |
| `components/ui/sonner.tsx` | 5 | — |
| `components/upload/UploadProgressPanel.tsx` | 11 | — |
| `pages/AuthPage.tsx` | 20 | QrCode, Mail, PhoneCall |
| `pages/NotFoundPage.tsx` | 1 | FileQuestion |
| `pages/SettingsPage.tsx` | 11 | — |

## Original lucide-react 1.90.0 notice (verbatim)

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

---

The following Lucide icons are derived from the Feather project:

airplay, alert-circle, alert-octagon, alert-triangle, aperture, arrow-down-circle, arrow-down-left, arrow-down-right, arrow-down, arrow-left-circle, arrow-left, arrow-right-circle, arrow-right, arrow-up-circle, arrow-up-left, arrow-up-right, arrow-up, at-sign, calendar, cast, check, chevron-down, chevron-left, chevron-right, chevron-up, chevrons-down, chevrons-left, chevrons-right, chevrons-up, circle, clipboard, clock, code, columns, command, compass, corner-down-left, corner-down-right, corner-left-down, corner-left-up, corner-right-down, corner-right-up, corner-up-left, corner-up-right, crosshair, database, divide-circle, divide-square, dollar-sign, download, external-link, feather, frown, hash, headphones, help-circle, info, italic, key, layout, life-buoy, link-2, link, loader, lock, log-in, log-out, maximize, meh, minimize, minimize-2, minus-circle, minus-square, minus, monitor, moon, more-horizontal, more-vertical, move, music, navigation-2, navigation, octagon, pause-circle, percent, plus-circle, plus-square, plus, power, radio, rss, search, server, share, shopping-bag, sidebar, smartphone, smile, square, table-2, tablet, target, terminal, trash-2, trash, triangle, tv, type, upload, x-circle, x-octagon, x-square, x, zoom-in, zoom-out

The MIT License (MIT) (for the icons listed above)

Copyright (c) 2013-present Cole Bemis

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
