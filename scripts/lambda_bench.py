"""Compatibility check and latency of the installed wheel, in a Lambda image.

    python scripts/lambda_bench.py <document.html>... [--runs 30]
        [--cold-runs 10] [--check-only]

Meant to run inside an AWS Lambda base image (public.ecr.aws/lambda/python)
with the reasyprint wheel installed, but works in any environment where the
`reasyprint` package is importable. It needs nothing else: no CLI, no
compiler, no network.

1. Check: every document renders to a PDF. A wheel that does not load on the
   image (glibc too old, wrong architecture) fails here, with exit code 1.
2. Cold start (skipped with --check-only): for each document, a new Python
   process per run that imports reasyprint, creates a Renderer and renders
   the document, which is what a Lambda init followed by a first invocation
   pays; with the process's peak resident memory, which is what sizes the
   function's memory setting.
3. Warm (skipped with --check-only): one long-lived Renderer rendering each
   document `--runs` times, which is what later invocations pay.

Prints Markdown tables (medians and 90th percentiles, in milliseconds), so
the output can be appended to $GITHUB_STEP_SUMMARY as is.
"""

from __future__ import annotations

import argparse
import json
import platform
import statistics
import subprocess
import sys
import time
from pathlib import Path

# Runs in a fresh interpreter: times the import and the first render
# separately, and prints them as JSON on the last line.
COLD = """
import json, resource, sys, time
from pathlib import Path
start = time.perf_counter()
import reasyprint
imported = time.perf_counter()
path = Path(sys.argv[1])
pdf = reasyprint.Renderer().render(path.read_text(encoding="utf-8"), base_dir=path.parent)
rendered = time.perf_counter()
assert pdf.startswith(b"%PDF-"), "not a PDF"
# Peak resident memory of this process. On Linux, ru_maxrss survives exec
# and would report the parent's peak, so read VmHWM (reset by exec) instead;
# macOS has no /proc and reports ru_maxrss in bytes.
try:
    hwm = next(l for l in open("/proc/self/status") if l.startswith("VmHWM:"))
    peak = int(hwm.split()[1]) / 1024
except OSError:
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss / (1024 * 1024)
print(json.dumps({"import": (imported - start) * 1000, "render": (rendered - imported) * 1000, "peak_mb": peak}))
"""


def percentiles(samples: list[float]) -> tuple[float, float]:
    ordered = sorted(samples)
    return statistics.median(ordered), ordered[max(int(len(ordered) * 0.9) - 1, 0)]


def cell(samples: list[float]) -> str:
    median, p90 = percentiles(samples)
    return f"{median:.2f} / {p90:.2f}"


def check(documents: list[Path]) -> None:
    from reasyprint import Renderer

    renderer = Renderer()
    for path in documents:
        report = renderer.render_with_report(
            path.read_text(encoding="utf-8"), base_dir=path.parent
        )
        if not report.pdf.startswith(b"%PDF-"):
            raise SystemExit(f"{path.name}: the output is not a PDF")
        if report.warnings:
            raise SystemExit(f"{path.name}: rendered with warnings: {report.warnings}")
        print(f"- `{path.name}`: {report.page_count} page(s), {len(report.pdf)} bytes")


def cold(documents: list[Path], runs: int) -> None:
    print(f"\nCold start, new process per run ({runs} runs per document), median / p90 in ms:\n")
    print("| document | import | first render | whole process | peak memory |")
    print("|---|---|---|---|---|")
    for document in documents:
        imports, renders, totals, peaks = [], [], [], []
        for _ in range(runs):
            start = time.perf_counter()
            result = subprocess.run(
                [sys.executable, "-c", COLD, str(document)],
                check=True,
                capture_output=True,
                text=True,
            )
            totals.append((time.perf_counter() - start) * 1000)
            timing = json.loads(result.stdout.strip().splitlines()[-1])
            imports.append(timing["import"])
            renders.append(timing["render"])
            peaks.append(timing["peak_mb"])
        print(
            f"| `{document.name}` | {cell(imports)} | {cell(renders)} | {cell(totals)}"
            f" | {max(peaks):.0f} MB |"
        )


def warm(documents: list[Path], runs: int) -> None:
    from reasyprint import Renderer

    renderer = Renderer()
    print(f"\nWarm `Renderer` ({runs} runs after one warm-up), median / p90 in ms:\n")
    print("| document | pages | render |")
    print("|---|--:|---|")
    for path in documents:
        html = path.read_text(encoding="utf-8")
        pages = renderer.render_with_report(html, base_dir=path.parent).page_count
        samples = []
        for _ in range(runs):
            start = time.perf_counter()
            renderer.render(html, base_dir=path.parent)
            samples.append((time.perf_counter() - start) * 1000)
        print(f"| `{path.name}` | {pages} | {cell(samples)} |")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("documents", type=Path, nargs="+")
    parser.add_argument("--runs", type=int, default=30)
    parser.add_argument("--cold-runs", type=int, default=10)
    parser.add_argument("--check-only", action="store_true")
    args = parser.parse_args()

    print(f"Python {platform.python_version()} on {platform.machine()}, {platform.libc_ver()}\n")
    check(args.documents)
    if args.check_only:
        return
    cold(args.documents, args.cold_runs)
    warm(args.documents, args.runs)


if __name__ == "__main__":
    main()
