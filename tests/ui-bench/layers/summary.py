#!/usr/bin/env python3
"""Print one CSV row per launch and phase from the run directories of run.sh."""
import csv
import re
import sys
from pathlib import Path

FIELDS = "run order backend phase mhz first_ms cpu_ms work_ms submit_ms p50_ms p95_ms over30 rss_mib".split()


def clock(path):
    rows = re.findall(r"^(\d{6,7}) (\d+)$", path.read_text(errors="replace"), re.M)
    return {int(khz): int(ticks) for khz, ticks in rows}


def mean_mhz(before, after):
    # The window covers the warm-up and both phases, so it is not exact for one phase.
    spent = {khz: after[khz] - before.get(khz, 0) for khz in after}
    total = sum(spent.values())
    return round(sum(khz * n for khz, n in spent.items()) / total / 1000) if total else ""


def rows(run):
    logs = sorted(run.glob("*.log"), key=lambda p: int(p.name.split("-")[0]))
    for log in logs:
        order, backend = log.stem.split("-", 1)
        mhz = mean_mhz(clock(log.with_suffix(".windows")), clock(log))
        text = log.read_text(errors="replace")
        first = int(re.search(r"layers first_us=(\d+)", text)[1])
        for line in re.findall(r"layers (phase=.*)", text):
            v = dict(item.split("=") for item in line.split())
            frames = int(v["frames"])
            per_frame = {f"{k}_ms": round(int(v[f"{k}_us"]) / frames / 1000, 2) for k in ("cpu", "work", "submit")}
            yield {
                "run": run.name,
                "order": order,
                "backend": backend,
                "phase": v["phase"],
                "mhz": mhz,
                "first_ms": round(first / 1000),
                **per_frame,
                "p50_ms": round(int(v["p50_us"]) / 1000, 1),
                "p95_ms": round(int(v["p95_us"]) / 1000, 1),
                "over30": v["over30"],
                "rss_mib": round(int(v["rss_kib"]) / 1024, 1),
            }


out = csv.DictWriter(sys.stdout, FIELDS, lineterminator="\n")
out.writeheader()
for arg in sys.argv[1:]:
    out.writerows(rows(Path(arg)))
