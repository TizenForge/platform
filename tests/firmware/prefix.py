"""Makes a folder for `qemu-arm -L` from the root of a firmware: prefix.py <root> <new folder>

The links of a firmware can be absolute, and qemu follows them on this computer. So this folder has links to the
resolved files. It also has the files that only a running TV has.
"""

import os
import sqlite3
import sys


def resolve(root, path):
    for _ in range(16):
        if not os.path.islink(path):
            return path
        target = os.readlink(path)
        path = root + target if target.startswith("/") else os.path.join(os.path.dirname(path), target)
    sys.exit(f"{path} is a loop of links")


root, out = (os.path.abspath(path) for path in sys.argv[1:])
for folder in ("lib", "usr/lib", "etc", "etc/config"):
    if os.path.islink(f"{out}/{folder}"):
        os.unlink(f"{out}/{folder}")
    os.makedirs(f"{out}/{folder}")
    source = resolve(root, f"{root}/{folder}")
    for name in os.listdir(source):
        target = resolve(root, f"{source}/{name}")
        if os.path.exists(target):
            os.symlink(target, f"{out}/{folder}/{name}")
# Since Tizen 8.0, some libraries are in the product partition.
product = f"{root}-product/usr/lib"
for name in os.listdir(product) if os.path.isdir(product) else ():
    if not os.path.lexists(f"{out}/usr/lib/{name}") and os.path.exists(f"{product}/{name}"):
        os.symlink(f"{product}/{name}", f"{out}/usr/lib/{name}")
os.symlink(resolve(root, f"{root}/usr/share"), f"{out}/usr/share")

# The start of all GStreamer plugins takes a minute, and some of them end the process.
os.makedirs(f"{out}/player")
plugins = "app audioconvert audiofx audioresample coreelements directvideosink mmaudiosink mmaudiosink2 mmpcmsink opus pulse pulseaudio tzappsrc volume"
for name in plugins.split():
    plugin = f"{root}/usr/lib/gstreamer-1.0/libgst{name}.so"
    if os.path.exists(plugin):
        os.symlink(resolve(root, plugin), f"{out}/player/libgst{name}.so")

# The plugin of the decoders waits for the hardware, so the tests read the names of its elements.
with open(f"{out}/etc/decoders.conf", "wb") as file:
    for config in ("gst-openmax.conf", "gst-tz-openmax.conf"):
        # The open source images of Tizen have no such file.
        for path in (f"{root}/{folder}/multimedia/{config}" for folder in ("etc", "hal/etc")):
            if os.path.exists(path):
                with open(path, "rb") as source:
                    file.write(source.read())
                break

# The libraries read the home folder of the user who runs the tests.
if os.path.lexists(f"{out}/etc/passwd"):
    os.unlink(f"{out}/etc/passwd")
with open(f"{out}/etc/passwd", "w") as file:
    file.write(f"owner:x:{os.getuid()}:{os.getgid()}::/home/owner:/bin/sh\n")

# The device tree of a model with a 4K panel. The numbers changed after Tizen 6, and Tizen 3.0 does not have it.
version = float(os.environ["TIZEN_VERSION"])
if version >= 4:
    os.makedirs(f"{out}/proc/device-tree/resource-manager")
    with open(f"{out}/proc/device-tree/resource-manager/rm_tbl_idx", "w") as file:
        file.write("21" if version < 6 else "32")

database = f"{out}/opt/dbspace/.appsvc.db"
os.makedirs(os.path.dirname(database))
with sqlite3.connect(database) as connection:
    connection.execute("CREATE TABLE appsvc (operation TEXT, mime_type TEXT, uri TEXT, pkg_name TEXT)")
    row = ("http://tizen.org/appcontrol/operation/main", "NULL", "NULL", "org.example.home")
    connection.execute("INSERT INTO appsvc VALUES (?, ?, ?, ?)", row)
