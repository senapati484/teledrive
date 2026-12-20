#!/usr/bin/env python3
"""Reject artifacts that are not the expected signed, loopback-scoped RE-TeleDrive APK."""
from __future__ import annotations

import argparse
import hashlib
import os
import re
import struct
import subprocess
from dataclasses import dataclass, field
from pathlib import Path
from zipfile import BadZipFile, ZipFile

from stage_android import APP_ID, RESOURCE, require

LIB = "libre_teledrive_android.so"
ABI_ELF = {
    "arm64-v8a": (2, 183),   # ELF64, EM_AARCH64
    "armeabi-v7a": (1, 40),  # ELF32, EM_ARM
    "x86": (1, 3),          # ELF32, EM_386
    "x86_64": (2, 62),      # ELF64, EM_X86_64
}
LOCAL_PERMISSION = APP_ID + ".DYNAMIC_RECEIVER_NOT_EXPORTED_PERMISSION"


def command(*args: str) -> bytes:
    return subprocess.run(
        args, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=150,
        check=True, env={**os.environ, "LC_ALL": "C"},
    ).stdout


def lines(*args: str) -> str:
    return command(*args).decode("utf-8", errors="replace")


@dataclass
class Node:
    tag: str
    attrs: dict[str, str] = field(default_factory=dict)
    children: list[Node] = field(default_factory=list)
    text: str = ""


def aapt_tree(dump: str) -> Node:
    """Read Android's xmltree tool output, not handwritten interpretations of APK XML."""
    stack: list[tuple[int, Node]] = []
    root: Node | None = None
    for raw in dump.splitlines():
        line = raw.strip()
        if line.startswith("E: "):
            depth = len(raw) - len(raw.lstrip())
            tag = line.split()[1]
            node = Node(tag)
            while stack and stack[-1][0] >= depth:
                stack.pop()
            if stack:
                stack[-1][1].children.append(node)
            else:
                require(root is None, "more than one XML root in packaged resource")
                root = node
            stack.append((depth, node))
        elif line.startswith("A: "):
            attribute = re.match(r"A: ([^=( ]+)(?:\(0x[0-9a-fA-F]+\))?=(.*)", line)
            require(attribute is not None and bool(stack), "cannot parse packaged XML attributes")
            name, value = attribute.groups()
            require(name not in stack[-1][1].attrs, "repeated packaged XML attribute")
            stack[-1][1].attrs[name] = value.split(" (Raw: ", 1)[0]
        elif line.startswith("C: ") and stack:
            stack[-1][1].text += line[3:].strip().strip('"')
    require(root is not None, "no packaged XML root")
    return root


def value(attr: str | None) -> str | None:
    if attr is None:
        return None
    if attr.startswith('"') and attr.endswith('"'):
        return attr[1:-1]
    return attr


def boolean(attr: str | None, expected: bool) -> bool:
    if value(attr) in ("true", "false"):
        return value(attr) == ("true" if expected else "false")
    match = re.fullmatch(r"\(type 0x12\)\s*0x([0-9a-fA-F]+)", attr or "")
    return bool(match and (int(match[1], 16) != 0) == expected)


def check_compiled_policy(doc: Node) -> None:
    require(doc.tag == "network-security-config" and not doc.attrs
            and [x.tag for x in doc.children] == ["base-config", "domain-config"],
            "APK has a different network-security-config shape")
    base, local = doc.children
    key = "cleartextTrafficPermitted"
    require(set(base.attrs) == {key} and boolean(base.attrs.get(key), False) and not base.children,
            "APK allows base cleartext traffic or extra trust policy")
    require(set(local.attrs) == {key} and boolean(local.attrs.get(key), True)
            and len(local.children) == 1, "APK lacks a single scoped loopback rule")
    node = local.children[0]
    require(node.tag == "domain" and node.text == "127.0.0.1" and not node.children
            and set(node.attrs) == {"includeSubdomains"}
            and boolean(node.attrs.get("includeSubdomains"), False), "APK permits another cleartext host")


def check_manifest(doc: Node) -> str:
    require(doc.tag == "manifest" and value(doc.attrs.get("package")) == APP_ID,
            "Android manifest package mismatch")
    apps = [x for x in doc.children if x.tag == "application"]
    require(len(apps) == 1, "unexpected number of manifest applications")
    app = apps[0]
    require(boolean(app.attrs.get("android:debuggable"), True), "APK is not debuggable")
    require(boolean(app.attrs.get("android:allowBackup"), False), "APK enables automatic backup")
    require(boolean(app.attrs.get("android:usesCleartextTraffic"), False), "APK uses global cleartext")
    config = app.attrs.get("android:networkSecurityConfig", "")
    require(bool(re.fullmatch(r"@0x[0-9a-fA-F]{8}", config)), "APK does not reference the network policy")

    uses = [value(x.attrs.get("android:name")) for x in doc.children if x.tag.startswith("uses-permission")]
    require(uses.count("android.permission.INTERNET") == 1
            and set(uses) <= {"android.permission.INTERNET", LOCAL_PERMISSION},
            f"unexpected permissions in merged APK manifest: {uses}")
    # AndroidX may declare an app-private signature permission for runtime receivers.
    decl = [x for x in doc.children if x.tag == "permission"]
    require(all(value(x.attrs.get("android:name")) == LOCAL_PERMISSION
                and value(x.attrs.get("android:protectionLevel")) in ("signature", "(type 0x11)0x2")
                for x in decl), "unexpected app-declared permission")
    for node in app.children:
        name = value(node.attrs.get("android:name"))
        if node.tag in {"provider", "activity", "activity-alias", "service", "receiver"}:
            if node.tag == "activity" and name in (".MainActivity", APP_ID + ".MainActivity"):
                require(boolean(node.attrs.get("android:exported"), True), "launcher is not exported")
            elif node.tag == "receiver" and name == "androidx.profileinstaller.ProfileInstallReceiver":
                require(value(node.attrs.get("android:permission")) == "android.permission.DUMP",
                        "AndroidX debug receiver lost its privileged permission guard")
            else:
                require(not boolean(node.attrs.get("android:exported"), True),
                        f"unexpected exported Android component: {name}")
                if node.tag == "provider":
                    require(boolean(node.attrs.get("android:exported"), False),
                            f"provider must explicitly deny export: {name}")
    return config[1:].lower()


def check_elf(apk: Path, abis: list[str]) -> None:
    found: set[str] = set()
    with ZipFile(apk) as archive:
        names = archive.namelist()
        require(len(set(names)) == len(names), "APK has ambiguous duplicate ZIP entries")
        require({"AndroidManifest.xml", "resources.arsc", "classes.dex"}.issubset(names), "APK lacks Android runtime payload")
        for member in names:
            if not (member.startswith("lib/") and member.endswith(".so")):
                continue
            words = member.split("/")
            require(len(words) == 3 and words[1] in abis, f"unexpected ABI entry in APK: {member}")
            abi = words[1]
            with archive.open(member) as image:
                header = image.read(20)
            require(len(header) == 20 and header[:4] == b"\x7fELF" and header[5:7] == b"\x01\x01",
                    f"not a little-endian ELF shared library: {member}")
            kind, machine = struct.unpack_from("<HH", header, 16)
            require(kind == 3 and (header[4], machine) == ABI_ELF[abi], f"wrong ELF ABI: {member}")
            if words[2] == LIB:
                found.add(abi)
        require(found == set(abis), "one or more requested ABIs do not contain the Rust Android library")


def verify(apk: Path, abis: list[str], keystore: Path) -> None:
    require(apk.is_file() and apk.suffix == ".apk", "APK missing")
    require(keystore.is_file(), "CI's disposable Android debug keystore is missing")
    signatures = lines("apksigner", "verify", "--verbose", "--print-certs", str(apk))
    signers = re.findall(r"^Signer #(\d+) certificate SHA-256 digest: ([0-9A-Fa-f]+)\s*$",
                         signatures, re.MULTILINE)
    require(len(signers) == 1 and signers[0][0] == "1"
            and bool(re.search(r"^Verified using v[23](?:\.1)? scheme .*: true\s*$", signatures, re.MULTILINE)),
            "APK lacks a single v2/v3 Android signer")
    cert = command("keytool", "-exportcert", "-keystore", str(keystore),
                   "-alias", "androiddebugkey", "-storepass", "android")
    require(signers[0][1].lower() == hashlib.sha256(cert).hexdigest(),
            "APK was not signed by this run's debug key")

    badging = lines("aapt", "dump", "badging", str(apk))
    require(bool(re.search(r"^package: name='" + re.escape(APP_ID) + r"' ", badging, re.MULTILINE))
            and "application-debuggable" in badging.splitlines()
            and bool(re.search(r"^launchable-activity: name='" + re.escape(APP_ID) + r"\.MainActivity'", badging, re.MULTILINE)),
            "unexpected package, build type or launcher in APK")
    sdk = re.search(r"^sdkVersion:'(\d+)'\s*$", badging, re.MULTILINE)
    require(sdk is not None and int(sdk[1]) >= 24, "minimum SDK must enforce Android Network Security Config")
    config = check_manifest(aapt_tree(lines("aapt", "dump", "xmltree", str(apk), "AndroidManifest.xml")))
    resources = lines("aapt", "dump", "resources", str(apk))
    name = re.escape(APP_ID + ":xml/" + RESOURCE.removesuffix(".xml"))
    ids = set(re.findall(r"\bresource (0x[0-9a-fA-F]+) " + name + r":", resources))
    require({x.lower() for x in ids} == {config}, "manifest references a different resource than the scoped cleartext policy")
    res_path = "res/xml/" + RESOURCE
    with ZipFile(apk) as archive:
        require([n for n in archive.namelist() if n.rsplit("/", 1)[-1] == RESOURCE] == [res_path],
                "APK has missing or variant-specific network policy resources")
    check_compiled_policy(aapt_tree(lines("aapt", "dump", "xmltree", str(apk), res_path)))
    check_elf(apk, abis)
    print(f"Verified signed debug APK for {APP_ID} ({', '.join(abis)}), loopback-only cleartext")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("--abis", nargs="+", required=True, choices=list(ABI_ELF))
    parser.add_argument("--debug-keystore", required=True, type=Path)
    args = parser.parse_args()
    try:
        verify(args.apk, args.abis, args.debug_keystore)
    except subprocess.CalledProcessError as error:
        message = error.stderr.decode("utf-8", errors="replace").strip()
        parser.exit(1, f"APK verification tool failed ({error.cmd[0]}): {message}\n")
    except (OSError, subprocess.TimeoutExpired, ValueError, BadZipFile) as error:
        parser.exit(1, f"APK verification rejected: {error}\n")


if __name__ == "__main__":
    main()
