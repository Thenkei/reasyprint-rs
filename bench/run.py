#!/usr/bin/env python3
"""Benchmark reasyprint (and WeasyPrint, when available) on bench/corpus/.

    python3 bench/run.py                          # reasyprint only
    WEASYPRINT_PYTHON=/path/to/python python3 bench/run.py  # also WeasyPrint + fidelity
    python3 bench/run.py --runs 10 --fresh 5 invoice letter   # quicker, a subset
    WEASYPRINT_PYTHON=... python3 bench/run.py --fidelity-only  # no timing, any load

Prints Markdown tables and writes the raw numbers to target/bench/results.json.

reasyprint, per document:
- warm: median of `--runs` renders with one Renderer (examples/bench.rs),
  first render excluded; the same with `--compression none`;
- new process: median of `--fresh` runs of the CLI, process start included;
- peak RSS of one CLI run (`/usr/bin/time -l` on macOS, `-v` on Linux);
- pages and output size.

WeasyPrint (WEASYPRINT_PYTHON points at a Python with WeasyPrint installed):
warm and new-process medians with scripts/bench_weasyprint.py, then fidelity
of reasyprint against WeasyPrint on the same HTML: text spans off by more
than 0.5 pt (scripts/textdiff.py) and the worst page's share of differing
pixels (scripts/compare.py), both run through `uv run` with PyMuPDF and
Pillow.

Builds both the CLI and the benchmark in release mode. Times depend on the
machine and its load. The load average is printed with the results.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import re
import statistics
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORPUS = ROOT / "bench" / "corpus"
OUT = ROOT / "target" / "bench"
CLI = ROOT / "target" / "release" / "reasyprint"
BENCH = ROOT / "target" / "release" / "examples" / "bench"


def run(cmd: list[str], **kw) -> subprocess.CompletedProcess:
    return subprocess.run(cmd, capture_output=True, text=True, **kw)


def bench_warm(files: list[Path], runs: int, compression: str) -> dict[str, dict]:
    out = run([str(BENCH), "--runs", str(runs), "--compression", compression, *map(str, files)], check=True)
    results = {}
    for line in out.stdout.splitlines()[1:]:
        fields = line.split()
        if len(fields) >= 3 and fields[2].endswith("ms"):
            results[fields[0]] = {"pages": int(fields[1]), "median_ms": float(fields[2][:-2])}
    return results


def fresh_cli(path: Path, runs: int, pdf: Path) -> float:
    samples = []
    for _ in range(runs + 1):
        start = time.perf_counter()
        run([str(CLI), str(path), str(pdf), "--quiet"], check=True)
        samples.append((time.perf_counter() - start) * 1000)
    return statistics.median(samples[1:])  # the first run warms the page cache


def peak_rss_mb(path: Path) -> float | None:
    if platform.system() == "Darwin":
        out = run(["/usr/bin/time", "-l", str(CLI), str(path), os.devnull, "--quiet"])
        match = re.search(r"(\d+)\s+maximum resident set size", out.stderr)
        return int(match.group(1)) / 1e6 if match else None
    out = run(["/usr/bin/time", "-v", str(CLI), str(path), os.devnull, "--quiet"])
    match = re.search(r"Maximum resident set size \(kbytes\): (\d+)", out.stderr)
    return int(match.group(1)) / 1e3 if match else None


def weasyprint(python: str, files: list[Path], runs: int, fresh: int) -> dict[str, dict]:
    raw = OUT / "weasyprint.json"
    run([python, str(ROOT / "scripts" / "bench_weasyprint.py"), "--runs", str(runs), "--fresh", str(fresh),
         "--json", str(raw), *map(str, files)], check=True)
    data = json.loads(raw.read_text())
    results = {"version": data["weasyprint"]}
    for name, doc in data["documents"].items():
        results[name] = {
            "pages": doc["pages"],
            "warm_ms": statistics.median(doc["warm"]),
            "fresh_ms": statistics.median(doc["fresh"]) if doc["fresh"] else None,
        }
    return results


def render_reference(python: str, path: Path, pdf: Path) -> None:
    code = "import sys; from weasyprint import HTML; HTML(filename=sys.argv[1]).write_pdf(sys.argv[2])"
    run([python, "-c", code, str(path), str(pdf)], check=True)


def fidelity(ours: Path, ref: Path) -> dict:
    text = run(["uv", "run", "-q", "--with", "pymupdf", str(ROOT / "scripts" / "textdiff.py"), str(ours), str(ref)])
    summary = re.search(r"pages ours=(\d+) reference=(\d+); (\d+) differing spans; worst matched delta ([\d.]+)pt",
                        text.stdout)
    pixels = run(["uv", "run", "-q", "--with", "pymupdf", "--with", "pillow", str(ROOT / "scripts" / "compare.py"),
                  str(ours), str(ref)])
    ratios = [float(r) for r in re.findall(r"^page \d+: ([\d.]+)% differ", pixels.stdout, re.M)]
    result = {"worst_page_pct": max(ratios) if ratios else None}
    if summary:
        result.update(pages_ours=int(summary[1]), pages_ref=int(summary[2]),
                      spans_off=int(summary[3]), worst_delta_pt=float(summary[4]))
    return result


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("documents", nargs="*", help="document names (default: all of bench/corpus)")
    parser.add_argument("--runs", type=int, default=40, help="warm renders per document")
    parser.add_argument("--fresh", type=int, default=15, help="new-process runs per document")
    parser.add_argument("--fidelity-only", action="store_true",
                        help="skip timings: pages, sizes and fidelity only (meaningful under any load)")
    args = parser.parse_args()

    files = sorted(p for p in CORPUS.glob("*.html") if not p.name.startswith("_"))
    if args.documents:
        files = [CORPUS / f"{name}.html" for name in args.documents]
    OUT.mkdir(parents=True, exist_ok=True)
    subprocess.run(["cargo", "build", "--release", "--locked", "--bin", "reasyprint", "--example", "bench"],
                   cwd=ROOT, check=True)

    load = os.getloadavg()[0] if hasattr(os, "getloadavg") else float("nan")
    print(f"{platform.machine()} {platform.system()} {platform.release()}, load average {load:.1f}", file=sys.stderr)
    results: dict = {"machine": platform.platform(), "load_average": load, "documents": {}}
    if args.fidelity_only:
        for path in files:
            pdf = OUT / f"{path.stem}.pdf"
            out = run([str(CLI), str(path), str(pdf), "--stats", "--quiet"], check=True)
            pages = int(re.search(r"pages=(\d+)", out.stderr)[1])
            results["documents"][path.stem] = {"pages": pages, "size_kb": pdf.stat().st_size / 1000}
    else:
        warm = bench_warm(files, args.runs, "default")
        raw_mode = bench_warm(files, args.runs, "none")
    for path in files if not args.fidelity_only else []:
        pdf = OUT / f"{path.stem}.pdf"
        doc = {
            "pages": warm[path.stem]["pages"],
            "warm_ms": warm[path.stem]["median_ms"],
            "warm_uncompressed_ms": raw_mode[path.stem]["median_ms"],
            "fresh_ms": fresh_cli(path, args.fresh, pdf),
            "peak_rss_mb": peak_rss_mb(path),
            "size_kb": pdf.stat().st_size / 1000,
        }
        results["documents"][path.stem] = doc
        print(f"  {path.stem}: done", file=sys.stderr)

    python = os.environ.get("WEASYPRINT_PYTHON")
    if python:
        weasy = {} if args.fidelity_only else weasyprint(python, files, args.runs, args.fresh)
        results["weasyprint"] = weasy.get("version") or run(
            [python, "-c", "import weasyprint; print(weasyprint.__version__)"], check=True).stdout.strip()
        for path in files:
            ref = OUT / f"{path.stem}.weasyprint.pdf"
            render_reference(python, path, ref)
            doc = results["documents"][path.stem]
            if path.stem in weasy:
                doc["weasyprint"] = weasy[path.stem]
            doc["fidelity"] = fidelity(OUT / f"{path.stem}.pdf", ref)

    (OUT / "results.json").write_text(json.dumps(results, indent=2) + "\n")
    print_tables(results)


def fmt(value: float | None, digits: int = 1) -> str:
    return "–" if value is None else f"{value:,.{digits}f}"


def print_tables(results: dict) -> None:
    docs = results["documents"]
    if any("warm_ms" not in d for d in docs.values()):
        print(f"\nFidelity against WeasyPrint {results.get('weasyprint', '?')} on the same HTML:\n")
        print("| Document | Pages (reasyprint / WeasyPrint) | Spans off > 0.5 pt | Largest offset of matched spans | "
              "Worst page, pixels | Size |")
        print("|---|--:|--:|--:|--:|--:|")
        for name, d in docs.items():
            f = d.get("fidelity", {})
            print(f"| {name} | {d['pages']} / {f.get('pages_ref', '–')} | {f.get('spans_off', '–')} | "
                  f"{fmt(f.get('worst_delta_pt'), 2)} pt | {fmt(f.get('worst_page_pct'), 2)} % | {fmt(d['size_kb'], 0)} KB |")
        return
    print(f"\nreasyprint ({results['machine']}, load average {results['load_average']:.1f}), times in ms:\n")
    print("| Document | Pages | Warm | Warm, `--compression none` | New process | Peak RSS | Size |")
    print("|---|--:|--:|--:|--:|--:|--:|")
    for name, d in docs.items():
        print(f"| {name} | {d['pages']} | {fmt(d['warm_ms'])} | {fmt(d['warm_uncompressed_ms'])} | "
              f"{fmt(d['fresh_ms'])} | {fmt(d['peak_rss_mb'])} MB | {fmt(d['size_kb'], 0)} KB |")
    if "weasyprint" not in results:
        return
    print(f"\nAgainst WeasyPrint {results['weasyprint']} on the same HTML, times in ms:\n")
    print("| Document | Pages (reasyprint / WeasyPrint) | WeasyPrint warm | reasyprint warm | Speed-up | "
          "WeasyPrint new process | reasyprint new process | Spans off > 0.5 pt | Worst page, pixels |")
    print("|---|--:|--:|--:|--:|--:|--:|--:|--:|")
    for name, d in docs.items():
        w, f = d["weasyprint"], d["fidelity"]
        speedup = w["warm_ms"] / d["warm_ms"] if d["warm_ms"] else None
        print(f"| {name} | {d['pages']} / {w['pages']} | {fmt(w['warm_ms'])} | {fmt(d['warm_ms'])} | "
              f"{fmt(speedup, 0)}× | {fmt(w['fresh_ms'], 0)} | {fmt(d['fresh_ms'])} | "
              f"{f.get('spans_off', '–')} | {fmt(f.get('worst_page_pct'), 2)} % |")


if __name__ == "__main__":
    main()
