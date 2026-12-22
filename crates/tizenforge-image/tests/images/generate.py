# /// script
# requires-python = ">=3.11"
# dependencies = ["pillow>=12", "pillow-heif", "pillow-jxl-plugin", "numpy", "openexr", "imagecodecs", "psd-tools"]
# ///
"""Makes the test images next to this file. Run `uv run generate.py` with `magick`, `avifenc`, `cjxl` and `ffmpeg` in the PATH.

Each image holds the pattern of `pattern`, which `tests/formats.rs` computes again.
"""

import gzip
import io
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

import imagecodecs
import numpy as np
import OpenEXR
import pillow_heif
import pillow_jxl  # noqa: F401
from PIL import Image, ImageCms
from psd_tools.compression import compress
from psd_tools.constants import Compression

HERE = Path(__file__).parent
pillow_heif.register_heif_opener()


def pattern(width, height, alpha=False):
    x = np.arange(width)[None, :].repeat(height, 0)
    y = np.arange(height)[:, None].repeat(width, 1)
    red, green = x * 255 // (width - 1), y * 255 // (height - 1)
    channels = [red, green, 255 - (red + green) // 2]
    if alpha:
        channels.append(255 - y * 200 // (height - 1))
    return Image.fromarray(np.stack(channels, -1).astype(np.uint8))


def save_exr(name, image):
    """Stores linear colors, which are premultiplied when the image has alpha."""
    pixels = np.asarray(image).astype(np.float32) / 255
    colors = pixels[..., :3]
    linear = np.where(colors <= 0.04045, colors / 12.92, ((colors + 0.055) / 1.055) ** 2.4)
    if image.mode == "RGBA":
        linear = np.concatenate([linear * pixels[..., 3:], pixels[..., 3:]], -1)
    header = {"compression": OpenEXR.ZIP_COMPRESSION, "type": OpenEXR.scanlineimage}
    OpenEXR.File(header, {image.mode: linear.astype(np.float16)}).write(str(HERE / name))


def save_psd(name, image, mode=3, resources=b""):
    """Photoshop draws the colors of a picture with alpha on white. The rows have PackBits compression without runs."""
    pixels = np.asarray(image).astype(np.float64)
    layers = b""
    if getattr(image, "mode", None) == "RGBA":
        alpha = pixels[..., 3:] / 255
        pixels = np.concatenate([pixels[..., :3] * alpha + 255 * (1 - alpha), pixels[..., 3:]], -1)
        layers = struct.pack(">Ih", 2, -1)
    height, width, channels = pixels.shape
    planes = pixels.round().astype(np.uint8).transpose(2, 0, 1).reshape(-1, width)
    header = b"8BPS" + struct.pack(">H6xHIIHH", 1, channels, height, width, 8, mode)
    sections = struct.pack(">II", 0, len(resources)) + resources + struct.pack(">I", len(layers)) + layers
    counts = struct.pack(">H", width + 1) * len(planes)
    rows = b"".join(bytes([width - 1]) + row.tobytes() for row in planes)
    (HERE / name).write_bytes(header + sections + struct.pack(">H", 1) + counts + rows)


def save_deep_psd(name, pixels, mode):
    """The rows have ZIP compression with prediction. The type of the numbers gives the depth."""
    height, width, channels = pixels.shape
    depth = pixels.dtype.itemsize * 8
    planes = pixels.transpose(2, 0, 1).astype(pixels.dtype.newbyteorder(">")).tobytes()
    packed = compress(planes, Compression.ZIP_WITH_PREDICTION, width, height * channels, depth)
    header = b"8BPS" + struct.pack(">H6xHIIHH", 1, channels, height, width, depth, mode)
    (HERE / name).write_bytes(header + bytes(12) + struct.pack(">H", 3) + packed)


def save_sgi(name, image):
    """Pillow writes only SGI files without compression. The rows go from the bottom to the top, without runs."""
    planes = np.asarray(image)[::-1].transpose(2, 0, 1).reshape(-1, image.width)
    header = struct.pack(">HBBHHHHII", 474, 1, 1, 3, image.width, image.height, 3, 0, 255).ljust(512, b"\0")
    size = image.width + 2
    starts = [512 + len(planes) * 8 + i * size for i in range(len(planes))]
    table = struct.pack(f">{len(planes)}I", *starts) + struct.pack(">I", size) * len(planes)
    rows = b"".join(bytes([0x80 | image.width]) + row.tobytes() + b"\0" for row in planes)
    (HERE / name).write_bytes(header + table + rows)


def save_dng(name, orientation=None):
    """Stores only the tags of the orientation and the version, and a JPEG preview, because the decoder uses no more."""
    jpeg = (HERE / "opaque.jpg").read_bytes()
    entries = [struct.pack("<HHIHH", 0x112, 3, 1, orientation, 0)] if orientation else []
    entries.append(struct.pack("<HHI4B", 0xC612, 1, 4, 1, 4, 0, 0))
    (HERE / name).write_bytes(b"II*\0" + struct.pack("<IH", 8, len(entries)) + b"".join(entries) + bytes(4) + jpeg)


# The colors of Adobe RGB (1998) and of sRGB as XYZ with the white of ICC profiles.
WHITE = np.array([0.9642, 1.0, 0.8249])
ADOBE = np.array([[0.60974, 0.31111, 0.01947], [0.20528, 0.62567, 0.06087], [0.14919, 0.06322, 0.74457]])
SRGB = np.array([[0.43607, 0.22249, 0.01392], [0.38515, 0.71687, 0.09708], [0.14307, 0.06061, 0.71410]])
GAMMA = 1.8


def linear(colors):
    return np.where(colors <= 0.04045, colors / 12.92, ((colors + 0.055) / 1.055) ** 2.4)


def xyz(values):
    return b"XYZ " + bytes(4) + struct.pack(">3i", *(round(v * 65536) for v in values))


def profile(space):
    """Makes an ICC profile with the gamma `GAMMA`. CMYK ink has a table from the light of each ink to XYZ."""
    curve = b"curv" + bytes(4) + struct.pack(">IH", 1, round(GAMMA * 256)) + bytes(2)
    tags = {b"desc": b"desc" + bytes(4) + struct.pack(">I", 5) + b"test\0" + bytes(79), b"wtpt": xyz(WHITE)}
    if space == b"RGB ":
        tags |= {name: xyz(color) for name, color in zip((b"rXYZ", b"gXYZ", b"bXYZ"), ADOBE)}
        tags |= {name: curve for name in (b"rTRC", b"gTRC", b"bTRC")}
    elif space == b"GRAY":
        tags[b"kTRC"] = curve
    else:
        light = (1 - np.arange(256) / 255) ** GAMMA
        ink = np.round((1 - light) * 65535).astype(">u2").tobytes()
        corners = [(1 - np.array([c, m, y])) * (1 - k) @ SRGB for c in (0, 1) for m in (0, 1) for y in (0, 1) for k in (0, 1)]
        table = np.round(np.array(corners) * 32768).clip(0, 65535).astype(">u2").tobytes()
        unit = struct.pack(">9i", 65536, 0, 0, 0, 65536, 0, 0, 0, 65536)
        tags[b"A2B0"] = b"mft2" + bytes(4) + bytes([4, 3, 2, 0]) + unit + struct.pack(">HH", 256, 2) + ink * 4 + table
        tags[b"A2B0"] += struct.pack(">HH", 0, 65535) * 3
    tags = {name: tag + bytes(-len(tag) % 4) for name, tag in tags.items()}
    offset, entries = 132 + 12 * len(tags), b""
    for name, tag in tags.items():
        entries += name + struct.pack(">II", offset, len(tag))
        offset += len(tag)
    kind = b"prtr" if space == b"CMYK" else b"mntr"
    header = struct.pack(">I4sI4s4s4s", offset, bytes(4), 0x02400000, kind, space, b"XYZ ") + struct.pack(">6H", 2026, 1, 1, 0, 0, 0)
    header += b"acsp" + bytes(28) + struct.pack(">3i", *(round(v * 65536) for v in WHITE))
    return header.ljust(128, b"\0") + struct.pack(">I", len(tags)) + entries + b"".join(tags.values())


def encode(light):
    """Stores linear light with the gamma of the profile."""
    return np.round(light.clip(0, 1) ** (1 / GAMMA) * 255).astype(np.uint8)


# The factors from linear sRGB to the linear colors of BT.2020 and Display P3.
BT2020 = np.linalg.inv([[1.660491, -0.587641, -0.072850], [-0.124550, 1.132900, -0.008349], [-0.018151, -0.100579, 1.118730]])
DISPLAY_P3 = np.linalg.inv([[1.224940, -0.224940, 0], [-0.042057, 1.042057, 0], [-0.019638, -0.078636, 1.098274]])


def hdr(image, transfer):
    """Gives 16-bit BT.2020 colors that the tone mapping of `src/tone.rs` makes the colors of an image. 1 is 203 nits."""
    light = linear(np.asarray(image) / 255)
    over = light.max(-1, keepdims=True) - 0.5
    bright = 0.5 + over / (1 - over * (2 - 1 / (1000 / 203 - 0.5)))
    light = np.where(over > 0, light * bright / (over + 0.5), light) @ BT2020.T * 203
    if transfer == "pq":
        power = (light / 10000) ** 0.1593017578125
        signal = ((0.8359375 + 18.8515625 * power) / (1 + 18.6875 * power)) ** 78.84375
    else:
        light = light / 1000
        luma = light @ [0.2627, 0.6780, 0.0593]
        scene = light / np.maximum(luma, 1e-9)[..., None] ** (0.2 / 1.2)
        a, b, c = 0.17883277, 0.28466892, 0.55991073
        signal = np.where(scene <= 1 / 12, np.sqrt(3 * scene), a * np.log(np.maximum(12 * scene - b, 1e-9)) + c)
    return np.round(signal.clip(0, 1) * 65535).astype(np.uint16)


def save_tiff_inks(name, pixels, profile):
    """Stores CMYK with 16 bits in a strip for each ink, which Pillow cannot write."""
    height, width, _ = pixels.shape
    size, start = width * height * 2, 8 + 2 + 12 * 11 + 4
    strips = start + 8 + 16 + 16
    tags = [(256, 3, 1, width), (257, 3, 1, height), (258, 3, 4, start), (259, 3, 1, 1), (262, 3, 1, 5), (273, 4, 4, start + 8)]
    tags += [(277, 3, 1, 4), (278, 3, 1, height), (279, 4, 4, start + 24), (284, 3, 1, 2), (34675, 7, len(profile), strips + 4 * size)]
    data = b"II*\0" + struct.pack("<IH", 8, len(tags)) + b"".join(struct.pack("<HHII", *tag) for tag in tags) + bytes(4)
    data += struct.pack("<4H", *[16] * 4) + struct.pack("<4I", *(strips + i * size for i in range(4))) + struct.pack("<4I", *[size] * 4)
    planes = (pixels.astype("<u2") * 257).transpose(2, 0, 1).tobytes()
    (HERE / name).write_bytes(data + planes + profile)


def save_jxr_with_profile(name, data, profile):
    """Moves the list of the tags to the end of the file and adds the tag of the profile."""
    data += bytes(len(data) % 2)
    start = struct.unpack("<I", data[4:8])[0]
    count = struct.unpack("<H", data[start : start + 2])[0]
    tags = [data[start + 2 + i * 12 :][:12] for i in range(count)] + [struct.pack("<HHII", 0x8773, 7, len(profile), len(data))]
    tags.sort(key=lambda tag: struct.unpack("<H", tag[:2]))
    data += profile + bytes(len(profile) % 2)
    end = struct.pack("<H", len(tags)) + b"".join(tags) + bytes(4)
    (HERE / name).write_bytes(data[:4] + struct.pack("<I", len(data)) + data[8:] + end)


def save_jp2_with_profile(name, pixels, profile):
    """Replaces the box of the color space."""
    stream = io.BytesIO()
    Image.fromarray(pixels, "CMYK" if pixels.shape[2] == 4 else None).save(stream, "JPEG2000")
    data = stream.getvalue()
    header = data.index(b"jp2h") - 4
    start = data.index(b"colr") - 4
    old = struct.unpack(">I", data[start : start + 4])[0]
    box = struct.pack(">I", 11 + len(profile)) + b"colr" + bytes([2, 0, 0]) + profile
    size = struct.unpack(">I", data[header : header + 4])[0] - old + len(box)
    (HERE / name).write_bytes(data[:header] + struct.pack(">I", size) + data[header + 4 : start] + box + data[start + old :])


def save_xcf(name, image, version, compression, precision=None, dtype=np.uint8):
    """Stores one layer of a GIMP file. The compression is 0 for none, 1 for runs and 2 for zlib."""
    pixels = np.asarray(image)
    height, width, channels = pixels.shape
    if np.dtype(dtype).kind == "u":
        pixels = pixels.astype(dtype) * (np.iinfo(dtype).max // 255)
    else:
        colors = pixels / 255
        pixels = np.where(colors <= 0.04045, colors / 12.92, ((colors + 0.055) / 1.055) ** 2.4).astype(dtype)
    size = channels * pixels.itemsize
    raw = pixels.astype(pixels.dtype.newbyteorder(">" if version >= 12 else "<")).tobytes()
    if compression == 2:
        raw = zlib.compress(raw)
    if compression == 1:
        long = struct.pack(">BH", 128, width * height)
        raw = b"".join(long + raw[plane::size] for plane in range(size))
    offset = ">Q" if version >= 11 else ">I"
    step = struct.calcsize(offset)
    start = b"gimp xcf " + (b"v%03d" % version if version else b"file") + b"\0" + struct.pack(">III", width, height, 0)
    if precision is not None:
        start += struct.pack(">I", precision)
    start += struct.pack(">IIBII", 17, 1, compression, 0, 0)
    layer = len(start) + 3 * step
    content = struct.pack(">IIII", width, height, channels - 3, 2) + b"a\0" + struct.pack(">II", 0, 0)
    hierarchy = layer + len(content) + 2 * step
    level = hierarchy + 12 + 2 * step
    tile = level + 8 + 2 * step
    start += struct.pack(offset, layer) + bytes(2 * step) + content + struct.pack(offset, hierarchy) + bytes(step)
    start += struct.pack(">III", width, height, size) + struct.pack(offset, level) + bytes(step)
    start += struct.pack(">II", width, height) + struct.pack(offset, tile) + bytes(step)
    (HERE / name).write_bytes(start + raw)


def run(*command):
    subprocess.run([str(c) for c in command], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)


opaque, clear = pattern(61, 47), pattern(61, 47, alpha=True)
other = Image.new("RGB", opaque.size, (255, 0, 255))


def save(name, image=opaque, **options):
    image.save(HERE / name, **options)


save("opaque.jpg", quality=95, subsampling=0)
save("opaque.png")
save("alpha.png", clear)
save("lossy.webp", quality=95)
save("lossless.webp", lossless=True)
save("alpha.webp", clear, lossless=True, exact=True)
save("animation.webp", save_all=True, append_images=[other], lossless=True, duration=100)
save("opaque.jxl", lossless=True)
save("alpha.jxl", clear, lossless=True)
save("opaque.jp2")
save("alpha.jp2", clear)
save("gray.jp2", opaque.convert("L"))
save("cmyk.jp2", opaque.convert("CMYK"))
save("tiles.j2k", tile_size=(32, 32), irreversible=True, quality_mode="dB", quality_layers=[30, 45])
save("opaque.pcx")
# Pillow enlarges the picture to 1024 × 1024, so this writes the only entry.
icon = io.BytesIO()
pattern(128, 128).save(icon, "PNG")
icon = b"ic07" + struct.pack(">I", len(icon.getvalue()) + 8) + icon.getvalue()
(HERE / "opaque.icns").write_bytes(b"icns" + struct.pack(">I", len(icon) + 8) + icon)
save("alpha.sgi", clear)
save_sgi("packed.sgi", opaque)
save("gray.pcx", opaque.convert("L"))
bits = opaque.getchannel("R").point(lambda v: 255 if v >= 128 else 0)
save("bits.pcx", bits.convert("1", dither=Image.Dither.NONE))
# A set bit of XBM is black, and Pillow stores white as a set bit.
save("bits.xbm", bits.point(lambda v: 255 - v).convert("1", dither=Image.Dither.NONE))
(HERE / "bits.wbmp").write_bytes(bytes([0, 0, 61, 47]) + np.packbits(np.asarray(bits) > 0, axis=1).tobytes())
names = {color: f"{i:03x}" for i, color in enumerate(sorted(set(opaque.getdata())))}
rows = ["".join(names[opaque.getpixel((x, y))] for x in range(61)) for y in range(47)]
lines = [f"61 47 {len(names)} 3", *(f"{name} c #{r:02x}{g:02x}{b:02x}" for (r, g, b), name in names.items()), *rows]
(HERE / "opaque.xpm").write_text("/* XPM */\nstatic char *image[] = {\n" + ",\n".join(f'"{line}"' for line in lines) + "\n};\n")
save_psd("opaque.psd", opaque)
save_psd("alpha.psd", clear)
profiles = ImageCms.createProfile("sRGB"), ImageCms.createProfile("LAB", 5000)
lab = np.asarray(ImageCms.profileToProfile(opaque, *profiles, outputMode="LAB"))
# Pillow stores the colors a and b with a sign, and Photoshop adds 128.
save_deep_psd("lab.psd", lab ^ np.array([0, 128, 128], np.uint8), 9)
colors = np.asarray(opaque) / np.float32(255)
save_deep_psd("float.psd", np.where(colors <= 0.04045, colors / 12.92, ((colors + 0.055) / 1.055) ** 2.4), 3)
save_dng("preview.dng")
DRAWING = b"""<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20" viewBox="0 0 40 20">
<rect width="20" height="20" fill="#ff8000"/><rect x="20" width="10" height="20" fill="#0000ff" fill-opacity="0.5"/></svg>
"""
(HERE / "drawing.svgz").write_bytes(gzip.compress(DRAWING, mtime=0))
save_xcf("opaque.xcf", opaque, 0, 1)
save_xcf("alpha.xcf", clear, 11, 2, 150)
save_xcf("deep.xcf", opaque, 12, 0, 250, np.uint16)
save_xcf("float.xcf", clear.convert("RGB"), 7, 2, 600, np.float32)
jxr = imagecodecs.jpegxr_encode
(HERE / "opaque.jxr").write_bytes(jxr(np.asarray(opaque), level=1.0))
(HERE / "lossy.jxr").write_bytes(jxr(np.asarray(opaque), level=0.95))
(HERE / "alpha.jxr").write_bytes(jxr(np.asarray(clear), level=1.0, hasalpha=True))
(HERE / "gray.jxr").write_bytes(jxr(np.asarray(opaque.convert("L")), level=1.0))
(HERE / "deep.jxr").write_bytes(jxr(np.asarray(opaque).astype(np.uint16) * 257, level=1.0))
jls = imagecodecs.jpegls_encode
(HERE / "opaque.jls").write_bytes(jls(np.asarray(opaque)))
(HERE / "near.jls").write_bytes(jls(np.asarray(opaque), level=3))
(HERE / "gray.jls").write_bytes(jls(np.asarray(opaque.convert("L"))))
(HERE / "deep.jls").write_bytes(jls(np.asarray(opaque.convert("L")).astype(np.uint16) * 257))
save("opaque.heic", pattern(128, 96), quality=95)
save("lzw.tif", compression="tiff_lzw")
save("alpha.tif", clear, compression="tiff_adobe_deflate")
save("gray.tif", opaque.convert("L"), compression="packbits")
save("opaque.bmp")
# Pillow does not pad the rows of the mask, so the width must be a multiple of 32.
save("opaque.ico", pattern(64, 64), sizes=[(64, 64)], bitmap_format="bmp")
cursor = bytearray((HERE / "opaque.ico").read_bytes())
cursor[2], cursor[10:14] = 2, struct.pack("<HH", 30, 60)
(HERE / "opaque.cur").write_bytes(cursor)
save("png.ico", pattern(48, 48), sizes=[(48, 48)])
save("alpha.tga", clear, compression="tga_rle")
save("opaque.ppm")
save("opaque.qoi")
save_exr("opaque.exr", opaque)
save_exr("alpha.exr", clear)
save("opaque.gif", opaque.quantize(255, dither=Image.Dither.NONE))
save("animation.gif", opaque.quantize(255, dither=Image.Dither.NONE), save_all=True, append_images=[other.quantize(4)], duration=100)
save("turned.avif", quality=95, subsampling="4:4:4", exif=b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0")
save("mirrored.avif", quality=95, subsampling="4:4:4", exif=b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x02\0\0\0\0\0\0\0")

# A value of 6 turns the picture to the right. JPEG has a file for each value of the tag.
TAG = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0%c\0\0\0\0\0\0\0"
for value in range(2, 9):
    save(f"turned-{value}.jpg", quality=95, subsampling=0, exif=TAG % value)
save("turned.png", exif=TAG % 6)
save("turned.webp", lossless=True, exif=TAG % 6)
save("turned.tif", compression="tiff_lzw", tiffinfo={274: 6})
for value in 3, 5, 6:
    save(f"turned-{value}.heic", pattern(128, 96), quality=95, exif=TAG % value)
save_dng("turned.dng", 6)
(HERE / "deep.png").write_bytes(imagecodecs.png_encode(np.asarray(opaque).astype(np.uint16) * 257))

# The colors of these files are the pattern only after the conversion with the profile.
light = linear(np.asarray(opaque) / 255)
wide = Image.fromarray(encode(light @ SRGB @ np.linalg.inv(ADOBE)))
rgb, gray, inks = profile(b"RGB "), profile(b"GRAY"), profile(b"CMYK")
save("profile.jpg", wide, quality=95, subsampling=0, icc_profile=rgb, exif=TAG % 6)
save("profile.png", wide, icc_profile=rgb)
save("profile.webp", wide, lossless=True, icc_profile=rgb)
save("profile.tif", wide, compression="tiff_lzw", icc_profile=rgb)
# The JPEG XL plugin of Pillow does not store the profile.
run("cjxl", "-d", "0", HERE / "profile.png", HERE / "profile.jxl")
save("profile.avif", wide, quality=95, subsampling="4:4:4", icc_profile=rgb)
save_jp2_with_profile("profile.jp2", np.asarray(wide), rgb)
resource = b"8BIM" + struct.pack(">HHI", 1039, 0, len(rgb)) + rgb
save_psd("profile.psd", wide, resources=b"8BIM" + struct.pack(">H", 1005) + b"\x02ab\0" + struct.pack(">I", 1) + b"x\0" + resource)
larger = linear(np.asarray(pattern(128, 96)) / 255)
save("profile.heic", Image.fromarray(encode(larger @ SRGB @ np.linalg.inv(ADOBE))), quality=95, icc_profile=rgb)
# libpng applies the gamma of this file when the decoder leaves it there.
data = (HERE / "profile.png").read_bytes()
gamma = b"gAMA" + struct.pack(">I", round(100000 / GAMMA))
(HERE / "gamma.png").write_bytes(data[:33] + struct.pack(">I", 4) + gamma + struct.pack(">I", zlib.crc32(gamma)) + data[33:])
alpha = np.concatenate([np.asarray(wide), np.asarray(clear)[..., 3:]], -1)
save("profile-alpha.png", Image.fromarray(alpha), icc_profile=rgb)
gray_light = linear(np.asarray(opaque.convert("L")) / 255)
save("profile-gray.png", Image.fromarray(encode(gray_light)), icc_profile=gray)
save("profile-gray.jpg", Image.fromarray(encode(gray_light)), quality=95, icc_profile=gray)
save("inks.jpg", opaque.convert("CMYK"), quality=95, subsampling=0)
paper = np.concatenate([255 - encode(light), np.zeros((47, 61, 1), np.uint8)], -1)
save("profile-inks.jpg", Image.fromarray(paper, "CMYK"), quality=95, subsampling=0, icc_profile=inks)
save_jp2_with_profile("profile-inks.jp2", paper, inks)
resource = b"8BIM" + struct.pack(">HHI", 1039, 0, len(inks)) + inks
# Photoshop stores the light that the inks leave.
save_psd("profile-inks.psd", 255 - paper, mode=4, resources=resource)

save("profile-inks.tif", Image.fromarray(paper, "CMYK"), compression="tiff_lzw", icc_profile=inks)
save_tiff_inks("profile-inks-deep.tif", paper, inks)
save_jxr_with_profile("profile.jxr", jxr(np.asarray(wide), level=1.0), rgb)
save_jxr_with_profile("profile-inks.jxr", jxr(paper, level=1.0, photometric="cmyk"), inks)
# The TV decodes only HEIC files with 8 bits, so there is no HDR file.
colors = (larger @ DISPLAY_P3.T).clip(0, 1)
colors = np.where(colors <= 0.0031308, colors * 12.92, 1.055 * colors ** (1 / 2.4) - 0.055)
numbers = {"color_primaries": 12, "transfer_characteristics": 13, "matrix_coefficients": 6, "full_range_flag": 1}
save("wide.heic", Image.fromarray(np.round(colors * 255).astype(np.uint8)), quality=95, **numbers)

with tempfile.TemporaryDirectory() as folder:
    source = Path(folder) / "opaque.png"
    opaque.save(source)
    clear_source = Path(folder) / "alpha.png"
    clear.save(clear_source)
    large = Path(folder) / "large.png"
    pattern(256, 200).save(large)
    blocks = Path(folder) / "blocks.png"
    pattern(64, 48).save(blocks)
    run("magick", blocks, "-define", "dds:compression=dxt5", "-define", "dds:mipmaps=0", HERE / "opaque.dds")
    run("magick", clear_source, f"FF:{HERE / 'alpha.ff'}")
    run("magick", source, HERE / "opaque.hdr")
    avif = ("avifenc", "--speed", "4", "--min", "0", "--max", "8")
    run(*avif, "--yuv", "420", "--depth", "8", source, HERE / "420.avif")
    run(*avif, "--yuv", "422", "--depth", "10", "--cicp", "1/13/9", "--range", "limited", source, HERE / "422-10bit-limited.avif")
    run(*avif, "--yuv", "444", "--depth", "12", source, HERE / "444-12bit.avif")
    run("avifenc", "--lossless", source, HERE / "lossless.avif")
    run(*avif, "--yuv", "444", clear_source, HERE / "alpha.avif")
    run(*avif, "--yuv", "444", "--premultiply", clear_source, HERE / "premultiplied.avif")
    run(*avif, "--yuv", "444", "--grid", "2x2", large, HERE / "grid.avif")
    second = Path(folder) / "second.png"
    other.save(second)
    run(*avif, "--yuv", "444", source, second, HERE / "animation.avif")
    for transfer, number, name in ("pq", 16, "PeQ"), ("hlg", 18, "HLG"):
        source = Path(folder) / f"{transfer}.png"
        source.write_bytes(imagecodecs.png_encode(hdr(opaque, transfer)))
        run(*avif, "--yuv", "444", "--depth", "10", "--cicp", f"9/{number}/9", source, HERE / f"hdr-{transfer}.avif")
        color = f"color_space=RGB_D65_202_Rel_{name}"
        run("cjxl", "-d", "0", "-x", color, source, HERE / f"hdr-{transfer}.jxl")
        # libjxl 0.6 of the TV gives wrong colors for lossy files with HLG.
        if transfer == "pq":
            run("cjxl", "-d", "0.1", "-x", color, source, HERE / "hdr-pq-lossy.jxl")
    source = Path(folder) / "p3.png"
    colors = (linear(np.asarray(opaque) / 255) @ DISPLAY_P3.T).clip(0, 1)
    colors = np.where(colors <= 0.0031308, colors * 12.92, 1.055 * colors ** (1 / 2.4) - 0.055)
    source.write_bytes(imagecodecs.png_encode(np.round(colors * 65535).astype(np.uint16)))
    run(*avif, "--yuv", "444", "--depth", "10", "--cicp", "12/13/6", source, HERE / "wide.avif")
