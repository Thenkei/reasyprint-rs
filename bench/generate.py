#!/usr/bin/env python3
"""Generate the public benchmark corpus in bench/corpus/.

    python3 bench/generate.py            # writes bench/corpus/*.html

Standard library only. Every document is synthetic: names, companies,
addresses and figures are invented and drawn from a seeded random generator,
so the output is the same on every run and every machine. Fonts are the
DejaVu faces in tests/fonts and bench/fonts, so both reasyprint and
WeasyPrint render the documents with the same glyphs.

Each document is a different typology with its own template and stylesheet:

    invoice       line items, totals in a tfoot, payment terms
    letter        letterhead, @page margin boxes, serif text
    report        cover, table of contents with target-counter(), running
                  headers, SVG charts, tables, 10-20 pages
    ledger        a long data table: repeated thead and tfoot, zebra rows,
                  collapsed borders, ~50 pages
    newsletter    multi-column text, column-span, pull quotes, a PNG image
    dashboard     landscape page, grid and flex cards, SVG sparklines
    contract      justified serif text, hyphenation, numbered clauses
    multilingual  Arabic, Hebrew and Latin text with bidi isolation
    accessible    a form-like document written for PDF/UA
    catalog       a product grid that breaks across pages

Keep every document free of reasyprint warnings: tests/public_corpus.rs
checks it, with the page counts in bench/corpus/manifest.txt.
"""

from __future__ import annotations

import base64
import html
import math
import random
import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent
OUT = ROOT / "corpus"
CREATED = "2026-11-14T09:00:00+01:00"

FONTS = """
@font-face { font-family: Sans; src: url(../../tests/fonts/DejaVuSans.ttf) }
@font-face { font-family: Sans; font-weight: bold; src: url(../fonts/DejaVuSans-Bold.ttf) }
@font-face { font-family: Serif; src: url(../fonts/DejaVuSerif.ttf) }
@font-face { font-family: Serif; font-weight: bold; src: url(../fonts/DejaVuSerif-Bold.ttf) }
@font-face { font-family: Mono; src: url(../fonts/DejaVuSansMono.ttf) }
"""

# ---- synthetic data ---------------------------------------------------------

FIRST = ["Ada", "Basile", "Chloé", "Dario", "Elin", "Farid", "Greta", "Hugo",
         "Inès", "Jonas", "Kaia", "Lior", "Maëlle", "Nils", "Oona", "Pavel"]
LAST = ["Arnaud", "Bergström", "Castell", "Dumont", "Esposito", "Fontaine",
        "Garnier", "Holm", "Ibarra", "Jansen", "Keller", "Lindqvist"]
COMPANIES = ["Northwind Instruments", "Bluefjord Logistics", "Copperleaf Studio",
             "Driftwood Analytics", "Emberline Foods", "Foxglove Systems",
             "Granite & Pine Ltd", "Harbourlight Media"]
STREETS = ["Rue des Tilleuls", "Kestrel Lane", "Avenue du Port", "Mill Road",
           "Chemin des Vignes", "Lantern Street"]
CITIES = [("75011", "Paris"), ("69003", "Lyon"), ("33000", "Bordeaux"),
          ("EC1V 2NX", "London"), ("1012 AB", "Amsterdam"), ("8001", "Zürich")]
PRODUCTS = ["Field sensor", "Calibration kit", "Mounting bracket", "Data logger",
            "Solar panel 40 W", "Weatherproof case", "Antenna module",
            "Battery pack", "Support plan (month)", "Installation (hour)",
            "Cable 10 m", "Gateway unit", "Firmware licence", "Spare filter"]

WORDS = """analysis approach budget capacity channel client cycle delivery demand
design device effort estimate evidence factor forecast growth impact input
interval level margin market measure method model network objective option
output pattern period plan policy practice pressure process product profile
project quality range rate ratio record region report resource result review
risk sample scale schedule scope sector segment service share signal source
stage standard strategy structure supply system target team trend unit value
variance volume window""".split()


def sentence(rng: random.Random, words: int | None = None) -> str:
    n = words or rng.randint(9, 22)
    text = " ".join(rng.choice(WORDS) for _ in range(n))
    return text[0].upper() + text[1:] + "."


def paragraph(rng: random.Random, sentences: int | None = None) -> str:
    return " ".join(sentence(rng) for _ in range(sentences or rng.randint(3, 6)))


def person(rng: random.Random) -> str:
    return f"{rng.choice(FIRST)} {rng.choice(LAST)}"


def address(rng: random.Random) -> list[str]:
    code, city = rng.choice(CITIES)
    return [f"{rng.randint(2, 180)} {rng.choice(STREETS)}", f"{code} {city}"]


def money(value: float) -> str:
    whole, cents = divmod(round(value * 100), 100)
    return f"{whole:,}".replace(",", " ") + f",{cents:02d} €"


def esc(text: str) -> str:
    return html.escape(text, quote=True)


def page(title: str, lang: str, css: str, body: str, *, dir_: str | None = None) -> str:
    dir_attr = f' dir="{dir_}"' if dir_ else ""
    return f"""<!doctype html>
<html lang="{lang}"{dir_attr}>
<head>
<meta charset="utf-8">
<title>{esc(title)}</title>
<meta name="dcterms.created" content="{CREATED}">
<meta name="author" content="reasyprint benchmark corpus (synthetic data)">
<style>{FONTS}{css}</style>
</head>
<body>
{body}
</body>
</html>
"""


# ---- graphics ---------------------------------------------------------------

def bar_chart(rng: random.Random, label: str, bars: int = 8, width: int = 420, height: int = 160) -> str:
    values = [rng.uniform(20, 100) for _ in range(bars)]
    step = width / bars
    parts = [f'<svg role="img" aria-label="{esc(label)}" width="{width}" height="{height}" '
             f'viewBox="0 0 {width} {height}" xmlns="http://www.w3.org/2000/svg">',
             f'<line x1="0" y1="{height - 20}" x2="{width}" y2="{height - 20}" stroke="#555" stroke-width="1"/>']
    for i, value in enumerate(values):
        h = (height - 30) * value / 100
        x = i * step + step * 0.15
        parts.append(f'<rect x="{x:.1f}" y="{height - 20 - h:.1f}" width="{step * 0.7:.1f}" '
                     f'height="{h:.1f}" fill="#2f6f9f"/>')
        parts.append(f'<text x="{x + step * 0.35:.1f}" y="{height - 6}" font-size="9" '
                     f'text-anchor="middle" fill="#333">Q{i % 4 + 1}</text>')
    parts.append("</svg>")
    return "".join(parts)


def line_chart(rng: random.Random, label: str, points: int = 24, width: int = 420, height: int = 140) -> str:
    value, coords = 50.0, []
    for i in range(points):
        value = max(5.0, min(95.0, value + rng.uniform(-9, 9)))
        coords.append(f"{i * width / (points - 1):.1f},{height - value * height / 100:.1f}")
    return (f'<svg role="img" aria-label="{esc(label)}" width="{width}" height="{height}" '
            f'viewBox="0 0 {width} {height}" xmlns="http://www.w3.org/2000/svg">'
            f'<rect width="{width}" height="{height}" fill="#f6f8fa"/>'
            f'<polyline points="{" ".join(coords)}" fill="none" stroke="#b5482b" stroke-width="2"/></svg>')


def sparkline(rng: random.Random, label: str) -> str:
    value, coords = 50.0, []
    for i in range(20):
        value = max(5.0, min(95.0, value + rng.uniform(-12, 12)))
        coords.append(f"{i * 6:.0f},{40 - value * 0.4:.1f}")
    return (f'<svg role="img" aria-label="{esc(label)}" width="114" height="40" viewBox="0 0 114 40" '
            f'xmlns="http://www.w3.org/2000/svg"><polyline points="{" ".join(coords)}" '
            f'fill="none" stroke="#2f6f9f" stroke-width="1.5"/></svg>')


def product_picture(rng: random.Random, label: str) -> str:
    hue = rng.choice(["#2f6f9f", "#b5482b", "#4f8a3c", "#8a5a9e", "#c49a2c"])
    shape = rng.choice(["circle", "rect", "poly"])
    if shape == "circle":
        inner = f'<circle cx="60" cy="45" r="28" fill="{hue}"/>'
    elif shape == "rect":
        inner = f'<rect x="28" y="18" width="64" height="54" rx="8" fill="{hue}"/>'
    else:
        inner = f'<polygon points="60,12 98,76 22,76" fill="{hue}"/>'
    return (f'<svg role="img" aria-label="{esc(label)}" width="120" height="90" viewBox="0 0 120 90" '
            f'xmlns="http://www.w3.org/2000/svg"><rect width="120" height="90" fill="#eef1f4"/>{inner}</svg>')


def png_data_uri(width: int, height: int, seed: int) -> str:
    """A small gradient PNG, encoded with the standard library only."""
    rng = random.Random(seed)
    base = [rng.randint(40, 200) for _ in range(3)]
    rows = bytearray()
    for y in range(height):
        rows.append(0)
        for x in range(width):
            t = (x / width + y / height) / 2
            rows.extend(int(min(255, c + 90 * t)) for c in base)

    def chunk(kind: bytes, data: bytes) -> bytes:
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(bytes(rows), 9)) + chunk(b"IEND", b""))
    return "data:image/png;base64," + base64.b64encode(png).decode()


# ---- documents --------------------------------------------------------------

def invoice() -> str:
    rng = random.Random(1)
    seller, buyer = rng.sample(COMPANIES, 2)
    rows, subtotal = [], 0.0
    for i in range(28):
        qty = rng.randint(1, 12)
        unit = rng.choice([4.5, 12.0, 39.9, 85.0, 120.0, 249.0, 640.0])
        total = qty * unit
        subtotal += total
        rows.append(f"<tr><td>{i + 1}</td><td>{esc(rng.choice(PRODUCTS))}</td>"
                    f"<td class=num>{qty}</td><td class=num>{money(unit)}</td><td class=num>{money(total)}</td></tr>")
    vat = subtotal * 0.2
    css = """
@page { size: A4; margin: 18mm 16mm 20mm; font-family: Sans;
  @bottom-right { content: "Page " counter(page) " / " counter(pages); font-size: 8pt; color: #666 } }
html { font: 9.5pt/1.4 Sans; color: #1d232a }
body { margin: 0 }
header { display: flex; justify-content: space-between; align-items: flex-start; margin-bottom: 14pt }
.brand { font-size: 18pt; font-weight: bold; color: #1f4e79 }
.meta { text-align: right; font-size: 9pt }
.meta h1 { font-size: 14pt; font-weight: bold; margin: 0 }
.parties { display: grid; grid-template-columns: 1fr 1fr; gap: 16pt; margin-bottom: 14pt }
.parties h2 { font-size: 8pt; text-transform: uppercase; letter-spacing: .08em; color: #667; margin: 0 0 3pt }
.parties p { margin: 0 }
table { width: 100%; border-collapse: collapse }
thead th { background: #1f4e79; color: #fff; text-align: left; padding: 4pt 5pt; font-weight: bold }
td { padding: 3pt 5pt; border-bottom: .5pt solid #d5dbe1 }
td.num, th.num { text-align: right; font-variant-numeric: tabular-nums }
tbody tr:nth-child(even) td { background: #f5f7f9 }
tfoot td { border: none; padding: 2pt 5pt }
tfoot tr.total td { font-weight: bold; font-size: 11pt; border-top: 1.5pt solid #1f4e79; padding-top: 4pt }
.terms { margin-top: 16pt; font-size: 8.5pt; color: #444; break-inside: avoid }
.terms h2 { font-size: 10pt; margin: 0 0 4pt; color: #1f4e79 }
"""
    body = f"""
<header>
  <div><div class="brand">{esc(seller)}</div><p>{"<br>".join(map(esc, address(rng)))}<br>VAT FR{rng.randint(10, 99)} {rng.randint(100000000, 999999999)}</p></div>
  <div class="meta"><h1>Invoice INV-2026-{rng.randint(1000, 9999)}</h1>Issued 14 November 2026<br>Due 14 December 2026</div>
</header>
<section class="parties">
  <div><h2>Billed to</h2><p><strong>{esc(buyer)}</strong><br>{esc(person(rng))}<br>{"<br>".join(map(esc, address(rng)))}</p></div>
  <div><h2>Delivered to</h2><p>{esc(buyer)}, warehouse {rng.randint(1, 9)}<br>{"<br>".join(map(esc, address(rng)))}</p></div>
</section>
<table>
  <thead><tr><th>#</th><th>Description</th><th class=num>Qty</th><th class=num>Unit price</th><th class=num>Amount</th></tr></thead>
  <tbody>{"".join(rows)}</tbody>
  <tfoot>
    <tr><td colspan=4 class=num>Subtotal</td><td class=num>{money(subtotal)}</td></tr>
    <tr><td colspan=4 class=num>VAT 20 %</td><td class=num>{money(vat)}</td></tr>
    <tr class=total><td colspan=4 class=num>Total due</td><td class=num>{money(subtotal + vat)}</td></tr>
  </tfoot>
</table>
<section class="terms">
  <h2>Payment terms</h2>
  <p>Payment within 30 days by bank transfer to IBAN FR76 3000 6000 0112 3456 7890 189. {paragraph(rng, 3)}</p>
</section>
"""
    return page("Invoice", "en", css, body)


def letter() -> str:
    rng = random.Random(2)
    company = rng.choice(COMPANIES)
    css = f"""
@page {{ size: A4; margin: 32mm 24mm 30mm; font-family: Sans;
  @top-left {{ content: "{company}"; font: bold 11pt Serif; color: #3b2f63 }}
  @top-right {{ content: "Research & Partnerships"; font-size: 8pt; color: #777 }}
  @bottom-center {{ content: "{company} · 14 Kestrel Lane · London EC1V 2NX · registered no. 0{rng.randint(1000000, 9999999)}";
                    font-size: 7.5pt; color: #777; border-top: .5pt solid #bbb; padding-top: 4pt }} }}
html {{ font: 10.5pt/1.55 Serif; color: #222 }}
body {{ margin: 0 }}
.to {{ margin: 0 0 24pt 55% }}
.date {{ text-align: right; margin-bottom: 18pt }}
.subject {{ font-weight: bold; margin-bottom: 14pt }}
p {{ margin: 0 0 9pt; text-align: justify; hyphens: auto }}
.sign {{ margin-top: 24pt }}
"""
    body = f"""
<address class="to">{esc(person(rng))}<br>{esc(rng.choice(COMPANIES))}<br>{"<br>".join(map(esc, address(rng)))}</address>
<p class="date">London, 14 November 2026</p>
<p class="subject">Subject: renewal of the field measurement partnership</p>
<p>Dear {esc(person(rng))},</p>
{"".join(f"<p>{paragraph(rng, rng.randint(3, 5))}</p>" for _ in range(4))}
<p>Yours sincerely,</p>
<p class="sign"><strong>{esc(person(rng))}</strong><br>Head of partnerships</p>
"""
    return page("Letter: partnership renewal", "en", css, body)


def report() -> str:
    rng = random.Random(3)
    chapters = ["Executive summary", "Market context", "Operations", "Customer segments",
                "Product performance", "Regional results", "Risk review", "Outlook",
                "Methodology", "Appendix: data tables"]
    toc = "".join(f'<li><a href="#ch{i}">{esc(c)}</a></li>' for i, c in enumerate(chapters))
    sections = []
    for i, title in enumerate(chapters):
        parts = [f'<h2 id="ch{i}">{i + 1}. {esc(title)}</h2>']
        for j in range(rng.randint(2, 3)):
            parts.append(f"<h3>{i + 1}.{j + 1} {esc(sentence(rng, 4)[:-1])}</h3>")
            parts.extend(f"<p>{paragraph(rng)}</p>" for _ in range(rng.randint(2, 3)))
            if rng.random() < .5:
                parts.append(f'<figure>{bar_chart(rng, f"Quarterly volume, section {i + 1}.{j + 1}")}'
                             f"<figcaption>Figure {i + 1}.{j + 1}: quarterly volume, synthetic data.</figcaption></figure>")
            elif rng.random() < .6:
                rows = "".join(f"<tr><td>{esc(rng.choice(WORDS).title())}</td>"
                               + "".join(f"<td class=num>{rng.uniform(-5, 15):.1f} %</td>" for _ in range(4)) + "</tr>"
                               for _ in range(rng.randint(5, 9)))
                parts.append(f"<table><thead><tr><th>Segment</th><th class=num>Q1</th><th class=num>Q2</th>"
                             f"<th class=num>Q3</th><th class=num>Q4</th></tr></thead><tbody>{rows}</tbody></table>")
        sections.append(f'<section class="chapter">{"".join(parts)}</section>')
    css = """
@page { size: A4; margin: 22mm 18mm 22mm; font-family: Sans;
  @top-left { content: string(chapter); font-size: 8pt; color: #666 }
  @top-right { content: "Annual operations review 2026"; font-size: 8pt; color: #666 }
  @bottom-right { content: counter(page) " / " counter(pages); font-size: 8pt; color: #666 } }
@page :first { margin: 0; @top-left { content: none } @top-right { content: none } @bottom-right { content: none } }
html { font: 10pt/1.5 Sans; color: #1b1f24 }
body { margin: 0 }
.cover { height: 297mm; box-sizing: border-box; padding: 70mm 22mm 0; background: #16324f; color: #fff; break-after: page }
.cover h1 { font-size: 30pt; margin: 0 0 8pt; line-height: 1.15 }
.cover p { font-size: 13pt; color: #c8d6e5; margin: 0 }
.toc { break-after: page }
.toc h2 { font-size: 16pt; color: #16324f }
.toc ol { list-style: none; padding: 0; margin: 0 }
.toc li { border-bottom: .5pt dotted #99a; margin: 0 0 6pt; padding-bottom: 2pt }
.toc a { color: inherit; text-decoration: none; display: flex; justify-content: space-between }
.toc a::after { content: target-counter(attr(href), page) }
h2 { font-size: 16pt; color: #16324f; string-set: chapter content(); margin: 0 0 8pt; bookmark-level: 1 }
.chapter { break-before: page }
h3 { font-size: 11.5pt; margin: 14pt 0 4pt; color: #2b4c6f; break-after: avoid }
p { margin: 0 0 7pt; text-align: justify; hyphens: auto; orphans: 2; widows: 2 }
figure { margin: 10pt 0; break-inside: avoid; text-align: center }
figcaption { font-size: 8pt; color: #555; margin-top: 3pt }
table { width: 100%; border-collapse: collapse; margin: 8pt 0; font-size: 9pt; break-inside: avoid }
th { background: #e6edf4; text-align: left; padding: 3pt 5pt; border-bottom: 1pt solid #16324f }
td { padding: 2.5pt 5pt; border-bottom: .5pt solid #d8dee5 }
.num { text-align: right; font-variant-numeric: tabular-nums }
"""
    body = f"""
<section class="cover"><h1>Annual operations review 2026</h1><p>{esc(rng.choice(COMPANIES))} · prepared with synthetic data</p></section>
<nav class="toc"><h2>Contents</h2><ol>{toc}</ol></nav>
{"".join(sections)}
"""
    return page("Annual operations review 2026", "en", css, body)


def ledger() -> str:
    rng = random.Random(4)
    rows, balance = [], 10_000.0
    for i in range(2600):
        amount = round(rng.uniform(-900, 1100), 2)
        balance += amount
        rows.append(f"<tr><td>{i + 1:05d}</td><td>2026-{rng.randint(1, 12):02d}-{rng.randint(1, 28):02d}</td>"
                    f"<td>{esc(rng.choice(COMPANIES))}</td><td>{esc(rng.choice(PRODUCTS))}</td>"
                    f"<td class=num>{money(amount)}</td><td class=num>{money(balance)}</td></tr>")
    css = """
@page { size: A4; margin: 15mm 12mm 16mm; font-family: Sans;
  @bottom-left { content: "General ledger, synthetic data"; font-size: 7pt; color: #777 }
  @bottom-right { content: "Page " counter(page) " of " counter(pages); font-size: 7pt; color: #777 } }
html { font: 8pt/1.3 Sans; color: #222 }
body { margin: 0 }
h1 { font-size: 14pt; margin: 0 0 6pt }
table { width: 100%; border-collapse: collapse }
th, td { border: .5pt solid #b8c2cc; padding: 1.5pt 4pt }
thead th { background: #2d3e50; color: #fff; text-align: left }
tfoot td { background: #eef1f4; font-size: 7pt; color: #555 }
tbody tr:nth-child(even) td { background: #f6f8fa }
.num { text-align: right; font-variant-numeric: tabular-nums; font-family: Mono }
"""
    body = f"""
<h1>General ledger 2026</h1>
<table>
  <thead><tr><th>Entry</th><th>Date</th><th>Counterparty</th><th>Item</th><th class=num>Amount</th><th class=num>Balance</th></tr></thead>
  <tfoot><tr><td colspan=6>Amounts in euros. Balance carried from the previous page.</td></tr></tfoot>
  <tbody>{"".join(rows)}</tbody>
</table>
"""
    return page("General ledger 2026", "en", css, body)


def newsletter() -> str:
    rng = random.Random(5)
    stories = []
    for i in range(6):
        title = sentence(rng, 5)[:-1]
        quote = sentence(rng, 12)
        body = "".join(f"<p>{paragraph(rng)}</p>" for _ in range(rng.randint(3, 5)))
        stories.append(f"""
<article>
  <h2>{esc(title)}</h2>
  <p class="byline">By {esc(person(rng))}</p>
  <div class="cols">{body}<blockquote>{esc(quote)}</blockquote>{"".join(f"<p>{paragraph(rng)}</p>" for _ in range(2))}</div>
</article>""")
    teasers = "".join(f'<div class="teaser">{product_picture(rng, f"Illustration for item {i + 1}")}'
                      f"<h3>{esc(sentence(rng, 4)[:-1])}</h3><p>{sentence(rng)}</p></div>" for i in range(6))
    css = """
@page { size: A4; margin: 16mm 14mm 18mm; font-family: Sans;
  @bottom-center { content: "The Field Notes · issue 47 · page " counter(page); font-size: 7.5pt; color: #777 } }
html { font: 9.5pt/1.45 Serif; color: #222 }
body { margin: 0 }
.masthead { display: flex; align-items: center; gap: 12pt; border-bottom: 3pt double #333; padding-bottom: 6pt; margin-bottom: 10pt }
.masthead img { width: 72pt; height: 48pt }
.masthead h1 { font: bold 28pt Serif; margin: 0 }
.masthead p { margin: 0; font: 8.5pt Sans; color: #555 }
article { margin-bottom: 12pt }
h2 { font: bold 15pt Serif; margin: 8pt 0 2pt; column-span: all }
.byline { font: 8pt Sans; color: #666; margin: 0 0 6pt }
.cols { columns: 3; column-gap: 12pt; column-rule: .5pt solid #ccc }
.cols p { margin: 0 0 6pt; text-align: justify; hyphens: auto }
blockquote { column-span: all; margin: 6pt 30pt; padding: 6pt 10pt; border-left: 3pt solid #b5482b; font: bold 12pt Serif; color: #b5482b }
.teasers { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10pt; break-before: page }
.teaser { border: .5pt solid #ccc; padding: 6pt; break-inside: avoid }
.teaser h3 { font: bold 10pt Sans; margin: 4pt 0 }
.teaser p { margin: 0; font-size: 8.5pt }
"""
    body = f"""
<header class="masthead"><img src="{png_data_uri(96, 64, 5)}" alt="The Field Notes logo, a gradient tile">
<div><h1>The Field Notes</h1><p>Issue 47 · November 2026 · a fictional newsletter</p></div></header>
{"".join(stories)}
<section class="teasers">{teasers}</section>
"""
    return page("The Field Notes, issue 47", "en", css, body)


def dashboard() -> str:
    rng = random.Random(6)
    cards = []
    for name in ["Revenue", "Orders", "Active users", "Churn", "NPS", "Tickets", "Uptime", "Lead time"]:
        value = rng.uniform(10, 999)
        delta = rng.uniform(-12, 18)
        cls = "up" if delta >= 0 else "down"
        cards.append(f'<div class="card"><h2>{name}</h2><p class="value">{value:,.1f}</p>'
                     f'<p class="delta {cls}">{delta:+.1f} % vs October</p>{sparkline(rng, f"{name} over 20 days")}</div>')
    regions = "".join(f"<tr><td>{c}</td>" + "".join(f"<td class=num>{rng.randint(80, 999)}</td>" for _ in range(5)) + "</tr>"
                      for _, c in CITIES)
    css = """
@page { size: A4 landscape; margin: 12mm; font-family: Sans;
  @bottom-right { content: "Generated 14 November 2026 · page " counter(page); font-size: 7pt; color: #888 } }
html { font: 8.5pt/1.35 Sans; color: #1d2733 }
body { margin: 0 }
header { display: flex; justify-content: space-between; align-items: baseline; margin-bottom: 8pt }
header h1 { margin: 0; font-size: 16pt }
.grid { display: grid; grid-template-columns: repeat(4, 1fr); gap: 8pt }
.card { border: .75pt solid #d4dbe3; border-radius: 4pt; padding: 6pt 8pt; background: #fbfcfd }
.card h2 { margin: 0; font-size: 8pt; text-transform: uppercase; letter-spacing: .06em; color: #667 }
.value { margin: 2pt 0 0; font-size: 18pt; font-weight: bold }
.delta { margin: 0 0 3pt; font-size: 8pt }
.up { color: #2e7d32 } .down { color: #c62828 }
.wide { display: flex; gap: 8pt; margin-top: 8pt }
.wide > * { flex: 1; border: .75pt solid #d4dbe3; border-radius: 4pt; padding: 6pt }
.wide h2 { margin: 0 0 4pt; font-size: 10pt }
table { width: 100%; border-collapse: collapse }
th, td { padding: 2pt 4pt; border-bottom: .5pt solid #e1e6eb; text-align: left }
.num { text-align: right; font-variant-numeric: tabular-nums }
"""
    body = f"""
<header><h1>Operations dashboard</h1><span>{esc(rng.choice(COMPANIES))} · November 2026 · synthetic data</span></header>
<section class="grid">{"".join(cards)}</section>
<section class="wide">
  <div><h2>Daily volume</h2>{line_chart(rng, "Daily volume over 24 days", width=360, height=120)}</div>
  <div><h2>By region</h2><table><thead><tr><th>Region</th><th class=num>Mon</th><th class=num>Tue</th><th class=num>Wed</th><th class=num>Thu</th><th class=num>Fri</th></tr></thead><tbody>{regions}</tbody></table></div>
</section>
"""
    return page("Operations dashboard", "en", css, body)


def contract() -> str:
    rng = random.Random(7)
    a, b = rng.sample(COMPANIES, 2)
    clauses = []
    for i in range(24):
        subs = "".join(f"<li>{paragraph(rng, rng.randint(1, 3))}</li>" for _ in range(rng.randint(0, 4)))
        clauses.append(f'<section class="clause"><h2>{esc(sentence(rng, 3)[:-1])}</h2>'
                       f"<p>{paragraph(rng, rng.randint(3, 7))}</p>{f'<ol>{subs}</ol>' if subs else ''}</section>")
    css = """
@page { size: A4; margin: 25mm 22mm 25mm; font-family: Serif;
  @bottom-center { content: counter(page) " / " counter(pages); font-size: 8pt }
  @top-right { content: "Master services agreement"; font-size: 8pt; color: #777 } }
@page :first { @top-right { content: none } }
html { font: 10pt/1.5 Serif; color: #111; counter-reset: clause }
body { margin: 0 }
h1 { text-align: center; font-size: 16pt; margin: 0 0 4pt }
.parties { text-align: center; margin: 0 0 18pt; color: #444 }
.clause { counter-increment: clause }
h2 { font-size: 11pt; margin: 12pt 0 4pt; break-after: avoid }
h2::before { content: "Article " counter(clause) ". " }
p { margin: 0 0 6pt; text-align: justify; hyphens: auto; orphans: 3; widows: 3 }
ol { margin: 0 0 6pt; padding-left: 22pt }
ol li { text-align: justify; hyphens: auto; margin-bottom: 3pt }
.signatures { display: flex; gap: 24pt; margin-top: 30pt; break-inside: avoid }
.signatures div { flex: 1; border-top: .5pt solid #333; padding-top: 4pt; height: 50pt }
"""
    body = f"""
<h1>Master services agreement</h1>
<p class="parties">between {esc(a)} and {esc(b)}, dated 14 November 2026</p>
{"".join(clauses)}
<section class="signatures"><div>For {esc(a)}</div><div>For {esc(b)}</div></section>
"""
    return page("Master services agreement", "en", css, body)


def multilingual() -> str:
    arabic = ("تقدم هذه الوثيقة ملخصا لنتائج الربع الثالث. ارتفعت المبيعات في جميع المناطق، "
              "وانخفضت التكاليف التشغيلية مقارنة بالعام الماضي.")
    hebrew = ("מסמך זה מציג סיכום של תוצאות הרבעון השלישי. המכירות עלו בכל האזורים, "
              "והעלויות התפעוליות ירדו בהשוואה לשנה שעברה.")
    css = """
@page { size: A4; margin: 20mm; font-family: Sans;
  @bottom-center { content: counter(page); font-size: 8pt } }
html { font: 11pt/1.6 Sans; color: #1b1b1b }
body { margin: 0 }
h1 { font-size: 18pt; margin: 0 0 10pt }
h2 { font-size: 13pt; margin: 16pt 0 6pt; color: #1f4e79 }
section { margin-bottom: 10pt }
[dir=rtl] { text-align: right }
.mixed { border-left: 2pt solid #1f4e79; padding-left: 8pt }
ul { margin: 0; padding: 0 0 0 18pt }
[dir=rtl] ul { padding: 0 18pt 0 0 }
table { border-collapse: collapse; width: 100% }
th, td { border: .5pt solid #aab; padding: 3pt 6pt }
"""
    rows = "".join(f'<tr><td>{en}</td><td dir="rtl" lang="ar">{ar}</td><td dir="rtl" lang="he">{he}</td></tr>'
                   for en, ar, he in [("Revenue", "الإيرادات", "הכנסות"), ("Costs", "التكاليف", "עלויות"),
                                      ("Margin", "الهامش", "מרווח"), ("Customers", "العملاء", "לקוחות")])
    body = f"""
<h1>Quarterly summary in three scripts</h1>
<section><h2>English</h2><p>This document summarises the third-quarter results. Sales rose in every region and operating costs fell compared with last year.</p></section>
<section dir="rtl" lang="ar"><h2>العربية</h2><p>{arabic}</p><ul><li>المبيعات: ‎+12 %‎</li><li>التكاليف: ‎−4 %‎</li></ul></section>
<section dir="rtl" lang="he"><h2>עברית</h2><p>{hebrew}</p><ul><li>מכירות: ‎+12 %‎</li><li>עלויות: ‎−4 %‎</li></ul></section>
<section class="mixed"><h2>Mixed direction</h2>
<p>The Arabic name <bdi lang="ar">شركة الشمال</bdi> and the Hebrew name <bdi lang="he">חברת הצפון</bdi> appear inside an English sentence, followed by order number 4417.</p>
<p dir="rtl" lang="he">ההזמנה של <bdi lang="en">Northwind Instruments</bdi> נשלחה ב־14 בנובמבר 2026.</p>
</section>
<section><h2>Glossary</h2><table><thead><tr><th>English</th><th>العربية</th><th>עברית</th></tr></thead><tbody>{rows}</tbody></table></section>
"""
    return page("Quarterly summary in three scripts", "en", css, body)


def accessible() -> str:
    rng = random.Random(9)
    fields = [("Full name", person(rng)), ("Date of birth", "1987-04-12"), ("Email", "a.person@example.org"),
              ("Phone", "+33 1 23 45 67 89"), ("Address", ", ".join(address(rng))), ("Employer", rng.choice(COMPANIES))]
    css = """
@page { size: A4; margin: 20mm; font-family: Sans;
  @bottom-right { content: "Page " counter(page) " of " counter(pages); font-size: 8pt } }
html { font: 10.5pt/1.5 Sans; color: #111 }
body { margin: 0 }
h1 { font-size: 18pt; margin: 0 0 4pt }
h2 { font-size: 13pt; margin: 18pt 0 6pt; border-bottom: 1pt solid #333; padding-bottom: 2pt }
h3 { font-size: 11pt; margin: 10pt 0 4pt }
.intro { color: #333 }
dl { display: grid; grid-template-columns: 40% 60%; margin: 0; border: .5pt solid #888 }
dt, dd { margin: 0; padding: 5pt 7pt; border-bottom: .5pt solid #bbb }
dt { font-weight: bold; background: #f1f1f1 }
.checks { list-style: none; padding: 0 }
.checks li::before { content: "☐ "; font-size: 12pt }
figure { margin: 10pt 0; break-inside: avoid }
figcaption { font-size: 9pt; color: #333 }
table { border-collapse: collapse; width: 100% }
th, td { border: .5pt solid #777; padding: 4pt 6pt; text-align: left }
"""
    body = f"""
<header><img src="{png_data_uri(40, 40, 9)}" alt="Office of Field Grants emblem" style="width:28pt;height:28pt;float:right">
<h1>Application for a field research grant</h1>
<p class="intro">Form G-12, Office of Field Grants (fictional). Please keep this copy for your records.</p></header>
<h2>1. Applicant</h2>
<dl>{"".join(f"<dt>{esc(k)}</dt><dd>{esc(v)}</dd>" for k, v in fields)}</dl>
<h2>2. Project</h2>
<h3>2.1 Summary</h3><p>{paragraph(rng, 4)}</p>
<h3>2.2 Budget</h3><p>The amounts below include taxes.</p>
<h3 id="budget-table">Requested budget by item</h3>
<table aria-describedby="budget-table"><thead><tr><th scope="col">Item</th><th scope="col">Amount</th></tr></thead>
<tbody>{"".join(f'<tr><th scope="row">{esc(p)}</th><td>{money(rng.uniform(200, 4000))}</td></tr>' for p in rng.sample(PRODUCTS, 6))}</tbody></table>
<figure>{bar_chart(rng, "Planned spending per quarter, in thousands of euros", bars=4, width=300, height=120)}
<figcaption>Planned spending per quarter.</figcaption></figure>
<h2>3. Declarations</h2>
<ul class="checks"><li>I confirm that the information above is accurate.</li><li>I accept the conditions of the grant.</li><li>I agree to publish the results under an open licence.</li></ul>
<p>Signed on 14 November 2026.</p>
"""
    return page("Application for a field research grant", "en", css, body)


def catalog() -> str:
    rng = random.Random(10)
    items = []
    for i in range(48):
        name = f"{rng.choice(['Compact', 'Pro', 'Field', 'Marine', 'Urban', 'Lite'])} {rng.choice(PRODUCTS).lower()}"
        items.append(f'<article class="item">{product_picture(rng, f"Picture of {name}")}'
                     f"<h2>{esc(name.capitalize())}</h2><p>{sentence(rng, 14)}</p>"
                     f'<p class="price">{money(rng.uniform(9, 1900))}</p><p class="ref">REF {rng.randint(10000, 99999)}</p></article>')
    css = """
@page { size: A4; margin: 15mm; font-family: Sans;
  @top-center { content: "Spring catalogue 2027"; font-size: 8pt; color: #777 }
  @bottom-center { content: counter(page); font-size: 8pt } }
html { font: 9pt/1.4 Sans; color: #222 }
body { margin: 0 }
h1 { font-size: 22pt; margin: 0 0 10pt }
.grid { display: grid; grid-template-columns: repeat(3, 1fr); gap: 10pt }
.item { border: .75pt solid #d6dbe0; border-radius: 4pt; padding: 8pt; break-inside: avoid }
.item svg { display: block; margin: 0 auto 4pt }
.item h2 { font-size: 10.5pt; margin: 0 0 3pt }
.item p { margin: 0 0 3pt }
.price { font-weight: bold; font-size: 12pt; color: #1f4e79 }
.ref { font: 7.5pt Mono; color: #777 }
"""
    body = f'<h1>Spring catalogue 2027</h1><section class="grid">{"".join(items)}</section>'
    return page("Spring catalogue 2027", "en", css, body)


DOCUMENTS = {
    "invoice": invoice,
    "letter": letter,
    "report": report,
    "ledger": ledger,
    "newsletter": newsletter,
    "dashboard": dashboard,
    "contract": contract,
    "multilingual": multilingual,
    "accessible": accessible,
    "catalog": catalog,
}


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    for name, build in DOCUMENTS.items():
        (OUT / f"{name}.html").write_text(build(), encoding="utf-8")
        print(f"wrote bench/corpus/{name}.html")


if __name__ == "__main__":
    main()
