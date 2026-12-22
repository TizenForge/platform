"""Summarize firmware PNG selection using a per-asset median from each run."""
import csv
import sys
from itertools import groupby

with open(sys.argv[1]) as source:
    rows = [tuple(map(int, row)) for row in list(csv.reader(source))[1:]]
for launch, group in groupby(rows, key=lambda row: row[0]):
    assets = list(group)
    if not all(row[-1] for row in assets):
        raise ValueError(f"pixel mismatch in run {launch}")
    print(f"Launch {launch}, {len(assets)} assets")
    for low, high in [(0, 5), (5, 10), (10, float("inf"))]:
        times = [(a, b) for _, _, c, p, n, a, b, _ in assets if low * c * p <= 100 * n < high * c * p]
        print(f"{low}–{high}% Rust wins {sum(b < a for a, b in times)}/{len(times)}")
    for cutoff in [0, 5, 10, float("inf")]:
        total = sum(b if 100 * n < cutoff * c * p else a for _, _, c, p, n, a, b, _ in assets)
        print(f"{cutoff}% summed medians {total / 1000:.2f} ms")
