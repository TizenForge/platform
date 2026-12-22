"""Repack the trusted media fixtures with stored DEFLATE blocks and identical PNG scanlines."""
import io
import struct
import sys
import tarfile
import zlib
from pathlib import Path


def stored(data):
    output = bytearray(data[:8])
    compressed = bytearray()
    offset = 8
    while offset < len(data):
        size, kind = struct.unpack_from(">I4s", data, offset)
        end = offset + size + 12
        if kind == b"IDAT":
            compressed.extend(data[offset + 8:end - 4])
        else:
            if compressed:
                filtered = zlib.decompress(compressed)
                payload = zlib.compress(filtered, level=0)
                assert zlib.decompress(payload) == filtered
                output.extend(struct.pack(">I", len(payload)))
                output.extend(b"IDAT" + payload)
                output.extend(struct.pack(">I", zlib.crc32(b"IDAT" + payload)))
                compressed.clear()
            output.extend(data[offset:end])
        offset = end
    return output


if __name__ == "__main__":
    src, dst = map(Path, sys.argv[1:])
    with tarfile.open(src) as source, tarfile.open(dst, "x") as target:
        for member in source:
            if not member.isfile():
                continue
            data = source.extractfile(member).read()
            if member.name.endswith(".png"):
                data = stored(data)
                member.size = len(data)
            target.addfile(member, io.BytesIO(data))
