#!/usr/bin/env python3
"""Build a Windows ICO from the exact user-supplied RGBA PNG."""
from io import BytesIO
from pathlib import Path
from struct import pack
import argparse

from PIL import Image

SIZES = (16, 20, 24, 32, 40, 48, 64, 96, 128, 256)

def make(source, dest):
    with Image.open(source) as image:
        if image.format != "PNG" or image.width != image.height:
            raise ValueError("Expected the original square PNG")
        rgba = image.convert("RGBA")
    frames = []
    for size in SIZES:
        scaled = rgba.resize((size, size), Image.Resampling.LANCZOS)
        if scaled.getchannel("A").getextrema() != (0, 255):
            raise ValueError("Original transparency and opacity did not survive resampling")
        stream = BytesIO()
        scaled.save(stream, format="PNG", compress_level=9)
        frames.append(stream.getvalue())
    directory = [pack("<HHH", 0, 1, len(frames))]
    at = 6 + 16 * len(frames)
    for size, frame in zip(SIZES, frames, strict=True):
        directory.append(pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(frame), at))
        at += len(frame)
    dest.write_bytes(b"".join(directory + frames))

if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("icon", type=Path)
    args = cli.parse_args()
    make(args.source, args.icon)
