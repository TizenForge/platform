"""Summarize tizenforge run JSON files. Reject crashes even if they logged a sample."""

import json
from pathlib import Path
import re
import sys

print("run           first ms    fps   CPU ms/frame   p95 ms   RSS MiB")
for path in sorted(Path(sys.argv[1]).glob("*.json"), key=lambda p: int(p.stem.split("-")[0])):
    run = json.loads(path.read_text())
    if run["exit_code"] != 0 or run["ended"] != "itself":
        sys.exit(f"Check {path} for an abnormal exit")
    log = "\n".join(line for line in run["log"] if " INFO bench " in line)
    data = {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", log)}
    frames = data["frames"]
    print(
        f"{path.stem:12} {data['first_ms']:9} {frames * 1e6 / data['wall_us']:6.1f}"
        f" {data['cpu_us'] / frames / 1000:14.2f} {data['p95_us'] / 1000:8.2f}"
        f" {data['rss_kib'] / 1024:9.1f}"
    )
