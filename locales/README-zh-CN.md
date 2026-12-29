<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**基于 Telegram 私有频道的无限个人云存储。**  
零服务器成本。零订阅费用。直连 Telegram 的原生 MTProto 加密通信。

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![最新版本](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![开源协议: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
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

[**官方网站**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**安装包下载**](#-下载) • [**架构设计文档 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**v0.1.8 更新日志 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**Beta 测试投票 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**视频演示**](#-视频演示与讲解) • [**提交问题**](https://github.com/senapati484/teledrive/issues/new/choose) • [**建议新功能**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 正式发布！** 带来可选的本地 **WebDAV 网络驱动器**（`127.0.0.1:8747`）、支持 VLC 播放的 **本地回环 HTTP 206 Range 流媒体**、自动 **Telegram 收件箱同步**（`/From Telegram`）、桌面端/Android/iOS 原生懒加载选择器驱动的 **零卡顿多文件即时上传**、多连接 MTProto 上传工作池、桌面端原生拖出、**回收站树状视图**、自托管 Inter 字体与 44×44px 移动端触控优化。查看完整 [**v0.1.8 发布说明**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) 或在下方下载经校验的原生安装包。

---

## 🎬 视频演示与讲解

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ 在 YouTube 上观看：“I Turned Telegram Into Unlimited Cloud Storage”](https://youtu.be/4AiMn7HSlFg)**  
*完整实机演示：直连 MTProto 文件流传输、多页 PDF 预览、CSV 表格数据分析、内置 CodeMirror 6 代码编辑器以及文件夹自动备份。*

<br/>

**按主题浏览 YouTube 短视频（Shorts）：**  
📱 **概览：** [*“Storage Full? Turn Telegram Into Your Cloud Drive”*](https://youtube.com/shorts/4-FxCzzUVKE) · **iOS 安装教程：** [*“iPhone Won't Open teledrive.ipa? Install It FREE”*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 为什么选择 TeleDrive？

Telegram 在私有频道中提供了近乎无限的云端存储容量，但缺乏文件夹层级、虚拟目录索引以及传统桌面云盘的操作体验。**TeleDrive** 完美填补了这一空白：

- **无中间中继服务器**：所有文件上传下载及 MTProto 网络协议通信均由本地设备直连 Telegram 官方数据中心。
- **虚拟云盘工作流**：多层级文件夹、即时搜索、加星标、归档与回收站均由置顶在频道内的 gzip 压缩 Schema v3 目录索引统一管理，并由本地 IndexedDB 进行高速缓存。
- **客户端隐私与加密保险箱**：本地登录凭证保存在原子的 Rust 键值保险箱 / Tauri Stronghold 快照中，上传文件支持可选的零知识 `TDE1` PBKDF2-SHA256 + AES-256-GCM 端到端加密。
- **多账号无缝切换**：支持在多个手机号之间一键切换，会话与本地加密存储完全独立隔离。

> 📱 **速览短视频（Short）：** [*“Storage Full? Turn Telegram Into Your Cloud Drive”*](https://youtube.com/shorts/4-FxCzzUVKE) — *直连 MTProto 云盘，无中间中继服务器。*

---

## 📥 下载

当前最新版本：**v0.1.8** · 支持 5 大平台的预编译原生安装包：

| 操作系统 | 安装包格式 | 直接下载链接 | 架构 / 兼容性 | 大小 |
|:---|:---|:---|:---|---:|
| **Windows** | 安装程序 (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64位 (Windows 10 / 11) | 6.7 MB |
| **Windows** | MSI 安装包 (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | 企业级安装包 (Win 10 / 11) | 8.5 MB |
| **macOS** | 通用镜像 (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) 与 Intel x64 | 16.6 MB |
| **Linux** | 通用 AppImage (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | 独立便携版 (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | 通用 APK (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | 侧载安装包 (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 所有软件包、镜像下载地址及加密校验码均可在 [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) 或 [**teledrive.space**](https://teledrive.space) 获取。  
> 📱 **在 iOS 上安装 `teledrive.ipa`？** 观看免费分步短视频教程：[*“iPhone Won't Open teledrive.ipa? Install It FREE”*](https://youtube.com/shorts/_Kcn0Rzaz5E)（Mac/Windows 使用 Sideloadly、信任证书与开发者模式，或 SideStore + WireGuard）。

<details>
<summary>🔐 <b>校验 SHA-256 加密散列校验码 (v0.1.8)</b></summary>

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

在终端中验证安装包完整性：
```bash
shasum -a 256 <文件名>
```
</details>

---

## ✨ 核心特性

- **网络驱动器（WebDAV, v0.1.8）**：可选本地 `127.0.0.1:8747` WebDAV 服务，支持 HTTP Basic Auth、Finder/Explorer/`gio mount`/VLC 挂载指南与一键复制（#90, #229）。
- **回环 HTTP 206 流媒体与系统播放器（v0.1.8）**：带缓冲进度条的即时音视频拖动与 VLC 打开支持（#262）。
- **Telegram 收件箱同步（v0.1.8）**：自动将 Telegram 中直接上传/转发的文件导入 `/From Telegram`（#159, #261），并修复同步与分页（#239–#241）。
- **零卡顿多文件上传与原生拖出（v0.1.8）**：Desktop、Android（`ACTION_OPEN_DOCUMENT`）和 iOS（`PHPickerViewController`）原生懒加载选择器，最高 4 连接 MTProto 池，暂停/继续/取消与原生拖出（#242, #255, #256, #277–#280）。
- **回收站树状视图、性能与安全（v0.1.8）**：已删备份显示在回收站（#253, #254），自托管 Inter 字体、减少 10 个 GPU 模糊层（#248, #260），44×44px 触控目标、Dependabot 修复（#250）与稳定的 iOS CI（#271–#276）。
- **多账号切换与频道缓存隔离 (v0.1.7)**：登录多个 Telegram 账号，在 **设置 → Telegram 账号** 中一键切换，并按存储频道隔离 IndexedDB/`localStorage` 缓存，且不中断正在进行的传输。
- **文件夹管理、移动选择器与递归拖放 (v0.1.7)**：通过可搜索的 **移动到** 目录树对话框、快捷 **新建文件夹** 按钮、原生递归文件夹拖放、批量重试以及大目录完整分页轻松整理文件。
- **Android 后台传输与跨系统通知 (v0.1.7)**：借助 Android 前台服务（`WakeLock` / `WifiLock`）在后台或锁屏时保持上传、下载和备份持续运行，并提供统一原生系统通知与大文件上传稳定性强化。
- **硬件生物识别与应用锁 (v0.1.5)**：通过 Touch ID、Windows Hello 和 Android 生物识别保护网盘，支持 4–6 位动态安全 PIN 码、系统多任务切换防窥隐私遮罩以及超时自动锁屏计时器。
- **应用内在线更新检查 (v0.1.5)**：基于官方发布的自动后台与即时语义版本检查，具备应用内更新弹窗提醒与直达 SourceForge 安装包下载能力。
- **真·无限制云存储**：以私人 Telegram 频道作为永久后端，无任何持续订阅费用；具备 SHA-256 重复文件秒传识别（`<= 2 GiB` 零上传秒级消息克隆）与断点续传检查点机制。
- **突破单文件体积上限 (`> 2/4 GB`)**：自动将超大文件切分为确定性顺序分段，在下载时无缝流式拼接还原。
- **可选端到端零知识加密 (`TDE1`)**：基于客户端 PBKDF2-SHA256 + 512 KiB 分块 AES-256-GCM 高性能加密，支持随机访问分块 Seek。
- **万能内置预览器与网格缩略图**：
  - 图片、浏览器可播放视频、PDF 文件（首页）的原生网格缩略图渲染。
  - 原生支持 PDF 预览 (`pdf.js`)、微软 Office 与 OpenDocument 文档 (`.docx`, `.odt`, `.rtf`, `.epub`)、多工作表表格 (`.xlsx`, `.ods`, `.csv`, `.tsv`)、演示幻灯片 (`.pptx`, `.odp`)、交互式压缩包 (`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`)、沙箱隔离 HTML、CodeMirror 6 代码编辑（支持 50+ 种语言）、UTF-16 文本、HEIC 图片以及全格式媒体流播放。
- **极简原生跨平台**：基于 Tauri v2 与 Rust 构建，轻量高效，内存占用极低（通常低于 250 MB）。
- **自动化文件夹备份与跨设备同步**：带有本地事务日志的 `v2` 增量备份引擎与多端实时 Delta 差异拉取轮询机制。
- **原生支持 11 种国际化语言**：简体中文、繁体中文、英语、西班牙语、德语、法语、葡萄牙语、俄语、印地语、印度尼西亚语与日语。
- **流水线化 MTProto 引擎**：512 KiB 分块直传，支持多达 3 个并发 MTProto `upload.GetFile` / `SaveBigFilePart` 传输工作线程与自适应 `FloodWait` 限速流控。

---

## ⚙️ 架构原理

```
┌─────────────────────────────────────────────────────────────────┐
│                       React 19 前端展示层                       │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    Zustand 全局状态 │             │ GramJS 客户端核心   │   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           直连 MTProto
         (内部桥接调用)                        (安全 SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│     Tauri Rust 核心     │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │      (私有专属频道)     │
│  │ Stronghold 保险箱 │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **直接通讯连接**：通过安全的 TLS 443 端口直连 Telegram 官方 MTProto 节点并完成鉴权。
2. **流水线分块传输**：大文件自动切分成 512 KiB 块并发传输，带断点续传检查点，超 2/4 GiB 文件自动多段分片。
3. **置顶目录索引与本地缓存**：通过单写入队列 `IndexQueue` 维护置顶于频道的 gzip 压缩 Schema v3 目录树，并在启动时从本地 IndexedDB (`teledrive_cache_v1`) 秒级恢复。

> 📘 **深度技术指南：** 查阅系统边界、时序图、Tauri Rust IPC 命令、加密格式与底层模块拆解，请参阅 [**技术架构设计与工程指南 (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md)。

---

## 🧪 Beta Testers Wanted!

我们正在招募测试人员参与新功能体验、性能优化与尝鲜测试：

> 🗳️ **社区投票：**  
> **👉 [想提前测试下一代版本的 TeleDrive 吗？ 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> 欢迎在社区讨论区投票，提交您的使用反馈并获取预发布预览版！

---

## 🚀 快速上手

### 🛠️ 开发者与贡献者极速起步

TeleDrive 100% 源代码开源，且内置开发环境免配置凭据，无需单独去 Telegram 注册开发者 App，2 分钟内即可在本地启动运行。

#### 1. 克隆代码仓库
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. 安装项目依赖
```bash
npm install
```
> ℹ️ *`postinstall` 钩子会自动对 GramJS 注入 Tauri 和浏览器环境兼容补丁 (`scripts/patch-telegram.cjs`)。*

#### 3. 启动开发服务器
```bash
# 启动跨平台桌面应用（支持 Tauri v2 热重载）：
npm run tauri dev

# 或在浏览器中预览 Web 客户端：
npm run dev
```

---

### 📋 环境要求

在本地构建或运行之前，请确认您的系统满足以下最低配置要求：

| 配置项 | 最低版本要求 | 说明 |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (推荐 `v22+` LTS) | JavaScript/TypeScript 运行时及包管理器 |
| **Rust** | 最新稳定版 (`rustup default stable`) | 编译 Tauri 本地 Rust 核心必需 |
| **系统编译工具链** | 依据操作系统而定 (见下方) | C/C++ 编译器及 WebView 底层支持库 |

#### 各平台编译依赖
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
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/)（勾选“使用 C++ 的桌面开发”）。
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/)（Windows 10/11 通常已自带）。

---

### 🧪 本地测试与校验

在提交 Pull Request 前，请先运行本地质量检查：

```bash
# 执行 Vitest 单元测试套件
npm test

# 检查 TypeScript 类型并测试 Vite 构建打包
npm run build

# 检查 Rust 后端代码并执行 Rust 测试
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Telegram API 凭据配置（可选）

TeleDrive 已内置本地开发凭据。如需接入您个人的 Telegram 应用：
1. 使用手机号登录 [**my.telegram.org**](https://my.telegram.org)。
2. 进入 **API development tools** 创建应用（例如 `TeleDrive-Dev`）。
3. 复制生成的 `api_id` 与 `api_hash`。
4. 在软件内的 **设置 → API 配置** 中填入，或在项目根目录新建 `.env` 文件：
   ```env
   VITE_TELEGRAM_API_ID=your_api_id
   VITE_TELEGRAM_API_HASH=your_api_hash
   ```

---

### 📦 最终用户预编译安装包

如果您不需要从源码编译，可直接通过上方 [**下载列表**](#-下载) 或前往 [**teledrive.space**](https://teledrive.space) 下载适配 macOS、Windows、Linux、Android 和 iOS 的官方最新安装包。

Pull Request 规范、分支管理及架构约束请阅读我们的 [**贡献指南 (CONTRIBUTING.md)**](../CONTRIBUTING.md)。

---

## ⌨️ 常用快捷键

| 快捷键 | 功能操作 |
|:---|:---|
| `/` 或 `⌘ F` | 聚焦顶部搜索框 |
| `⌘ A` | 全选当前目录下所有文件/文件夹 |
| `⌘ D` | 批量下载所选项目 |
| `F2` | 重命名所选文件/文件夹 |
| `Backspace` / `Del` | 将所选文件/文件夹移动至回收站 |
| `Esc` | 取消选择 / 退出搜索焦点 |
| `?` | 打开快捷键帮助面板 |

---

## 🤝 参与贡献

热烈欢迎提交 Issue、功能建议、用户反馈与 Pull Request！

- 🧪 **Beta 尝鲜**: [想参与下一版本测试吗？ 🧪](https://github.com/senapati484/teledrive/discussions/35) — 欢迎前往讨论区投票！
- 💬 **社区讨论**: 加入 [GitHub Discussions](https://github.com/senapati484/teledrive/discussions) 交流想法。
- 🛠️ **开发规范**: 阅读 [**CONTRIBUTING.md**](../CONTRIBUTING.md) 了解开发准则与分支规范。
- 🏗️ **架构深度**: 阅读 [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) 深入了解 MTProto 通讯协议与底层 Rust 核心实现。
- 🐛 **提交 Bug**: 请使用标准 [问题反馈表单](https://github.com/senapati484/teledrive/issues/new/choose)。

---

## 📜 开源协议

TeleDrive 属于开源软件，在 [GNU GPL-3.0 协议](../LICENSE) 下公开发布。

*免责声明：TeleDrive 是一项独立的开源软件项目，与 Telegram FZ-LLC 官方没有任何附属、赞助或背书关系。超大容量文件存储须严格遵守 Telegram 的服务条款及 API 合理使用政策。*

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
