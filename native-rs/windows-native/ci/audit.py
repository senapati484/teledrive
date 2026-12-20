#!/usr/bin/env python3
"""Fail closed for a malformed/native-Windows-artifact policy violation.

No binary execution, third-party Python dependencies, or symbol scraping.
PE offsets follow Microsoft's PE Format documentation; inspect both imports
and delay imports, rather than treating absence of printable strings as proof.
"""

import argparse
import json
from pathlib import Path
import re
import struct
import sys

PACKAGE = "re-teledrive-native"
PE_NAME = "re-teledrive-native.exe"
MAX_BINARY = 256 * 1024**2
MAX_METADATA = 64 * 1024**2
WEB_SUFFIXES = {
    ".htm", ".html", ".js", ".mjs", ".cjs", ".jsx", ".ts", ".tsx",
    ".wasm", ".asar", ".pak",
}
WEB_TERMS = re.compile(
    r"tauri|(?:^|[^a-z0-9])wry(?:[^a-z0-9]|$)|webview|electron|chromium|"
    r"webkit|libcef|(?:^|[^a-z0-9])cef(?:[^a-z0-9]|$)|"
    r"chrome_elf|(?:^|[^a-z0-9])chrome(?:[^a-z0-9]|$)|"
    r"mshtml|ieframe|webkitgtk|xul\.dll",
    re.IGNORECASE,
)
HTML_MARKER = re.compile(rb"<!doctype\s+html\b|<html(?:\s|>)", re.IGNORECASE)


class AuditError(ValueError):
    """A policy violation or malformed input."""


def checked(ok, message):
    if not ok:
        raise AuditError(message)


def bounded_file(path, max_size):
    checked(path.is_file() and not path.is_symlink(), f"not a regular input: {path}")
    with path.open("rb") as source:
        payload = source.read(max_size + 1)
    checked(len(payload) <= max_size, f"input too large: {path}")
    return payload


def reject_web_names(items, description):
    blocked = sorted({item for item in items if WEB_TERMS.search(item)})
    checked(not blocked, f"forbidden web runtime {description}: {', '.join(blocked)}")


def check_cargo(metadata, manifest):
    """Audit only the selected package graph, not unrelated workspace members."""
    packages = {item["id"]: item for item in metadata["packages"]}
    nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
    local = [
        item for item in packages.values()
        if item["name"] == PACKAGE
        and Path(item["manifest_path"]).resolve() == manifest.resolve()
    ]
    checked(len(local) == 1, "native Windows package not found at its expected manifest")
    root = local[0]
    checked(
        any(PACKAGE == x["name"] and "bin" in x["kind"] for x in root["targets"]),
        "native Windows package does not declare the intended binary",
    )
    seen, todo, names = set(), [root["id"]], []
    while todo:
        package_id = todo.pop()
        if package_id in seen:
            continue
        seen.add(package_id)
        p = packages[package_id]
        node = nodes[package_id]
        names.append(p["name"])
        for dependency in node["deps"]:
            kinds = dependency["dep_kinds"]
            # Cargo's target-filtered graph can have dev edges, which do not
            # enter the release binary. Build/normal and unclassified edges do.
            if not kinds or any(kind["kind"] != "dev" for kind in kinds):
                names.append(dependency["name"])  # aliases must not hide a web runtime
                todo.append(dependency["pkg"])
    reject_web_names(names, "Cargo packages/aliases")
    return len(seen)


def check_source_tree(manifest):
    checked(manifest.is_file() and not manifest.is_symlink(), "native manifest absent")
    root = manifest.parent
    for path in root.rglob("*"):
        if any(part in {"target", ".git", "__pycache__"} for part in path.relative_to(root).parts):
            continue
        if path.is_file() or path.is_symlink():
            checked(path.suffix.lower() not in WEB_SUFFIXES, f"web asset in native crate: {path}")
            checked(not path.is_symlink(), f"symlink in native crate: {path}")


class PeImage:
    """Bounded little-endian PE32+ file view; accepts only mapped import bytes."""

    def __init__(self, data):
        self.data = data
        checked(len(data) >= 0x40 and data[:2] == b"MZ", "invalid DOS/PE header")
        pe, = self.unpack("<I", 0x3C)
        checked(pe >= 0x40 and data[pe:pe + 4] == b"PE\x00\x00", "invalid PE signature")
        machine, nsects = self.unpack("<HH", pe + 4)
        opt_len, flags = self.unpack("<HH", pe + 20)
        checked(machine == 0x8664, "binary is not PE AMD64")
        checked(flags & 2 and not flags & 0x2000, "PE is not a standalone executable")
        checked(0 < nsects <= 96, "invalid PE section count")
        opt = pe + 24
        checked(112 <= opt_len and opt + opt_len + nsects * 40 <= len(data), "truncated optional/section headers")
        magic, = self.unpack("<H", opt)
        sub, = self.unpack("<H", opt + 68)
        entry, = self.unpack("<I", opt + 16)
        checked(magic == 0x20B and sub == 2 and entry != 0, "binary is not a PE32+ Windows GUI image")
        self.headers_size, = self.unpack("<I", opt + 60)
        checked(opt + opt_len + nsects * 40 <= self.headers_size <= len(data), "invalid PE header span")
        n_dirs, = self.unpack("<I", opt + 108)
        checked(2 <= n_dirs <= 16 and 112 + n_dirs * 8 <= opt_len, "invalid PE data directories")
        self.directories = [self.unpack("<II", opt + 112 + i * 8) for i in range(n_dirs)]
        checked(self.directory(14) == (0, 0), "managed CLR executable is not the Windows native target")
        self.sections = []
        for number in range(nsects):
            p = opt + opt_len + number * 40
            vsize, va, rsize, off = self.unpack("<IIII", p + 8)
            if rsize:
                checked(self.headers_size <= off <= len(data) and rsize <= len(data) - off, "section exceeds file")
                self.sections.append((va, min(vsize or rsize, rsize), off))
        self.span(entry)

    def unpack(self, fmt, offset):
        checked(0 <= offset <= len(self.data) - struct.calcsize(fmt), "truncated PE structure")
        return struct.unpack_from(fmt, self.data, offset)

    def directory(self, number):
        return self.directories[number] if number < len(self.directories) else (0, 0)

    def span(self, rva):
        """Map an RVA to a half-open, file-backed byte span."""
        if 0 < rva < self.headers_size:
            return rva, self.headers_size
        matches = [
            (off + (rva - va), off + length)
            for va, length, off in self.sections if va <= rva < va + length
        ]
        checked(len(matches) == 1, f"invalid or ambiguous PE RVA 0x{rva:x}")
        return matches[0]

    def import_name(self, rva):
        checked(rva > 0, "missing PE import name")
        begin, end = self.span(rva)
        stop = self.data.find(b"\x00", begin, min(end, begin + 260))
        checked(stop > begin, "missing PE import name terminator")
        raw = self.data[begin:stop]
        checked(all(0x21 <= v <= 0x7e for v in raw), "invalid PE import name")
        return raw.decode("ascii")

    def dlls(self, number, delayed=False):
        rva, size = self.directory(number)
        if not rva and not size:
            return []
        rec_size = 32 if delayed else 20
        checked(rva and rec_size <= size, "invalid PE import directory")
        begin, limit = self.span(rva)
        end = min(limit, begin + size)
        result = []
        for p in range(begin, end - rec_size + 1, rec_size):
            desc = self.unpack("<8I" if delayed else "<5I", p)
            if not any(desc):
                return result
            checked(len(result) < 4096, "too many PE import descriptors")
            if delayed:
                checked(desc[0] == 1, "unexpected PE32+ delay descriptor format")
                nrva = desc[1]
            else:
                nrva = desc[3]
            result.append(self.import_name(nrva))
        raise AuditError("unterminated PE import descriptor table")


def check_pe(data):
    pe = PeImage(data)
    direct, late = pe.dlls(1), pe.dlls(13, delayed=True)
    imported = sorted(set(direct + late), key=str.casefold)
    checked(any(d.lower() == "user32.dll" or d.lower().startswith("api-ms-win-ntuser-") for d in imported),
            "expected a real Win32 user-interface import")
    reject_web_names(imported, "PE imports (normal or delay-load)")
    checked(not HTML_MARKER.search(data), "raw HTML document marker embedded in the executable")
    return direct, late


def selftest():
    """Generated minimal PE layout; fixture is not executable and isn't run."""
    def fixture(direct=b"USER32.dll", delay=None):
        image = bytearray(0x600)
        def put(fmt, offset, *values):
            struct.pack_into(fmt, image, offset, *values)
        image[:2] = b"MZ"
        pe = 0x80
        put("<I", 0x3C, pe)
        image[pe:pe + 4] = b"PE\0\0"
        put("<HH", pe + 4, 0x8664, 1)
        put("<HH", pe + 20, 240, 2)
        opt = pe + 24
        put("<H", opt, 0x20B)
        put("<I", opt + 16, 0x1000)
        put("<I", opt + 60, 0x200)
        put("<H", opt + 68, 2)
        put("<I", opt + 108, 16)
        put("<II", opt + 112 + 8, 0x1010, 40)
        put("<IIII", opt + 240 + 8, 0x400, 0x1000, 0x400, 0x200)
        put("<I", 0x210 + 12, 0x1100)
        image[0x300:0x300 + len(direct)] = direct
        if delay:
            put("<II", opt + 112 + 13 * 8, 0x1080, 64)
            put("<II", 0x280, 1, 0x1140)
            image[0x340:0x340 + len(delay)] = delay
        return image

    def fails(description, call):
        try:
            call()
        except AuditError as e:
            checked(description in str(e), f"unexpected self-test error: {e}")
        else:
            raise AuditError("self-test accepted: " + description)

    assert check_pe(fixture(delay=b"DWRITE.dll")) == (["USER32.dll"], ["DWRITE.dll"])
    fails("forbidden web runtime", lambda: check_pe(fixture(direct=b"USER32.dll", delay=b"WebView2Loader.dll")))
    # Keep a legitimate delay USER32 import so this specifically hits the
    # ordinary import blacklist, not the missing-GUI condition.
    fails("forbidden web runtime", lambda: check_pe(fixture(direct=b"libcef.dll", delay=b"USER32.dll")))
    fails("section exceeds file", lambda: check_pe(fixture()[:0x340]))
    raw = fixture()
    raw[0x500:0x50F] = b"<!doctype html>"
    fails("raw HTML", lambda: check_pe(raw))
    fails("expected a real Win32", lambda: check_pe(fixture(direct=b"KERNEL32.dll")))

    def package(pid, name):
        return dict(id=pid, name=name, manifest_path="Cargo.toml", targets=[dict(name=PACKAGE, kind=["bin"])])
    def dep(pid, name, kind=None):
        return dict(pkg=pid, name=name, dep_kinds=[{"kind": kind}])
    packages = [package("root", PACKAGE), package("native", "windows"), package("other", "tauri")]
    root = dict(id="root", deps=[dep("native", "win32"), dep("other", "dev_only", "dev")])
    mock = dict(packages=packages, resolve=dict(nodes=[root, dict(id="native", deps=[]), dict(id="other", deps=[])]))
    assert check_cargo(mock, Path("Cargo.toml")) == 2
    root["deps"].append(dep("other", "browser", "build"))
    fails("forbidden web runtime", lambda: check_cargo(mock, Path("Cargo.toml")))
    print("Audit self-tests: native PE, direct/delay web import rejection, malformed PE, HTML, GUI import, scoped Cargo graph.")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("selftest")
    cargo = commands.add_parser("cargo")
    cargo.add_argument("metadata", type=Path)
    cargo.add_argument("manifest", type=Path)
    pe = commands.add_parser("pe")
    pe.add_argument("exe", type=Path)
    args = parser.parse_args()
    if args.command == "selftest":
        selftest()
    elif args.command == "cargo":
        data = json.loads(bounded_file(args.metadata, MAX_METADATA))
        count = check_cargo(data, args.manifest)
        check_source_tree(args.manifest.resolve())
        print(f"Native Windows dependency audit passed: {count} selected packages, no web asset paths.")
    else:
        direct, late = check_pe(bounded_file(args.exe, MAX_BINARY))
        print("PE32+ AMD64 Windows GUI import audit passed.")
        print("Normal DLL imports: " + ", ".join(direct))
        print("Delay-load DLL imports: " + (", ".join(late) if late else "(none)"))


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError, TypeError) as error:
        print(f"native audit failed: {error}", file=sys.stderr)
        sys.exit(1)
