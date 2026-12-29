<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**Неограниченное персональное облачное хранилище на базе вашего личного приватного канала Telegram.**  
Без затрат на серверы. Без ежемесячных подписок. Прямое сквозное шифрование MTProto в Telegram.

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Релиз](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![Лицензия: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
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

[**Веб-сайт**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**Скачать**](#-скачать) • [**Документация по архитектуре 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**Что нового в v0.1.8 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**Опрос бета-тестирования 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**Видео Демо**](#-видео-демонстрация) • [**Сообщить об ошибке**](https://github.com/senapati484/teledrive/issues/new/choose) • [**Предложить функцию**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 официально доступен!** Добавлены **опциональный локальный сетевой диск WebDAV** (`127.0.0.1:8747`), **потоковое HTTP 206 Range в loopback** с открытием в VLC, автоматическая **синхронизация входящих из Telegram** (`/From Telegram`), **мгновенные загрузки множества файлов** через нативные отложенные пикеры (Desktop, Android, iOS), пул MTProto-подключений, нативное перетаскивание наружу, **дерево Корзины**, локальные шрифты Inter и мобильные кнопки 44×44px. Ознакомьтесь с [**примечаниями к релизу v0.1.8**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) или скачайте проверенные установщики ниже.

---

## 🎬 Видео-демонстрация

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ Смотреть на YouTube: «I Turned Telegram Into Unlimited Cloud Storage»](https://youtu.be/4AiMn7HSlFg)**  
*Полный видеообзор: прямая передача файлов по MTProto, многостраничный просмотр PDF, анализ таблиц CSV, редактор кода CodeMirror 6 и автоматическое резервное копирование папок.*

<br/>

**Короткие YouTube Shorts по темам:**  
📱 **Обзор:** [*«Storage Full? Turn Telegram Into Your Cloud Drive»*](https://youtube.com/shorts/4-FxCzzUVKE) · **Установка на iOS:** [*«iPhone Won't Open teledrive.ipa? Install It FREE»*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 Почему TeleDrive?

Telegram предоставляет практически неограниченное облачное пространство в личных каналах, но не имеет иерархии папок, виртуального каталога и привычного интерфейса десктопного диска. **TeleDrive** решает эту проблему:

- **Без Промежуточных Серверов**: Все операции с файлами и подключения по протоколу MTProto происходят напрямую с вашего устройства на серверы Telegram.
- **Виртуальный Диск**: Вложенные каталоги, мгновенный поиск, избранное, архив и корзина индексируются в сжатом gzip каталоге Schema v3, закрепленном в вашем канале и кэшируемом локально в IndexedDB.
- **Локальная Конфиденциальность и Безопасное Хранилище**: Учетные данные хранятся в атомарном Rust key-value хранилище / снимке Tauri Stronghold, с возможностью включения сквозного шифрования с нулевым разглашением `TDE1` PBKDF2-SHA256 + AES-256-GCM.
- **Мульти-Аккаунт**: Удобное переключение между несколькими номерами телефонов с полной изоляцией сессий и локальных хранилищ.

> 📱 **Короткий обзор (Short):** [*«Storage Full? Turn Telegram Into Your Cloud Drive»*](https://youtube.com/shorts/4-FxCzzUVKE) — *прямое хранилище по MTProto без промежуточных серверов.*

---

## 📥 Скачать

Текущая версия: **v0.1.8** · Предварительно скомпилированные нативные установщики для всех 5 платформ:

| Операционная система | Формат пакета | Прямая ссылка на загрузку | Архитектура / Совместимость | Размер |
|:---|:---|:---|:---|---:|
| **Windows** | Установщик (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64-Bit (Windows 10 / 11) | 6.7 MB |
| **Windows** | Пакет MSI (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | Корпоративный установщик (Win 10 / 11) | 8.5 MB |
| **macOS** | Универсальный образ (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) и Intel x64 | 16.6 MB |
| **Linux** | Универсальный AppImage (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | Автономный портативный (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | Универсальный APK (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | Пакет Sideload (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 Полный каталог пакетов, зеркала и контрольные суммы доступны на [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) или на [**teledrive.space**](https://teledrive.space).  
> 📱 **Ставите `teledrive.ipa` на iOS?** Смотрите бесплатный пошаговый Short: [*«iPhone Won't Open teledrive.ipa? Install It FREE»*](https://youtube.com/shorts/_Kcn0Rzaz5E) (Sideloadly на Mac/Windows, Доверять и Режим разработчика, или SideStore + WireGuard).

<details>
<summary>🔐 <b>Проверка криптографических контрольных сумм SHA-256 (v0.1.8)</b></summary>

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

Проверка целостности файла в терминале:
```bash
shasum -a 256 <имя_файла>
```
</details>

---

## ✨ Возможности

- **Сетевой диск (WebDAV, v0.1.8)**: Опциональный локальный сервер `127.0.0.1:8747` с HTTP Basic Auth, инструкциями монтирования (Finder, Explorer, `gio mount`, VLC) и копированием в один клик (#90, #229).
- **Loopback HTTP 206 Range и системный плеер (v0.1.8)**: Мгновенная перемотка видео/аудио с буфером и передача в VLC (#262).
- **Синхронизация входящих из Telegram (v0.1.8)**: Автоматический импорт файлов из Telegram в `/From Telegram` (#159, #261), исправления синхронизации и пагинации (#239–#241).
- **Мгновенные мультизагрузки и нативный drag-out (v0.1.8)**: Нативные отложенные пикеры для Desktop, Android (`ACTION_OPEN_DOCUMENT`) и iOS (`PHPickerViewController`), пул MTProto до 4 сокетов, пауза/продолжение/отмена и перетаскивание наружу (#242, #255, #256, #277–#280).
- **Дерево Корзины, производительность и безопасность (v0.1.8)**: Удалённые бэкапы в Корзине (#253, #254), встроенные шрифты Inter, на 10 GPU-размытий меньше (#248, #260), зоны касания 44×44px, фиксы Dependabot (#250) и стабильная CI для iOS (#271–#276).
- **Переключение аккаунтов и изоляция каналов (v0.1.7)**: Входите в несколько аккаунтов Telegram, переключайтесь в разделе **Настройки → Аккаунт Telegram** и храните кэши IndexedDB/`localStorage` изолированно по каждому каналу без прерывания активных передач.
- **Управление папками, перемещение и рекурсивный drag-and-drop (v0.1.7)**: Организуйте файлы через дерево **Переместить в** с поиском, быструю кнопку **Новая папка**, нативный рекурсивный перенос папок, пакетный повтор и исправленную пагинацию для больших каталогов.
- **Фоновые передачи Android и системные уведомления (v0.1.7)**: Загрузки, выгрузки и резервные копии продолжаются в фоне через foreground-сервис Android (`WakeLock` / `WifiLock`), с едиными нативными уведомлениями и повышенной устойчивостью для больших файлов.
- **Аппаратная биометрия и блокировка приложения (v0.1.5)**: Защита вашего диска с помощью Touch ID, Windows Hello и биометрии Android, настраиваемый 4–6-значный динамический PIN-код, защита конфиденциальности в окне переключения приложений ОС и таймеры автоблокировки при бездействии.
- **Встроенная проверка обновлений (v0.1.5)**: Автоматическая фоновая и ручная проверка версий относительно официальных релизов с уведомлениями о новых версиях и прямым доступом к установщикам SourceForge.
- **Действительно безлимитное облако**: Ваш личный канал Telegram используется как хранилище без абонентской платы, с дедупликацией файлов SHA-256 (`<= 2 ГиБ` мгновенное клонирование сообщений без повторной загрузки) и возможностью докачки.
- **Преодоление лимита размера файла (`> 2/4 ГБ`)**: Автоматическое детерминированное сегментирование больших файлов и прозрачное бесшовное объединение в потоке при скачивании.
- **Опциональное сквозное E2EE-шифрование с нулевым разглашением (`TDE1`)**: Клиентское шифрование PBKDF2-SHA256 + 512 КиБ блочное AES-256-GCM с поддержкой произвольного доступа к блокам.
- **Универсальный встроенный просмотрщик и сетка миниатюр**:
  - Настоящие миниатюры для изображений, видеофайлов и документов PDF (страница 1).
  - Встроенный просмотр PDF (`pdf.js`), документов Office и OpenDocument (`.docx`, `.odt`, `.rtf`, `.epub`), электронных таблиц (`.xlsx`, `.ods`, `.csv`, `.tsv`), презентаций (`.pptx`, `.odp`), интерактивных архивов (`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`), изолированного HTML, редактор кода CodeMirror 6 (50+ языков), текст UTF-16, фото HEIC и медиастриминг.
- **Нативная кроссплатформенность**: Легковесное приложение для 5 платформ (macOS, Windows, Linux, Android и iOS) на базе Tauri v2 и Rust с минимальным потреблением ресурсов (< 250 МБ).
- **Автоматическое резервное копирование папок и синхронизация**: Журналируемые локальные манифесты `v2` для инкрементного копирования с защитой от сбоев и дельта-синхронизация между устройствами.
- **11 локализованных языков**: Полная нативная поддержка русского, английского, испанского, немецкого, французского, португальского, китайского (упрощенного и традиционного), хинди, индонезийского и японского языков.
- **Конвейерный движок MTProto**: Прямая потоковая передача блоками по 512 КиБ с поддержкой до 3 параллельных воркеров `upload.GetFile` / `SaveBigFilePart` и адаптивной обработкой лимитов `FloodWait`.

---

## ⚙️ Архитектура и принципы работы

```
┌─────────────────────────────────────────────────────────────────┐
│                       Фронтенд React 19                         │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    Состояние Zustand│             │ Клиентский движок   │   │
│   │                     │             │ GramJS              │   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           Прямой MTProto
       (Мостовые вызовы)                      (Защищенный SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│    Ядро Tauri на Rust   │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │    (Приватный канал)   │
│  │Сейф Stronghold    │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **Прямое соединение**: Прямая авторизация на серверах MTProto Telegram через защищенный порт TLS 443.
2. **Конвейерная передача данных**: Разделение файлов на фрагменты по 512 КиБ с точками возобновления, опциональным AEAD-шифрованием `TDE1` и сегментированием файлов более 2/4 ГиБ.
3. **Закрепленный индекс каталога и локальный кэш**: Поддержание сжатого gzip индекса JSON Schema v3 в вашем канале с помощью единой очереди записи `IndexQueue`, загружаемого при старте из IndexedDB (`teledrive_cache_v1`).

> 📘 **Глубокий технический анализ:** Границы системы, диаграммы последовательностей, IPC-команды Tauri Rust, формат шифрования и описание модулей в [**Техническом руководстве по архитектуре (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md).

---

## 🧪 Beta Testers Wanted!

Мы ищем бета-тестировщиков для проверки будущих версий, оптимизаций производительности и новых возможностей:

> 🗳️ **Опрос сообщества:**  
> **👉 [Хотите протестировать следующую версию TeleDrive? 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> Проголосуйте в опросе, оставьте отзыв и получите ранний доступ к предварительным сборкам!

---

## 🚀 Начало работы

### 🛠️ Быстрый старт для разработчиков

TeleDrive на 100% бесплатен и имеет открытый исходный код. Развертывание локально занимает менее 2 минут благодаря встроенным учетным данным разработки, не требующим создания приложения на Telegram API.

#### 1. Клонировать репозиторий
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. Установить зависимости
```bash
npm install
```
> ℹ️ *Скрипт `postinstall` автоматически применяет патчи совместимости GramJS MTProto (`scripts/patch-telegram.cjs`), необходимые для работы в Tauri и веб-браузерах.*

#### 3. Запустить сервер разработки
```bash
# Запуск кроссплатформенного приложения с горячей перезагрузкой Tauri v2:
npm run tauri dev

# Или запуск веб-версии в браузере:
npm run dev
```

---

### 📋 Предварительные требования

Перед локальным запуском убедитесь, что ваше окружение соответствует следующим требованиям:

| Требование | Поддерживаемая версия | Примечания |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (рекомендуется `v22+` LTS) | Среда выполнения JS/TS и менеджер пакетов |
| **Rust** | Последняя стабильная (`rustup default stable`) | Требуется для сборки нативного бэкенда Tauri |
| **Системные утилиты** | Зависит от ОС (см. ниже) | Компилятор C/C++ и библиотеки среды webview |

#### Системные зависимости для сборки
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
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (выберите «Разработка классических приложений на C++»).
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) (предустановлен в Windows 10/11).

---

### 🧪 Проверка и тестирование

Перед созданием pull request выполните локальные проверки:

```bash
# Запуск тестов Vitest
npm test

# Проверка типов TypeScript и сборки Vite
npm run build

# Проверка компиляции Rust-бэкенда и запуск тестов
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Учетные данные Telegram API (Необязательно)

TeleDrive включает предустановленные учетные данные для локальной разработки. Если вы хотите использовать собственное приложение Telegram:
1. Авторизуйтесь на [**my.telegram.org**](https://my.telegram.org) по номеру телефона.
2. Перейдите в раздел **API development tools** и создайте приложение (например, `TeleDrive-Dev`).
3. Скопируйте `api_id` и `api_hash`.
4. Введите их в приложении в разделе **Настройки → Конфигурация API** или создайте файл `.env` в корневой папке:
   ```env
   VITE_TELEGRAM_API_ID=your_api_id
   VITE_TELEGRAM_API_HASH=your_api_hash
   ```

---

### 📦 Готовые установщики для пользователей

Если вам не требуется сборка из исходников, загрузите официальные установщики для macOS, Windows, Linux, Android или iOS напрямую из [**таблицы загрузок**](#-скачать) выше или на сайте [**teledrive.space**](https://teledrive.space).

Правила создания pull request, именования веток и стандарты архитектуры описаны в [**Руководстве для контрибьюторов (CONTRIBUTING.md)**](../CONTRIBUTING.md).

---

## ⌨️ Сочетания клавиш

| Сочетание | Действие |
|:---|:---|
| `/` или `⌘ F` | Фокус на строке поиска |
| `⌘ A` | Выбрать все элементы в папке |
| `⌘ D` | Скачать выбранные элементы |
| `F2` | Переименовать выбранный элемент |
| `Backspace` / `Del` | Переместить выбранный элемент в Корзину |
| `Esc` | Снять выделение / убрать фокус с поиска |
| `?` | Показать справку по горячим клавишам |

---

## 🤝 Участие в проекте

Мы рады любым отчетам об ошибках, предложениям, идеям и pull request!

- 🧪 **Бета-тестирование**: [Хотите протестировать следующую версию TeleDrive? 🧪](https://github.com/senapati484/teledrive/discussions/35) — Проголосуйте в опросе!
- 💬 **Обсуждения**: Присоединяйтесь к [GitHub Discussions](https://github.com/senapati484/teledrive/discussions), чтобы задать вопрос или поделиться идеей.
- 🛠️ **Инструкция для разработчиков**: Прочтите [**CONTRIBUTING.md**](../CONTRIBUTING.md) для настройки окружения и стандартов PR.
- 🏗️ **Архитектурный справочник**: Прочтите [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) для изучения деталей движка MTProto и ядра Rust.
- 🐛 **Сообщить об ошибке**: Используйте структурированные [формы обращений](https://github.com/senapati484/teledrive/issues/new/choose).

---

## 📜 Лицензия

TeleDrive — это программное обеспечение с открытым исходным кодом под лицензией [GNU GPL-3.0](../LICENSE).

*Отказ от ответственности: TeleDrive является независимым проектом с открытым исходным кодом и не связан, не спонсируется и не одобряется Telegram FZ-LLC. Хранение больших объемов данных регулируется Условиями использования Telegram и политиками добросовестного использования API.*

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
