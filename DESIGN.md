---
name: TeleDrive
description: A calm, Google Drive-inspired personal cloud interface backed directly by a private Telegram channel on desktop and mobile.
colors:
  drive-cobalt: "#0b57d0"
  drive-cobalt-deep: "#0842a0"
  drive-blue-dark: "#a8c7fa"
  drive-blue-dark-ink: "#003258"
  sky-pill: "#c2e7ff"
  sky-pill-ink: "#001d35"
  night-pill: "#004a77"
  porcelain-canvas: "#f8fafd"
  sheet-white: "#ffffff"
  soft-mist: "#edf2fc"
  muted-cloud: "#f0f4f9"
  charcoal-ink: "#1f1f1f"
  slate-variant: "#444746"
  hairline-stone: "#e0e3e7"
  true-amoled: "#000000"
  amoled-sheet: "#0a0a0a"
  amoled-card: "#111214"
  amoled-popover: "#141518"
  amoled-input: "#161719"
  dark-ink: "#e3e3e3"
  dark-muted-ink: "#8e918f"
  dark-hairline: "rgba(255, 255, 255, 0.09)"
  alert-crimson: "#b3261e"
  alert-rose-dark: "#f2b8b5"
  status-emerald: "#1e8e3e"
  status-amber: "#f9ab00"
  status-coral: "#d93025"
  status-violet: "#a142f4"
typography:
  headline:
    fontFamily: "'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
    fontSize: "1.125rem"
    fontWeight: 600
    lineHeight: 1.35
    letterSpacing: "-0.01em"
  dialog-title:
    fontFamily: "'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
    fontSize: "1rem"
    fontWeight: 600
    lineHeight: 1.375
    letterSpacing: "-0.01em"
  body:
    fontFamily: "'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
    fontSize: "0.875rem"
    fontWeight: 400
    lineHeight: 1.5
    letterSpacing: "0em"
  markdown-body:
    fontFamily: "-apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, 'Helvetica Neue', Arial, sans-serif"
    fontSize: "0.9375rem"
    fontWeight: 400
    lineHeight: 1.72
    letterSpacing: "0em"
  label:
    fontFamily: "'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
    fontSize: "0.75rem"
    fontWeight: 500
    lineHeight: 1.35
    letterSpacing: "0em"
  micro-label:
    fontFamily: "'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif"
    fontSize: "0.6875rem"
    fontWeight: 600
    lineHeight: 1.3
    letterSpacing: "0.02em"
  mono:
    fontFamily: "'JetBrains Mono', 'Fira Code', ui-monospace, SFMono-Regular, Menlo, monospace"
    fontSize: "0.8125rem"
    fontWeight: 400
    lineHeight: 1.6
    letterSpacing: "0em"
rounded:
  sm: "0.45rem"
  md: "0.6rem"
  lg: "0.75rem"
  xl: "1.05rem"
  sheet: "1.25rem"
  "2xl": "1.35rem"
  pill: "9999px"
spacing:
  xs: "0.25rem"
  sm: "0.5rem"
  md: "0.75rem"
  base: "1rem"
  lg: "1.25rem"
  xl: "1.5rem"
  topbar: "4rem"
  mobile-nav: "3.5rem"
  sidebar: "16rem"
  sidebar-tablet: "13.25rem"
components:
  button-primary:
    backgroundColor: "{colors.drive-cobalt}"
    textColor: "{colors.sheet-white}"
    typography: "{typography.body}"
    rounded: "{rounded.lg}"
    padding: "0 0.625rem"
    height: "2rem"
  button-primary-hover:
    backgroundColor: "{colors.drive-cobalt-deep}"
    textColor: "{colors.sheet-white}"
  button-outline:
    backgroundColor: "{colors.porcelain-canvas}"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.lg}"
    padding: "0 0.625rem"
    height: "2rem"
  button-secondary:
    backgroundColor: "{colors.soft-mist}"
    textColor: "{colors.sky-pill-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.lg}"
    padding: "0 0.625rem"
    height: "2rem"
  new-action-button:
    backgroundColor: "{colors.sheet-white}"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.2xl}"
    padding: "0 1.25rem"
    height: "3.5rem"
  search-pill:
    backgroundColor: "{colors.soft-mist}"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.pill}"
    padding: "0 1rem"
    height: "2.75rem"
  nav-pill-active:
    backgroundColor: "{colors.sky-pill}"
    textColor: "{colors.sky-pill-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.pill}"
    padding: "0 1rem"
    height: "2.5rem"
  badge-default:
    backgroundColor: "{colors.drive-cobalt}"
    textColor: "{colors.sheet-white}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "0.125rem 0.5rem"
    height: "1.25rem"
  input-default:
    backgroundColor: "transparent"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.lg}"
    padding: "0.25rem 0.625rem"
    height: "2rem"
  card-sheet:
    backgroundColor: "{colors.sheet-white}"
    textColor: "{colors.charcoal-ink}"
    rounded: "{rounded.sheet}"
    padding: "1rem"
  bulk-action-bar:
    backgroundColor: "{colors.sheet-white}"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.label}"
    rounded: "{rounded.pill}"
    padding: "0.625rem 1.25rem"
  toast-card:
    backgroundColor: "{colors.sheet-white}"
    textColor: "{colors.charcoal-ink}"
    typography: "{typography.body}"
    rounded: "{rounded.xl}"
    padding: "0.75rem 1rem"
---

# Design System: TeleDrive

## Overview

**Creative North Star: "The Quiet Vault"**

TeleDrive feels like a calm, instantly familiar cloud workspace resting directly on the user's own hardware. In light mode, a bright Porcelain Canvas frames a single rounded white file sheet so files, folders, and sync status carry the visual weight. In dark mode, the canvas drops to True AMOLED black with barely elevated charcoal sheets and crisp hairline borders rather than muddy gray washouts.

The aesthetic rejects flashy consumer gradients, neon telemetry panels, heavy decorative glassmorphism, and full-viewport blur shaders. Every persistent element earns its place by helping a user locate, preview, organize, or safely transfer files stored inside their private Telegram channel. When the window loses focus or hides behind an OS task switcher, the Privacy Shield swaps to a zero-blur opaque cover and pauses CSS animations to spare integrated GPUs.

**Key Characteristics:**
- Calm Google Drive-inspired chrome built on one ambient canvas and one rounded content sheet.
- Dual first-class themes: airy Porcelain Canvas light mode and true pitch-black AMOLED dark mode.
- One clear accent family (Drive Cobalt / Dark Blue) reserved for active states, primary actions, links, and focus rings.
- Tonal surfaces handle day-to-day separation; ambient shadow is reserved strictly for lifted actions and transient overlays.
- Adaptive layout that shares one token vocabulary across desktop (macOS, Windows, Linux) and mobile (Android, iOS).

## Colors

One restrained blue accent drives orientation and action across a near-neutral canvas, with semantic status colors reserved for feedback, file-type icons, and charts.

### Primary
- **Drive Cobalt** (`#0b57d0`): Light-theme primary button fills, active focus rings, storage meter fill, links, and upload progress arcs (`--primary`, `--ring`, `--color-brand-500`).
- **Drive Cobalt Deep** (`#0842a0`): Hover state for light-theme primary controls and toast action buttons (`--color-brand-600`).
- **Drive Blue Dark** (`#a8c7fa`): Dark-theme counterpart for primary fills, focus rings, links, and active highlights on AMOLED surfaces (`--primary` in `.dark`).
- **Drive Blue Dark Ink** (`#003258`): High-contrast dark ink paired on Drive Blue Dark fills (`--primary-foreground` in `.dark`).

### Secondary
- **Sky Pill** (`#c2e7ff`): Active sidebar navigation pill, selected filter chips, text selection highlight, and soft selected-row tint (`--accent`, `--sidebar-accent`).
- **Sky Pill Ink** (`#001d35`): Deep navy text and icon color paired with Sky Pill backgrounds (`--accent-foreground`, `--sidebar-accent-foreground`).
- **Night Pill** (`#004a77`): Dark-theme active navigation pill and text selection surface, paired with Sky Pill text (`--accent` in `.dark`).

### Neutral
- **Porcelain Canvas** (`#f8fafd`): Ambient outer workspace, header, and sidebar backdrop in light mode (`--background`, `--sidebar`).
- **Sheet White** (`#ffffff`): Primary rounded file browser sheet, cards, popovers, and elevated light-mode dialogs (`--surface`, `--card`, `--popover`).
- **Soft Mist** (`#edf2fc`): Resting search pill, secondary buttons, and form field tint (`--secondary`, `--input`).
- **Muted Cloud** (`#f0f4f9`): Soft container hover fills, transfer panel headers, and subtle row highlights (`--muted`).
- **Charcoal Ink** (`#1f1f1f`): Primary readable foreground ink across light surfaces (`--foreground`, `--card-foreground`).
- **Slate Variant** (`#444746`): Secondary captions, resting icons, and metadata labels (`--muted-foreground`).
- **Hairline Stone** (`#e0e3e7`): Structural dividers, table rules, and subtle light-mode card outlines (`--border`).
- **True AMOLED** (`#000000`): Outer canvas, header, sidebar, and CodeMirror background in dark mode (`--background` and `--sidebar` in `.dark`).
- **AMOLED Sheet** (`#0a0a0a`): Primary file container sheet barely lifted from True AMOLED (`--surface` in `.dark`).
- **AMOLED Card** (`#111214`): Settings cards, elevated code blocks, and surface tiles (`--card` in `.dark`).
- **AMOLED Popover** (`#141518`): Dropdowns, floating bulk bar, `+ New` trigger, and suggestion menus (`--popover` in `.dark`).
- **AMOLED Input** (`#161719`): Resting dark inputs and subtle dark hover wells (`--input` in `.dark`).
- **Dark Ink** (`#e3e3e3`): Primary light-gray text on dark surfaces (`--foreground` in `.dark`).
- **Dark Muted Ink** (`#8e918f`): Secondary labels and timestamps on dark surfaces (`--muted-foreground` in `.dark`).
- **Dark Hairline** (`rgba(255, 255, 255, 0.09)`): Crisp translucent borders separating true black layers (`--border` in `.dark`).

### Semantic & File-Type Accents
- **Alert Crimson** (`#b3261e`) / **Alert Rose Dark** (`#f2b8b5`): Destructive actions, errors, and invalid input rings (`--destructive`).
- **Status Emerald** (`#1e8e3e`), **Status Amber** (`#f9ab00`), **Status Coral** (`#d93025`), **Status Violet** (`#a142f4`): Reserved for charts, toast state rings, and recognizable file-type icons (such as red image badges and green/amber status cues). Dark equivalents soften to `#81c995`, `#fdd663`, `#f28b82`, and `#d7aefb`.

**The Single Cobalt Rule.** Keep interactive emphasis concentrated in Drive Cobalt (or Drive Blue Dark in `.dark`); never introduce competing brand hues across buttons, active navigation, or links.

**The True Black Rule.** Dark mode anchors outer chrome directly on True AMOLED (`#000000`) and steps upward with charcoal sheets (`#0a0a0a` → `#111214` → `#141518`) bounded by Dark Hairline (`rgba(255, 255, 255, 0.09)`); avoid mid-gray slate backdrops that flatten depth.

## Typography

**Display / Body / Label Fonts:** Google Sans, Inter, and system sans fallbacks (`'Google Sans', 'Inter', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, sans-serif`) for crisp geometric clarity across file names, tables, navigation, and dense settings forms. Note that `@fontsource-variable/geist` is also bundled in `package.json`, while `index.html` currently declares Google Fonts links for Google Sans, Inter, and Roboto.

**Markdown & Code Fonts:** System sans for rendered rich Markdown prose (`.teledrive-markdown-body`) and monospace (`'JetBrains Mono', 'Fira Code', ui-monospace, SFMono-Regular, Menlo, monospace`) for CodeMirror editors, inline code snippets, and keyboard shortcut badges (`<kbd>`).

### Hierarchy
- **Headline** (600, `18px`, line-height `1.35`, tracking `-0.01em`): Empty-state headers and major view section headings.
- **Dialog Title** (600, `15px` mobile / `16px` desktop, line-height `1.375`, tracking `-0.01em`): Modal headers with trailing clearance (`32px`) for the circular close button.
- **Body** (400–500, `14px`, line-height `1.5`, tracking `0em`): Default UI text, sidebar links, table filenames, and button labels. Mobile text inputs stay at `16px` to prevent unwanted OS zoom on focus.
- **Markdown Body** (400, `15px`, line-height `1.72`, `word-break: break-word`): Long-form preview prose with `2em` / `1.5em` / `1.25em` H1–H3 steps and bottom hairline rules on H1–H2.
- **Label** (500–600, `12px`–`13px`, line-height `1.35`): Table column headers, dialog descriptions, card metadata, menu items, and badge counts.
- **Micro-Label** (600, `11px`, line-height `1.3`, tracking `0.02em`): Uppercase quick-search section headers, sidebar item badges, and subtle folder counts. Avoid shrinking functional text below the `11px` floor.
- **Monospace** (400–600, `13px`, line-height `1.6`): Code previews, line-number gutters, IDs, and `<kbd>` shortcut hints.

**The Scannable Hierarchy Rule.** Separate chrome from content through weight (`400` metadata vs `500`–`600` titles) and tone (`Slate Variant` vs `Charcoal Ink`) rather than oversized headings or decorative uppercase walls.

## Layout

TeleDrive uses a calm, app-shell layout that keeps navigation, search, and the active file sheet visible without nested scrolling traps.

- **Desktop Shell (≥ `768px`):** Three-column top bar grid (`minmax(var(--sidebar-width), 1fr) minmax(0, 42rem) minmax(var(--sidebar-width), 1fr)`) pinning the brand lockup left, centering the search pill up to `672px` (`42rem`), and docking sync/settings/account actions right. Header height is `64px` plus `--safe-area-top`.
- **Sidebar Width:** `256px` (`--sidebar-width: 256px`) on desktop, tightening automatically to `212px` on tablet widths (`768px`–`1023px`).
- **Content Sheet:** Main workspace occupies `flex-1` beside the sidebar, wrapped in a rounded Sheet container (`20px` radius on `md+`) inset `12px`–`16px` from the trailing and bottom window edges. Settings constrains inner forms to `max-w-4xl` (`896px`).
- **Mobile Shell (< `768px`):** Compact floating top pill bar (`48px` tall) housing menu drawer trigger, search, and account controls; fixed bottom navigation bar (`56px` tall, dropping to `48px` when viewport height ≤ `520px`); slide-out drawer capped at `280px` (`max-w-[82vw]`).
- **Safe Areas & Platform Rhythm:** Root defines `--safe-area-top/bottom/left/right` from `env(safe-area-inset-*)`. On `.platform-mobile`, top and bottom insets enforce minimums of `16px` and `12px` respectively. Bottom content scrolls clear `mobile-nav-height + safe-area-bottom + 4.5rem`.
- **Spacing Rhythm:** Standard `4px` Tailwind base step (`4px`, `8px`, `12px`, `16px`, `20px`, `24px`); dialogs pad `20px` on phone and `24px` on `sm+`.

## Elevation & Depth

TeleDrive uses **tonal sheets with selective lift**. Most of the workspace sits flat on two adjacent tonal planes — Porcelain Canvas next to Sheet White (or True AMOLED next to AMOLED Sheet) — so calm daylight/black space does the separation work. Ambient shadows appear only on objects that genuinely float above the sheet or invite primary action (`+ New`, focused Search pill, dialogs, upload panel, bulk action bar, and toasts).

### Shadow Vocabulary
- **Flat Sheet Hairline** (`0 1px 2px 0 rgba(0, 0, 0, 0.05)` / `shadow-xs` + `1px` border): Resting file sheet edge and unfocused search pill.
- **New Action Ambient** (`0 1px 2px 0 rgba(60, 64, 67, 0.3), 0 1px 3px 1px rgba(60, 64, 67, 0.15)` resting; lifts to `0 4px 8px 3px rgba(60, 64, 67, 0.15)` on hover; dark mode `0 1px 2px 0 rgba(0, 0, 0, 0.5)`): Tactile Google Drive `+ New` trigger.
- **Focused Search Lift** (`0 1px 3px 0 rgba(60, 64, 67, 0.28), 0 4px 8px 3px rgba(60, 64, 67, 0.12)` + `1px` cobalt ring tint; dark mode `0 4px 16px rgba(0, 0, 0, 0.65)`): Separates active fuzzy search from underlying chrome.
- **Menu / Popover Lift** (`0 4px 16px rgba(0, 0, 0, 0.12), 0 1px 4px rgba(0, 0, 0, 0.08)`; dark mode `0 8px 24px rgba(0, 0, 0, 0.6)`): Dropdown menus and `+ New` popover.
- **Toast Elevation** (`0 10px 25px -4px rgba(15, 23, 42, 0.1), 0 4px 8px -2px rgba(15, 23, 42, 0.04)`; dark mode `0 14px 36px -4px rgba(0, 0, 0, 0.55)`): Transient notification cards paired with `blur(16px)`.
- **Modal / Floating Bar Depth** (`0 25px 50px -12px rgba(0, 0, 0, 0.25)`; dark dialogs `0 25px 70px -15px rgba(0, 0, 0, 0.7)`): Dialogs, bottom-docked transfer panel, and bulk selection pill.

### Motion & GPU Guardrails
- Entrances use restrained deceleration curves: `fadeIn` (`0.45s cubic-bezier(0.16, 1, 0.3, 1)`), `slideUpFadeIn` (`0.35s`), `folderDropBadge` (`0.18s`), and toast transitions (`0.25s`).
- `html.teledrive-privacy-shield` replaces blur shaders with a zero-blur opaque cover showing the app mark (`64px × 64px`), and both `.teledrive-privacy-shield` and `.teledrive-window-hidden` pause all CSS animations and transitions.
- `@media (prefers-reduced-motion: reduce)` collapses keyframe durations to `0.01ms` while keeping quick `120ms` state transitions and `scroll-behavior: auto`.

**The Selective Lift Rule.** Keep file rows, settings panels, and sidebar items flat on tonal planes with hairlines; reserve drop shadows for controls that trigger creation or float above the canvas.

## Shapes

TeleDrive pairs generous pill geometry on navigation and search controls with softly rounded rectangular sheets so the shell feels approachable without turning toy-like.

- **Base Radius (`--radius: 0.75rem` / `12px`):** Tailwind tokens scale proportionally — `sm` (`7.2px`), `md` (`9.6px`), `lg` (`12px`), `xl` (`16.8px`), `2xl` (`21.6px`), `3xl` (`26.4px`), `4xl` (`31.2px`).
- **Full Pills (`9999px`):** Search bar, sidebar navigation items, top-bar icon buttons, floating bulk action bar, toast action buttons, and badges.
- **Sheets & Modals (`16px`–`20px`):** Main Drive sheet (`20px` on `md+`), dialogs, transfer panel, mobile bottom sheet top corners (`rounded-t-2xl`), and quick-search popover (`16px`). Toasts use `18px`.
- **Standard Controls (`12px` / `8px`):** Primary buttons, inputs, dropdown menu items (`12px`), and dialog action buttons (`8px`–`10px` where compact).
- **Borders & Clipping:** Hairlines stay `1px` (`Hairline Stone` light, `Dark Hairline` dark). Cards clip media cleanly (`overflow-hidden`), and custom scrollbars render `8px` transparent-track pills.

## Components

Built on `shadcn/ui` (`radix-nova` style with `lucide-react` icons and CSS variables). Every interactive component carries a visible keyboard focus ring (`2px` solid `--ring`, `2px` offset, or `ring-3 ring-ring/50`).

### Buttons (`src/components/ui/button.tsx`)
Crisp, compact controls sized for dense desktop toolbars while scaling up inside touch surfaces.
- **Shape & Sizing:** Gently rounded (`12px` default), `32px` height (`default`), `28px` (`sm`), `24px` (`xs`), `36px` (`lg`), and square icon sizes (`24px`, `28px`, `32px`, `36px`).
- **Variants:**
  - `default`: Drive Cobalt fill with white ink; hover softens to `80%` opacity (`Drive Cobalt Deep` in custom modal CTAs).
  - `outline`: Hairline border on canvas background; hover shifts to Muted Cloud.
  - `secondary`: Soft Mist fill with deep navy ink; subtle `color-mix` darken on hover.
  - `ghost`: Transparent resting surface; Muted Cloud fill on hover.
  - `destructive`: `10%` Alert Crimson tint with Alert Crimson ink (`20%` tint hover; dark mode lifts to `20%` / `30%`).
  - `link`: Drive Cobalt text with underline on hover.
- **States:** Active press translates `1px` down (non-menu triggers); disabled drops to `50%` opacity and blocks pointer events; `aria-invalid` rings destructive red.

### `+ New` Action Button & Mobile FAB (`src/components/layout/NewActionButton.tsx`)
The signature creation anchor featuring a multi-color four-arm plus glyph (`GooglePlusIcon`, `28px × 28px`).
- **Desktop:** Elevated `56px`-tall white/dark-card rounded rectangle (`16px`–`21.6px`), `min-w-[124px]`, `20px` horizontal padding, subtle ambient shadow that expands on hover; opens a `224px`-wide popover menu.
- **Mobile FAB:** Fixed `56px × 56px` rounded square docked `16px` above the bottom nav bar and safe-area edge, scaling to `0.95` on tap.

### Search Pill (`src/components/layout/SearchBar.tsx`)
Centered command-style fuzzy search bar evoking Google Drive.
- **Anatomy:** Full pill (`9999px`), `40px` height mobile / `44px` desktop, `14px`–`16px` horizontal padding, leading search icon, transparent input (`16px` mobile / `14px` desktop), trailing clear icon button when non-empty.
- **States:** Resting Soft Mist fill with faint border; focused switches to Sheet White (or `#111318` dark) with Focused Search Lift shadow and subtle cobalt ring tint. Inline quick-result dropdown (`16px` radius, top-5 fuzzy matches) dims to `60%` opacity while `useDeferredValue` computes stale results.

### Navigation (`src/components/layout/DriveSidebar.tsx`, `DriveLayout.tsx`)
Pill-based spatial orientation across desktop sidebar, mobile drawer, and bottom bar.
- **Sidebar Pills:** Full pill (`9999px`), `40px` desktop / `44px` touch height, `16px` horizontal padding, `14px` icon-label gap. Active pill uses Sky Pill + Sky Pill Ink (`Night Pill` + `Sky Pill` in `.dark`) with `600` weight; drag-over target previews `70%` Sky Pill fill.
- **Storage Footer:** Compact `4px`-tall linear progress bar (`#e0e2ec` / `#161719` track, Drive Cobalt fill) above formatted used size.
- **Mobile Bottom Bar:** Up to `80px`-wide stacked icon+label items inside the `56px` bar with full-pill active icon halo.

### Badges & Chips (`src/components/ui/badge.tsx`)
Compact status and count pills with non-wrapping text.
- **Shape & Roles:** Full pill (`9999px`), `20px` height, `8px` horizontal padding, `12px` `500`-weight label, `12px` embedded icon size. Mirrors button semantic variants (`default`, `secondary`, `destructive`, `outline`, `ghost`, `link`).

### Inputs (`src/components/ui/input.tsx`)
Clean single-line entry controls with zero visual clutter.
- **Shape & Roles:** `32px` height, `12px` radius, transparent light / `30%` dark-input fill, `1px` `--input` border, `10px` horizontal padding, `16px` text on mobile / `14px` on `md+`.
- **States:** `focus-visible` shifts border to `--ring` with `3px` translucent ring; `aria-invalid` rings destructive red; disabled drops to `50%` opacity with muted fill.

### Cards & Transfer Panel (`src/components/ui/card.tsx`, `UploadProgressPanel.tsx`)
Tonal containers that group related settings, file items, or active uploads.
- **Card:** `12px` radius (`rounded-xl`), `16px` internal rhythm (`12px` in `size="sm"`), `1px` `foreground/10%` ring, flat `CardHeader` / `CardContent` / muted `CardFooter` slots.
- **Upload/Download Panel:** Fixed bottom-right floating `16px`-radius sheet with muted header strip, `1px` item dividers, circular SVG progress ring, and `32px` mobile / `28px` desktop icon controls.

### Dialogs & Bottom Sheets (`src/components/ui/dialog.tsx`)
Focused interruption layers for renames, moves, confirmations, and encryption unlocks.
- **Overlay:** `40%` light / `60%` dark scrim with subtle backdrop blur (`sm`/`md`).
- **Surface:** `16px` radius, max `512px` width (`calc(100% - 2rem)` on phone), `20px`–`24px` padding, max height `calc(100dvh - 2rem)` with scrollable body, circular `32px` top-right close button, footer button row reversing to stacked layout on phones.

### Floating Bulk Action Bar (`src/components/files/FileBrowser.tsx`)
Transient pill toolbar appearing when one or more items are selected.
- **Anatomy:** Full pill (`9999px`), `95%` translucent white / `#141518` surface with `blur(12px)`, `1px` border, bold cobalt selection count badge, vertical hairline separator, and circular icon buttons (`40px` mobile / `34px` desktop) with explicit `aria-label`s and focus rings.

### Toasts (`src/components/ui/sonner.tsx`, `src/index.css`)
High-contrast porcelain notification cards anchored bottom-right on desktop and top-center below the header on mobile.
- **Anatomy:** `18px` radius, `12px 16px` padding, `32px` tinted circular icon badge (`emerald`, `blue`, `amber`, `rose`), `13.5px` `600`-weight title, `12px` description, `28px`-tall pill action button, and subtle `22px` hover-revealed close button. Type-specific `40%`–`45%` border tint signals outcome without screaming fills.

## Do's and Don'ts

### Do:
- **Do** use semantic CSS variables (`--background`, `--surface`, `--card`, `--popover`, `--foreground`, `--muted-foreground`, `--border`, `--primary`, `--accent`, `--destructive`) for new screens so light mode and True AMOLED dark mode stay in lockstep.
- **Do** keep dark mode grounded on True AMOLED (`#000000`) with stepped charcoal sheets (`#0a0a0a`, `#111214`, `#141518`) and Dark Hairline borders (`rgba(255, 255, 255, 0.09)`).
- **Do** respect safe-area insets (`--safe-area-top`, `--safe-area-bottom`, `--safe-area-left`, `--safe-area-right`) on every fixed header, bottom bar, FAB, toast, and bottom sheet.
- **Do** provide explicit `aria-label` attributes and `focus-visible` rings on every icon-only button, slider, and toolbar action, and pair every form input with a bound `<label>` or `aria-label`.
- **Do** keep mobile input font size at `16px` (`text-base md:text-sm`) and scale touch targets toward `40px`–`44px+` on compact viewports.
- **Do** honor `prefers-reduced-motion: reduce` and `.teledrive-privacy-shield` / `.teledrive-window-hidden` animation-pause hooks when adding new animations.

### Don't:
- **Don't** hardcode dark-only slate backgrounds (such as `bg-slate-950` / `text-white`) on shared views or fallback screens like `ErrorBoundary`.
- **Don't** apply full-viewport CSS `filter: blur(...)` for the Privacy Shield or idle overlays — it forces continuous GPU rasterization on integrated GPUs and WebKit.
- **Don't** shrink functional UI captions, key hints, or badges below the `11px` floor on touch viewports.
- **Don't** add competing accent colors alongside Drive Cobalt (`#0b57d0` / `#a8c7fa`) for primary CTAs, links, or active navigation states.
- **Don't** pile drop shadows onto resting table rows, sidebar links, or nested settings cards; use tonal steps and `1px` hairlines instead.
- **Don't** rely on placeholder text alone as an input label or on `title=` alone without an `aria-label`.
