#!/usr/bin/env python3
"""Time WeasyPrint on HTML files, for comparison with `examples/bench.rs`.

Run with a Python that has WeasyPrint installed:

    python scripts/bench_weasyprint.py --runs 15 documents/*.html

Warm mode reuses one FontConfiguration in one interpreter and excludes the
first render, like a warm worker. `--fresh N` also times N new processes per
file (interpreter start, imports and one render).
"""
import argparse
import json
import statistics
import subprocess
import sys
import time
from pathlib import Path


def render_once(path):
    from weasyprint import HTML
    from weasyprint.text.fonts import FontConfiguration

    HTML(filename=str(path)).write_pdf(font_config=FontConfiguration())


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("files", nargs="+", type=Path)
    parser.add_argument("--runs", type=int, default=15)
    parser.add_argument("--fresh", type=int, default=0)
    parser.add_argument("--one", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--json", type=Path, help="write raw samples to this file")
    args = parser.parse_args()

    if args.one:
        render_once(args.files[0])
        return

    from weasyprint import HTML, __version__
    from weasyprint.text.fonts import FontConfiguration

    config = FontConfiguration()
    results = {"weasyprint": __version__, "units": "ms", "documents": {}}
    print(f"WeasyPrint {__version__}")
    print(f"{'document':<16} {'pages':>5} {'median':>9} {'min':>9} {'max':>9} {'fresh':>9}")
    for path in args.files:
        # Match examples/bench.rs: HTML in memory, local assets relative to the file.
        markup = path.read_text(encoding="utf-8")
        base_url = path.resolve().as_uri()
        document = HTML(string=markup, base_url=base_url).render(font_config=config)
        pages = len(document.pages)
        document.write_pdf()  # Exclude one complete render, including PDF serialization.
        warm = []
        for _ in range(args.runs):
            start = time.perf_counter()
            HTML(string=markup, base_url=base_url).write_pdf(font_config=config)
            warm.append((time.perf_counter() - start) * 1000)
        fresh = []
        for _ in range(args.fresh):
            start = time.perf_counter()
            subprocess.run([sys.executable, __file__, "--one", str(path)], check=True)
            fresh.append((time.perf_counter() - start) * 1000)
        fresh_text = f"{statistics.median(fresh):>7.1f}ms" if fresh else f"{'-':>9}"
        print(f"{path.stem:<16} {pages:>5} {statistics.median(warm):>7.1f}ms {min(warm):>7.1f}ms {max(warm):>7.1f}ms {fresh_text}")
        results["documents"][path.stem] = {"pages": pages, "warm": warm, "fresh": fresh}
    if args.json:
        args.json.write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    main()
