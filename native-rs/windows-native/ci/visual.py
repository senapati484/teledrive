#!/usr/bin/env python3
"""Convert only bounded native smoke frames (32-bit top-down BMP) to PNG."""
import argparse
import pathlib
import struct
import zlib

ALLOWED = ("drive-dark", "drive-light", "settings-appearance", "motion-early", "motion-late")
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
    args = cli.parse_args()
    frames = [parse(args.source / f"{name}.bmp") for name in ALLOWED]
    check(all(frame[:2] == frames[0][:2] for frame in frames), "window resized during visual checks")
    check(frames[0][:2] == frames[1][:2] and frames[0][2] != frames[1][2],
          "light and dark frames must have the same dimensions and different pixels")
    check(frames[0][2] != frames[2][2], "moving to Settings did not change the frame")
    check(frames[3][2] != frames[4][2], "the two actually rendered entrance frames are identical")
    args.output.mkdir()
    for name, (w, h, bgra) in zip(ALLOWED, frames, strict=True):
        with (args.output / f"{name}.png").open("xb") as f:
            f.write(encode(w, h, bgra))
        print(f"{name}: native smoke frame {w}x{h}")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, struct.error) as exc:
        raise SystemExit(str(exc)) from exc
