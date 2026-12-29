<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**Unbegrenzter persönlicher Cloud-Speicher, betrieben über deinen privaten Telegram-Kanal.**  
Keine Serverkosten. Keine monatlichen Abos. Direkte MTProto-Verschlüsselung direkt zu Telegram.

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Release](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![Lizenz: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
[![GitHub stars](https://img.shields.io/github/stars/senapati484/teledrive?style=flat-square&logo=github)](https://github.com/senapati484/teledrive/stargazers)
[![Tauri v2](https://img.shields.io/badge/Tauri-v2-FFC131.svg?style=flat-square&logo=tauri&logoColor=black)](https://tauri.app/)
[![React 19](https://img.shields.io/badge/React-19-61dafb.svg?style=flat-square&logo=react&logoColor=black)](https://react.dev/)

<br/>

<p align="center">
  <a href="https://www.producthunt.com/products/teledrive-3?utm_source=badge-featured&utm_medium=badge&utm_campaign=badge-teledrive-3" target="_blank" rel="noopener noreferrer">
    <img src="https://api.producthunt.com/widgets/embed-image/v1/featured.svg?post_id=1293880&theme=light" alt="TeleDrive on Product Hunt" style="width: 250px; height: 54px;" width="250" height="54" />
  </a>
  &nbsp;&nbsp;
  <a href="https://sourceforge.net/projects/teledrive/files/latest/download" target="_blank" rel="noopener noreferrer">
    <img src="https://a.fsdn.com/con/app/sf-download-button" alt="Download TeleDrive on SourceForge" style="width: 276px; height: 54px;" width="276" height="54" />
  </a>
</p>

<p align="center">
  <a href="https://sourceforge.net/projects/teledrive/" target="_blank" rel="noopener noreferrer">
    <img src="https://b.sf-syn.com/badge_img/4107869/oss-rising-star-black?achievement=oss-rising-star" alt="SourceForge Rising Star Award" width="105" />
  </a>
  &nbsp;&nbsp;
  <a href="https://sourceforge.net/projects/teledrive/" target="_blank" rel="noopener noreferrer">
    <img src="https://b.sf-syn.com/badge_img/4107869/oss-sf-favorite-black?achievement=oss-sf-favorite" alt="SourceForge Favorite Award" width="105" />
  </a>
  &nbsp;&nbsp;
  <a href="https://sourceforge.net/projects/teledrive/" target="_blank" rel="noopener noreferrer">
    <img src="https://b.sf-syn.com/badge_img/4107869/oss-open-source-excellence-black?achievement=oss-open-source-excellence" alt="SourceForge Open Source Excellence Award" width="105" />
  </a>
  &nbsp;&nbsp;
  <a href="https://sourceforge.net/projects/teledrive/" target="_blank" rel="noopener noreferrer">
    <img src="https://b.sf-syn.com/badge_img/4107869/oss-community-choice-black?achievement=oss-community-choice" alt="SourceForge Community Choice Award" width="105" />
  </a>
  &nbsp;&nbsp;
  <a href="https://sourceforge.net/projects/teledrive/" target="_blank" rel="noopener noreferrer">
    <img src="https://b.sf-syn.com/badge_img/4107869/oss-users-love-us-black" alt="SourceForge Users Love Us Award" width="105" />
  </a>
</p>

<br/><br/>

[**Webseite**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**Downloads**](#-downloads) • [**Architektur-Dokumentation 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**Neues in v0.1.8 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**Beta Testing Umfrage 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**Video-Demo**](#-video-demo) • [**Fehler melden**](https://github.com/senapati484/teledrive/issues/new/choose) • [**Funktion vorschlagen**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 ist offiziell live!** Mit optionalem lokalem **WebDAV-Netzlaufwerk** (`127.0.0.1:8747`), **Loopback-HTTP-206-Range-Streaming** inkl. VLC-Übergabe, automatischem **Telegram-Posteingangs-Sync** (`/From Telegram`), **sofortigen Multi-Datei-Uploads ohne Verzögerung** über native Lazy-Picker (Desktop, Android, iOS), Multi-Verbindungs-MTProto-Upload-Pool, nativem OS-Drag-Out, **Papierkorb-Baumansicht**, selbst gehosteten Inter-Schriften und 44×44px-Touch-Zielen. Lesen Sie die [**v0.1.8-Versionshinweise**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) oder laden Sie die verifizierten Installationsprogramme unten herunter.

---

## 🎬 Video-Demo

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ Auf YouTube ansehen: „I Turned Telegram Into Unlimited Cloud Storage“](https://youtu.be/4AiMn7HSlFg)**  
*Vollständige Demonstration: direktes MTProto-Streaming, mehrseitiger PDF-Viewer, CSV-Tabellenanalyse, integrierter CodeMirror 6 Code-Editor und automatische Verzeichnis-Backups.*

<br/>

**Kurze YouTube Shorts nach Thema:**  
📱 **Überblick:** [*„Storage Full? Turn Telegram Into Your Cloud Drive“*](https://youtube.com/shorts/4-FxCzzUVKE) · **iOS-Installationsanleitung:** [*„iPhone Won't Open teledrive.ipa? Install It FREE“*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 Warum TeleDrive?

Telegram bietet in privaten Kanälen praktisch unbegrenzten Cloud-Speicher, jedoch ohne Ordnerhierarchie, virtuellen Katalog oder klassischen Desktop-Drive-Workflow. **TeleDrive** schließt diese Lücke:

- **Keine Zwischenserver**: Sämtliche Dateiübertragungen und MTProto-Verbindungen laufen direkt von Ihrem lokalen Computer zu den Telegram-Rechenzentren.
- **Virtuelles Laufwerk**: Verschachtelte Ordner, Sofortsuche, Favoriten, Archiv und Papierkorb werden in einem mit gzip komprimierten Schema v3-Katalog in Ihrem Kanal verwaltet und lokal in IndexedDB zwischengespeichert.
- **Client-Datenschutz & Lokaler Tresor**: Zugangsdaten liegen im atomaren Rust-Schlüssel-Wert-Tresor / Tauri Stronghold-Snapshot; optionales clientseitiges Zero-Knowledge `TDE1` PBKDF2-SHA256 + AES-256-GCM verschlüsselt hochgeladene Dateien Ende-zu-Ende.
- **Multi-Account**: Nahtloses Umschalten zwischen mehreren Telefonnummern mit vollständiger Sitzungs- und Tresorisolierung.

> 📱 **Kurzüberblick (Short):** [*„Storage Full? Turn Telegram Into Your Cloud Drive“*](https://youtube.com/shorts/4-FxCzzUVKE) — *direkter MTProto-Speicher ohne Zwischenserver in 60 Sekunden.*

---

## 📥 Downloads

Aktuelle Version: **v0.1.8** · Vorkompilierte native Installationsprogramme für alle 5 Plattformen:

| Betriebssystem | Paketformat | Direkter Download | Architektur / Kompatibilität | Dateigröße |
|:---|:---|:---|:---|---:|
| **Windows** | Setup-Installer (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64-Bit (Windows 10 / 11) | 6.7 MB |
| **Windows** | MSI-Paket (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | Enterprise-Installer (Win 10 / 11) | 8.5 MB |
| **macOS** | Universal Disk Image (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) & Intel x64 | 16.6 MB |
| **Linux** | Universal AppImage (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | Standalone portabel (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | Universal APK (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | Sideload-Paket (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 Vollständige Paketübersicht, Mirror-Links und kryptografische Prüfsummen sind auf [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) oder [**teledrive.space**](https://teledrive.space) abrufbar.  
> 📱 **`teledrive.ipa` unter iOS installieren?** Kostenlose Schritt-für-Schritt-Anleitung (Short): [*„iPhone Won't Open teledrive.ipa? Install It FREE“*](https://youtube.com/shorts/_Kcn0Rzaz5E) (Sideloadly unter Mac/Windows, Vertrauen & Entwicklermodus oder SideStore + WireGuard).

<details>
<summary>🔐 <b>SHA-256 Prüfsummen anzeigen (v0.1.8)</b></summary>

```
3fdf0c45263a848f71aad305ced6af332f666754f66bd09967b495c0212144ee  teledrive-setup.exe
66f8af5b516b79b3e322474c2a4a7662edc5f1562f62eb4c1aff2bbfd80ee64d  teledrive.AppImage
6bf439b1d636dce85fc204b6b6916e0c552d8d51cdd87db73a26f453b8665421  teledrive.apk
7c0654fefa0d64ec69bbcc62038fdd9791f0192e2885814d1d8ac6adda13a9e8  teledrive.deb
a87732c43d85a4902417bc59e044b60b36a0df51b0b61ad8182dbdb389f12a27  teledrive.dmg
3a98a4bd983ff51423224ed8c7216d78cb84b986d5ad812e69fa8667625e12e9  teledrive.ipa
02d7523f2baadc499f4791985166ef87b923cef30ddafa8d84a888db668f8e3d  teledrive.msi
25e1b55e464af66ca223f0b0b1b4b1df201d4ea4170263ce0b4e2d6377cd1618  teledrive.rpm
```

Integrität der Binärdateien im Terminal überprüfen:
```bash
shasum -a 256 <dateiname>
```
</details>

---

## ✨ Features

- **Netzlaufwerk (WebDAV, v0.1.8)**: Optionaler lokaler `127.0.0.1:8747`-WebDAV-Server mit HTTP Basic Auth, OS-Anleitungen (Finder, Explorer, `gio mount`, VLC) und Ein-Klick-Kopierfunktion (#90, #229).
- **Loopback-HTTP-206-Streaming & System-Player (v0.1.8)**: Sofortiges Vorspulen mit gepufferter Fortschrittsleiste und Desktop-Übergabe an VLC/System-Player (#262).
- **Telegram-Posteingangs-Sync (v0.1.8)**: Importiert direkt in Telegram hochgeladene/weitergeleitete Dateien automatisch nach `/From Telegram` (#159, #261), inkl. Sync-/Pagination-Fixes (#239–#241).
- **Sofortige Multi-Datei-Uploads & Natives Drag-Out (v0.1.8)**: Native Lazy-Picker für Desktop, Android (`ACTION_OPEN_DOCUMENT`) und iOS (`PHPickerViewController`), Multi-Verbindungs-MTProto-Pool (bis 4 Sockets), Pause/Fortsetzen/Abbrechen und OS-Drag-Out (#242, #255, #256, #277–#280).
- **Papierkorb-Baumansicht, Performance & Sicherheit (v0.1.8)**: Gelöschte Backup-Dateien im Papierkorb (#253, #254), selbst gehostete Inter-WOFF2-Schriften, 10 weniger GPU-Blurs (#248, #260), 44×44px-Touch-Ziele, Dependabot-Fixes (#250) und stabile iOS-CI (#271–#276).
- **Multi-Account-Wechsel & Kanaltrennung (v0.1.7)**: Melden Sie sich bei mehreren Telegram-Konten an, wechseln Sie nahtlos unter **Einstellungen → Telegram-Konto** und halten Sie IndexedDB-/`localStorage`-Caches je Kanal strikt getrennt, ohne laufende Übertragungen zu unterbrechen.
- **Ordnerverwaltung, Verschieben-Dialog & rekursives Drag-and-Drop (v0.1.7)**: Organisieren Sie Dateien mit dem durchsuchbaren **Verschieben nach**-Ordnerbaum, schnellen **Neuer Ordner**-Aktionen, nativem rekursivem Ordner-Drag-and-Drop, Batch-Wiederholungen und vollständiger Paginierung für große Verzeichnisse.
- **Android-Hintergrundübertragungen & OS-Benachrichtigungen (v0.1.7)**: Führen Sie Uploads, Downloads und Backups im Hintergrund über den Android-Vordergrunddienst (`WakeLock` / `WifiLock`) zuverlässig fort – mit einheitlichen nativen Benachrichtigungen und robusteren Uploads großer Dateien.
- **Hardware-Biometrie & App-Sperre (v0.1.5)**: Schützen Sie Ihr Laufwerk mit Touch ID, Windows Hello und Android-Biometrie, konfigurierbarer 4–6-stelliger dynamischer PIN, Privatsphäre-Sichtschutz im Betriebssystem-App-Umschalter und automatischer Inaktivitätssperre.
- **Live-Update-Prüfung in der App (v0.1.5)**: Automatische Hintergrund- und manuelle Versionsprüfung gegen offizielle Releases mit Update-Benachrichtigungen und direktem Zugriff auf SourceForge-Installationsdateien.
- **Echter unbegrenzter Speicher**: Nutzt Ihren privaten Telegram-Kanal als Cloud-Backend ohne wiederkehrende Gebühren, SHA-256-Duplikaterkennung (`<= 2 GiB` Zero-Upload Nachrichtenklonung) und fortsetzbare Upload-Checkpoints.
- **Überwindung von Einzeldatei-Limits (`> 2/4 GB`)**: Teilt übergroße Dateien automatisch in deterministische Segmente auf und fügt sie beim Herunterladen nahtlos als Stream wieder zusammen.
- **Optionales Zero-Knowledge E2EE (`TDE1`)**: Clientseitige PBKDF2-SHA256 + 512 KiB blockbasierte AES-256-GCM-Verschlüsselung mit direktem Random-Access-Blockzugriff.
- **Universelle integrierte Dateivorschau & Raster-Thumbnails**:
  - Echte Raster-Miniaturansichten für Bilder, im Browser abspielbare Videos und PDFs (Seite 1).
  - Native Vorschau für PDFs (`pdf.js`), Office- und OpenDocument-Dateien (`.docx`, `.odt`, `.rtf`, `.epub`), Tabellenkalkulationen mit mehreren Arbeitsblättern (`.xlsx`, `.ods`, `.csv`, `.tsv`), Präsentationen (`.pptx`, `.odp`), interaktive Archive (`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`), isoliertes HTML, CodeMirror 6 Code-Editor (über 50 Sprachen), UTF-16-Text, HEIC-Bilder und Medienstreaming.
- **Nativ und plattformübergreifend**: Schlanke Anwendung für 5 Plattformen (macOS, Windows, Linux, Android und iOS), entwickelt mit Tauri v2 und Rust.
- **Automatische Verzeichnis-Backups & geräteübergreifende Synchronisierung**: Journalbasierte `v2` lokale Manifeste für absturzsichere inkrementelle Verzeichnis-Backups und schreibgeschützte Multi-Geräte-Delta-Kanal-Synchronisierung.
- **11 lokalisierte Sprachen**: Vollständige Lokalisierung für Deutsch, Englisch, Spanisch, Französisch, Portugiesisch, Russisch, Chinesisch (vereinfacht & traditionell), Hindi, Indonesisch und Japanisch.
- **Pipelined MTProto-Engine**: Direktes 512-KiB-Block-Streaming mit bis zu 3 parallelen MTProto `upload.GetFile` / `SaveBigFilePart`-Workern und adaptiver `FloodWait`-Ratenbegrenzungsbehandlung.

---

## ⚙️ Funktionsweise

```
┌─────────────────────────────────────────────────────────────────┐
│                      React 19 Frontend                          │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    Zustand State    │             │ GramJS Client Engine│   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           Direktes MTProto
        (Bridge-Aufrufe)                      (Sicheres SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│     Tauri Rust Core     │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │    (Privater Kanal)    │
│  │ Stronghold Vault  │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **Direktverbindung**: Authentifiziert sich über den sicheren TLS-Port 443 direkt bei den Telegram-MTProto-Servern.
2. **Pipelined-Medientransfer**: Zerlegt Dateien in 512-KiB-Segmente mit fortsetzbaren Prüfpunkten, optionaler `TDE1`-AEAD-Verschlüsselung und Multi-Segment-Aufteilung für Dateien über 2/4 GiB.
3. **Angehefteter Katalog & Lokaler Cache**: Hält einen gzip-komprimierten Schema v3 JSON-Index im Kanal synchron über eine Single-Writer `IndexQueue`, beim Start initialisiert aus IndexedDB (`teledrive_cache_v1`).

> 📘 **Architektur-Details:** Systemgrenzen, Sequenzdiagramme, Tauri Rust IPC-Befehle, Verschlüsselungsaufbau und Modulreferenzen finden Sie im ausführlichen [**Technischen Architektur- und Entwicklerleitfaden (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md).

---

## 🧪 Beta Testers Wanted!

Wir suchen Beta-Tester, die kommende Versionen, Leistungsverbesserungen und neue Funktionen vorab ausprobieren möchten:

> 🗳️ **Community-Umfrage:**  
> **👉 [Möchten Sie die nächste TeleDrive-Version testen? 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> Stimmen Sie in unserer Community-Umfrage ab, teilen Sie Ihr Feedback und erhalten Sie Vorabzugriff auf Vorabversionen!

---

## 🚀 Erste Schritte

### 🛠️ Schnellstart für Entwickler & Mitwirkende

TeleDrive ist 100 % Open Source und lokal in unter zwei Minuten eingerichtet. Dank vorkonfigurierter Entwickler-Zugangsdaten ist kein eigenes Telegram-Entwicklerkonto nötig.

#### 1. Repository klonen
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. Abhängigkeiten installieren
```bash
npm install
```
> ℹ️ *Der `postinstall`-Hook wendet automatisch GramJS MTProto-Kompatibilitätspatches (`scripts/patch-telegram.cjs`) für Tauri- und Browser-Laufzeiten an.*

#### 3. Entwicklungsserver starten
```bash
# Plattformübergreifende Desktop-App mit Tauri v2 Hot-Reloading starten:
npm run tauri dev

# Oder Web-Client-Vorschau im Browser starten:
npm run dev
```

---

### 📋 Systemvoraussetzungen

Stellen Sie vor der lokalen Ausführung sicher, dass Ihre Entwicklungsumgebung folgende Mindestanforderungen erfüllt:

| Anforderung | Unterstützte Version | Anmerkungen |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (`v22+` LTS empfohlen) | JavaScript/TypeScript-Laufzeitumgebung und Paketwerkzeuge |
| **Rust** | Aktuelle stabile Version (`rustup default stable`) | Erforderlich zur Kompilierung des nativen Tauri-Rust-Kerns |
| **System-Toolchain** | Plattformspezifisch (siehe unten) | C/C++-Compiler und WebView-Laufzeitbibliotheken |

#### Plattformspezifische Build-Abhängigkeiten
- **macOS**:
  ```bash
  xcode-select --install
  ```
- **Linux (Ubuntu / Debian)**:
  ```bash
  sudo apt update && sudo apt install -y build-essential libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
  ```
- **Linux (Fedora / RHEL)**:
  ```bash
  sudo dnf install -y webkit2gtk4.1-devel openssl-devel libappindicator-gtk3-devel librsvg2-devel
  ```
- **Windows**:
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (Option „Desktopentwicklung mit C++“ auswählen).
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) (unter Windows 10/11 vorinstalliert).

---

### 🧪 Tests & Verifizierung

Führen Sie vor dem Einreichen eines Pull Requests die lokalen Validierungsprüfungen durch:

```bash
# Vitest Testsuite ausführen
npm test

# TypeScript-Typen und Vite-Build prüfen
npm run build

# Rust Backend-Kompilierung und Unit-Tests prüfen
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Telegram API-Zugangsdaten (Optional)

TeleDrive enthält bereits eingebaute Zugangsdaten für die lokale Entwicklung. Wenn Sie Ihre eigenen Telegram-API-Daten verwenden möchten:
1. Melden Sie sich unter [**my.telegram.org**](https://my.telegram.org) mit Ihrer Telefonnummer an.
2. Erstellen Sie unter **API development tools** eine Anwendung (z. B. `TeleDrive-Dev`).
3. Kopieren Sie `api_id` und `api_hash`.
4. Tragen Sie diese in TeleDrive unter **Einstellungen → API-Konfiguration** ein oder erstellen Sie eine `.env`-Datei im Hauptverzeichnis:
   ```env
   VITE_TELEGRAM_API_ID=your_api_id
   VITE_TELEGRAM_API_HASH=your_api_hash
   ```

---

### 📦 Fertige Installationsprogramme für Endbenutzer

Wenn Sie TeleDrive als Endbenutzer ohne Kompilierung aus dem Quellcode verwenden möchten, laden Sie die offiziellen Installationsdateien für macOS, Windows, Linux, Android oder iOS direkt aus der [**Download-Tabelle**](#-downloads) oben oder von [**teledrive.space**](https://teledrive.space) herunter.

Hinweise zu Pull-Request-Konventionen, Branch-Benennungen und Architekturrichtlinien finden Sie in unserem [**Leitfaden für Mitwirkende (CONTRIBUTING.md)**](../CONTRIBUTING.md).

---

## ⌨️ Tastaturkürzel

| Tastenkürzel | Aktion |
|:---|:---|
| `/` oder `⌘ F` | Suchleiste fokussieren |
| `⌘ A` | Alle Elemente im Ordner auswählen |
| `⌘ D` | Ausgewählte Elemente herunterladen |
| `F2` | Ausgewähltes Element umbenennen |
| `Backspace` / `Entf` | Ausgewähltes Element in den Papierkorb verschieben |
| `Esc` | Auswahl aufheben / Suchfokus verlassen |
| `?` | Tastatur-Übersicht anzeigen |

---

## 🤝 Mitwirken

Wir freuen uns über Feedback, Fehlerberichte, Ideen und Pull Requests!

- 🧪 **Beta-Testing**: [Möchten Sie die nächste TeleDrive-Version testen? 🧪](https://github.com/senapati484/teledrive/discussions/35) — Stimme in der Community-Umfrage ab!
- 💬 **Diskussionen**: Besuchen Sie unsere [GitHub Discussions](https://github.com/senapati484/teledrive/discussions) für Fragen und Anregungen.
- 🛠️ **Entwicklungsleitfaden**: Lesen Sie [**CONTRIBUTING.md**](../CONTRIBUTING.md) für Umgebungseinrichtung, PR-Richtlinien und Testworkflows.
- 🏗️ **Architekturreferenz**: Lesen Sie [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) für fundierte technische Einblicke in MTProto-Engine, Schema v3-Katalog und Rust-Kern.
- 🐛 **Fehler melden**: Nutzen Sie unsere strukturierten [Issue-Formulare](https://github.com/senapati484/teledrive/issues/new/choose).

---

## 📜 Lizenz

TeleDrive ist freie und quelloffene Software unter der [GNU GPL-3.0 Lizenz](../LICENSE).

*Haftungsausschluss: TeleDrive ist ein unabhängiges Open-Source-Projekt und steht in keiner Verbindung zu Telegram FZ-LLC, wird von diesem weder unterstützt noch gesponsert. Die Speicherung großer Datenmengen unterliegt den Nutzungsbedingungen und API-Fair-Use-Richtlinien von Telegram.*

---

## Star History

<a href="https://www.star-history.com/?repos=senapati484%2Fteledrive&type=date&releases=&legend=bottom-right">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/chart?repos=senapati484/teledrive&type=date&theme=dark&legend=top-left" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/chart?repos=senapati484/teledrive&type=date&legend=top-left" />
   <img alt="Star History Chart" src="https://api.star-history.com/chart?repos=senapati484/teledrive&type=date&legend=top-left" />
 </picture>
</a>

---

<div align="center">

Created with ❤️ by **[Senapati484](https://github.com/senapati484)**

If you like TeleDrive, give it a ⭐ on [GitHub](https://github.com/senapati484/teledrive)!

</div>
