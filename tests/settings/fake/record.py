#!/usr/bin/env python3
"""Makes menu.json for the fake service from a scan of the TV and its menu files: record.py <scan.json> <folder with jsons>.
The names of the devices of the owner become samples."""
import json, os, sys

SAMPLES = {"devicename": ("0", "Samsung TV", [["0", "Samsung TV", True, True], ["1", "User Input", True, True]]),
           "soundoutput": ("0", "TV Speaker", [["0", "TV Speaker", True, True], ["5", "Sample Headphones (Bluetooth)", True, True]])}
scan = json.load(open(sys.argv[1]))
definitions = {}
for folder in ("tv", "nonsmartmonitor", "htv"):
    path = os.path.join(sys.argv[2], folder)
    for name in sorted(os.listdir(path)) if os.path.isdir(path) else []:
        for item, definition in json.load(open(os.path.join(path, name))).get("menuitems", {}).items():
            definitions.setdefault((name.removesuffix(".json"), item), definition)
items = {}
for item, old in scan.items():
    if old.get("hidden"):
        continue
    new = {"name": old["name"] or "", "enabled": bool(old["e"])}
    if old["ch"]:
        new["children"] = [child for child in old["ch"] if child in scan and not scan[child].get("hidden")]
    if old["value"] is not None:
        new["value"] = old["value"]
    if old["vname"] is not None:
        new["text"] = old["vname"]
    if old["range"]:
        new["range"] = old["range"]
    if isinstance(old.get("opts"), list):
        new["options"] = [list(option) for option in old["opts"] if option[2]]
    if item in SAMPLES:
        new["value"], new["text"], new["options"] = SAMPLES[item]
    for parent in (p for p, page in scan.items() if item in page.get("ch", [])):
        definition = definitions.get((parent, item))
        if definition is None:
            print("no definition:", parent, item, file=sys.stderr)
            continue
        part = {key: definition[key] for key in ("pinprompt",) if key in definition}
        style = definition.get("setting-ui", {}).get("style") if isinstance(definition.get("setting-ui"), dict) else None
        if style is not None:
            part["setting-ui"] = {"style": style}
        new.setdefault("pages", {})[parent] = part
    items[item] = new
json.dump(items, sys.stdout, ensure_ascii=False, indent=0, separators=(",", ":"))
