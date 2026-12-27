"""Per-document latency: the Python binding against the CLI in a subprocess.

    python scripts/bench_python.py <cli> <document.html>... [--runs 30]

Needs the binding installed in the running interpreter (`maturin develop
--release` in python/). Each document is rendered `--runs` times, after one
warm-up, three ways:

- binding, warm: one long-lived `Renderer`, fonts already parsed;
- binding, cold: a new `Renderer` per document (fonts parsed every time);
- CLI: `reasyprint <file> -` in a subprocess per document.

Prints the median and the 90th percentile in milliseconds.
"""

from __future__ import annotations

import argparse
import statistics
import subprocess
import time
from pathlib import Path

from reasyprint import Renderer


def measure(runs: int, render) -> tuple[float, float]:
    render()  # warm-up: page cache, first-use costs
    samples = []
    for _ in range(runs):
        start = time.perf_counter()
        render()
        samples.append((time.perf_counter() - start) * 1000)
    samples.sort()
    return statistics.median(samples), samples[int(len(samples) * 0.9) - 1]


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("cli", type=Path)
    parser.add_argument("documents", type=Path, nargs="+")
    parser.add_argument("--runs", type=int, default=30)
    args = parser.parse_args()

    warm = Renderer()
    print(f"{'document':<22} {'warm':>14} {'cold':>14} {'cli':>14}   (median / p90, ms)")
    for path in args.documents:
        html = path.read_text(encoding="utf-8")
        base = path.parent
        rows = [
            measure(args.runs, lambda: warm.render(html, base_dir=base)),
            measure(args.runs, lambda: Renderer().render(html, base_dir=base)),
            measure(
                args.runs,
                lambda: subprocess.run(
                    [str(args.cli), str(path), "-", "--quiet"],
                    check=True,
                    capture_output=True,
                ),
            ),
        ]
        cells = " ".join(f"{median:6.2f} /{p90:6.2f}" for median, p90 in rows)
        print(f"{path.name:<22} {cells}")


if __name__ == "__main__":
    main()
