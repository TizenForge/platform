"""Align app phases and S90C display events on CLOCK_MONOTONIC."""

import argparse
import csv
import re
from collections import Counter
from pathlib import Path
from statistics import median


def trace(path):
    lines = path.read_text().splitlines()
    count = re.search(r"entries-in-buffer/entries-written: (\d+)/(\d+)", "\n".join(lines[:10]))
    events = [line for line in lines if line and not line.startswith("#")]
    if not count or count[1] != count[2] or len(events) != int(count[1]):
        raise ValueError(f"{path}: incomplete or overwritten trace")
    pending = Counter()
    flips, gpu = [], []
    launch = None
    for line in events:
        stamp = re.search(r"(\d+)\.(\d{6}): ", line)
        at = int(stamp[1] + stamp[2])
        if line.endswith(": launch"):
            launch = at
        if "gpu_kib=" in line:
            gpu.append((at, int(line.split("gpu_kib=")[1])))
        match = re.search(r"drm_vblank_event_(queued|delivered): file=(\w+), crtc=0, seq=(\d+)", line)
        if not match:
            continue
        key = match[2], match[3]
        if match[1] == "queued":
            pending[key] += 1
        elif pending[key]:
            pending[key] -= 1
        elif not flips or at - flips[-1] > 1000:
            # S90C page flips deliver an event without a corresponding vblank wait.
            flips.append(at)
    if launch is None or not flips:
        raise ValueError(f"{path}: missing launch or display events")
    return launch, flips, gpu


def system(path):
    """The temperature and cpufreq samples that the runner writes each second."""
    samples = []
    for line in path.read_text().splitlines():
        if ": sys " not in line:
            continue
        stamp = re.search(r"(\d+)\.(\d{6}): ", line)
        fields = dict(pair.split("=", 1) for pair in line.split(": sys ", 1)[1].split())
        state = {int(f): int(t) for f, t in (p.split(":") for p in fields.pop("tis").strip(",").split(","))}
        samples.append((int(stamp[1] + stamp[2]), {k: int(v) for k, v in fields.items()}, state))
    return samples


def cpu_fields(samples, begin, end):
    inside = [s for s in samples if begin <= s[0] < end]
    if len(inside) < 2:
        return dict(cpu_mhz_avg="", cpu_mhz_max_limit="", temp_c_max="", tmu_max="")
    first, last = inside[0][2], inside[-1][2]
    spent = {f: last[f] - first.get(f, 0) for f in last}
    total = sum(spent.values())
    return dict(
        cpu_mhz_avg=round(sum(f * t for f, t in spent.items()) / total / 1000) if total else "",
        cpu_mhz_max_limit=min(s[1]["max_khz"] for s in inside) // 1000,
        temp_c_max=max(s[1]["temp"] for s in inside),
        tmu_max=max(s[1]["tmu"] for s in inside),
    )


def phases(folder):
    launch, flips, gpu = trace(folder / "display.trace")
    samples = system(folder / "display.trace")
    header, *passes = [
        {k: int(v) for k, v in (pair.split("=") for pair in line.split())}
        for line in (folder / "media.log").read_text().splitlines()
    ]
    if [p["phase"] for p in passes] != list(range(6)):
        raise ValueError(f"{folder}: missing phases")
    setup = header["start"] + header["setup_us"]
    if not launch <= setup < passes[0]["begin"]:
        raise ValueError("app and trace clocks disagree")
    for p in passes:
        begin, end = p["begin"], p["end"]
        shown = [t for t in flips if begin <= t < end]
        gaps = sorted(b - a for a, b in zip(shown, shown[1:]))
        memory = [v for t, v in gpu if begin <= t < end]
        yield dict(
            backend=folder.name,
            phase=p["phase"],
            launch_setup_us=setup - launch,
            setup_us=header["setup_us"],
            **{k: header[k] for k in ("first_art_us",) if k in header},
            elapsed_us=end - begin,
            cpu_us=p["cpu_us"],
            rss_kib=p["rss"],
            hwm_kib=p["peak"],
            mali_max_kib=max(memory, default=""),
            mali_last_kib=memory[-1] if memory else "",
            flips=len(shown),
            gap50_us=gaps[len(gaps) // 2] if gaps else "",
            gap95_us=gaps[len(gaps) * 95 // 100] if gaps else "",
            gap99_us=gaps[len(gaps) * 99 // 100] if gaps else "",
            over30=sum(g > 30000 for g in gaps),
            tick95_us=p["tick95"],
            **cpu_fields(samples, begin, end),
            **{k: p[k] for k in ("native", "direct", "decodes", "errors", "uploads", "evictions",
                                  "stale_slot_ticks", "shown_late", "late_max_us",
                                  "changes", "visible_stale", "hero_stale", "replaced",
                                  "ready50_us", "ready95_us", "ready_max_us") if k in p},
        )


def report(rows):
    display = []
    print(
        "| Backend | Launch to setup ms | Idle CPU % | Wall s first / repeat | CPU s first / repeat | RSS MiB 1 → 5 | Peak Mali MiB |"
    )
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
    for name in dict.fromkeys(r["backend"] for r in rows):
        idle, first, *warm = [r for r in rows if r["backend"] == name]

        def mid(k):
            return median(r[k] for r in warm)

        gpu = max((r["mali_max_kib"] for r in [first, *warm] if r["mali_max_kib"]), default=None)
        gpu_text = f"{gpu / 1024:.1f}" if gpu else "–"
        print(
            f'| {name} | {idle["launch_setup_us"]/1000:.0f} | {idle["cpu_us"]*100/idle["elapsed_us"]:.2f} | '
            f'{first["elapsed_us"]/1e6:.2f} / {mid("elapsed_us")/1e6:.2f} | '
            f'{first["cpu_us"]/1e6:.2f} / {mid("cpu_us")/1e6:.2f} | '
            f'{first["rss_kib"]/1024:.1f} → {warm[-1]["rss_kib"]/1024:.1f} | {gpu_text} |'
        )
        display.append(
            f'| {name} | {idle["flips"]} | {first["flips"]} / {mid("flips"):g} | '
            f'{mid("gap50_us")/1000:.1f} / {mid("gap95_us")/1000:.1f} / {mid("gap99_us")/1000:.1f} | '
            f'{mid("over30"):g} | {mid("tick95_us")/1000:.1f} |'
        )

    print(
        "\n| Backend | Idle flips | Flips first / repeat | Gap p50 / p95 / p99 ms | Gaps >30 ms | Tick p95 ms |"
    )
    print("| --- | ---: | ---: | ---: | ---: | ---: |")
    print(*display, sep="\n")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("paths", nargs="+", type=Path)
    parser.add_argument("--csv", type=Path)
    args = parser.parse_args()
    rows = []
    for path in args.paths:
        if path.is_dir():
            rows.extend(phases(path))
        else:
            with path.open() as f:
                rows.extend(
                    {k: int(v) if v.isdigit() else v for k, v in row.items()} for row in csv.DictReader(f)
                )
    if args.csv:
        with args.csv.open("w") as f:
            fields = dict.fromkeys(k for row in rows for k in row)
            writer = csv.DictWriter(f, fieldnames=fields, restval="", lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    report(rows)
