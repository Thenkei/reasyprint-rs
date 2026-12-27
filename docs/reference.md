# reasyprint reference

[Quick start](../README.md) · [CSS support](#css-support) · [Limits](#limits) ·
[Runtime options](#operating-it) · [Python](#using-it-from-python) ·
[AWS Lambda](#running-it-on-aws-lambda-without-python) ·
[Architecture](#how-it-works) · [Development](#development)

## Public benchmark corpus

[`bench/generate.py`](../bench/generate.py) generates ten documents from
invented data using a fixed seed. Each has its own template and uses the
DejaVu fonts in `tests/fonts` and `bench/fonts`.

| Document | Pages | What it exercises |
|---|--:|---|
| `invoice` | 2 | flex header, grid address blocks, a line-item table with a `tfoot` of totals, zebra rows |
| `letter` | 1 | serif text, `@page` margin boxes as letterhead and footer, justified hyphenated text |
| `report` | 21 | full-bleed cover, table of contents with `target-counter()`, running headers (`string-set`), `counter(pages)`, SVG charts with text, tables |
| `ledger` | 51 | a 2,600-row table: repeated `thead` and `tfoot`, collapsed borders, zebra rows, monospace figures |
| `newsletter` | 6 | three-column articles, `column-span: all` pull quotes, a PNG `data:` URI, a grid of cards |
| `dashboard` | 1 | landscape page, grid and flex cards, SVG sparklines and a line chart |
| `contract` | 10 | justified serif text with `hyphens: auto`, clause counters in `::before`, orphans and widows |
| `multilingual` | 1 | Arabic and Hebrew paragraphs under `dir="rtl"`, `<bdi>` isolation, a mixed-direction table |
| `accessible` | 2 | a form-like document written for PDF/UA: headings, a definition grid, `scope` on table headers, alt text |
| `catalog` | 6 | a grid of 48 product cards that breaks across pages |

### Timing and memory

These figures come from the [same run as the README](../README.md#benchmarks).
The CLI measurement includes launching a new process, reading the HTML,
loading fonts and writing a PDF. Each value is the median of three launches
after a warm-up. Peak RSS is measured on a separate CLI run. The two
warm columns use nine renders per compression setting in the same process.

| Document | Warm (ms) | Warm, `--compression none` (ms) | CLI (ms) | Peak RSS (MB) | PDF (kB) |
|---|---:|---:|---:|---:|---:|
| `dashboard` | 1.89 | 1.57 | 12.0 | 11.1 | 35.0 |
| `letter` | 1.96 | 1.59 | 12.9 | 10.3 | 40.3 |
| `multilingual` | 1.83 | 1.48 | 9.6 | 10.5 | 39.2 |
| `accessible` | 1.96 | 1.62 | 15.8 | 11.6 | 36.0 |
| `invoice` | 3.07 | 2.18 | 12.2 | 11.6 | 39.8 |
| `catalog` | 5.70 | 4.33 | 16.6 | 13.0 | 64.4 |
| `newsletter` | 11.56 | 8.85 | 23.0 | 14.4 | 79.2 |
| `contract` | 11.05 | 8.35 | 22.3 | 14.7 | 66.8 |
| `report` | 18.87 | 13.77 | 32.7 | 18.4 | 100.2 |
| `ledger` | 224.24 | 133.53 | 248.1 | 135.8 | 866.3 |

### Fidelity

Both engines produced the same page count for all ten documents.
[`textdiff.py`](../scripts/textdiff.py) compares spans on each page. It counts
a span if it only occurs in one PDF or if either end or the baseline is off
by more than 0.5 pt. Different line breaks can produce several such spans.
[`compare.py`](../scripts/compare.py) rasterizes at 96 dpi and measures the
fraction of pixels whose absolute RGB difference, converted to grayscale,
exceeds 48 out of 255. The table shows the largest fraction on any one page.

| Document | Pages | Differing spans | Worst page, pixels differing | What to look for |
|---|---:|---:|---:|---|
| `dashboard` | 1 | 0 | 0.002% | Chart labels |
| `letter` | 1 | 24 | 3.855% | Hyphenation |
| `multilingual` | 1 | 21 | 0.305% | Mixed-direction text runs and table headers |
| `accessible` | 2 | 0 | 0.201% | Form labels |
| `invoice` | 2 | 0 | 0.479% | Table rules |
| `catalog` | 6 | 279 | 8.590% | Grid gaps after page breaks |
| `newsletter` | 6 | 988 | 21.537% | Hyphenation and column balancing |
| `contract` | 10 | 351 | 16.617% | Hyphenation and page breaks |
| `report` | 21 | 214 | 3.754% | Hyphenation in body text |
| `ledger` | 51 | 0 | 1.915% | Collapsed borders |

### Where the output differs from WeasyPrint

1. **Collapsed borders.** reasyprint draws each resolved border inside the
   cell grid, so a table is exactly as large as its cells; WeasyPrint centres
   it on the grid line. Lines land within half a border width of each other.
2. **Hyphenation patterns.** reasyprint uses the TeX patterns of the
   `hypher` crate, WeasyPrint the LibreOffice patterns of Pyphen. They break
   some words at different points (`bud-get`, `esti-mate`), which moves line
   breaks in justified, hyphenated text and, over a long document, page
   breaks.
3. **Grid gaps at a page break.** When a grid row moves to the next page,
   reasyprint drops the row gap above it; WeasyPrint keeps it at the top of
   the page.
4. **Table header cells are centred.** The HTML Standard's rendering rules
   (§15.3.8) centre a `th` whose parent has the initial `text-align`, as
   browsers do; reasyprint does too, WeasyPrint aligns it to the start.
5. **Column balancing.** reasyprint balances columns at the smallest
   height the break rules (orphans, widows, `avoid`) allow. WeasyPrint grows
   its column height from the average in coarse steps and can stop above
   that minimum. An 18-line paragraph, a 6 pt gap and a 10-line paragraph in
   three columns, as in `newsletter`, come out 200 pt tall with 10, 8 and 10
   lines in reasyprint, and at least 206 pt tall with 10, 10 and 8 lines in
   WeasyPrint, where two lines of the second paragraph fit at the bottom of
   the second column. WeasyPrint also keeps the top margin of a paragraph
   that starts a column, which CSS Fragmentation truncates at a break.

Font metrics deliberately follow Pango: `line-height: normal` is ascent plus
descent without the line gap, and a narrow no-break space the font lacks is
half a space (the HarfBuzz fallback).

## CSS support

Supported, with the corpus above as the acceptance suite:

| Area | Supported |
|---|---|
| Selectors | type, class, id, attribute, universal; descendant, child and sibling combinators; `:first-child`, `:last-child`, `:nth-child()` family, `:not()`, `:is()`, `:where()`, `:has()`, `:root`, `:empty`, `:link`, `:dir()`; `::before`, `::after`, `::marker` |
| Cascade | specificity, source order, `!important`, inline styles, inheritance, `inherit`/`initial`/`unset`, custom properties with `var()` and fallbacks, a user-agent stylesheet, `@media print` |
| Values | `calc()`, `min()`, `max()`, `clamp()` wherever a length or number is accepted, including inside `var()` and grid track lists; sums of lengths and percentages, and comparisons between them such as `min(100%, 120mm)` or `clamp(10em, 40%, 300pt)`, are resolved at layout |
| Box model | margins (collapsing, negative, `auto`), padding, borders (solid, double, dashed, dotted), `border-radius`, `box-sizing`, min/max sizes, percentages; the flow-relative properties of CSS Logical Properties 1 (`margin-inline-start`, `padding-block`, `border-inline-end-color`, `inset-inline`, `inline-size`, `max-block-size`…), sharing one value with their physical twins so that the later declaration wins |
| Text | `@font-face` (TrueType, OpenType/CFF, WOFF, WOFF2; `src` fallback lists with `format()` hints), weight matching, system and per-character fallback, HarfBuzz-compatible shaping with kerning and ligatures, UAX #14 line breaking, `text-align` including `justify`, `start` and `end`, `letter-spacing`, `word-spacing`, `text-transform`, `white-space`, `overflow-wrap`, `text-indent`, `vertical-align`, underline and line-through, tabular figures |
| Hyphenation | `hyphens: none / manual / auto` with patterns for English, French, German, Spanish, Italian, Portuguese and Dutch (chosen by `lang`), soft hyphens, `hyphenate-character`, `hyphenate-limit-chars` |
| Bidirectional text | the Unicode bidirectional algorithm (UAX #9), `direction`, `unicode-bidi`, `dir` (including `auto`), `<bdi>`, `<bdo>`; Arabic joining and mirrored punctuation; right-aligned blocks, indents and list markers under `direction: rtl`; right-to-left table columns (spans, collapsed borders, `<col>` widths) and flex rows (main axis from the right, `justify-content` `flex-start` / `start` / `left` each against its own reference), grid columns (line 1 on the right; placement, spans, areas and `justify-content` / `justify-self` from the inline start, `left` and `right` physical), over-constrained blocks placed from the right, `float: inline-start` |
| Layout | block and inline flow, inline-block, tables (fixed and automatic layout, spans, collapsed borders with the CSS 2.1 conflict resolution between cells, rows, row groups and the table, per column under spanning cells, including `hidden`, vertical alignment; `<col>` borders are not supported), lists and counters, `position: relative/absolute/fixed`, simple floats |
| Flexbox | single and multi-line (`flex-wrap: wrap / wrap-reverse`), all four directions, `order`, grow/shrink, `gap`, `align-content`, alignment, auto margins |
| Grid | `display: grid / inline-grid`; track lists with `fr`, `minmax()`, `fit-content()`, `repeat()` including `auto-fill` and `auto-fit`; named lines and `grid-template-areas`; placement by line, span and area; sparse and dense auto-placement; implicit tracks; item and content alignment, including the physical `left` and `right` of `justify-self` and `justify-items`; the `grid`, `grid-template`, `grid-area`, `place-*` shorthands |
| Multi-column | `columns`, `column-count`, `column-width`, `column-gap`, `column-rule`, `column-fill`, `column-span: all`, column breaks, balancing, orphans and widows in columns; containers nested in columns, whose columns continue from one outer column to the next |
| Effects | 2D `transform` and `transform-origin`; `overflow: hidden / clip / auto / scroll` (rounded, per-axis with `clip`); `opacity` as a group; `box-shadow` (outer, inset, blur, spread, several) |
| Paged media | `@page` size and margins, named pages, `:first`/`:left`/`:right` (content laid out at the width of the page it starts on), the 16 margin boxes, `counter(page)`, `counter(pages)`, `counter-reset: page`, `string-set`/`string()`, running elements (`position: running()`/`element()`), `target-counter()`, forced breaks, `break-inside`/`break-before`/`break-after: avoid`, orphans and widows, repeated table headers and footers, including those of a table nested in a split row or flex item (its header at the top of the cell on the next page, its footer under the cell's break) |
| Fragmentation | table rows, flex containers and grid rows split across pages: the cells of a row and the items of a line break side by side, each at its own lines, and so do the columns of a flex container wrapped in columns; a multi-column container taller than a page continues on the next one, also inside a table cell or a flex item, below the header a table repeats; one that fits on a page but not in the room left where it lands starts its columns there and continues on the next page, unless `break-inside: avoid`; a multi-column container nested in another one's column is fragmented by the outer columns as by pages: its first row fills the room left in its column, each further row the next column, on any page |
| Images | JPEG, PNG, GIF, WebP, SVG files, inline `<svg>`, `data:` URIs, `background-image` with position, size and repeat; SVG text in the document's `@font-face` fonts (inline `<svg>` inherits `font-family` and `font-size` from the HTML around it); the installed fonts are scanned, once per renderer, only when SVG text needs a family or a character the declared faces lack |
| PDF | text as text (selectable, subset fonts), bookmarks from headings, internal and external links, document information from `<title>`, `lang` and `<meta>`, deterministic output; PDF/A-1b/1a/2b/2u/2a/3b/3u/3a/4 and PDF/UA-1; tagged PDF with a structure tree in document order |

Not supported yet, and reported as a warning when a document uses it:

- `min()`, `max()` and `clamp()` comparing a percentage with a length in
  `background-position`: the declaration is dropped.
- In grids: `subgrid`, masonry, baseline alignment, grid placement of
  absolutely positioned children.
- 3D transforms, the individual `translate`/`rotate`/`scale` properties,
  `transform` on table rows; `filter`, `mix-blend-mode`, `text-shadow`,
  `clip-path`, `mask`; `text-overflow: ellipsis`; `box-shadow` on an inline
  box; `overflow` on a table.
- Vertical writing modes. Grid columns are not mirrored under
  `direction: rtl`.
- `hyphens: auto` for a language without patterns (no hyphenation).
- Multi-column layout on the root or `<body>`; columns that overflow a fixed
  height are laid out to the side.
- In a tagged PDF, `opacity` is applied to each element of the box rather
  than to the box as a group (a transparency group cannot hold tagged
  content).
- Footnotes, crop marks and bleed, blank pages for `left`/`right` breaks,
  table captions (laid out as plain blocks).

Approximated without a warning, because the document itself is valid:

- Text does not wrap around a float beyond the block the float starts in.
  That block does not grow to contain the float (CSS 2.1 §10.6.3) unless it
  is a block formatting context root; the next box in the same flow is kept
  below the float instead of flowing beside it, and the flow that holds
  them grows to contain it. Floats placed before a block (only white space
  between) move into it when its content box starts at its margin box on
  the top and both sides, so that the block is not pushed down.
- Pages of different widths (`@page :first { margin: 0 }` on a cover,
  `:left`/`:right` or named pages of another size): each top-level child of
  `<body>` is laid out at the width of the page it starts on. A child that
  continues onto a page of another width keeps the width of its first page,
  and the root's and body's horizontal margins, borders and padding are
  those computed for the section's ordinary page.
- A table cell split across pages aligns its content to the top; flex and
  grid items keep the alignment computed before the split.
- A forced break inside a table cell or a flex-row item is ignored; inside
  columns it is a column break.
- A multi-column container that fits a page but not the room left on the
  current one moves whole. One nested in another column is not split
  across pages. Inside a table cell or a flex item, every row of columns
  after the first is as tall as the smallest page of the document allows
  (a page that repeats a table header or footer is smaller), so pages
  without one can end with unused room. Table rows and flex rows are
  never cut by a column break, and table headers are not repeated per column.
- Transformed boxes, inline-blocks and images are never split.
- `border-style: double` is drawn as one solid line of the full width.
- Blurred shadows are drawn as layered vector shapes (about 3 kB each), with
  corners rounded by distance rather than by a true Gaussian.
- A hyphenation point inside a ligature is skipped. Letter-spacing in
  right-to-left runs is added on the right of each cluster.
- Logical properties are mapped with the direction the cascade gives the
  element: `dir="auto"`, resolved later from the text, does not change
  them, and `inherit` on a logical property copies the parent's value for
  the same physical side.
- `opacity` on an inline box fades its text and its own background, not the
  inline-blocks or images it contains.
- A change of `page` is honored between top-level children of `<body>` only.
- Tagged PDF: `headers`/`id` associations of table cells are not written
  (scope is), tables built from generic elements with `display: table` are
  tagged as `Div`, and `position: fixed` content is always an artifact.
- Collapsed borders: where two spanning cells overlap a grid line with an
  offset, or a row-spanning cell on the table's edge meets rows with
  different borders, one side draws the resolved border of a segment along
  its whole length.
- No forms or attachments.


## Limits

- **Fidelity is measured on ten synthetic documents.** Check your own
  templates for layout differences. The 600 generated documents in the
  [fuzzing job](#fuzzing) exercise stability and determinism only.
- **PDF/A and PDF/UA validation depends on the document.** CI runs veraPDF
  on the two examples in `tests/conformance/` and all ten benchmarks.
  Validate your own output and review reading order and text alternatives.
- **Deployed Lambda numbers cover three documents and one region.** The
  [deployed measurement](#measured-in-deployed-lambda-functions) ran
  `invoice`, `report` and `ledger` at 512, 1024 and 1769 MB, on x86_64 in
  `eu-west-3`, on one day. The other Lambda measurements come from
  containers on a GitHub runner.
- **Wheels are built for Linux only** (manylinux2014, `x86_64` and
  `aarch64`) and are not published to PyPI; macOS and Windows users build
  from source.
- **Single-threaded renders.** One render uses one core; throughput scales
  with workers or threads sharing a `Renderer`.
- **Experimental.** v0.1, no stability guarantee on the Rust or Python API,
  and the output bytes may change between versions (they are reproducible
  for a given version and platform).

## Operating it


**Diagnostics.** `Output::warnings` lists distinct problems with a document.
Treat unexpected warnings as a failed check in CI. The
[CSS support table](#css-support) lists approximations that have no warning.

**Timings.** `Output::timings` gives the wall-clock time per stage (parse,
style, layout, paint); the CLI prints them with `--stats`.

**Layout assertions.** With `Options::trace`, `Output::trace` reports, per
page, every text run and every element with an `id`, in points. Checks such
as "the legal mentions are on every page" or "the total row is on the same
page as the table header" need no PDF parsing:

```rust
let output = renderer.render(&html, &Options { trace: true, ..Options::default() })?;
for page in output.trace.as_deref().unwrap_or_default() {
    assert!(page.text().contains("Company registration no. 123 456 789"));
}
```

**Resources.** Documents can load local files and `data:` URIs. The
renderer does not fetch network URLs. Missing assets fail a render by
default. Limit file access with `ResourcePolicy::allowed_roots` or
`--allow-root`. This check is lexical and does not resolve symlinks.
Use trusted asset directories and isolate the process if you accept
untrusted input.

**Conformance.** `Options::pdf_variant` (CLI `--pdf-variant pdf/a-2b`,
`pdf/ua-1`, or both joined by `+`) makes the file claim a standard, and
`Options::tagged` (`--tagged`) writes the structure tree without a claim. A
document that cannot conform fails with `Error::Conformance`, which lists
every violation and names the element: PDF/UA-1 needs a `<title>`, a `lang`
on `<html>` and a text alternative on every image that is not decorative
(`alt=""`, `role="presentation"` and `aria-hidden="true"` mark decoration);
PDF/A needs a creation date, given by `Options::creation_date`
(`--creation-date`) or `<meta name="dcterms.created">`. The clock is never
read implicitly, so output stays reproducible. Conformance is checked by the
PDF backend's own validator at render time; CI also validates the documents
in `tests/conformance/` with veraPDF (PDF/A-2b and PDF/UA-1, see
[Development](#development)).
`Output::structure` (with `trace`) reports the structure tree for reading order checks.

**Pagination defaults.** Table rows, flex containers and grid rows split
across pages when they do not fit. `break-inside: avoid` on the row, the
container or an item keeps it whole, and with the default `orphans` and
`widows` a cell of two or three lines never splits.

**Effects in the trace.** The trace reports layout geometry: a `transform`
does not move the boxes it reports. `PageTrace::effects` gives the matrix,
opacity, clip and shadows of each element with an `id`. Rotations, skews and
blurred shadows go through `sin`/`cos`/`exp`, so the bytes of a document
using them can differ between platforms; they are stable on one platform.

**Compression.** `--compression none` skips compression of page content
streams and leaves fonts and images compressed. This trades larger files for
faster renders. See [measurements on the corpus](#timing-and-memory) or run
`cargo run --release --example bench -- --compression none file.html`.

**Page limit.** Without a limit, pagination stops at a built-in cap of
100 000 pages: a few kilobytes of HTML with a box millions of points tall
run to it, and painting that many pages takes seconds and tens of
megabytes. `Options::max_pages` (`--max-pages N`) fails the render with
`Error::TooManyPages` as soon as the document needs more than N pages,
before any page is painted, so a runaway document costs milliseconds. A
document within the limit renders to the same bytes as without it. Set it
from what your templates can legitimately produce.

**Concurrency.** `Renderer` caches parsed fonts and their shaping plans for
its lifetime and can be shared; a render itself is single-threaded. Font files are read once per
renderer: restart workers to pick up a changed font file.

### Using it from Python

The `python/` directory is a PyO3 binding, built with
[maturin](https://www.maturin.rs) into one abi3 wheel per platform (CPython
3.10 and later). The wheel is self-contained: no Pango, Cairo or fontconfig.

```python
from reasyprint import ConformanceError, Renderer, ResourceError

renderer = Renderer()  # one per worker: parsed fonts stay warm across renders

pdf: bytes = renderer.render(markup, base_dir=assets_dir, allowed_roots=[assets_dir])

report = renderer.render_with_report(
    markup, base_dir=assets_dir, pdf_variant="pdf/a-2b", creation_date="2026-11-14"
)
assert not report.warnings, report.warnings
```

- Options are keyword-only and mirror `Options`: `base_dir`, `allowed_roots`,
  `strict_resources`, `pdf_variant`, `tagged`, `creation_date` (a string or a
  `datetime.date`), `compression` (`"default"` or `"none"`), `max_pages` (at
  least 1). Invalid values raise `ValueError`.
- `render_with_report` adds `page_count`, `layout_passes`, `warnings` and
  `timings` (seconds per stage).
- Errors are `ResourceError` (with `url` and `reason`), `ConformanceError`
  (with `variant` and `violations`) and `PageLimitError` (with `limit`), all
  subclasses of `ReasyprintError`.
- Renders release the GIL, so one `Renderer` can serve several threads.
- Type stubs ship with the package.

Build it with `maturin develop --release` (into the active virtualenv) or
`maturin build --release` in `python/`; `pytest python/tests` runs its tests.

**Wheels for deployment.** CI builds one manylinux2014 abi3 wheel per
architecture (`x86_64`, `aarch64`) and uploads them as the
`wheel-linux-x86_64` and `wheel-linux-aarch64` artifacts of each run.
manylinux2014 needs glibc 2.17, so the same wheel loads on every AWS Lambda
Python runtime: 3.10 and 3.11 run on Amazon Linux 2 (glibc 2.26), 3.12 and
later on Amazon Linux 2023 (glibc 2.34). They are built with the `wheel`
cargo profile, which drops the debug info the `release` profile keeps for
profiling, strips symbols and uses fat LTO with one codegen unit:

| Build | extension | wheel | build time |
|---|---|---|---|
| macOS arm64, `--release` | 9.8 MB | 4.1 MB | 43 s |
| macOS arm64, `--profile wheel` | 6.4 MB | 3.4 MB | 84 s |
| manylinux2014 x86_64, `--profile wheel` (CI) | | 3.7 MB | |
| manylinux2014 aarch64, `--profile wheel` (CI) | | 3.5 MB | |

To build one locally: `maturin build --profile wheel --locked` in `python/`
(add `--target x86_64-unknown-linux-gnu --manylinux 2014 --zig`, or run in
the manylinux container, for a Lambda wheel from another OS). Vendor it into
a deployment package with `pip install --target <package dir> <wheel>`.
Publishing to PyPI is not set up.

To compare a warm Python worker, a fresh `Renderer` and the CLI, run
`python scripts/bench_python.py target/release/reasyprint bench/corpus/invoice.html`
after building the CLI and installing the binding.

On Linux, CI's `lambda` job installs the manylinux wheel in the AWS Lambda
base images (`public.ecr.aws/lambda/python`) and measures, with
`scripts/lambda_bench.py`, a new process importing reasyprint and rendering
`tests/conformance/report.html` (3 pages: headings, a table, a figure), 10
times, then warm renders, 30 times. Medians from the run of 14 November
2026, on a GitHub-hosted x86_64 runner:

| Lambda image | import | first render | whole process | warm render |
|---|---:|---:|---:|---:|
| Python 3.11, Amazon Linux 2 (glibc 2.26) | 3.9 ms | 8.3 ms | 31.8 ms | 6.2 ms |
| Python 3.13, Amazon Linux 2023 (glibc 2.34) | 4.7 ms | 10.0 ms | 43.2 ms | 7.2 ms |

The same job renders the ten documents of the
[public corpus](#public-benchmark-corpus), each in a new process (10 runs)
and then warm (30 runs). These medians come from the Python 3.13 / Amazon
Linux 2023 image on 14 November 2026. Timings vary between runners.

| Document | Pages | import | first render | whole process | peak memory | warm render |
|---|--:|--:|--:|--:|--:|--:|
| `letter` | 1 | 3.6 ms | 5.8 ms | 30.6 ms | 23 MB | 3.0 ms |
| `multilingual` | 1 | 3.7 ms | 5.6 ms | 31.5 ms | 23 MB | 2.9 ms |
| `dashboard` | 1 | 3.6 ms | 5.8 ms | 31.3 ms | 23 MB | 3.1 ms |
| `invoice` | 2 | 3.7 ms | 7.7 ms | 34.1 ms | 23 MB | 4.7 ms |
| `accessible` | 2 | 3.6 ms | 6.1 ms | 31.9 ms | 23 MB | 3.1 ms |
| `catalog` | 6 | 3.6 ms | 12.3 ms | 38.5 ms | 25 MB | 8.3 ms |
| `newsletter` | 6 | 3.6 ms | 21.9 ms | 47.9 ms | 25 MB | 17.0 ms |
| `contract` | 10 | 3.6 ms | 21.8 ms | 48.1 ms | 26 MB | 16.8 ms |
| `report` | 21 | 3.7 ms | 32.3 ms | 58.8 ms | 29 MB | 27.8 ms |
| `ledger` | 51 | 3.6 ms | 425 ms | 457 ms | 119 MB | 382 ms |

Peak memory is the new process's resident high-water mark (`VmHWM`),
Python included: every document but the 2,600-row ledger fits in the
smallest Lambda memory setting (128 MB) with room to spare.

"Whole process" includes starting the Python interpreter itself, which a
Lambda pays once per execution environment, not per invocation. The
`aarch64` wheel is checked under QEMU (import and render, no timings). This
runs the Lambda image, not a deployed function: the Lambda runtime, its
memory setting and its CPU share are not measured.

Without the binding, the CLI over standard input and output works from any
language:

```python
import subprocess

def render_pdf(markup: str, assets_dir: str) -> bytes:
    result = subprocess.run(
        ["reasyprint", "-", "-", "--allow-root", assets_dir, "--quiet"],
        input=markup.encode(), capture_output=True, check=False,
    )
    if result.returncode != 0:
        raise RuntimeError(result.stderr.decode().strip())
    return result.stdout
```

### Running it on AWS Lambda without Python

`lambda/` is a Lambda custom runtime: an executable named `bootstrap` for
the `provided.al2023` runtime, with no interpreter to start. It creates one
`Renderer` per execution environment, before the first invocation, so
later invocations reuse its parsed fonts.

```sh
cargo build -p reasyprint-lambda --profile lambda   # on Amazon Linux 2023 (glibc 2.34)
```

The deployment zip holds `bootstrap` at its root and whatever the documents
load (fonts, images), at the paths their URLs expect. Two event shapes:

```json
{"html": "<html>…</html>", "base_dir": "assets", "return_pdf": true, "max_pages": 50}
```

renders the HTML once and returns `{"pdf_base64", "page_count", "bytes",
"warnings", "render_ms"}` (`return_pdf: false` leaves the PDF out);

```json
{"document": "bench/corpus/report.html", "runs": 10}
```

renders a file of the package `runs` times and returns `{"first_invocation",
"init_ms", "times_ms", "page_count", "bytes", "peak_mb"}`, for benchmarks.
A render error, including `max_pages`, comes back as the invocation's error
with reasyprint's message.

The handler uses the task root (`LAMBDA_TASK_ROOT`) for file access.
`base_dir` and `document` must be relative paths without `..` that still lie
under the root once symbolic links are resolved, and every render runs with
the task root as its only allowed resource root. Keep the whole package free
of sensitive files and symlinks to external resources. Network URLs are never
fetched.

CI's `lambda-native` job builds `bootstrap` in `amazonlinux:2023`, so that it
links the runtime's glibc (2.34) and its allocator, packages it with the
public corpus as the `reasyprint-lambda-x86_64` artifact, and runs every
corpus document in the `public.ecr.aws/lambda/provided:al2023` image under
its Runtime Interface Emulator (`scripts/lambda_native_bench.py`): a first
invocation in a fresh container, 10 warm renders, and one `html` request.
Like the Python job, it runs the Lambda image, not a deployed function.

### Measured in deployed Lambda functions

On 14 November 2026, three deployments of reasyprint ran as real Lambda
functions (x86_64, `eu-west-3`), each with an execution role that can only
write its own logs, and were deleted after the run:

- **Rust, glibc**: the `reasyprint-lambda-x86_64` artifact of the
  `lambda-native` CI job, on `provided.al2023`;
- **Rust, static musl**: the same handler code built for
  `x86_64-unknown-linux-musl` (a prototype, not shipped), on
  `provided.al2023`;
- **Python**: the manylinux2014 `x86_64` wheel with
  [`bench/lambda/python_handler.py`](../bench/lambda/python_handler.py), on
  `python3.13`.

**Method.** [`scripts/lambda_deployed_bench.py`](../scripts/lambda_deployed_bench.py)
creates the functions, measures them and attempts cleanup on exit. For
each memory setting (512, 1024 and 1769 MB; 1769 MB is one full vCPU) and
each of three documents of the [public corpus](#public-benchmark-corpus)
(`invoice`, 2 pages; `report`, 21 pages; `ledger`, 51 pages):

1. **5 cold starts.** Each one is forced by giving an environment variable a
   new value, which makes Lambda discard its execution environments, then
   invoking the function once. Every cold sample reported an Init Duration,
   so none was served warm by mistake.
2. **20 warm invocations** of the same execution environment.
3. Every invocation asks for its log tail. Lambda's `REPORT` line gives
   **Init Duration** (cold only: runtime and process start, imports,
   creating the `Renderer`), **Duration** (the invocation) and **Max Memory
   Used** (the whole process). The handler also returns the time of the
   render call alone (**warm render**).
4. Medians are reported; max memory is the maximum over all 25 invocations.

Client round trips were also recorded, but they are measured around the AWS
CLI, which starts a new process for every call, from a laptop: they measure
the CLI and the network more than Lambda, and are left out here.

The first invocation in a new execution environment measured as follows at 1769 MB.

| document | engine | init | first invocation | total | max memory |
|---|---|--:|--:|--:|--:|
| `invoice`, 2 pages | Rust, glibc | 52 ms | 69 ms | 121 ms | 28 MB |
| | Rust, static musl | 53 ms | 76 ms | 128 ms | 27 MB |
| | Python 3.13 + wheel | 109 ms | 83 ms | 192 ms | 46 MB |
| `report`, 21 pages | Rust, glibc | 52 ms | 124 ms | 176 ms | 33 MB |
| | Rust, static musl | 51 ms | 152 ms | 203 ms | 33 MB |
| | Python 3.13 + wheel | 110 ms | 135 ms | 245 ms | 52 MB |
| `ledger`, 51 pages | Rust, glibc | 52 ms | 787 ms | 839 ms | 140 MB |
| | Rust, static musl | 49 ms | 1,295 ms | 1,344 ms | 133 MB |
| | Python 3.13 + wheel | 105 ms | 814 ms | 919 ms | 169 MB |

Warm render, by memory setting:

| document | engine | 512 MB | 1024 MB | 1769 MB |
|---|---|--:|--:|--:|
| `invoice` | Rust, glibc | 11.3 ms | 8.9 ms | 7.4 ms |
| | Rust, static musl | 36.9 ms | 12.9 ms | 14.0 ms |
| | Python 3.13 + wheel | 13.5 ms | 7.2 ms | 9.2 ms |
| `report` | Rust, glibc | 148 ms | 79 ms | 55 ms |
| | Rust, static musl | 260 ms | 130 ms | 77 ms |
| | Python 3.13 + wheel | 153 ms | 85 ms | 53 ms |
| `ledger` | Rust, glibc | 2,177 ms | 1,022 ms | 605 ms |
| | Rust, static musl | 3,131 ms | 1,527 ms | 845 ms |
| | Python 3.13 + wheel | 2,145 ms | 1,034 ms | 607 ms |

At 1769 MB the native glibc runtime initialized in 52 ms and the Python
runtime in 105–110 ms. Both use the same Rust engine. Their warm times for
the 21-page report were within 2 ms of each other. The 2,600-row ledger
benefited most from increasing memory and was the only document to use
more than 128 MB.

This optional benchmark creates billable AWS resources. Use a dedicated
account and an unused function prefix. The script needs permission to
create, invoke, update and delete the test functions and to pass a
logs-only execution role. Check cleanup if the script is interrupted.

```sh
python3 scripts/lambda_deployed_bench.py \
  --role arn:aws:iam::<account>:role/<logs-only-role> \
  --rust-zip reasyprint-lambda-x86_64.zip \
  --python-wheel reasyprint-0.1.0-cp310-abi3-manylinux_2_17_x86_64.whl \
  --region eu-west-3
```

## How it works

```
HTML ──► DOM ──► cascade ──► box tree ──► layout ──► pagination ──► paint ──► PDF
         dom.rs   css/        boxes.rs     layout/    paginate.rs    paint.rs   (krilla)
                                                      pages.rs
```

- **`css/`** is a from-scratch CSS implementation: tokenizer, selectors with
  specificity, property parsing into a typed `Style`, and the cascade. Owning
  it keeps unsupported input observable (every dropped declaration is a
  warning) and the dependency tree small.
- **`boxes.rs`** turns styled elements into boxes: anonymous blocks and table
  parts, blockification, pseudo-elements, list markers, counters. Fixed and
  running elements leave the flow here.
- **`layout/`** lays each formatting context out on an unbounded vertical axis.
  Inline content is flattened into one string per block so that white-space
  collapsing and line breaking see across element boundaries; shaping results
  are cached on the box and shared by intrinsic sizing and layout, and runs
  that come back (repeated table headers, running headers, a second layout
  pass) are shaped once per render.
- **`layout/grid.rs`**, **`layout/flex.rs`**, **`layout/table.rs`** and
  **`layout/multicol.rs`** are the other formatting contexts. Columns reuse
  the page-breaking rules: the content is laid out as one narrow column,
  then cut into column heights and balanced.
- **`paginate.rs`** cuts that column into pages. A page is a window over the
  column, so breaking never re-runs layout, it only chooses where the next
  window starts. Boxes that sit side by side (the cells of a row, the items
  of a flex line or grid row) rarely share a break position: each is cut at
  its own, and what lies between its break and the page cut is *carried* to
  the top of the next page by the assembler. Break rules degrade in tiers:
  all `avoid` rules, then none, then a cut at the page limit, so pagination
  always terminates.
- **`pages.rs`** distributes fragments over the windows and builds the
  page-level boxes: margin boxes, running elements, fixed boxes. The paint
  list of a page is flat, with brackets around the boxes that transform,
  clip or fade their descendants (`effects.rs` holds the geometry).
- **`tagging.rs`** builds the PDF structure tree from the DOM, so reading
  order is document order whatever the layout does, and marks each draw
  call as content of its element or as an artifact. **`conformance.rs`**
  maps the PDF variants and turns validator findings into messages that
  name the HTML element.
- **`python/`** is the PyO3 binding: a frozen `Renderer` class over the Rust
  one, options as keyword arguments, errors mapped to an exception
  hierarchy, the GIL released for the whole render. It adds no code path to
  the engine: the binding's bytes equal the CLI's.
- **Page references** (`target-counter()`, `counter(pages)`) need a layout to
  know page numbers and change the layout once resolved. Layout runs again
  until they stop moving, at most four times. Documents without such
  references are laid out once.
- **Pages of different widths** use the same loop: when a section's pages
  do not all share one content width, each pass paginates the previous one
  and lays every top-level box out again at the width of the page it
  starts on, until no box changes page width. Documents whose pages share
  one width take no extra pass.

Dependencies do the parts with no reason to be rewritten: `html5ever` (via
`scraper`) for HTML parsing, `rustybuzz` for shaping, `unicode-linebreak` for
break opportunities, `unicode-bidi` for embedding levels, `hypher` for
hyphenation patterns, `wuff` and `flate2` for WOFF2 and WOFF, `usvg` for SVG,
`krilla` for PDF writing, font subsetting, tagging and validation.

## Development

```sh
cargo test --locked
cargo clippy --all-targets --locked -- -D warnings
cargo fmt --all --check
```

CI (`.github/workflows/ci.yml`) runs on every pull request and on `main`:

- `check`: `cargo fmt --check`, a check that `bench/corpus/` is exactly
  what `bench/generate.py` writes, `cargo clippy --all-targets -- -D warnings`
  and `cargo test`, on Linux.
- `fuzz`: renders 600 generated documents in release mode (see
  [Fuzzing](#fuzzing)): a fixed range of seeds on pull requests, a new range
  on every push to `main`.
- `python`: builds the binding's wheel, installs it on CPython 3.10 and 3.14
  and runs `pytest python/tests`, which also checks that the binding's bytes
  equal the CLI's and that renders release the GIL.
- `conformance`: renders each document in `tests/conformance/` as PDF/A-2b
  and as PDF/A-2b + PDF/UA-1, and each document of the public benchmark
  corpus as PDF/A-2b + PDF/UA-1, then validates the files with a pinned release
  of [veraPDF](https://verapdf.org), the reference validator, independent of
  the PDF backend's own checks. The job fails on any non-compliant file and
  uploads the PDFs and veraPDF's XML reports as the `conformance` artifact.
- `wheels`: builds the manylinux2014 wheels for `x86_64` and `aarch64` with
  the `wheel` profile and uploads them as artifacts.
- `lambda`: installs the wheel with `pip --target` in the AWS Lambda images
  for Python 3.11 (Amazon Linux 2) and 3.13 (Amazon Linux 2023), checks that
  the conformance documents render without warnings, and reports cold start
  and warm render times in the job summary; on `aarch64` it runs under QEMU
  and only checks that the wheel loads and renders.

The same check runs locally with `scripts/verapdf.sh`, using a `verapdf`
command on the `PATH` (or `VERAPDF=/path/to/verapdf`), or else the
`verapdf/cli` Docker image:

```sh
scripts/verapdf.sh                 # render and validate, into target/conformance
scripts/verapdf.sh --render-only   # render only, no veraPDF needed
```

Conformance documents must render without warnings and use only the bundled
DejaVu Sans, including in `@page` margin boxes, which inherit their font from
the page and not from the document; `cargo test` checks both.

### The public benchmark corpus

```sh
python3 bench/generate.py      # regenerate bench/corpus/*.html (deterministic)
python3 bench/run.py           # timings, memory and sizes, as Markdown tables
WEASYPRINT_PYTHON=/path/to/python python3 bench/run.py --runs 9 --fresh 3  # also WeasyPrint and fidelity
WEASYPRINT_PYTHON=/path/to/python python3 bench/run.py --fidelity-only   # no timings
```

To rebuild the [README animation](benchmark.gif), run `python3 bench/demo.py`
after the full timing comparison. The script uses reasyprint to typeset the
frames, Poppler (`pdftoppm`) to rasterize the pages and FFmpeg to encode the GIF.

`tests/public_corpus.rs` renders every document of `bench/corpus/` and
checks the page counts and texts recorded in `bench/corpus/manifest.txt`,
with no warning allowed. A document marked `# slow` in the manifest only
runs with `cargo test --release --test public_corpus -- --include-ignored`;
none is at the moment. `tests/table_scaling.rs` checks that table layout
grows linearly with the number of rows, in both border models.
Change the generator, not the HTML: CI fails when the committed documents
differ from its output. The extra DejaVu faces (Sans Bold, Serif, Serif Bold,
Sans Mono) live in `bench/fonts/`, under the DejaVu licence.

Timings depend on the machine and its load: `bench/run.py` prints the load
average with its results; measure on an otherwise idle machine.

### Fuzzing

`tests/fuzz.rs` generates random but plausible documents from a 64-bit seed
and renders each end to end: nested formatting contexts, table spans that
overlap or exceed the grid, nested `calc()`/`min()`/`max()`/`clamp()`,
huge, zero and negative lengths, forced and avoided breaks, positioned and
running elements, bidirectional text, unbalanced CSS. Every case must render
without panicking, within a time budget (10 s per render and 5 ms per page
in release, `REASYPRINT_FUZZ_BUDGET_MS` to tighten it; a hang is reported
after 120 s), produce a PDF with at least one page, and give the same bytes when
rendered twice and by a fresh `Renderer`. It needs no nightly toolchain and
no dependency: generation is structure-aware rather than coverage-guided,
which reaches layout code that mutating HTML bytes rarely does.

```sh
cargo test --test fuzz                                            # 48 cases
REASYPRINT_FUZZ_CASES=5000 cargo test --release --test fuzz -- --nocapture
REASYPRINT_FUZZ_START=0x9999 ...                                  # another range
REASYPRINT_FUZZ_SEED=0x1234abcd cargo test --release --test fuzz  # replay one
REASYPRINT_FUZZ_SEED=0x1234abcd REASYPRINT_FUZZ_DUMP=case.html cargo test --test fuzz
```

A dumped case renders with `reasyprint case.html out.pdf -u tests --lenient`.
`REASYPRINT_FUZZ_VERBOSE=1` prints each case's page count and render time.
Fix what it finds with a regression test reproducing the minimal input, in
the test file of the area concerned.

### Guarding your own documents

`tests/corpus.rs` reads an optional manifest at `fixtures/private/manifest.txt`.
Git ignores the entire `fixtures/` directory. Each line names an HTML
file and its expected page count. Indent checks below the file they apply to.

```text
# file          pages
invoice.html    2
report.html     21
    passes 2
    page 2 contains Contents
    every page from 3 contains Annual operations review 2026
```

Every listed document must also render without warnings.

### Comparing with WeasyPrint

Render the same HTML with both engines, then compare text geometry and pixels:

```sh
python -c "from weasyprint import HTML; HTML(filename='report.html').write_pdf('ref.pdf')"
./target/release/reasyprint report.html out.pdf
uv run --with pymupdf scripts/textdiff.py out.pdf ref.pdf
uv run --with pymupdf --with pillow scripts/compare.py out.pdf ref.pdf --out diff/
```

Compare on identical HTML only: templates that measure text to size columns
give different markup from one environment to the next.
