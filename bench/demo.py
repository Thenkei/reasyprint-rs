"""Render the README animation from bench/run.py results and the matching PDFs.

    WEASYPRINT_PYTHON=/path/to/python python3 bench/run.py --runs 9 --fresh 3
    python3 bench/demo.py

Requires pdftoppm (Poppler) and ffmpeg. reasyprint typesets the frames.
"""

import json
import subprocess
from pathlib import Path
from tempfile import TemporaryDirectory

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target" / "bench"
CLI = ROOT / "target" / "release" / "reasyprint"
SCENES = [("invoice", 1, "Invoice"), ("catalog", 1, "Product catalog"), ("report", 3, "Annual report")]

STYLE = """
@font-face { font-family: Demo; src: url(tests/fonts/DejaVuSans.ttf) }
@font-face { font-family: Demo; font-weight: bold; src: url(bench/fonts/DejaVuSans-Bold.ttf) }
@page { size: 1040px 424px; margin: 0 }
body { margin: 0; color: white; font: 20px/1 Demo }
section { position: relative; height: 424px; overflow: hidden; background: #102435 }
aside { position: absolute; left: 592px; width: 448px; height: 424px; background: #b7e5d8 }
img { position: absolute; left: 642px; width: 348px; box-shadow: 0 4px 18px #537f7955 }
main { position: absolute; left: 46px; top: 39px; width: 500px }
.row { display: flex; justify-content: space-between; align-items: center }
.title { font-size: 30px; font-weight: bold; letter-spacing: -0.8px }
.pages { font-size: 19px; color: #b8cbd6 }
.ratio { margin: 23px 0 32px; font: bold 86px/1 Demo; color: #79ebc8; letter-spacing: -4px }
.ratio span { font-size: 40px; letter-spacing: -1px }
.ours { font-weight: bold; color: #79ebc8 }
.track { margin: 12px 0 23px; height: 8px; background: #284255 }
.bar { height: 8px; background: #79ebc8 }
.reference { background: #b8cbd6 }
footer { margin-top: 37px; color: #b8cbd6; font-size: 17px }
i { display: inline-block; height: 5px; width: 24px; background: #456073; margin-left: 6px }
.active { background: #79ebc8 }
"""


def scene(index, title, doc, version, preview, progress):
    ours = doc["warm_ms"]
    reference = doc["weasyprint"]["warm_ms"]
    if doc["pages"] != doc["weasyprint"]["pages"] or ours >= reference:
        raise ValueError(f"{title} needs a new caption for these results")
    steps = "".join(f'<i class="{"active" if n == index else ""}"></i>' for n in range(len(SCENES)))
    return f"""<section>
    <aside></aside><img src="{preview.as_uri()}" style="top: {39 + 36 * (1-progress):.1f}px">
    <main>
      <div class="row"><div class="title">{title}</div><div class="pages">{doc['pages']} pages</div></div>
      <div class="ratio">{reference/ours:.0f}× <span>faster</span></div>
      <div class="row ours"><div>reasyprint</div><div>{ours:.2f} ms</div></div>
      <div class="track"><div class="bar" style="width: {100*progress*ours/reference:.3f}%"></div></div>
      <div class="row"><div>WeasyPrint {version}</div><div>{reference:,.1f} ms</div></div>
      <div class="track"><div class="bar reference" style="width: {100*progress:.2f}%"></div></div>
      <footer class="row"><div>HTML → PDF · Warm median</div><div>{steps}</div></footer>
    </main></section>"""


def render(results, work):
    frames = []
    timeline = []
    for index, (name, page, title) in enumerate(SCENES):
        preview = work / name
        subprocess.run(["pdftoppm", "-png", "-singlefile", "-scale-to-x", "696", "-scale-to-y", "-1",
                        "-f", str(page), OUT / f"{name}.pdf", preview], check=True)
        for step in range(1, 11):
            progress = 1 - (1 - step / 10) ** 3
            frames.append(scene(index, title, results["documents"][name], results["weasyprint"],
                                preview.with_suffix(".png"), progress))
            timeline.append(len(frames))
        timeline.extend([len(frames)] * 40)

    pdf = work / "demo.pdf"
    markup = f"<!doctype html><style>{STYLE}</style>" + "".join(frames)
    subprocess.run([CLI, "-", pdf, "--base-url", ROOT, "--max-pages", str(len(frames))],
                   input=markup, text=True, check=True)
    subprocess.run(["pdftoppm", "-png", "-r", "96", pdf, work / "page"], check=True)
    # Open on the full comparison, including for readers with animation disabled.
    for n, page in enumerate(timeline[10:] + timeline[:10]):
        (work / f"frame{n:03}.png").symlink_to(work / f"page-{page:02}.png")
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-framerate", "20", "-i", work / "frame%03d.png",
                    "-filter_complex", "split[a][b];[a]palettegen[p];[b][p]paletteuse=dither=none",
                    "-loop", "0", ROOT / "docs" / "benchmark.gif"], check=True)


if __name__ == "__main__":
    with TemporaryDirectory() as work:
        render(json.loads((OUT / "results.json").read_text()), Path(work).resolve())
