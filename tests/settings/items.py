#!/usr/bin/env python3
"""Checks items.json, the facts of each item of the settings menu, and writes docs/tv-settings-items.md from it.
`items.py --check` only compares the page."""
import json
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
PAGE = HERE.parents[1] / "docs/tv-settings-items.md"
COLUMNS = {"does": "Function", "service": "Service", "read": "Read", "write": "Write", "event": "Event", "rights": "Rights",
           "disabled": "Disabled", "effects": "Side effects", "reason": "Reason of the group", "proof": "Proof"}
GROUPS = {"api": "Our API", "samsung": "Samsung's screen", "never": "Not for an app", "hidden": "Hidden"}
SECTIONS = ["picture", "sound", "connection", "broadcasting", "system", "support"]

items = json.loads((HERE / "items.json").read_text())


def section(name):
    seen = set()
    while name not in SECTIONS and name not in seen:
        seen.add(name)
        name = items.get(name, {}).get("page", "")
    return name


def cell(text):
    return text.replace("|", "\\|").replace("<", "&lt;").replace("*", "\\*").replace("_", "\\_")


def row(name, item):
    title = f"`{name}`" + (f"<br>{cell(item['name'])}" if item["name"] else "")
    texts = [item["hidden"] + " " + item[column] if column == "disabled" and "hidden" in item else item[column] for column in COLUMNS]
    return "| " + " | ".join([title, item["control"], GROUPS[item["class"]] + (", hidden" if not item["visible"] and item["class"] != "hidden" else ""), *map(cell, texts)]) + " |"


empty = [f"{name}: {column}" for name, item in items.items() for column in ["class", *COLUMNS] if not item[column].strip()]
wrong = [name for name, item in items.items() if item["class"] not in GROUPS or item["class"] == "hidden" and item["visible"]]
if empty or wrong:
    sys.exit(f"empty cells: {empty}, wrong groups: {wrong}")

out = [
    "# The items of the settings menu", "",
    "`tests/settings/items.py` makes this page from `tests/settings/items.json`. Do not edit it. [The settings menu of the TV](tv-settings.md)"
    " describes the API, the rules and the tests.", "",
    "All facts are for the S90C with Tizen 7 on 2026-12-22. The column Proof says if a fact is measured, read in the code or not tested."
    " \"Bench\" is a run of the Samsung provider library in qemu with a fake TV below it. The groups are:", "",
    "- \"Our API\": `TvSetting` or a typed call does it.",
    "- \"Samsung's screen\": only the Samsung menu does it. `TvSetting::open` opens it.",
    "- \"Not for an app\": an app must not do it.",
    "- \"Hidden\": the Samsung menu does not show the item on this TV. The other groups have the word \"hidden\" for such an item when its code was read.", "",
    "| Section | " + " | ".join(GROUPS.values()) + " |", "|---" * (len(GROUPS) + 1) + "|",
]
parts = {name: {} for name in ["", *SECTIONS]}
for name, item in items.items():
    parts[section(name)][name] = item
for name, part in parts.items():
    counts = [sum(item["class"] == group for item in part.values()) for group in GROUPS]
    out.append(f"| {name or 'main menu'} | " + " | ".join(map(str, counts)) + " |")
controls = {name: item for name, item in items.items()
            if item["visible"] and item["class"] == "api" and item["control"] in ("switch", "choice", "slider")}
untested = [name for name, item in controls.items() if not any(text in item["proof"] for text in ("rite measured", "Measured with"))]
out += ["", "## Controls without a write test", "",
        f"`TvSetting::set` has a write test for {len(controls) - len(untested)} of the {len(controls)} visible switches, choices and sliders of our API."
        f" These {len(untested)} have none, by page:", ""]
for page in dict.fromkeys(items[name]["page"] for name in untested):
    out.append(f"- `{page}`: " + ", ".join(f"`{name}`" for name in untested if items[name]["page"] == page))
for name, part in parts.items():
    out += ["", f"## {(name or 'main menu').capitalize()}", "", "| Item | Control | Group | " + " | ".join(COLUMNS.values()) + " |",
            "|---" * (len(COLUMNS) + 3) + "|"]
    out += [row(item, part[item]) for item in part]
text = "\n".join(out) + "\n"
if "--check" in sys.argv:
    if PAGE.read_text() != text:
        sys.exit(f"{PAGE} is old: run tests/settings/items.py")
else:
    PAGE.write_text(text)
print(f"{len(items)} items, no empty cell")
