#!/usr/bin/env python3
"""Compare two PDFs page by page.

Rasterizes both documents and reports, for each page, the share of pixels
that differ and the bounding box of the differences. With --out, writes a
`<name>-<page>.png` triptych (ours | reference | differences in red).

    uv run --with pymupdf --with pillow scripts/compare.py ours.pdf reference.pdf --out /tmp/diff

Exit status is 1 when the page counts differ or any page exceeds --threshold.
"""
import argparse
import sys
from pathlib import Path

import pymupdf
from PIL import Image, ImageChops


def raster(page, dpi):
    pix = page.get_pixmap(dpi=dpi, alpha=False)
    return Image.frombytes("RGB", (pix.width, pix.height), pix.samples)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("ours", type=Path)
    parser.add_argument("reference", type=Path)
    parser.add_argument("--dpi", type=int, default=96)
    parser.add_argument("--tolerance", type=int, default=48, help="per-channel difference ignored (antialiasing)")
    parser.add_argument("--threshold", type=float, default=1.0, help="max %% of differing pixels per page")
    parser.add_argument("--out", type=Path, help="directory for diff images")
    args = parser.parse_args()

    ours, ref = pymupdf.open(args.ours), pymupdf.open(args.reference)
    failed = len(ours) != len(ref)
    print(f"pages: ours={len(ours)} reference={len(ref)}")
    for index in range(min(len(ours), len(ref))):
        a, b = raster(ours[index], args.dpi), raster(ref[index], args.dpi)
        if a.size != b.size:
            print(f"page {index + 1}: size differs {a.size} vs {b.size}")
            failed = True
            continue
        diff = ImageChops.difference(a, b).convert("L").point(lambda v: 255 if v > args.tolerance else 0)
        bbox = diff.getbbox()
        ratio = 100.0 * sum(diff.histogram()[255:]) / (a.width * a.height)
        failed |= ratio > args.threshold
        print(f"page {index + 1}: {ratio:.3f}% differ, bbox={bbox}")
        if args.out and bbox:
            args.out.mkdir(parents=True, exist_ok=True)
            red = Image.new("RGB", a.size, (255, 255, 255))
            red.paste((220, 0, 0), mask=diff)
            sheet = Image.new("RGB", (a.width * 3, a.height), (255, 255, 255))
            for slot, image in enumerate((a, b, red)):
                sheet.paste(image, (slot * a.width, 0))
            sheet.save(args.out / f"{args.ours.stem}-{index + 1}.png")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
