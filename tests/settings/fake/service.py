#!/usr/bin/env python3
"""settings_service.message with the recorded answers of a TV, on the bus of DBUS_SYSTEM_BUS_ADDRESS. The first argument is a
folder for the menu files."""
import asyncio, json, os, sys
from dbus_fast import BusType
from dbus_fast.aio import MessageBus
from dbus_fast.service import ServiceInterface, dbus_method

here = os.path.dirname(os.path.abspath(__file__))
items = json.load(open(os.path.join(here, "menu.json")))
rules = json.load(open(os.path.join(here, "rules.json")))
conditions = {item: needs for group, needs in rules["enabled_if"].items() for item in group.split()}
parents = {child: item for item, data in items.items() for child in data.get("children", [])}


def path(item):
    above = []
    while item != "mainmenu":
        above.insert(0, item)
        item = parents[item]
    return ["mainmenu"] + above if above else []


def enabled(item):
    needs = conditions.get(item)
    children = items[item].get("children", [])
    # A page without a rule follows its items.
    if needs is None and any(touched & conditions.get(child, {}).keys() for child in children):
        return any(enabled(child) for child in children)
    if needs is None or not touched & needs.keys():
        return items[item]["enabled"]
    return all(items[other]["value"] in values for other, values in needs.items())


# The recording has the states of the TV. A rule counts only after a change of an item that it names.
touched = set()


def change(item, value):
    data = items[item]
    data["value"] = value
    names = {option[0]: option[1] for option in data.get("options", [])}
    data["text"] = names.get(value, value)
    touched.add(item)
    for other, value in rules["also_sets"].get(f"{item}={value}", {}).items():
        change(other, value)


def answer(method, data):
    item, value = data["menuID"], data.get("Value")
    known = items.get(item)
    # The TV gives a success for the state of an unknown item.
    if known is None:
        return False if method.endswith(("Visible", "Enable")) else True if method == "SetItemValue" else None
    option = next((option for option in known.get("options", []) if option[0] == value), None)
    match method:
        case "GetItemChildList":
            return "".join(child + "//" for child in known.get("children", [])) or None
        case "GetItemPath":
            return "".join(page + "//" for page in path(item))
        case "GetItemDisplayName":
            return known["name"]
        case "GetItemValue":
            return known.get("value")
        case "GetItemValueName":
            return known.get("text")
        case "GetItemDataList":
            return "".join(f"{option[0]}=={option[1]}//" for option in known.get("options", [])) or None
        case "GetItemVisible" | "GetItemPathVisible":
            return True
        case "GetItemEnable":
            return enabled(item)
        case "GetItemPathEnable":
            return all(enabled(page) for page in path(item))
        case "GetItemDataVisible" | "GetItemDataEnable":
            return option is not None and option[2 if method == "GetItemDataVisible" else 3]
        case "SetItemValue":
            change(item, value)
            return True
    return None


class Settings(ServiceInterface):
    @dbus_method()
    def SendMessage(self, name: "s", number: "u", sender: "s", body: "s") -> "suss":
        request = json.loads(body)
        reply = {"call_api_success": True}
        if request["method"] == "GetItemMinMaxStepValue":
            numbers = items.get(request["data"]["menuID"], {}).get("range")
            reply |= dict(zip(("return_min", "return_max", "return_step"), numbers)) if numbers else {"call_api_success": False}
        else:
            reply["return_data"] = answer(request["method"], request["data"])
            reply["call_api_success"] = reply["return_data"] is not None
        return [name, number, sender, json.dumps(reply)]


async def main():
    pages = {}
    for item, data in items.items():
        for page, definition in data.get("pages", {}).items():
            pages.setdefault(page, {})[item] = definition
    os.makedirs(sys.argv[1], exist_ok=True)
    for page, definitions in pages.items():
        json.dump({"menuitems": definitions}, open(os.path.join(sys.argv[1], page + ".json"), "w"))
    bus = await MessageBus(bus_type=BusType.SYSTEM).connect()
    bus.export("/settings_service/message", Settings("settings_service.message"))
    await bus.request_name("settings_service.message")
    print("ready", flush=True)
    try:
        await bus.wait_for_disconnect()
    except EOFError:
        pass  # The script stopped the bus.


asyncio.run(main())
