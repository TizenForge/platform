"""Makes `layers.xcf` with GIMP 3, and `layers.tga` with the picture that GIMP shows for it. Run in this folder:

gimp-console -idf --batch-interpreter python-fu-eval -b "exec(open('layers.py').read())" --quit
"""

import struct

import gi

gi.require_version("Gegl", "0.4")
gi.require_version("Gimp", "3.0")
from gi.repository import Gegl, Gimp, Gio

Mode = Gimp.LayerMode


def fill(drawable, width, height, format, color):
    pixels = bytes(value for y in range(height) for x in range(width) for value in color(x, y))
    buffer = drawable.get_buffer()
    buffer.set(Gegl.Rectangle.new(0, 0, width, height), format, pixels)
    buffer.flush()


def add(image, size, offset, opacity, mode, color, mask=False, group=None):
    layer = Gimp.Layer.new(image, "layer", *size, Gimp.ImageType.RGBA_IMAGE, opacity, mode)
    image.insert_layer(layer, group, 0)
    layer.set_offsets(*offset)
    fill(layer, *size, "R'G'B'A u8", color)
    if mask:
        layer.add_mask(layer.create_mask(Gimp.AddMaskType.WHITE))
        fill(layer.get_mask(), *size, "Y' u8", lambda x, y: [x * 255 // (size[0] - 1)])


def add_group(image, opacity, mode):
    group = Gimp.GroupLayer.new(image, "group")
    image.insert_layer(group, None, 0)
    group.set_opacity(opacity)
    group.set_mode(mode)
    return group


image = Gimp.Image.new(90, 70, Gimp.ImageBaseType.RGB)
add(image, (90, 70), (0, 0), 100, Mode.NORMAL, lambda x, y: [x * 2, y * 3, 200, 255 if x < 70 else 120])
add(image, (80, 12), (5, -4), 90, Mode.MULTIPLY, lambda x, y: [x * 3, 160, 90, 255])
add(image, (80, 8), (5, 8), 100, Mode.OVERLAY, lambda x, y: [x * 3, 60, 90, 200], mask=True)
add(image, (80, 8), (20, 16), 100, Mode.SCREEN_LEGACY, lambda x, y: [x * 3, 60, 90, 200])
add(image, (80, 8), (5, 24), 100, Mode.LCH_COLOR, lambda x, y: [250, x * 2, 20, 255])
add(image, (80, 8), (5, 32), 70, Mode.HSL_COLOR, lambda x, y: [20, x * 2, 250, 255])
group = add_group(image, 60, Mode.PASS_THROUGH)
add(image, (70, 12), (5, 40), 100, Mode.DIFFERENCE, lambda x, y: [x * 3, 60, 90, 255], group=group)
add(image, (30, 14), (50, 42), 100, Mode.NORMAL, lambda x, y: [255, 255, y * 10, 255], group=group)
group = add_group(image, 80, Mode.ADDITION)
add(image, (70, 10), (5, 56), 100, Mode.NORMAL, lambda x, y: [x * 3, 60, 90, 255], group=group)
add(image, (30, 12), (50, 56), 50, Mode.NORMAL, lambda x, y: [0, 255, 0, 255], group=group)

file = Gio.File.new_for_path("layers.xcf")
Gimp.file_save(Gimp.RunMode.NONINTERACTIVE, image, file, None)
image = Gimp.file_load(Gimp.RunMode.NONINTERACTIVE, file)
visible = Gimp.Layer.new_from_visible(image, image, "visible")
image.insert_layer(visible, None, 0)
pixels = bytearray(visible.get_buffer().get(Gegl.Rectangle.new(0, 0, 90, 70), 1.0, "R'G'B'A u8", Gegl.AbyssPolicy.NONE))
# TGA has the blue color first.
pixels[0::4], pixels[2::4] = pixels[2::4], pixels[0::4]
with open("layers.tga", "wb") as file:
    file.write(struct.pack("<3B5x4H2B", 0, 0, 2, 0, 0, 90, 70, 32, 0x28) + pixels)
