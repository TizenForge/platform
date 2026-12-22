"""Combine complete, restored gallery runs into CSV and print a Markdown comparison."""
import csv
import sys
from pathlib import Path
from statistics import median


def collect(directory):
    for path in directory.glob("[0-9]*-*.log"):
        backend = path.stem.split("-", 1)[1]
        lines = path.read_text().splitlines()
        if not lines or not lines[-1].startswith("Restored "):
            raise ValueError(f"{path} lacks the restoration check")
        (sample,) = (line for line in lines if line.startswith("steps="))
        fields = dict(pair.split("=") for pair in sample.split())
        if int(fields["steps"]) != 240:
            raise ValueError(f"Incomplete gallery run in {path}")
        yield path.stat().st_mtime_ns, dict(
            backend=backend, app_bytes=(directory / f"{backend}.so").stat().st_size, **fields
        )


def report(rows):
    print("| Renderer | Runs | CPU ms | RSS MiB | Update p50 / p95 ms | Interval p50 / p95 ms | >30 ms | App KiB |")
    print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
    names = {"efl": "Direct Evas", "elementary": "Elementary window + Evas",
             "dali": "DALi Toolkit", "slint": "Slint (FemtoVG)"}
    for name, label in names.items():
        samples = [row for row in rows if row["backend"] == name]

        if not samples:
            continue

        def mid(key):
            return median(int(row[key]) for row in samples)

        def pair(key):
            return " / ".join(f"{mid(key + q + '_us') / 1000:.2f}" for q in ("50", "95"))

        slow = sum(int(row["slow"]) for row in samples)
        total = sum(int(row["steps"]) - 1 for row in samples)
        print(f"| {label} | {len(samples)} | {mid('cpu_ms'):g} | {mid('rss_kib') / 1024:.2f} | "
              f"{pair('update')} | {pair('interval')} | {slow}/{total} | {mid('app_bytes') / 1024:.1f} |")


if __name__ == "__main__":
    paths = [Path(p) for p in sys.argv[1:]]
    if not paths:
        sys.exit("Pass run directories or one results CSV")
    if len(paths) == 1 and paths[0].is_file():
        with paths[0].open() as source:
            rows = list(csv.DictReader(source))
    else:
        samples = sorted((s for p in paths for s in collect(p)), key=lambda s: s[0])
        rows = [row for _, row in samples]
        if not rows:
            sys.exit("No gallery samples")
        with (paths[0] / "results.csv").open("w", newline="") as out:
            writer = csv.DictWriter(out, fieldnames=rows[0], lineterminator="\n")
            writer.writeheader()
            writer.writerows(rows)
    report(rows)
