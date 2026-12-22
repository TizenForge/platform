"""Add local firmware PNGs to a temporary media archive for same-device testing."""
import hashlib
import io
import os
import struct
import sys
import tarfile
from pathlib import Path


def corpus(root):
    images = {}
    for folder, _, names in os.walk(root):
        for name in names:
            path = Path(folder, name)
            if path.suffix != ".png" or path.is_symlink() or not path.is_file():
                continue
            try:
                data = path.read_bytes()
            except PermissionError:
                continue
            if len(data) < 33 or not data.startswith(b"\x89PNG\r\n\x1a\n"):
                continue
            width, height, depth, color, _, _, interlace = struct.unpack(">IIBBBBB", data[16:29])
            if depth == 8 and color in (2, 6) and not interlace and 60000 <= width * height <= 950000:
                images[hashlib.sha256(data).digest()] = data
    for digest in sorted(images):
        yield images[digest]


if __name__ == "__main__":
    src, root, dst = map(Path, sys.argv[1:])
    with tarfile.open(src) as source, tarfile.open(dst, "x") as target:
        for member in source:
            if member.isfile() and member.name.endswith(".jpg"):
                target.addfile(member, source.extractfile(member))
        for index, data in enumerate(corpus(root)):
            entry = tarfile.TarInfo(f"asset{index}.png")
            entry.size = len(data)
            target.addfile(entry, io.BytesIO(data))
