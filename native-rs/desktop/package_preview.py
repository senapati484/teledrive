#!/usr/bin/env python3
"""Smoke-test and archive the actual release binaries, leaving user data untouched."""
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
from tempfile import TemporaryDirectory

TARGETS = {
    "x86_64-unknown-linux-gnu",
    "x86_64-pc-windows-msvc",
    "aarch64-apple-darwin",
    "x86_64-apple-darwin",
}
target = sys.argv[1]
if target not in TARGETS:
    raise SystemExit("Unsupported desktop packaging target")
suffix = ".exe" if "windows" in target else ""
desktop = Path(__file__).resolve().parent
native = desktop.parent
host = native / "target" / target / "release" / f"re-teledrive{suffix}"
shell = desktop / "target" / target / "release" / f"re-teledrive-desktop{suffix}"
assets = native / "ui" / "dist"
if not (assets / "index.html").is_file() or not any(assets.glob("*.wasm")):
    raise SystemExit("Missing compiled Rust/WASM UI")

build_dir = native / "artifacts"
build_dir.mkdir(exist_ok=True)
with TemporaryDirectory(prefix="re-teledrive-preview-") as work:
    work = Path(work)
    stage = work / "RE-TeleDrive"
    stage.mkdir()
    env = os.environ.copy()
    home = work / "home"
    home.mkdir(mode=0o700)
    for key in ("HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "XDG_DATA_HOME"):
        env[key] = str(home)
    # dirs-sys uses KnownFolder APIs on Windows, and env variables need not
    # override those. Supply a CLI smoke-only root in a controlled runner.
    for key in tuple(env):
        if key.startswith(("TELEGRAM_", "TELEDRIVE_")):
            del env[key]
    shutil.copy2(host, stage / host.name)
    shutil.copy2(shell, stage / shell.name)
    shutil.copytree(assets, stage / "ui")
    shutil.copy2(native.parent / "LICENSE", stage)
    shutil.copy2(native / "START-RU.md", stage)
    if suffix:
        (stage / "START.cmd").write_text(
            '@echo off\n"%~dp0re-teledrive-desktop.exe" --offline --assets "%~dp0ui"\n',
            encoding="utf-8", newline="\r\n",
        )
    else:
        launch = stage / "start.sh"
        launch.write_text(
            '#!/bin/sh\nset -eu\ndir=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)\n'
            'exec "$dir/re-teledrive-desktop" --offline --assets "$dir/ui"\n',
            encoding="utf-8",
        )
        launch.chmod(launch.stat().st_mode | stat.S_IXUSR)
    subprocess.run(
        [str(stage / shell.name), "--offline", "--assets", str(stage / "ui"),
         "--profile", "ci-smoke", "--check-launch", "--smoke-data-dir", str(home)],
        cwd=stage, env=env, check=True, timeout=90,
    )
    print(shutil.make_archive(
        str(build_dir / f"RE-TeleDrive-{target}"),
        "zip" if suffix else "gztar", root_dir=work, base_dir=stage.name,
    ))
