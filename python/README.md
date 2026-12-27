# reasyprint for Python

Python binding for [reasyprint](https://github.com/Thenkei/reasyprint-rs), an
HTML/CSS paged-media to PDF renderer written in Rust. No Pango, Cairo or
fontconfig needed at run time: the wheel is self-contained.

```python
from reasyprint import Renderer, ResourceError, ConformanceError

renderer = Renderer()  # one per worker: fonts stay parsed across renders

pdf: bytes = renderer.render(html, base_dir="templates", allowed_roots=["templates"])

report = renderer.render_with_report(html, base_dir="templates", pdf_variant="pdf/a-2b+pdf/ua-1",
                                     creation_date="2026-11-14")
assert not report.warnings, report.warnings
print(report.page_count, report.timings.total)
```

- Renders release the GIL; one `Renderer` can be shared between threads.
- Errors: `ResourceError` (`url`, `reason`), `ConformanceError` (`variant`,
  `violations`), both subclasses of `ReasyprintError`; invalid options raise
  `ValueError`.
- `reasyprint.render(html, **options)` uses a process-wide renderer.

Build from source with [maturin](https://www.maturin.rs): `maturin develop`
or `maturin build --release` in this directory.
