# WinFsp DLL Loading Issue - Fix Guide

## Problem
TeleDrive shows "winfsp-x64.dll was not found" error even when WinFsp is installed.

## Root Cause
The `winfsp = "0.13"` crate statically links to `winfsp-x64.dll` at compile time. Windows tries to load this DLL before the app starts, before any detection code can run.

## Quick Fixes (for users)

### Fix 1: Add WinFsp to System PATH
1. Find WinFsp installation (usually `C:\Program Files\WinFsp\bin`)
2. Add to System PATH:
   - Win + R → `sysdm.cpl` → Advanced → Environment Variables
   - Edit System `Path` → Add `C:\Program Files\WinFsp\bin`
   - Restart computer

### Fix 2: Copy DLL to App Directory
1. Copy `winfsp-x64.dll` from `C:\Program Files\WinFsp\bin`
2. Paste into the folder containing `TeleDrive.exe`
3. Run TeleDrive

## Developer Fix (for next build)

### Option A: Make WinFsp Optional (Recommended)
Modify `src-tauri/Cargo.toml`:
```toml
[features]
default = []
winfsp-mount = ["winfsp"]

[dependencies]
winfsp = { version = "0.13", optional = true }
```

Then modify `src-tauri/src/webdav_mount.rs` to conditionally compile WinFsp code.

### Option B: Bundle WinFsp DLL with Installer
Add WinFsp DLL to Tauri bundle resources in `tauri.conf.json`:
```json
{
  "bundle": {
    "resources": [
      "icons/notification-logo.png",
      "../winfsp-binaries/winfsp-x64.dll"
    ]
  }
}
```

### Option C: Use Dynamic Loading
Instead of static linking, use `LoadLibrary` at runtime (requires major refactor).

## Status
- **Current build**: Has static linking issue
- **User impact**: Must add WinFsp to PATH or copy DLL manually
- **Next build**: Should implement Option A (optional feature flag)