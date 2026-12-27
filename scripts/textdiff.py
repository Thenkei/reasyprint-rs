#!/usr/bin/env python3
"""Compare the text geometry of two PDFs.

Extracts every text span (text, origin, size) from both documents and reports
spans whose position differs by more than --tolerance points, plus spans that
exist in only one document. This catches what a pixel diff cannot explain:
a shifted baseline, a different line break, a drifting advance.

    uv run --with pymupdf scripts/textdiff.py ours.pdf reference.pdf
"""
import argparse
import sys
from collections import defaultdict

import pymupdf


def spans(page):
    out = []
    for block in page.get_text("dict")["blocks"]:
        for line in block.get("lines", []):
            for span in line["spans"]:
                # WeasyPrint maps substituted space glyphs back to U+0020.
                text = " ".join(span["text"].replace("\u202f", " ").replace("\u00a0", " ").split())
                if text:
                    x0, y0, x1, y1 = span["bbox"]
                    out.append((text, x0, span["origin"][1], x1, span["size"]))
    return out


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ours")
    parser.add_argument("reference")
    parser.add_argument("--tolerance", type=float, default=0.5, help="points")
    parser.add_argument("--limit", type=int, default=40, help="max lines printed per page")
    args = parser.parse_args()

    ours, ref = pymupdf.open(args.ours), pymupdf.open(args.reference)
    worst = 0.0
    problems = 0
    for index in range(min(len(ours), len(ref))):
        a, b = spans(ours[index]), spans(ref[index])
        by_text = defaultdict(list)
        for item in b:
            by_text[item[0]].append(item)
        printed = 0
        matched = 0
        for text, x0, base, x1, size in a:
            candidates = by_text.get(text)
            if not candidates:
                problems += 1
                if printed < args.limit:
                    print(f"p{index + 1} only in ours: {text[:60]!r} at x={x0:.1f} y={base:.1f}")
                    printed += 1
                continue
            best = min(candidates, key=lambda c: abs(c[1] - x0) + abs(c[2] - base))
            candidates.remove(best)
            matched += 1
            dx0, dy, dx1 = x0 - best[1], base - best[2], x1 - best[3]
            delta = max(abs(dx0), abs(dy), abs(dx1))
            worst = max(worst, delta)
            if delta > args.tolerance:
                problems += 1
                if printed < args.limit:
                    print(f"p{index + 1} {text[:50]!r}: dx0={dx0:+.2f} dx1={dx1:+.2f} dy={dy:+.2f} (size {size:.1f})")
                    printed += 1
        for text, items in by_text.items():
            for item in items:
                problems += 1
                if printed < args.limit:
                    print(f"p{index + 1} only in reference: {text[:60]!r} at x={item[1]:.1f} y={item[2]:.1f}")
                    printed += 1
        print(f"p{index + 1}: {matched} spans matched")
    print(f"pages ours={len(ours)} reference={len(ref)}; {problems} differing spans; worst matched delta {worst:.2f}pt")
    return 1 if problems or len(ours) != len(ref) else 0


if __name__ == "__main__":
    sys.exit(main())
