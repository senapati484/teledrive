<div align="center">

<img src="../docs/logo.png" alt="TeleDrive logo" width="110" />

# TeleDrive

**Stockage cloud personnel illimité, propulsé par votre propre canal privé Telegram.**  
Zéro coût de serveur. Zéro abonnement. Chiffrement MTProto direct vers Telegram.

[**English**](../README.md) • [**Português (Brasil)**](README-pt-BR.md) • [**Español**](README-es.md) • [**繁體中文**](README-zh-TW.md) • [**简体中文**](README-zh-CN.md) • [**हिन्दी**](README-hi.md) • [**Français**](README-fr.md) • [**Bahasa Indonesia**](README-id.md) • [**Русский**](README-ru.md) • [**日本語**](README-ja.md) • [**Deutsch**](README-de.md)

[![Total Downloads](https://img.shields.io/sourceforge/dt/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Monthly Downloads](https://img.shields.io/sourceforge/dm/teledrive?style=flat-square&logo=sourceforge&logoColor=white)](https://sourceforge.net/projects/teledrive/files/)
[![Version](https://img.shields.io/badge/release-v0.1.8-2082f7.svg?style=flat-square)](https://sourceforge.net/projects/teledrive/files/v0.1.8/)
[![Product Hunt](https://img.shields.io/badge/Product%20Hunt-Featured-FF6154.svg?style=flat-square&logo=producthunt&logoColor=white)](https://www.producthunt.com/products/teledrive-3)
[![YouTube Walkthrough](https://img.shields.io/badge/YouTube-Video%20Demo-red.svg?style=flat-square&logo=youtube&logoColor=white)](https://youtu.be/4AiMn7HSlFg)
[![Licence: GPL v3](https://img.shields.io/badge/license-GPLv3-gray.svg?style=flat-square)](../LICENSE)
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

[**Site Officiel**](https://teledrive.space) • [**Product Hunt 🚀**](https://www.producthunt.com/products/teledrive-3) • [**Téléchargements**](#-téléchargements) • [**Documentation d'Architecture 🏗️**](../docs/ARCHITECTURE.md) • [**Star History ⭐**](#star-history) • [**Nouveautés de la v0.1.8 📝**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) • [**Sondage Beta Testing 🧪**](https://github.com/senapati484/teledrive/discussions/35) • [**Vidéo Démo**](#-visite-guidée-en-vidéo--démo) • [**Signaler un Bug**](https://github.com/senapati484/teledrive/issues/new/choose) • [**Proposer une Fonctionnalité**](https://github.com/senapati484/teledrive/issues/new/choose)

</div>

---

> [!IMPORTANT]
> 🚀 **TeleDrive v0.1.8 est officiellement disponible !** Introduit un **lecteur réseau WebDAV local optionnel** (`127.0.0.1:8747`), le **streaming HTTP 206 Range en loopback** avec ouverture VLC, la **synchronisation de la boîte Telegram** (`/From Telegram`), les **téléversements multi-fichiers instantanés** via sélecteurs natifs différés (Bureau, Android, iOS), un pool MTProto multi-connexions, le glisser-sortir natif de l’OS, la **corbeille en arborescence**, des polices Inter auto-hébergées et des zones tactiles mobiles de 44×44px. Consultez les [**notes de version v0.1.8**](https://github.com/senapati484/teledrive/releases/tag/v0.1.8) ou téléchargez les installateurs vérifiés ci-dessous.

---

## 🎬 Visite guidée en vidéo & Démo

<div align="center">

<a href="https://youtu.be/4AiMn7HSlFg" target="_blank">
  <img src="https://img.youtube.com/vi/4AiMn7HSlFg/maxresdefault.jpg" alt="TeleDrive Demo Video" width="800" style="max-width: 100%; border-radius: 12px; box-shadow: 0 10px 30px rgba(0,0,0,0.2);" />
</a>

<br/>

**[▶️ Regarder sur YouTube : « I Turned Telegram Into Unlimited Cloud Storage »](https://youtu.be/4AiMn7HSlFg)**  
*Démonstration vidéo complète : streaming direct MTProto, visionneuse PDF multipage, inspection de données CSV, éditeur de code CodeMirror 6 et sauvegardes automatiques de dossiers.*

<br/>

**YouTube Shorts rapides par thème :**  
📱 **Aperçu :** [*« Storage Full? Turn Telegram Into Your Cloud Drive »*](https://youtube.com/shorts/4-FxCzzUVKE) · **Guide d'installation iOS :** [*« iPhone Won't Open teledrive.ipa? Install It FREE »*](https://youtube.com/shorts/_Kcn0Rzaz5E)

</div>

---

## 💡 Pourquoi TeleDrive ?

Telegram propose un stockage cloud virtuellement illimité dans ses canaux privés, mais sans hiérarchie de dossiers, catalogue virtuel ni interface de bureau de type drive. **TeleDrive** comble cet écart :

- **Aucun Serveur Relais** : Toutes les opérations de fichiers et connexions MTProto s'effectuent directement depuis votre appareil local vers les centres de données de Telegram.
- **Drive Virtuel** : Dossiers imbriqués, recherche instantanée, favoris, archive et corbeille sont indexés dans un catalogue Schema v3 compressé en gzip, épinglé dans votre canal et mis en cache localement dans IndexedDB.
- **Confidentialité Côté Client et Coffre-fort Local** : Vos identifiants résident dans un coffre-fort atomique clé-valeur Rust / instantané Tauri Stronghold, avec chiffrement optionnel à divulgation nulle de connaissance `TDE1` PBKDF2-SHA256 + AES-256-GCM pour les fichiers transférés.
- **Multi-Comptes** : Basculez en toute fluidité entre plusieurs numéros de téléphone avec une isolation complète des sessions et des coffres locaux.

> 📱 **Aperçu rapide (Short) :** [*« Storage Full? Turn Telegram Into Your Cloud Drive »*](https://youtube.com/shorts/4-FxCzzUVKE) — *stockage direct MTProto sans serveur relais.*

---

## 📥 Téléchargements

Dernière version : **v0.1.8** · Programmes d'installation natifs précompilés pour les 5 plateformes :

| Système d'exploitation | Format de paquet | Téléchargement direct | Architecture / Compatibilité | Taille |
|:---|:---|:---|:---|---:|
| **Windows** | Programme d'installation (`.exe`) | [**teledrive-setup.exe**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive-setup.exe/download) | x64 64-Bit (Windows 10 / 11) | 6.7 MB |
| **Windows** | Paquet MSI (`.msi`) | [**teledrive.msi**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.msi/download) | Installateur Entreprise (Win 10 / 11) | 8.5 MB |
| **macOS** | Image disque universelle (`.dmg`) | [**teledrive.dmg**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.dmg/download) | Apple Silicon (M1–M4) et Intel x64 | 16.6 MB |
| **Linux** | AppImage universelle (`.AppImage`) | [**teledrive.AppImage**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.AppImage/download) | Autonome et portable (glibc 2.31+) | 87.4 MB |
| **Linux** | Debian / Ubuntu (`.deb`) | [**teledrive.deb**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.deb/download) | x86_64 / amd64 | 9.4 MB |
| **Linux** | Fedora / RHEL (`.rpm`) | [**teledrive.rpm**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.rpm/download) | x86_64 / amd64 | 9.4 MB |
| **Android** | APK universel (`.apk`) | [**teledrive.apk**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.apk/download) | Android 8.0+ (ARM64, ARMv7a, x86_64) | 52.3 MB |
| **iOS** | Paquet Sideload (`.ipa`) | [**teledrive.ipa**](https://sourceforge.net/projects/teledrive/files/v0.1.8/teledrive.ipa/download) | iOS 15.0+ (Sideloadly / SideStore / AltStore) | 25.5 MB |

> 🌐 Catalogue complet, liens miroirs et sommes de contrôle disponibles sur [**SourceForge**](https://sourceforge.net/projects/teledrive/files/v0.1.8/) ou [**teledrive.space**](https://teledrive.space).  
> 📱 **Installer `teledrive.ipa` sur iOS ?** Regardez le Short gratuit étape par étape : [*« iPhone Won't Open teledrive.ipa? Install It FREE »*](https://youtube.com/shorts/_Kcn0Rzaz5E) (Sideloadly sur Mac/Windows, Faire confiance & Mode Développeur, ou SideStore + WireGuard).

<details>
<summary>🔐 <b>Vérifier les sommes de contrôle cryptographiques SHA-256 (v0.1.8)</b></summary>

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

Vérifier l'intégrité binaire dans le terminal :
```bash
shasum -a 256 <nom_du_fichier>
```
</details>

---

## ✨ Fonctionnalités

- **Lecteur réseau (WebDAV, v0.1.8)** : Serveur WebDAV local optionnel `127.0.0.1:8747` avec HTTP Basic Auth, guides de montage (Finder, Explorer, `gio mount`, VLC) et copie en un clic (#90, #229).
- **Streaming HTTP 206 Range & lecteur système (v0.1.8)** : Recherche instantanée dans les vidéos/audios avec barre de tampon et ouverture dans VLC (#262).
- **Sync de la boîte Telegram (v0.1.8)** : Importe automatiquement les fichiers envoyés via Telegram dans `/From Telegram` (#159, #261), avec correctifs de sync et pagination (#239–#241).
- **Téléversements multi-fichiers instantanés & glisser-sortir natif (v0.1.8)** : Sélecteurs natifs différés sur Bureau, Android (`ACTION_OPEN_DOCUMENT`) et iOS (`PHPickerViewController`), pool MTProto jusqu’à 4 connexions, pause/reprise/annulation et glisser-sortir natif (#242, #255, #256, #277–#280).
- **Corbeille en arborescence, performance & sécurité (v0.1.8)** : Sauvegardes supprimées visibles dans la corbeille (#253, #254), polices Inter auto-hébergées, 10 flous GPU supprimés (#248, #260), cibles tactiles 44×44px, correctifs Dependabot (#250) et CI iOS stabilisée (#271–#276).
- **Multi-comptes & Isolation par canal (v0.1.7)** : Connectez plusieurs comptes Telegram, basculez facilement depuis **Paramètres → Compte Telegram** et isolez les caches IndexedDB/`localStorage` par canal sans interrompre les transferts actifs.
- **Gestion des dossiers, Déplacer vers & Glisser-déposer récursif (v0.1.7)** : Organisez vos fichiers avec l’arborescence recherchable **Déplacer vers**, l’action rapide **Nouveau dossier**, le glisser-déposer récursif natif de dossiers, les nouvelles tentatives groupées et la pagination corrigée pour les grands dossiers.
- **Transferts en arrière-plan Android & Notifications multi-OS (v0.1.7)** : Poursuivez vos envois, téléchargements et sauvegardes en arrière-plan grâce au service Android (`WakeLock` / `WifiLock`), avec notifications natives unifiées et envois de gros fichiers renforcés.
- **Biométrie matérielle & Verrouillage de l'application (v0.1.5)** : Sécurisez votre drive avec Touch ID, Windows Hello et la biométrie Android, un code PIN dynamique personnalisable de 4 à 6 chiffres, un bouclier de confidentialité lors du changement de fenêtre et un verrouillage automatique par minuterie.
- **Vérificateur de mises à jour intégré (v0.1.5)** : Détection sémantique automatique des versions en arrière-plan et à la demande avec alertes intégrées et accès direct aux installateurs SourceForge.
- **Stockage Cloud Réellement Illimité** : Utilise votre canal privé Telegram sans frais récurrents, avec détection des doublons SHA-256 (`<= 2 Gio` clonage de message sans renvoi) et points de reprise.
- **Dépassement de la Limite de Fichier Unique (`> 2/4 Go`)** : Découpe automatiquement les très gros fichiers en segments déterministes ordonnés et les réassemble de manière transparente en flux continu lors du téléchargement.
- **Chiffrement E2EE optionnel à divulgation nulle (`TDE1`)** : Chiffrement client PBKDF2-SHA256 + AES-256-GCM par blocs de 512 Kio avec positionnement aléatoire.
- **Visionneuse Universelle Intégrée & Miniatures en Grille** :
  - Vraies miniatures en grille pour images, vidéos lisibles dans le navigateur et fichiers PDF (page 1).
  - Visionneuses natives pour PDF (`pdf.js`), fichiers bureautiques Office et OpenDocument (`.docx`, `.odt`, `.rtf`, `.epub`), classeurs multi-feuilles (`.xlsx`, `.ods`, `.csv`, `.tsv`), présentations (`.pptx`, `.odp`), archives interactives (`.zip`, `.tar`, `.tar.gz`, `.tgz`, `.gz`, `.apk`, `.jar`), HTML isolé, éditeur de code CodeMirror 6 (plus de 50 langages), texte UTF-16, images HEIC et streaming multimédia.
- **Léger et multiplateforme natif** : Développé avec Tauri v2 et Rust pour 5 plateformes (macOS, Windows, Linux, Android et iOS) avec une réactivité instantanée et une empreinte mémoire minimale (< 250 Mo).
- **Sauvegardes de dossiers automatisées & Synchronisation multi-appareils** : Manifestes locaux journalisés `v2` pour des sauvegardes incrémentielles résistantes aux plantages et synchronisation delta entre plusieurs appareils.
- **11 Langues Localisées** : Prise en charge native du français, anglais, espagnol, allemand, portugais, russe, chinois (simplifié et traditionnel), hindi, indonésien et japonais.
- **Moteur MTProto Pipelined** : Streaming direct par blocs de 512 Kio avec jusqu'à 3 workers MTProto concurrents `upload.GetFile` / `SaveBigFilePart` et gestion adaptative du débit `FloodWait`.

---

## ⚙️ Fonctionnement

```
┌─────────────────────────────────────────────────────────────────┐
│                       Frontend React 19                         │
│   ┌─────────────────────┐             ┌─────────────────────┐   │
│   │    État Zustand     │             │ Moteur Client GramJS│   │
│   └──────────┬──────────┘             └──────────┬──────────┘   │
└──────────────┼───────────────────────────────────┼──────────────┘
               │                                   │
           Tauri IPC                           MTProto Direct
       (Appels Passerelle)                    (Sécurisé SSL/TLS)
               │                                   │
┌──────────────▼──────────┐              ┌─────────▼──────────────┐
│     Cœur Rust Tauri     │              │   Telegram Cloud API   │
│  ┌───────────────────┐  │              │     (Canal Privé)      │
│  │ Coffre Stronghold │  │              └────────────────────────┘
│  └───────────────────┘  │
└─────────────────────────┘
```

1. **Connexion Directe** : Authentification directe auprès des serveurs MTProto de Telegram via le port sécurisé TLS 443.
2. **Transfert Pipelined** : Découpage des fichiers en blocs de 512 Kio avec points de reprise, chiffrement AEAD `TDE1` optionnel et fractionnement multi-segments pour les fichiers dépassant 2/4 Gio.
3. **Index de Catalogue Épinglé & Cache Local** : Maintien d'un index JSON Schema v3 compressé en gzip épinglé sur votre canal via une file d'écriture unique `IndexQueue`, hydraté au démarrage depuis IndexedDB (`teledrive_cache_v1`).

> 📘 **Analyse Approfondie :** Limites du système, diagrammes de séquence, commandes IPC Tauri Rust, structure de chiffrement et modules détaillés dans le [**Guide Technique d'Architecture & d'Ingénierie (`docs/ARCHITECTURE.md`)**](../docs/ARCHITECTURE.md).

---

## 🧪 Beta Testers Wanted!

Nous recherchons des bêta-testeurs pour évaluer les prochaines versions, les gains de performance et les nouvelles fonctionnalités :

> 🗳️ **Sondage Communautaire :**  
> **👉 [Souhaitez-vous tester la prochaine version de TeleDrive ? 🧪](https://github.com/senapati484/teledrive/discussions/35)**  
> Votez dans le sondage communautaire, partagez vos retours et obtenez un accès anticipé aux pré-versions !

---

## 🚀 Prise en Main

### 🛠️ Démarrage Rapide pour Développeurs & Contributeurs

TeleDrive est 100 % open-source et se configure localement en moins de 2 minutes. Des identifiants de développement intégrés vous évitent de devoir créer une application développeur sur Telegram.

#### 1. Cloner le Dépôt
```bash
git clone https://github.com/senapati484/teledrive.git
cd teledrive
```

#### 2. Installer les Dépendances
```bash
npm install
```
> ℹ️ *Le hook `postinstall` applique automatiquement les correctifs de compatibilité MTProto pour GramJS (`scripts/patch-telegram.cjs`) indispensables pour Tauri et les navigateurs.*

#### 3. Lancer le Serveur de Développement
```bash
# Lancer l'application de bureau multiplateforme avec le rechargement à chaud Tauri v2 :
npm run tauri dev

# Ou lancer l'aperçu web dans le navigateur :
npm run dev
```

---

### 📋 Prérequis

Assurez-vous que votre environnement respecte les exigences minimales suivantes :

| Prérequis | Version prise en charge | Remarques |
|:---|:---|:---|
| **Node.js** | `>= 20.19.0` (recommandé `v22+` LTS) | Runtime JavaScript/TypeScript et gestionnaire de paquets |
| **Rust** | Dernière version stable (`rustup default stable`) | Requis pour compiler le cœur natif Tauri en Rust |
| **Toolchain Système** | Spécifique à la plateforme (voir ci-dessous) | Compilateur C/C++ et bibliothèques runtime webview |

#### Dépendances de Compilation par Plateforme
- **macOS** :
  ```bash
  xcode-select --install
  ```
- **Linux (Ubuntu / Debian)** :
  ```bash
  sudo apt update && sudo apt install -y build-essential libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf
  ```
- **Linux (Fedora / RHEL)** :
  ```bash
  sudo dnf install -y webkit2gtk4.1-devel openssl-devel libappindicator-gtk3-devel librsvg2-devel
  ```
- **Windows** :
  - [Visual Studio C++ Build Tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (sélectionner « Développement Desktop en C++ »).
  - [WebView2 Runtime](https://developer.microsoft.com/en-us/microsoft-edge/webview2/) (préinstallé sur Windows 10/11).

---

### 🧪 Vérification & Tests

Avant de soumettre une pull request, exécutez les vérifications locales :

```bash
# Exécuter la suite de tests Vitest
npm test

# Valider les types TypeScript et le bundle Vite
npm run build

# Valider la compilation du backend Rust et exécuter les tests
cargo check --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path src-tauri/Cargo.toml
```

---

### 🔑 Identifiants Telegram API (Optionnel)

TeleDrive comprend des identifiants intégrés pour le développement local. Si vous préférez utiliser vos propres identifiants API Telegram :
1. Connectez-vous sur [**my.telegram.org**](https://my.telegram.org) avec votre numéro de téléphone.
2. Allez dans **API development tools** et créez une application (par ex. `TeleDrive-Dev`).
3. Copiez votre `api_id` et votre `api_hash`.
4. Renseignez-les dans TeleDrive sous **Paramètres → Configuration de l'API**, ou créez un fichier `.env` à la racine :
   ```env
   VITE_TELEGRAM_API_ID=votre_api_id
   VITE_TELEGRAM_API_HASH=votre_api_hash
   ```

---

### 📦 Installateurs Précompilés pour Utilisateurs

Si vous souhaitez utiliser TeleDrive sans le compiler vous-même, téléchargez les installateurs officiels pour macOS, Windows, Linux, Android ou iOS directement depuis le [**tableau des téléchargements**](#-téléchargements) ci-dessus ou sur [**teledrive.space**](https://teledrive.space).

Pour les conventions de pull requests, la gestion des branches et l'architecture, consultez notre [**Guide de Contribution (CONTRIBUTING.md)**](../CONTRIBUTING.md).

---

## ⌨️ Raccourcis Clavier

| Raccourci | Action |
|:---|:---|
| `/` ou `⌘ F` | Activer la barre de recherche |
| `⌘ A` | Sélectionner tous les éléments du dossier |
| `⌘ D` | Télécharger les éléments sélectionnés |
| `F2` | Renommer l'élément sélectionné |
| `Retour arrière` / `Suppr` | Mettre l'élément sélectionné à la Corbeille |
| `Échap` | Annuler la sélection / quitter la recherche |
| `?` | Afficher l'aide des raccourcis clavier |

---

## 🤝 Contribuer

Les retours, signalements de bugs, suggestions et pull requests sont les bienvenus !

- 🧪 **Beta Testing** : [Envie de tester la prochaine version de TeleDrive ? 🧪](https://github.com/senapati484/teledrive/discussions/35) — Votez dans le sondage communautaire !
- 💬 **Discussions** : Rejoignez nos [Discussions GitHub](https://github.com/senapati484/teledrive/discussions) pour échanger des idées.
- 🛠️ **Guide de Développement** : Consultez [**CONTRIBUTING.md**](../CONTRIBUTING.md) pour la configuration locale et les règles de contribution.
- 🏗️ **Référence d'Architecture** : Consultez [**docs/ARCHITECTURE.md**](../docs/ARCHITECTURE.md) pour une documentation technique approfondie.
- 🐛 **Signaler un Bug** : Utilisez nos [Formulaires d'Issues](https://github.com/senapati484/teledrive/issues/new/choose).

---

## 📜 Licence

TeleDrive est un logiciel libre et open-source publié sous la [Licence GNU GPL-3.0](../LICENSE).

*Avertissement : TeleDrive est un projet open-source indépendant et n'est ni affilié, ni financé, ni approuvé par Telegram FZ-LLC. Le stockage de volumes importants de fichiers est soumis aux conditions d'utilisation et aux règles d'usage équitable de l'API de Telegram.*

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
