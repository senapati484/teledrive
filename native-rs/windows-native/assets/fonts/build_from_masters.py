#!/usr/bin/env python3
"""Reproducible offline conversion with FontTools 4.61.1.

Pass an input folder containing the three SHA-pinned Google Fonts masters
listed in FONT-SOURCES.md as google.ttf, inter.ttf, and roboto.ttf.
This developer tool does not download or execute anything at app runtime.
"""
from argparse import ArgumentParser
from hashlib import sha256
from pathlib import Path
from tempfile import TemporaryDirectory

from fontTools.ttLib import TTCollection, TTFont
from fontTools.varLib.instancer import instantiateVariableFont

FAMILIES = [
    ("google", "GoogleSans", [400, 500, 600, 700],
     "d0a87d835a944b8b40d0e82a5651bb59ab97b936a2aeed5946eb57e7b2a3a90a"),
    ("inter", "Inter", [400, 500, 600, 700],
     "29160a80ff49ddcab2c97711247e08b1fab27a484a329ce8b813d820dc559031"),
    ("roboto", "Roboto", [400, 500, 700],
     "d7598e12c5dbef095ff8272cfc55da0250bd07fbdecbac8a530b9b277872a134"),
]


def google_semibold_name(font):
    # The original variable font has a genuine wght=600 coordinate, but no
    # corresponding named STAT record. Name this actual interpolated face in
    # the same legacy/typographic pairing as the other Windows weights.
    names = font["name"]
    replacement = {
        1: "Google Sans SemiBold",
        2: "Regular",
        3: "14.000;Google;GoogleSans-SemiBold",
        4: "Google Sans SemiBold",
        6: "GoogleSans-SemiBold",
        16: "Google Sans",
        17: "SemiBold",
        21: "Google Sans",
        22: "SemiBold",
    }
    locales = {
        (n.platformID, n.platEncID, n.langID)
        for n in names.names if n.nameID in replacement
    } | {(3, 1, 0x409)}
    for location in sorted(locales):
        for key, val in replacement.items():
            names.setName(val, key, *location)
    font["head"].macStyle &= ~3
    font["OS/2"].fsSelection = (font["OS/2"].fsSelection & ~((1 << 5) | 1)) | (1 << 6)


def main():
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("masters", type=Path)
    parser.add_argument("output", type=Path)
    options = parser.parse_args()
    options.output.mkdir(parents=True, exist_ok=True)
    for alias, family, weights, digest in FAMILIES:
        master = options.masters / (alias + ".ttf")
        if sha256(master.read_bytes()).hexdigest() != digest:
            raise SystemExit(f"unexpected official {family} master hash")
        collection = TTCollection()
        # Serialize static TTFs once (including normal TrueType bounding and
        # metric table finalization), then share their already stable tables.
        with TemporaryDirectory() as root:
            for weight in weights:
                font = TTFont(master, recalcTimestamp=False)
                axes = {a.axisTag: a.defaultValue for a in font["fvar"].axes}
                axes["wght"] = weight
                custom_name = alias == "google" and weight == 600
                font = instantiateVariableFont(
                    font, axes, inplace=True,
                    optimize=not custom_name, updateFontNames=not custom_name,
                )
                if custom_name:
                    google_semibold_name(font)
                assert "fvar" not in font
                assert font["OS/2"].usWeightClass == weight
                assert font["OS/2"].fsType == 0
                face = Path(root) / f"{weight}.ttf"
                font.save(face)
                font.close()
                collection.fonts.append(TTFont(face, recalcBBoxes=False, recalcTimestamp=False))
            output = options.output / (family + ".ttc")
            collection.save(output, shareTables=True)
            collection.close()
        print(output.name, output.stat().st_size, sha256(output.read_bytes()).hexdigest())


if __name__ == "__main__":
    main()
