#!/bin/bash
# ==============================================================================
# TeleDrive - Universal 1-Line Installer for macOS & Linux
# https://github.com/senapati484/teledrive
# ==============================================================================

set -e

RED='\033[0;31m'
GREEN='\033[0;32m'
BLUE='\033[0;34m'
CYAN='\033[0;36m'
NC='\033[0m' # No Color

echo ""
echo -e "${CYAN}╔═══════════════════════════════════════════════════════════════╗${NC}"
echo -e "${CYAN}║                    TeleDrive Installer                        ║${NC}"
echo -e "${CYAN}║        Fast, unlimited cloud storage powered by Telegram      ║${NC}"
echo -e "${CYAN}╚═══════════════════════════════════════════════════════════════╝${NC}"
echo ""

OS="$(uname -s)"
ARCH="$(uname -m)"

VERSION="0.1.9"
RELEASE_URL="https://github.com/senapati484/teledrive/releases/download/v${VERSION}"
SF_DOWNLOAD="https://downloads.sourceforge.net/project/teledrive/v${VERSION}"

verify_sha256() {
    local file_path="$1"
    local expected_name="$2"
    local sums_file="$3"
    local actual=""
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$file_path" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$file_path" | awk '{print $1}')"
    else
        echo -e "  ${YELLOW}✖ Neither sha256sum nor shasum found — aborting unverified install.${NC}"
        exit 1
    fi
    local expected=""
    expected="$(awk -v name="$expected_name" '$2 == name || $2 == "*"name {print $1; exit}' "$sums_file")"
    if [ -z "$expected" ] || [ "$actual" != "$expected" ]; then
        echo -e "  ${YELLOW}✖ SHA-256 verification failed for ${expected_name} — aborting.${NC}"
        exit 1
    fi
    echo -e "  ${GREEN}✔ SHA-256 verified (${expected_name})${NC}"
}

if [ "$OS" = "Darwin" ]; then
    echo -e "${BLUE}▶ Detected macOS ($ARCH)${NC}"
    echo -e "  Downloading TeleDrive v${VERSION} Universal DMG..."

    TMP_DIR="$(mktemp -d)"
    DMG_PATH="$TMP_DIR/teledrive.dmg"
    SUMS_PATH="$TMP_DIR/SHA256SUMS.txt"
    MOUNT_DIR="$TMP_DIR/mount"
    cleanup() {
        hdiutil detach "$MOUNT_DIR" -quiet 2>/dev/null || true
        rm -rf "$TMP_DIR"
    }
    trap cleanup EXIT

    if curl -fsSL "$RELEASE_URL/TeleDrive_${VERSION}_universal.dmg" -o "$DMG_PATH" 2>/dev/null \
        && curl -fsSL "$RELEASE_URL/SHA256SUMS.txt" -o "$SUMS_PATH" 2>/dev/null; then
        verify_sha256 "$DMG_PATH" "TeleDrive_${VERSION}_universal.dmg" "$SUMS_PATH"
    else
        echo -e "  Fetching from primary mirror..."
        curl -fsSL "$SF_DOWNLOAD/teledrive.dmg" -o "$DMG_PATH"
        curl -fsSL "$SF_DOWNLOAD/SHA256SUMS.txt" -o "$SUMS_PATH"
        verify_sha256 "$DMG_PATH" "teledrive.dmg" "$SUMS_PATH"
    fi

    echo -e "  Mounting disk image..."
    mkdir -p "$MOUNT_DIR"
    hdiutil attach "$DMG_PATH" -mountpoint "$MOUNT_DIR" -nobrowse -quiet

    echo -e "  Installing TeleDrive to /Applications..."
    if [ -d "/Applications/TeleDrive.app" ]; then
        rm -rf "/Applications/TeleDrive.app"
    fi
    cp -R "$MOUNT_DIR/TeleDrive.app" /Applications/TeleDrive.app

    echo -e "  Note: TeleDrive is currently unsigned; only clear quarantine if you verified the checksum above."
    xattr -cr /Applications/TeleDrive.app 2>/dev/null || true
    codesign --force --deep --sign - /Applications/TeleDrive.app 2>/dev/null || true

    echo -e "  Cleaning up..."
    hdiutil detach "$MOUNT_DIR" -quiet 2>/dev/null || true

    echo ""
    echo -e "${GREEN}✔ TeleDrive successfully installed to /Applications/TeleDrive.app${NC}"
    echo ""
    
    # Prompt to launch
    read -p "Launch TeleDrive now? [Y/n]: " -n 1 -r
    echo ""
    if [[ $REPLY =~ ^[Yy]$ ]] || [[ -z $REPLY ]]; then
        open /Applications/TeleDrive.app
    fi

elif [ "$OS" = "Linux" ]; then
    echo -e "${BLUE}▶ Detected Linux ($ARCH)${NC}"
    INSTALL_DIR="$HOME/.local/bin"
    mkdir -p "$INSTALL_DIR"
    TMP_DIR="$(mktemp -d)"
    trap 'rm -rf "$TMP_DIR"' EXIT
    STAGE_PATH="$TMP_DIR/teledrive.AppImage"
    SUMS_PATH="$TMP_DIR/SHA256SUMS.txt"
    APPIMAGE_PATH="$INSTALL_DIR/teledrive.AppImage"

    echo -e "  Downloading TeleDrive v${VERSION} AppImage..."
    if curl -fsSL "$RELEASE_URL/TeleDrive_${VERSION}_amd64.AppImage" -o "$STAGE_PATH" 2>/dev/null \
        && curl -fsSL "$RELEASE_URL/SHA256SUMS.txt" -o "$SUMS_PATH" 2>/dev/null; then
        verify_sha256 "$STAGE_PATH" "TeleDrive_${VERSION}_amd64.AppImage" "$SUMS_PATH"
    else
        curl -fsSL "$SF_DOWNLOAD/teledrive.AppImage" -o "$STAGE_PATH"
        curl -fsSL "$SF_DOWNLOAD/SHA256SUMS.txt" -o "$SUMS_PATH"
        verify_sha256 "$STAGE_PATH" "teledrive.AppImage" "$SUMS_PATH"
    fi

    install -m 0755 "$STAGE_PATH" "$APPIMAGE_PATH"

    echo ""
    echo -e "${GREEN}✔ TeleDrive AppImage installed to $APPIMAGE_PATH${NC}"
    echo -e "  You can run it directly: $APPIMAGE_PATH"
    echo ""

else
    echo -e "${RED}Unsupported operating system: $OS${NC}"
    echo "Please download the Windows installer (.exe) directly from https://sourceforge.net/projects/teledrive/"
    exit 1
fi
