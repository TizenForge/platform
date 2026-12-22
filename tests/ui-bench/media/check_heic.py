"""Check the S90C DVDE grid probe log, including teardown and pixel errors."""

import math
from pathlib import Path
import sys


def check(log):
    lines = log.splitlines()
    required = [
        "HEIF items=4", "OMX init=0", "OMX deinit=0",
        "DVDE get=0x0 handle=true", "DVDE flags=0x1 descriptor=true",
        "DVDE frame=1024x1024 tags=[5, 5, 5] pitches=[1024, 1024, 1024]", "done",
    ]
    for stage in ("input", "config", "grid", "output", "idle", "executing",
                  "filled", "stopped", "free_input", "free_output", "loaded", "free"):
        required.append(f"DVDE {stage}=0x0")
    for line in required:
        if lines.count(line) != 1:
            raise ValueError(f"expected exactly once: {line}")
    for stage in ("submit", "empty"):
        if lines.count(f"DVDE {stage}=0x0") != 4:
            raise ValueError(f"expected four {stage} completions")
    for plane in range(3):
        prefix = f"DVDE plane={plane} mae="
        error, = [float(line.removeprefix(prefix)) for line in lines if line.startswith(prefix)]
        if not math.isfinite(error) or not 0 <= error <= 2:
            raise ValueError(f"plane {plane} mean absolute error {error}")


if __name__ == "__main__":
    check(Path(sys.argv[1]).read_text())
