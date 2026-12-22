"""Pack four independent 512px HEVC tiles into an S90C HEIF grid fixture."""

from io import BytesIO
from pathlib import Path
from struct import pack
import sys

import pillow_heif
from PIL import Image

pillow_heif.register_heif_opener()


def box(kind, data):
    return pack(">I4s", 8 + len(data), kind) + data


def full(kind, data):
    return box(kind, bytes(4) + data)


def extract(encoded, kind):
    start = encoded.index(kind) - 4
    size = int.from_bytes(encoded[start:start + 4], "big")
    return encoded[start:start + size]


def grid(image):
    tiles = []
    configs = []
    for x, y in [(0, 0), (512, 0), (0, 512), (512, 512)]:
        stream = BytesIO()
        image.crop((x, y, x + 512, y + 512)).save(stream, format="HEIF")
        data = stream.getvalue()
        configs.append(extract(data, b"hvcC"))
        tiles.append(extract(data, b"mdat")[8:])
    assert len(set(configs)) == 1
    items = tiles + [pack(">BBBBHH", 0, 0, 1, 1, 1024, 1024)]
    ftyp = extract(data, b"ftyp")
    handler = extract(data, b"hdlr")
    primary = full(b"pitm", pack(">H", 5))
    info = full(b"iinf", pack(">H", 5) + b"".join(
        box(b"infe", pack(">IHH4sx", 0x02000000 | (i < 5), i, 0, b"hvc1" if i < 5 else b"grid"))
        for i in range(1, 6)
    ))
    refs = full(b"iref", box(b"dimg", pack(">6H", 5, 4, 1, 2, 3, 4)))
    props = box(b"ipco", configs[0] + extract(data, b"ispe") + extract(data, b"pixi")
                + full(b"ispe", pack(">II", 1024, 1024)))
    links = b"".join(pack(">HB", i, 3) + bytes([129, 2, 3]) for i in range(1, 5))
    props = box(b"iprp", props + full(b"ipma", pack(">I", 5) + links + pack(">HBBB", 5, 2, 4, 3)))

    def meta(offset):
        entries = bytearray()
        for i, item in enumerate(items, 1):
            entries.extend(pack(">HHHII", i, 0, 1, offset, len(item)))
            offset += len(item)
        locations = full(b"iloc", pack(">HH", 0x4400, 5) + entries)
        return full(b"meta", handler + primary + locations + info + refs + props)

    encoded = ftyp + meta(len(ftyp) + len(meta(0)) + 8) + box(b"mdat", b"".join(items))
    with Image.open(BytesIO(encoded)) as check:
        check.load()
        reference = check.convert("YCbCr").tobytes()
        assert check.size == (1024, 1024)
    return encoded, reference


if __name__ == "__main__":
    output = Path(sys.argv[2])
    encoded, reference = grid(Image.open(sys.argv[1]).convert("RGB").resize((1024, 1024)))
    output.write_bytes(encoded)
    output.with_suffix(".ycbcr").write_bytes(reference)
