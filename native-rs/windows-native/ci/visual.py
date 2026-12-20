#!/usr/bin/env python3
"""Convert only bounded native smoke frames (32-bit top-down BMP) to PNG."""
import argparse
import pathlib
import struct
import zlib

LIVE = ("drive-dark", "drive-light", "settings-appearance", "motion-early", "motion-late",
        "tab-early", "tab-late", "filter-before", "filter-pressed")
QUICK_SEARCH = ("search-suggestions-early", "search-suggestions-settled",
                "search-suggestions-light-early", "search-suggestions-light")
SCALING = ("drive-light-96", "drive-dark-96", "drive-light-144", "drive-dark-144")
DIALOG = ("folder-modal-early", "folder-modal-settled", "folder-modal-exit")
ALLOWED = (*LIVE, *SCALING, *QUICK_SEARCH)
LIMIT = 12 * 1024**2 + 54


def check(ok, message):
    if not ok:
        raise ValueError(message)


def parse(path):
    check(path.is_file() and not path.is_symlink(), f"missing frame {path.name}")
    with path.open("rb") as f:
        data = f.read(LIMIT + 1)
    check(54 <= len(data) <= LIMIT and data[:2] == b"BM", "invalid BMP size/header")
    size, _, offset, dib, w, neg_h, planes, bits, compression, payload = struct.unpack_from(
        "<IIIIiiHHII", data, 2
    )
    h = -neg_h
    check(0 < w <= 4096 and 0 < h <= 4096, "invalid frame dimensions")
    check(size == len(data) and offset == 54 and dib == 40, "unexpected BMP structure")
    check(planes == 1 and bits == 32 and compression == 0, "unexpected frame encoding")
    check(w * h * 4 == payload == len(data) - offset, "invalid frame payload")
    colors = set()
    for y in range(0, h, max(1, h // 32)):
        for x in range(0, w, max(1, w // 32)):
            i = offset + (y * w + x) * 4
            colors.add(data[i:i + 3])
    check(len(colors) >= 4, "captured frame is effectively blank")
    return w, h, data[offset:]


def chunk(name, payload):
    return struct.pack(">I", len(payload)) + name + payload + struct.pack(
        ">I", zlib.crc32(name + payload)
    )


def encode(w, h, bgra):
    stride = w * 4
    rows = bytearray((w * 3 + 1) * h)
    for y in range(h):
        row = bgra[y * stride:(y + 1) * stride]
        offset = y * (w * 3 + 1) + 1
        end = offset + w * 3
        rows[offset:end:3] = row[2::4]
        rows[offset + 1:end:3] = row[1::4]
        rows[offset + 2:end:3] = row[0::4]
    return (b"\x89PNG\r\n\x1a\n"
            + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(rows, 6))
            + chunk(b"IEND", b""))


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("source", type=pathlib.Path)
    cli.add_argument("output", type=pathlib.Path)
    cli.add_argument("--modal-dir", type=pathlib.Path)
    args = cli.parse_args()
    frames = {name: parse(args.source / f"{name}.bmp") for name in ALLOWED}
    check(all(frames[name][:2] == frames[LIVE[0]][:2] for name in LIVE),
          "window resized during live visual checks")
    check(frames["drive-dark"][2] != frames["drive-light"][2],
          "light and dark live frames must differ")
    check(frames["drive-dark"][2] != frames["settings-appearance"][2],
          "moving to Settings did not change the frame")
    check(frames["motion-early"][2] != frames["motion-late"][2],
          "the two rendered Drive entrance frames are identical")
    check(frames["tab-early"][2] != frames["tab-late"][2],
          "the two rendered Settings tab-content frames are identical")
    check(frames["filter-before"][2] != frames["filter-pressed"][2],
          "the real filter press did not change the painted pixels")
    check(all(frames[name][:2] == frames[QUICK_SEARCH[0]][:2] for name in QUICK_SEARCH),
          "the HWND changed size during Quick Search evidence")
    check(all(frames[QUICK_SEARCH[i]][2] != frames[QUICK_SEARCH[j]][2]
              for i, j in ((0, 1), (2, 3), (1, 3))),
          "Quick Search must visibly animate in both distinct themes")
    for dpi in (96, 144):
        light, dark = frames[f"drive-light-{dpi}"], frames[f"drive-dark-{dpi}"]
        check(light[:2] == dark[:2] and light[2] != dark[2],
              f"physical {dpi} DPI light and dark frames must differ")
    for low, high in zip(frames["drive-light-96"][:2], frames["drive-light-144"][:2], strict=True):
        check(abs(2 * high - 3 * low) <= 2, "physical 144 DPI raster is not 1.5x the logical canvas")
    if args.modal_dir:
        modal = {name: parse(args.modal_dir / f"{name}.bmp") for name in DIALOG}
        stable = modal["folder-modal-settled"]
        check(all(scene[:2] == stable[:2] for scene in modal.values()),
              "New Folder client changed size during a proof")
        check(modal["folder-modal-early"][2] != stable[2] and
              modal["folder-modal-exit"][2] != stable[2],
              "New Folder must have distinct opening and closing evidence")
        frames.update(modal)
        frames["drive-selection"] = parse(args.modal_dir / "drive-selection.bmp")
    args.output.mkdir()
    for name, (w, h, bgra) in frames.items():
        with (args.output / f"{name}.png").open("xb") as f:
            f.write(encode(w, h, bgra))
        print(f"{name}: native smoke frame {w}x{h}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, struct.error) as exc:
        raise SystemExit(str(exc)) from exc
