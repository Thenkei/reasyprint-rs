# reasyprint

**Render HTML and CSS to paginated PDFs in Rust.** Use the CLI, embed the
renderer in a Rust or Python service, or deploy it as a native AWS Lambda.
No browser, JavaScript runtime or network requests.

With fonts cached on an Apple M3, reasyprint rendered a
[two-page invoice](bench/corpus/invoice.html) in **3.07 ms** and a
[21-page report](bench/corpus/report.html) in **18.87 ms**.
[See the benchmark and layout differences](#benchmarks).

![Warm HTML-to-PDF medians versus WeasyPrint 69.0. Invoice 30×, product catalog 81× and annual report 28× faster on the test machine.](docs/benchmark.gif)

## Try it

From a checkout with the Rust toolchain installed, render the invoice
shown above. The sample includes its fonts.

```sh
cargo build --release --locked
./target/release/reasyprint bench/corpus/invoice.html invoice.pdf --stats
```

Open `invoice.pdf` to inspect the line items, repeated headers and totals.
`--stats` reports the page count, file size and time spent parsing, styling,
laying out and painting the document.

## What you can build

- **Reports with page references.** Generate a table of contents, running
  section titles, page numbers, bookmarks and clickable links with print CSS.
- **Long tables.** Repeat headers and footers across page breaks. The
  [ledger example](bench/corpus/ledger.html) spans 2,600 rows and 51 pages.
- **Accessible and archival documents.** Request tagged PDFs, PDF/UA-1 or
  PDF/A. CI validates the bundled examples with veraPDF.
- **Layout tests.** The Rust API exposes text positions and element bounds
  per page. Assert that an invoice total stays with its label before shipping
  a template change.

**Experimental v0.1.** Support for floats is partial. Vertical writing
is unsupported. Check [CSS coverage](docs/reference.md#css-support)
and [limits](docs/reference.md#limits) for your templates. Use trusted local
assets and [restrict file access](docs/reference.md#operating-it).

## Embed it

Reuse a `Renderer` across requests to keep parsed fonts in memory.

### Rust

```rust
use reasyprint::{Options, Renderer};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let renderer = Renderer::new();
    let html = std::fs::read_to_string("bench/corpus/invoice.html")?;
    let options = Options {
        base_dir: Some(std::fs::canonicalize("bench/corpus")?),
        ..Options::default()
    };
    let output = renderer.render(&html, &options)?;
    for warning in &output.warnings {
        eprintln!("warning: {warning}");
    }
    std::fs::write("invoice.pdf", output.pdf)?;
    Ok(())
}
```

### Python

With Rust and Python 3.10+ installed, run `python -m pip install ./python`
in a virtual environment at the repository root.

```python
from pathlib import Path
from reasyprint import Renderer

renderer = Renderer()
source = Path("bench/corpus/invoice.html").resolve()
report = renderer.render_with_report(
    source.read_text(encoding="utf-8"), base_dir=source.parent, max_pages=10
)
print(report.page_count, report.warnings)
Path("invoice.pdf").write_bytes(report.pdf)
```

[Python API and wheels](docs/reference.md#using-it-from-python) ·
[Native AWS Lambda](docs/reference.md#running-it-on-aws-lambda-without-python) ·
[Lambda benchmarks](docs/reference.md#measured-in-deployed-lambda-functions)

## Benchmarks

On ten [synthetic documents](bench/corpus), reasyprint rendered **13× to
81× faster** than [WeasyPrint](https://weasyprint.org/) 69.0 in this run.
Both engines produced the same page counts. Four documents had no unmatched
text spans or shifts over 0.5 pt. Hyphenation, columns and page breaks caused
larger differences elsewhere. On the worst newsletter page, **21.5%** of
pixels differed. [Inspect the per-document comparisons](docs/reference.md#fidelity).

| HTML input | Pages | reasyprint | WeasyPrint 69.0 | Speedup |
|---|---:|---:|---:|---:|
| [dashboard](bench/corpus/dashboard.html) | 1 | 1.89 ms | 67.4 ms | 36× |
| [letter](bench/corpus/letter.html) | 1 | 1.96 ms | 25.7 ms | 13× |
| [multilingual](bench/corpus/multilingual.html) | 1 | 1.83 ms | 33.9 ms | 19× |
| [accessible](bench/corpus/accessible.html) | 2 | 1.96 ms | 41.4 ms | 21× |
| [invoice](bench/corpus/invoice.html) | 2 | 3.07 ms | 92.5 ms | 30× |
| [catalog](bench/corpus/catalog.html) | 6 | 5.70 ms | 462.4 ms | 81× |
| [newsletter](bench/corpus/newsletter.html) | 6 | 11.56 ms | 469.7 ms | 41× |
| [contract](bench/corpus/contract.html) | 10 | 11.05 ms | 185.5 ms | 17× |
| [report](bench/corpus/report.html) | 21 | 18.87 ms | 522.6 ms | 28× |
| [ledger](bench/corpus/ledger.html) | 51 | 224.24 ms | 9,236.6 ms | 41× |

**Method.** Median of nine warm renders per engine after one full warm-up per
document. Each engine starts with the same HTML in memory and loads the same
DejaVu fonts. reasyprint reuses a `Renderer` and WeasyPrint reuses a
`FontConfiguration`. Timings end at PDF bytes and exclude process startup
and writing the file. Measured on 27 December 2026 on an Apple M3 running
macOS 27.3, Rust 1.94.0 in release mode, Python 3.12.9 and Pango 1.58.2.
Results depend on the machine, load and layout.

Run the comparison with `uv` on your `PATH` and a Python environment containing
WeasyPrint 69.0 and its native dependencies. Omit `WEASYPRINT_PYTHON` to
benchmark reasyprint alone.

```sh
WEASYPRINT_PYTHON="$(command -v python3)" python3 bench/run.py --runs 9 --fresh 3
```

The runner writes PDFs and measurements to `target/bench/`.
[Results from this run](docs/benchmark.json) ·
[Memory and CLI latency](docs/reference.md#timing-and-memory) ·
[Rebuild the GIF](docs/reference.md#the-public-benchmark-corpus)

## Contributing

Run `cargo test --locked` and `cargo fmt --all --check`. For a layout bug,
include a minimal HTML example with invented data and the expected page
break or text position. See [how it works](docs/reference.md#how-it-works)
and [development checks](docs/reference.md#development).

## License

MIT, see [LICENSE](LICENSE). The test font `tests/fonts/DejaVuSans.ttf` is
redistributed under the DejaVu Fonts license in
[tests/fonts/LICENSE-DejaVu.txt](tests/fonts/LICENSE-DejaVu.txt), and
`tests/fonts/DejaVuSans-subset.woff2` is a subset of it. The DejaVu faces in
`bench/fonts/` are under the same licence, in
[bench/fonts/LICENSE-DejaVu.txt](bench/fonts/LICENSE-DejaVu.txt). The hyphenation
patterns compiled in through the `hypher` crate come from the TeX
hyphenation project and keep their own licences (LPPL, MPL, MIT and others,
depending on the language); see that crate for the details.

reasyprint is an independent implementation and shares no code with
WeasyPrint.
