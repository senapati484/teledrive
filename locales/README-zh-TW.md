<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**基於 Telegram 私有頻道的無限個人雲端儲存。**  
零伺服器成本。零訂閱費用。直連 Telegram 的原生 MTProto 加密通訊。

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![最新版本](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![開源授權: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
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

[**官方網站**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**安裝包下載**](#-下載) • [**架構設計文件 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**v0.1.8 更新日誌 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**Beta 測試投票 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**影片示範**](#-影片示範與講解) • [**回報問題**](https://github.com/senapati484/teledrive/issues/new/choose) • [**建議新功能**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 正式發布！** 帶來可選的本地 **WebDAV 網路磁碟機**（`127.0.0.1:8747`）、支援 VLC 播放的 **本地迴環 HTTP 206 Range 串流**、自動 **Telegram 收件匣同步**（`/From Telegram`）、桌面端/Android/iOS 原生延遲選擇器驅動的 **零卡頓多檔案即時上傳**、多連線 MTProto 上傳工作池、桌面端原生拖出、**垃圾桶樹狀檢視**、自託管 Inter 字型與 44×44px 行動端觸控最佳化。檢視完整 [**v0.1.8 發布說明**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) 或於下方下載經驗證的原生安裝檔。

---

## 🎬 影片示範與講解

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ 在 YouTube 上觀看：「I Turned Telegram Into Unlimited Cloud Storage」](https://youtu.be/4AiMn7HSlFg)**  
*完整實機展示：直連 MTProto 檔案串流傳輸、多頁 PDF 預覽、CSV 試算表資料分析、內建 CodeMirror 6 程式碼編輯器以及資料夾自動備份。*

<br/>

**依主題瀏覽 YouTube 短片（Shorts）：**  
📱 **概覽：** [*「Storage Full? Turn Telegram Into Your Cloud Drive」*](https://youtube.com/shorts/4-FxCzzUVKE) · **iOS 安裝教學：** [*「iPhone Won't Open teledrive.ipa? Install It FREE」*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 為什麼選擇 TeleDrive？

Telegram 在私有頻道中提供了近乎無限的雲端儲存容量，但缺乏資料夾階層、虛擬目錄索引以及傳統桌面雲端硬碟的操作體驗。**TeleDrive** 完美填補了這一空白：

- **無中繼代理伺服器**：所有檔案上傳下載及 MTProto 協定通訊均由本地裝置直連 Telegram 官方資料中心。
- **虛擬雲端硬碟工作流程**：多階層資料夾、即時搜尋、星號標記、封存與垃圾桶均由置頂於頻道內的 gzip 壓縮 Schema v3 目錄索引統一管理，並由本地 IndexedDB 進行高速快取。
- **用戶端隱私與加密保險箱**：本地登入憑證儲存在原子的 Rust 鍵值保險箱 / Tauri Stronghold 快照中，上傳檔案支援可選的零知識 `TDE1` PBKDF2-SHA256 + AES-256-GCM 端對端加密。
- **多帳號無縫切換**：支援在多個電話號碼之間快速切換，工作階段與本地加密儲存完全隔離。

> 📱 **速覽短片（Short）：** [*「Storage Full? Turn Telegram Into Your Cloud Drive」*](https://youtube.com/shorts/4-FxCzzUVKE) — *直連 MTProto 雲端硬碟，無中繼代理伺服器。*

---

## 📥 下載

目前最新版本：**v0.1.8** · 支援 5 大平台的預先編譯原生安裝包：

| 作業系統 | 安裝包格式 | 直接下載連結 | 架構 / 相容性 | 大小 |
|:---|:---|:---|:---|---:|
| **Windows** | 安裝程式 (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64位元 (Windows 10 / 11) | 6.7 MB |
| **Windows** | MSI 安裝包 (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | 企業級安裝包 (Win 10 / 11) | 8.5 MB |
| **macOS** | 通用映像檔 (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) 與 Intel x64 | 16.6 MB |
| **Linux** | 通用 AppImage (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | 獨立可攜版 (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | 通用 APK (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | 側載安裝包 (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 所有套件、映像檔下載位址及加密校驗碼均可在 [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) 或 [**teledrive.space**](https://teledrive.space) 取得。  
> 📱 **在 iOS 上安裝 `teledrive.ipa`？** 觀看免費分步短片教學：[*「iPhone Won't Open teledrive.ipa? Install It FREE」*](https://youtube.com/shorts/_Kcn0Rzaz5E)（Mac/Windows 使用 Sideloadly、信任憑證與開發者模式，或 SideStore + WireGuard）。

<details>
<summary>🔐 <b>驗證 SHA-256 加密雜湊校驗碼 (v0.1.8)</b></summary>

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

在終端機中驗證安裝包完整性：
```bash
shasum -a 256 <檔案名稱>
```
</details>

---

## ✨ 核心特性

- **網路磁碟機（WebDAV, v0.1.8）**：可選本地 `127.0.0.1:8747` WebDAV 服務，支援 HTTP Basic Auth、Finder/Explorer/`gio mount`/VLC 掛載指南與一鍵複製（#90, #229）。
- **迴環 HTTP 206 串流與系統播放器（v0.1.8）**：附緩衝進度條的即時影音拖曳與 VLC 開啟支援（#262）。
- **Telegram 收件匣同步（v0.1.8）**：自動將 Telegram 中直接上傳/轉寄的檔案匯入 `/From Telegram`（#159, #261），並修復同步與分頁（#239–#241）。
- **零卡頓多檔案上傳與原生拖出（v0.1.8）**：Desktop、Android（`ACTION_OPEN_DOCUMENT`）與 iOS（`PHPickerViewController`）原生延遲選擇器，最高 4 連線 MTProto 池，暫停/繼續/取消與原生拖出（#242, #255, #256, #277–#280）。
- **垃圾桶樹狀檢視、效能與安全（v0.1.8）**：已刪備份顯示於垃圾桶（#253, #254），自託管 Inter 字型、減少 10 個 GPU 模糊層（#248, #260），44×44px 觸控目標、Dependabot 修復（#250）與穩定 iOS CI（#271–#276）。
- **多帳號切換與頻道快取隔離 (v0.1.7)**：登入多個 Telegram 帳號，在 **設定 → Telegram 帳號** 中一鍵切換，並依儲存頻道隔離 IndexedDB/`localStorage` 快取，且不中斷進行中的傳輸。
- **資料夾管理、移動選擇器與遞迴拖放 (v0.1.7)**：透過可搜尋的 **移動至** 目錄樹對話框、快捷 **新增資料夾** 按鈕、原生遞迴資料夾拖放、批次重試以及大目錄完整分頁輕鬆整理檔案。
- **Android 背景傳輸與跨系統通知 (v0.1.7)**：透過 Android 前景服務（`WakeLock` / `WifiLock`）在背景或鎖定螢幕時保持上傳、下載與備份持續進行，並提供統一原生系統通知與大檔案上傳穩定性強化。
- **硬體生物辨識與應用程式鎖 (v0.1.5)**：透過 Touch ID、Windows Hello 和 Android 生物辨識保護雲端硬碟，支援 4–6 位動態安全 PIN 碼、系統多工切換防窺隱私遮罩以及逾時自動鎖定計時器。
- **應用程式內線上更新檢查 (v0.1.5)**：基於官方發布的自動背景與即時語意版本檢查，具備應用程式內更新彈窗提醒與直達 SourceForge 安裝包下載能力。
- **真·無限制雲端儲存**：以私密 Telegram 頻道作為永久後端，無任何持續訂閱費用；具備 SHA-256 重複檔案秒傳識別（`<= 2 GiB` 零上傳秒級訊息複製）與斷點續傳檢查點機制。
- **突破單一檔案大小上限 (`> 2/4 GB`)**：自動將超大檔案分割為確定性順序分段，在下載時無縫串流拼接還原。
- **可選端到端零知識加密 (`TDE1`)**：基於用戶端 PBKDF2-SHA256 + 512 KiB 分塊 AES-256-GCM 高效能加密，支援隨機存取區塊 Seek。
- **萬能內建預覽器與網格縮圖**：
  - 圖片、瀏覽器可播放影片、PDF 檔案（首頁）的原生網格縮圖渲染。
  - 原生支援 PDF 預覽 (`pdf.js`)、微軟 Office 與 OpenDocument 文件 (`.docx`, `.odt`, `.rtf`, `.epub`)、多工作表試算表 (`.xlsx`, `.ods`, `.csv`, `.tsv`)、簡報投影片 (`.pptx`, `.odp`)、互動式壓縮檔 (`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`)、沙箱隔離 HTML、CodeMirror 6 程式碼編輯（支援 50+ 種語言）、UTF-16 文字、HEIC 相片以及全格式媒體串流播放。
- **極簡原生跨平台**：基於 Tauri v2 與 Rust 構建，輕量高效，記憶體佔用極低（通常低於 250 MB）。
- **自動化資料夾備份與跨裝置同步**：帶有本機交易記錄的 `v2` 增量備份引擎與多端即時 Delta 差異輪詢機制。
- **原生支援 11 種國際化語言**：繁體中文、簡體中文、英語、西班牙語、德語、法語、葡萄牙語、俄語、印地語、印尼語與日語。
- **管線化 MTProto 引擎**：512 KiB 分塊直傳，支援多達 3 個並行 MTProto `upload.GetFile` / `SaveBigFilePart` 傳輸工作執行緒與自適應 `FloodWait` 限速流控。

---

## ⚙️ 架構原理

```
┌─────────────────────────────────────────────────────────────────┐
│                       React 19 前端展示層                       │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    Zustand 全域狀態 │             │ GramJS 用戶端核心   │   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           直連 MTProto
         (內部橋接呼叫)                        (安全 SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│     Tauri Rust 核心     │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │      (私有專屬頻道)     │
│  │ Stronghold 保險箱 │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **直接通訊連線**：透過安全的 TLS 443 埠直連 Telegram 官方 MTProto 節點並完成鑑權。
2. **管線化分塊傳輸**：大檔案自動切分成 512 KiB 區塊並行傳輸，帶斷點續傳檢查點，超 2/4 GiB 檔案自動多段分片。
3. **置頂目錄索引與本機快取**：透過單一寫入佇列 `IndexQueue` 維護置頂於頻道的 gzip 壓縮 Schema v3 目錄樹，並在啟動時從本機 IndexedDB (`teledrive_cache_v1`) 秒級復原。

> 📘 **深度技術指南：** 查閱系統邊界、循序圖、Tauri Rust IPC 命令、加密格式與底層模組拆解，請參閱 [**技術架構設計與工程指南 (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md)。

---

## 🧪 Beta Testers Wanted!

我們正在招募測試人員參與新功能體驗、效能最佳化與搶先測試：

> 🗳️ **社群投票：**  
> **👉 [想提前測試下一代版本的 TeleDrive 嗎？ 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> 歡迎在社群討論區投票，提交您的使用回饋並取得預先發布預覽版！

---

## 🚀 快速上手

### 🛠️ 開發者與貢獻者極速起步

TeleDrive 100% 原始碼開源，且內建開發環境免設定憑證，無需單獨前往 Telegram 註冊開發者 App，2 分鐘內即可在本機啟動運行。

#### 1. 複製程式碼倉庫
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. 安裝專案依賴套件
```bash
npm install
```
> ℹ️ *`postinstall` 鉤子會自動對 GramJS 注入 Tauri 和瀏覽器環境相容修補程式 (`scripts/patch-telegram.cjs`)。*

#### 3. 啟動開發伺服器
```bash
# 啟動跨平台桌面應用程式（支援 Tauri v2 熱重載）：
npm run tauri dev

# 或在瀏覽器中預覽 Web 用戶端：
npm run dev
```

---

### 📋 環境需求

在本機建置或運行之前，請確認您的系統滿足以下最低設定要求：

| 設定項目 | 最低版本要求 | 說明 |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (建議 `v22+` LTS) | JavaScript/TypeScript 執行階段及套件管理工具 |
| **Rust** | 最新穩定版 (`rustup default stable`) | 編譯 Tauri 本地 Rust 核心必需 |
| **系統編譯工具鏈** | 依據作業系統而定 (見下方) | C/C++ 編譯器及 WebView 底層支援庫 |

#### 各平台編譯相依套件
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
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)（勾選「使用 C++ 的桌面開發」）。
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/)（Windows 10/11 通常已內建）。

---

### 🧪 本地測試與驗證

在提交 Pull Request 前，請先執行本地品質檢查：

```bash
# 執行 Vitest 單元測試套件
npm test

# 檢查 TypeScript 型別並測試 Vite 建置打包
npm run build

# 檢查 Rust 後端程式碼並執行 Rust 測試
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Telegram API 憑證設定（選用）

TeleDrive 已內建本地開發憑據。如需使用您個人的 Telegram 應用程式：
1. 使用手機號碼登入 [**my.telegram.org**](https://my.telegram.org)。
2. 進入 **API development tools** 建立應用程式（例如 `TeleDrive-Dev`）。
3. 複製產生的 `api_id` 與 `api_hash`。
4. 在軟體內的 **設定 → API 設定** 中填入，或在專案根目錄新增 `.env` 檔案：
   ```env
   VITE_TELEGRAM_API_ID=your_api_id
   VITE_TELEGRAM_API_HASH=your_api_hash
   ```

---

### 📦 最終使用者預先編譯安裝包

如果您不需要從原始碼編譯，可直接透過上方 [**下載列表**](#-下載) 或前往 [**teledrive.space**](https://teledrive.space) 下載適用於 macOS、Windows、Linux、Android 和 iOS 的官方最新安裝包。

Pull Request 規範、分支管理及架構約束請閱讀我們的 [**貢獻指南 (CONTRIBUTING.md)**](../CONTRIBUTING.md)。

---

## ⌨️ 常用快捷鍵

| 快捷鍵 | 功能操作 |
|:---|:---|
| `/` 或 `⌘ F` | 聚焦頂部搜尋框 |
| `⌘ A` | 全選目前目錄下所有檔案/資料夾 |
| `⌘ D` | 批次下載所選項目 |
| `F2` | 重新命名所選檔案/資料夾 |
| `Backspace` / `Del` | 將所選檔案/資料夾移動至垃圾桶 |
| `Esc` | 取消選取 / 退出搜尋焦點 |
| `?` | 開啟快捷鍵說明面板 |

---

## 🤝 參與貢獻

誠摯歡迎提交 Issue、功能建議、使用者回饋與 Pull Request！

- 🧪 **Beta 測試**: [想參與下一版本測試嗎？ 🧪](https://github.com/senapati484/teledrive/discussions/35) — 歡迎前往社群討論區投票！
- 💬 **社群討論**: 加入 [GitHub Discussions](https://github.com/senapati484/teledrive/discussions) 交流想法。
- 🛠️ **開發規範**: 閱讀 [**CONTRIBUTING.md**](../CONTRIBUTING.md) 了解開發準則與分支規範。
- 🏗️ **架構深度**: 閱讀 [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) 深入了解 MTProto 通訊協定與底層 Rust 核心實作。
- 🐛 **回報問題**: 請使用標準 [問題回報表單](https://github.com/senapati484/teledrive/issues/new/choose)。

---

## 📜 開源協議

TeleDrive 屬於開源軟體，在 [GNU GPL-3.0 授權](../LICENSE) 下公開發布。

*免責聲明：TeleDrive 是一項獨立的開源軟體專案，與 Telegram FZ-LLC 官方沒有任何附屬、贊助或背書關係。超大容量檔案儲存須嚴格遵守 Telegram 的服務條款及 API 合理使用政策。*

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
