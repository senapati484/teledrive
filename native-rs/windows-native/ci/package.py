#!/usr/bin/env python3
"""Stage a portable, explicitly allowlisted Windows Actions artifact."""

import argparse
from pathlib import Path
import re
import shutil
import sys

from audit import MAX_BINARY, PE_NAME, bounded_file, check_pe, checked

DOC_MAX = 1024 * 1024
EXPECTED = {PE_NAME, "LICENSE", "START-RU.md", "ICON-SOURCES.md", "FONT-NOTICES.txt"}


def stage(exe, license_path, notices, font_notices, quickstart, output, repository, commit):
    checked(exe.name == PE_NAME, f"binary must be named {PE_NAME}")
    checked(re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9-]*/[A-Za-z0-9_.-]+", repository), "invalid GitHub repository slug")
    checked(re.fullmatch(r"[a-f0-9]{40}", commit), "expected a full source commit SHA")
    binary = bounded_file(exe, MAX_BINARY)
    check_pe(binary)
    license_bytes = bounded_file(license_path, DOC_MAX)
    checked(b"GNU GENERAL PUBLIC LICENSE" in license_bytes and b"Version 3" in license_bytes,
            "expected upstream GPL-3.0 license text")
    instructions = bounded_file(quickstart, DOC_MAX).decode("utf-8").strip()
    checked(bool(instructions), "missing native quickstart text")
    icon_sources = bounded_file(notices, DOC_MAX)
    checked(b"ISC License" in icon_sources and b"Feather" in icon_sources and b"MIT License" in icon_sources,
            "Lucide and Feather icon notices are required")
    font_sources = bounded_file(font_notices, DOC_MAX)
    checked(font_sources.count(b"SIL OPEN FONT LICENSE Version 1.1") == 3
            and all(name in font_sources for name in (b"Google Sans", b"Inter", b"Roboto")),
            "all three embedded typefaces require attribution and complete OFL texts")
    source = f"https://github.com/{repository}/tree/{commit}"
    # A fresh, exclusively created folder; never expose user data or silently
    # keep any file from a former build. If staging fails, do not upload it.
    output.mkdir()
    try:
        (output / PE_NAME).write_bytes(binary)
        (output / "LICENSE").write_bytes(license_bytes)
        (output / "ICON-SOURCES.md").write_bytes(icon_sources)
        (output / "FONT-NOTICES.txt").write_bytes(font_sources)
        (output / "START-RU.md").write_text(
            instructions + f"\n\nИсходный код этой сборки: [{commit}]({source})\n",
            encoding="utf-8", newline="\n",
        )
        found = {child.name for child in output.iterdir() if child.is_file() and not child.is_symlink()}
        checked(found == EXPECTED and len(list(output.iterdir())) == len(EXPECTED), "unexpected package content")
    except BaseException:
        shutil.rmtree(output)
        raise
    print(f"Staged portable package in {output}: {', '.join(sorted(EXPECTED))}")
    return source


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--exe", type=Path, required=True)
    parser.add_argument("--license", type=Path, required=True)
    parser.add_argument("--notices", type=Path, required=True)
    parser.add_argument("--font-notices", type=Path, required=True)
    parser.add_argument("--quickstart", type=Path, required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--commit", required=True)
    args = parser.parse_args()
    stage(args.exe, args.license, args.notices, args.font_notices, args.quickstart, args.out, args.repository, args.commit)


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        print(f"native package failed: {error}", file=sys.stderr)
        sys.exit(1)
