"""Summarize one directory printed by cards/run.sh, with frame and key weighting."""

import json
from pathlib import Path
import re
from statistics import mean, median
import sys


def intervals(values):
    return dict(gaps=len(values), late=sum(g > 30 for g in values),
                median_gap_ms=round(median(values), 2) if values else None)


def summarize(path):
    log = (path / "keys.log").read_text()
    rss = re.search(r"VmRSS:\s+(\d+)", log)
    if not rss:
        raise ValueError(f"No memory measurement in {path}")
    result = {"rss_kib": int(rss[1])}
    samples = [path / f"{name}.log" for name in ("cold1", "warm1", "cold2", "warm2")]
    samples = [p for p in samples if p.exists()]
    if samples and len(samples) != 4:
        raise ValueError(f"Incomplete startup samples in {path}")
    for name in ("Checks.dll", "libchecks.so", "libgles_cards.so"):
        artifact = path / name
        if artifact.exists():
            result["bytes"] = artifact.stat().st_size
            if (path / "card.edj").exists():
                result["bytes"] += (path / "card.edj").stat().st_size
            break
    if 'rendered id=' in log:
        gaps = re.findall(r'interval id=(\d+) ms=([\d.]+)', log)
        if gaps:
            if {int(i) for i, _ in gaps} != set(range(1, 13)):
                raise ValueError(f"Incomplete animation sampling in {path}")
            result.update(intervals([float(ms) for _, ms in gaps]))
        for stage in ('rendered', 'presented'):
            pattern = rf'{stage} id=(\d+) card=(\d+) ms=([\d.]+)'
            rows = re.findall(pattern, log)
            if [(int(i), int(c)) for i, c, _ in rows] != list(enumerate(map(int, "0123210123210"))):
                raise ValueError(f"Bad {stage} sequence in {path}")
            result[stage + "_key_ms"] = round(mean(float(row[2]) for row in rows[1:]), 2)
            result[stage + "_starts_ms"] = [
                float(re.findall(pattern, p.read_text())[0][2]) for p in samples
            ]
        return result
    if '{"mode":' in log:
        data = json.loads(log[log.index('{"mode":'):])
        if "error" in data:
            raise ValueError(data["error"])
        widget = path / (data["mode"] + ".wgt")
        if widget.exists():
            result["bytes"] = widget.stat().st_size
        if [key[0] for key in data['keys']] != list(map(int, "123210123210")):
            raise ValueError(f"Bad {data['mode']} sequence in {path}")
        result.update(mode=data['mode'], starts_ms=[round(json.loads(p.read_text())['first'], 2) for p in samples],
                      key_ms=round(mean(key[1] for key in data['keys']), 2),
                      **intervals(data['gaps']))
        return result
    for state in ("cold1", "warm1", "cold2", "warm2"):
        sample = path / (state + ".log")
        if sample.exists():
            result[state + "_ms"] = int(re.findall(r"(?:first frame after |first_ms=)(\d+)", sample.read_text())[-1])
    if "cards first_ms" in log:
        trace = log.partition("cards key=")[2]
        if re.findall(r"selected=(\d+)", trace) != list("123210123210"):
            raise ValueError("Unexpected card sequence")
        latency = [int(x) / 1000 for x in re.findall(r"latency_us=(\d+)", trace)]
        render = [int(x) / 1000 for x in re.findall(r"render_us=(\d+)", trace)]
        gaps = [int(x) for x in re.findall(r"gap_us=(\d+)", trace)]
        result.update(frames=len(render), render_ms=round(mean(render), 3),
                      **intervals([us / 1000 for us in gaps]))
    else:
        latency = []
        for n, ms in re.findall(r"(\d+) keys, from key to shown frame ([\d.]+) ms", log):
            latency.extend([float(ms)] * int(n))
        frames = late = gaps = 0
        work = swap = 0.0
        for line in log.splitlines():
            match = re.search(r"(\d+) frames in .*work ([\d.]+) ms, then present ([\d.]+) ms; (\d+) of (\d+)", line)
            if match and int(match[5]):  # Exclude the standalone first frame.
                n = int(match[1])
                frames += n
                work += n * float(match[2])
                swap += n * float(match[3])
                late += int(match[4])
                gaps += int(match[5])
        if not frames:
            raise ValueError(f"No animated frames in {path}")
        result.update(frames=frames, work_ms=round(work / frames, 3), swap_ms=round(swap / frames, 3),
                      gaps=gaps, late=late)
    if len(latency) != 12:
        raise ValueError(f"Expected 12 key measurements, got {len(latency)}")
    result.update(keys=len(latency), key_ms=round(mean(latency), 2))
    return result


if __name__ == "__main__":
    if sys.argv[1:2] == ["--json"]:
        runs = dict(arg.split("=", 1) for arg in sys.argv[2:])
        print(json.dumps({name: summarize(Path(path)) for name, path in runs.items()}, indent=2))
    else:
        for directory in sys.argv[1:]:
            print(directory, json.dumps(summarize(Path(directory)), indent=2))
