<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**非公開の Telegram チャンネルを活用した、真に無制限のプライベートクラウドストレージ。**  
サーバー費用ゼロ。月額サブスクリプション不要。Telegram への直接 MTProto 暗号化通信。

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![リリース](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![ライセンス: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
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

[**公式サイト**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**ダウンロード**](#-ダウンロード) • [**アーキテクチャ設計書 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**v0.1.8 の新機能 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**ベータテスト投票 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**デモ動画**](#-デモ動画) • [**バグ報告**](https://github.com/senapati484/teledrive/issues/new/choose) • [**機能リクエスト**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 が正式リリースされました！** オプションのローカル **WebDAV ネットワークドライブ** (`127.0.0.1:8747`)、VLC 連携対応の **ループバック HTTP 206 Range ストリーミング**、自動 **Telegram 受信トレイ同期** (`/From Telegram`)、デスクトップ/Android/iOS のネイティブ遅延ピッカーによる **待ち時間ゼロの複数ファイルアップロード**、マルチ接続 MTProto ワーカープール、ネイティブ OS ドラッグアウト、**ゴミ箱ツリー表示**、セルフホスト Inter フォント、44×44px モバイルタッチ領域を提供します。[**v0.1.8 リリースノート**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8)を読むか、以下から検証済みインストーラーをダウンロードしてください。

---

## 🎬 デモ動画

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ YouTube で視聴する：「I Turned Telegram Into Unlimited Cloud Storage」](https://youtu.be/4AiMn7HSlFg)**  
*完全実演動画：直接 MTProto ファイルストリーミング、複数ページ PDF ビューアー、CSV データ解析、CodeMirror 6 コードエディター、フォルダー自動バックアップ。*

<br/>

**トピック別 YouTube ショート:**  
📱 **概要:** [*「Storage Full? Turn Telegram Into Your Cloud Drive」*](https://youtube.com/shorts/4-FxCzzUVKE) · **iOS インストール手順:** [*「iPhone Won't Open teledrive.ipa? Install It FREE」*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 なぜ TeleDrive なのか？

Telegram はプライベートチャンネルで実質無制限のクラウド容量を提供しますが、フォルダー階層や仮想カタログ、デスクトップドライブ風の操作体系が備わっていません。**TeleDrive** はその課題を解決します：

- **中継サーバー完全排除**：すべてのファイル操作と MTProto 通信は、ローカル環境から直接 Telegram データセンター間で行われます。
- **仮想ドライブ設計**：階層フォルダー、高速検索、お気に入り、アーカイブ、ゴミ箱は、チャンネルにピン留めされた gzip 圧縮 Schema v3 カタログで管理され、ローカル IndexedDB にキャッシュされます。
- **クライアントサイド秘匿性＆安全な保管庫**：ログイン認証情報はアトミックな Rust キーバリューストア / Tauri Stronghold スナップショットに保持され、アップロードファイルは任意のゼロ知識 `TDE1` PBKDF2-SHA256 + AES-256-GCM で保護されます。
- **マルチアカウント対応**：セッションとローカル保管庫を完全分離した状態で、複数の電話番号アカウントをワンクリックで切り替え可能です。

> 📱 **概要ショート動画（Short）:** [*「Storage Full? Turn Telegram Into Your Cloud Drive」*](https://youtube.com/shorts/4-FxCzzUVKE) — *中継サーバー不要の直接 MTProto ストレージ。*

---

## 📥 ダウンロード

最新リリース: **v0.1.8** · 全5プラットフォーム対応ビルド済みネイティブインストーラー：

| OS | パッケージ形式 | 直接ダウンロードリンク | アーキテクチャ / 互換性 | ファイルサイズ |
|:---|:---|:---|:---|---:|
| **Windows** | セットアップインストーラー (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64-Bit (Windows 10 / 11) | 6.7 MB |
| **Windows** | MSI パッケージ (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | エンタープライズ版 (Win 10 / 11) | 8.5 MB |
| **macOS** | ユニバーサルディスクイメージ (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) & Intel x64 | 16.6 MB |
| **Linux** | ユニバーサル AppImage (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | スタンドアロンポータブル版 (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | ユニバーサル APK (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | サイドロードパッケージ (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 全パッケージ、ミラーリンク、暗号化チェックサムは [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) または [**teledrive.space**](https://teledrive.space) でご確認いただけます。  
> 📱 **iOS に `teledrive.ipa` をインストールしますか？** 無料のショート動画手順を見る：[*「iPhone Won't Open teledrive.ipa? Install It FREE」*](https://youtube.com/shorts/_Kcn0Rzaz5E)（Mac/Windows の Sideloadly、信頼とデベロッパモード、または SideStore + WireGuard）。

<details>
<summary>🔐 <b>SHA-256 暗号化チェックサムの検証 (v0.1.8)</b></summary>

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

ターミナルでバイナリの整合性を確認：
```bash
shasum -a 256 <ファイル名>
```
</details>

---

## ✨ 主な機能

- **ネットワークドライブ（WebDAV, v0.1.8）**：HTTP Basic 認証、Finder/Explorer/`gio mount`/VLC 手順、ワンクリックコピー対応のローカル `127.0.0.1:8747` WebDAV サーバー（#90, #229）。
- **ループバック HTTP 206 ストリーミング＆システムプレーヤー（v0.1.8）**：バッファ表示バー付きの即時シークと VLC 起動（#262）。
- **Telegram 受信トレイ同期（v0.1.8）**：Telegram から直接送信したファイルを `/From Telegram` へ自動取り込み（#159, #261）、同期・ページネーション修正（#239–#241）。
- **即座に始まる複数ファイルアップロード＆ネイティブドラッグアウト（v0.1.8）**：Desktop・Android（`ACTION_OPEN_DOCUMENT`）・iOS（`PHPickerViewController`）のネイティブ遅延ピッカー、最大 4 ソケットの MTProto プール、一時停止/再開/キャンセル、OS ドラッグアウト（#242, #255, #256, #277–#280）。
- **ゴミ箱ツリー表示・性能・セキュリティ（v0.1.8）**：削除済みバックアップをゴミ箱に表示（#253, #254）、Inter フォント同梱、GPU ブラー 10 箇所削減（#248, #260）、44×44px タッチ領域、Dependabot 対応（#250）、iOS CI 安定化（#271–#276）。
- **マルチアカウント切り替えとチャンネル分離 (v0.1.7)**：複数の Telegram アカウントにサインインし、**設定 → Telegram アカウント**から即座に切り替え可能。進行中の転送を中断せず、チャンネルごとの IndexedDB/`localStorage` キャッシュを完全に分離します。
- **フォルダ管理・移動ピッカー・再帰的ドラッグ＆ドロップ (v0.1.7)**：検索可能な **移動** フォルダツリーダイアログ、**新規フォルダ**ツールバー操作、ネイティブの再帰的フォルダドラッグ＆ドロップ、一括リトライ、大規模フォルダのページネーション修正に対応。
- **Android バックグラウンド転送＆クロスOS通知 (v0.1.7)**：Android フォアグラウンドサービス（`WakeLock` / `WifiLock`）でバックグラウンド中もアップロード・ダウンロード・バックアップを継続し、統一されたネイティブOS通知と大容量ファイルアップロードの安定性を強化。
- **ハードウェア生体認証＆アプリロック (v0.1.5)**：Touch ID、Windows Hello、Android 生体認証による安全なロック解除、4〜6桁のカスタマイズ可能な動的PIN、OSアプリスイッチャー用のプライバシー保護シールド、無操作自動ロックタイマーを搭載。
- **アプリ内リアルタイムアップデート確認 (v0.1.5)**：バックグラウンドおよび手動でのセマンティックバージョン自動確認、アプリ内アップデート通知、SourceForge からの直接インストーラーダウンロードに対応。
- **真の無制限クラウド**：非公開 Telegram チャンネルをバックエンドストレージとして活用し、月額費用は永年ゼロ。SHA-256 重複検出（`<= 2 GiB` ゼロアップロード即時複製）と再開可能なアップロードチェックポイント。
- **単一ファイル制限の回避 (`> 2/4 GB`)**：巨大ファイルを決定論的順序で自動分割し、ダウンロード時にストリーミングで結合再生。
- **任意のゼロ知識 E2EE (`TDE1`)**：クライアント側 PBKDF2-SHA256 + 512 KiB 分割 AES-256-GCM によるランダムアクセス対応ブロック暗号化。
- **ユニバーサル内蔵プレビュー＆グリッドサムネイル**：
  - 画像、ブラウザ再生可能な動画、PDF（1ページ目）のグリッドサムネイル。
  - PDF (`pdf.js`)、Office および OpenDocument ファイル（`.docx`, `.odt`, `.rtf`, `.epub`）、複数シート表計算（`.xlsx`, `.ods`, `.csv`, `.tsv`）、プレゼンテーション（`.pptx`, `.odp`）、対話型アーカイブ（`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`）、分離 HTML、CodeMirror 6 コードエディター（50以上の言語対応）、UTF-16 テキスト、HEIC 画像、各種メディアストリーミング。
- **超軽量ネイティブクロスプラットフォーム**：Tauri v2 + Rust を採用し、メモリ消費量は通常 250MB 未満と極めて軽量。
- **自動フォルダーバックアップ＆マルチデバイス同期**：耐障害性に優れたジャーナル式 `v2` ローカルマニフェストと、複数端末間での差分同期ポーリング。
- **11言語のネイティブ多言語対応**：日本語、英語、スペイン語、ドイツ語、フランス語、ポルトガル語、ロシア語、中国語（簡体字・繁体字）、ヒンディー語、インドネシア語を完全サポート。
- **パイプライン化 MTProto エンジン**：最大 3 並列の MTProto `upload.GetFile` / `SaveBigFilePart` ワーカーと適応型 `FloodWait` レートリミット制御。

---

## ⚙️ システム構成と仕組み

```
┌─────────────────────────────────────────────────────────────────┐
│                       React 19 フロントエンド                    │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    Zustand State    │             │ GramJS クライアント │   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           直接 MTProto
       (Bridge 呼び出し)                      (セキュア SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│     Tauri Rust Core     │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │    （非公開チャンネル） │
│  │ Stronghold 保管庫 │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **直接接続**：TLS ポート 443 経由で Telegram の MTProto サーバーへ直接安全に認証接続します。
2. **パイプライン転送**：ファイルを 512 KiB ごとのチャンクに分割し、チェックポイント、任意 `TDE1` AEAD 暗号化、2/4 GiB 超過ファイルのマルチセグメント処理を行います。
3. **ピン留めカタログ索引＆ローカルキャッシュ**：単一ライター `IndexQueue` によりチャンネルへ gzip 圧縮 Schema v3 JSON カタログを常時同期し、IndexedDB (`teledrive_cache_v1`) から高速復元します。

> 📘 **詳細な技術仕様：** システム境界、シーケンス図、Tauri Rust IPC コマンド、暗号化仕様などは、[**技術アーキテクチャ設計書 (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md) をご覧ください。

---

## 🧪 Beta Testers Wanted!

私たちは、今後の新機能、パフォーマンス向上、先行機能のテストにご協力いただけるベータテスターを募集しています：

> 🗳️ **コミュニティ投票：**  
> **👉 [次期 TeleDrive のベータテストに参加しませんか？ 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> 投票に参加し、フィードバックを共有して先行リリースビルドをお試しください！

---

## 🚀 はじめに

### 🛠️ 開発者・コントリビューター向けクイックスタート

TeleDrive は完全オープンソースであり、開発用ダミー認証情報が内蔵されているため、Telegram 開発者ポータルでアプリを作成することなく 2 分以内に開発を開始できます。

#### 1. リポジトリをクローン
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. 依存関係のインストール
```bash
npm install
```
> ℹ️ *`postinstall` フックにより、Tauri およびブラウザ環境に必要な GramJS MTProto 互換パッチ (`scripts/patch-telegram.cjs`) が自動適用されます。*

#### 3. 開発サーバーの起動
```bash
# Tauri v2 のホットリロード付きクロスプラットフォームデスクトップアプリを起動：
npm run tauri dev

# またはブラウザで Web クライアントプレビューを起動：
npm run dev
```

---

### 📋 開発要件

ローカルでビルド・実行する前に、環境が以下の要件を満たしていることをご確認ください：

| 要件 | 対応バージョン | 備考 |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (`v22+` LTS 推奨) | JavaScript/TypeScript 実行環境およびパッケージマネージャー |
| **Rust** | 最新安定版 (`rustup default stable`) | Tauri ネイティブ Rust コアのコンパイルに必須 |
| **システムツール** | 各 OS 固有（下記参照） | C/C++ コンパイラーおよび WebView ランタイムライブラリ |

#### プラットフォーム別ビルド依存関係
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
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)（「C++ によるデスクトップ開発」を選択）。
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/)（Windows 10/11 に標準搭載）。

---

### 🧪 テストと検証

プルリクエストを作成する前に、ローカル検証を実行してください：

```bash
# Vitest テストスイートの実行
npm test

# TypeScript 型定義および Vite バンドルの検証
npm run build

# Rust バックエンドのコンパイルチェックとユニットテスト
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Telegram API 認証情報（任意）

TeleDrive にはローカル開発用の認証情報があらかじめ含まれています。ご自身の Telegram アプリケーション ID を使用したい場合：
1. [**my.telegram.org**](https://my.telegram.org) に電話番号でログインします。
2. **API development tools** に移動し、新規アプリを作成します（例: `TeleDrive-Dev`）。
3. `api_id` と `api_hash` をコピーします。
4. アプリ内の **設定 → API 設定** に入力するか、プロジェクト直下に `.env` ファイルを作成します：
   ```env
   VITE_TELEGRAM_API_ID=your_api_id
   VITE_TELEGRAM_API_HASH=your_api_hash
   ```

---

### 📦 エンドユーザー向けビルド済みインストーラー

ソースコードからビルドせずに TeleDrive を利用したいエンドユーザーの方は、上記の [**ダウンロード表**](#-ダウンロード) または [**teledrive.space**](https://teledrive.space) から最新版を直接ダウンロードしてください。

プルリクエスト規約、ブランチ運用、アーキテクチャ方針については、[**コントリビューションガイド (CONTRIBUTING.md)**](../CONTRIBUTING.md) をご確認ください。

---

## ⌨️ キーボードショートカット

| ショートカット | 動作 |
|:---|:---|
| `/` または `⌘ F` | 検索バーにフォーカス |
| `⌘ A` | フォルダー内の全項目を選択 |
| `⌘ D` | 選択項目をダウンロード |
| `F2` | 選択項目の名前を変更 |
| `Backspace` / `Del` | 選択項目をゴミ箱へ移動 |
| `Esc` | 選択解除 / 検索フォーカス解除 |
| `?` | キーボードショートカット一覧を表示 |

---

## 🤝 コントリビューション

バグ報告、機能提案、プルリクエストをいつでも歓迎しています！

- 🧪 **ベータテスト**：[次期バージョンのテストに参加しませんか？ 🧪](https://github.com/senapati484/teledrive/discussions/35) — コミュニティ投票にご参加ください！
- 💬 **ディスカッション**：質問やアイデアは [GitHub Discussions](https://github.com/senapati484/teledrive/discussions) で共有してください。
- 🛠️ **開発ガイド**：環境構築や PR ガイドラインは [**CONTRIBUTING.md**](../CONTRIBUTING.md) を参照してください。
- 🏗️ **アーキテクチャ詳細**：MTProto エンジンや Rust コアの内部構造は [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) をご覧ください。
- 🐛 **不具合の報告**：[Issue フォーム](https://github.com/senapati484/teledrive/issues/new/choose) をご利用ください。

---

## 📜 ライセンス

TeleDrive は [GNU GPL-3.0 ライセンス](../LICENSE) のもとで公開されているオープンソースソフトウェアです。

*免責事項：TeleDrive は独立したオープンソースプロジェクトであり、Telegram FZ-LLC との提携、スポンサー、公認関係にはありません。大量のファイル保管は Telegram の利用規約および API フェアユースポリシーに従う必要があります。*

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
