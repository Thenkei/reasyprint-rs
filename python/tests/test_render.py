"""The Python contract of the binding: outputs, options, errors, threads.

Documents use the DejaVu Sans bundled in the repository's tests/fonts, so the
results do not depend on the fonts installed on the machine.
"""

from __future__ import annotations

import datetime
import os
import shutil
import subprocess
import threading
import time
from pathlib import Path

import pytest

import reasyprint
from reasyprint import (
    ConformanceError,
    PageLimitError,
    ReasyprintError,
    Renderer,
    ResourceError,
)

REPO = Path(__file__).resolve().parents[2]
TESTS = REPO / "tests"

BASE_CSS = """
@font-face { font-family: Test; src: url(fonts/DejaVuSans.ttf) }
@page { size: A4; margin: 20mm }
body { font: 10pt/14pt Test }
"""


def document(body: str, css: str = "", head: str = "") -> str:
    return (
        f"<!doctype html><html lang=en><head><title>Test</title>{head}"
        f"<style>{BASE_CSS}{css}</style></head><body>{body}</body></html>"
    )


@pytest.fixture(scope="module")
def renderer() -> Renderer:
    return Renderer()


def test_renders_a_pdf(renderer: Renderer) -> None:
    pdf = renderer.render(document("<p>Hello</p>"), base_dir=TESTS)
    assert isinstance(pdf, bytes)
    assert pdf.startswith(b"%PDF-")
    assert pdf.rstrip().endswith(b"%%EOF")


def test_output_is_deterministic(renderer: Renderer) -> None:
    html = document("<h1>Title</h1><p>Some text.</p>")
    assert renderer.render(html, base_dir=TESTS) == renderer.render(html, base_dir=TESTS)
    assert Renderer().render(html, base_dir=str(TESTS)) == renderer.render(html, base_dir=TESTS)


def test_report_gives_pages_warnings_and_timings(renderer: Renderer) -> None:
    html = document("<p>One</p><p style='break-before: page'>Two</p>", css="p { colour: red }")
    report = renderer.render_with_report(html, base_dir=TESTS)
    assert report.pdf.startswith(b"%PDF-")
    assert report.page_count == 2
    assert report.layout_passes >= 1
    assert any("colour" in warning for warning in report.warnings), report.warnings
    timings = report.timings
    assert timings.total > 0
    assert timings.total >= max(timings.parse, timings.style, timings.layout, timings.paint)
    assert "page_count=2" in repr(report)


def test_module_level_render_shares_one_renderer() -> None:
    html = document("<p>x</p>")
    assert reasyprint.render(html, base_dir=TESTS) == Renderer().render(html, base_dir=TESTS)
    assert reasyprint.__version__


def test_missing_resource_raises_resource_error(renderer: Renderer) -> None:
    html = document("<p>x</p>", css="@font-face { font-family: X; src: url(fonts/missing.otf) }")
    with pytest.raises(ResourceError) as raised:
        renderer.render(html, base_dir=TESTS)
    assert "missing.otf" in raised.value.url
    assert raised.value.reason
    assert isinstance(raised.value, ReasyprintError)


def test_lenient_mode_reports_missing_resources_as_warnings(renderer: Renderer) -> None:
    html = document(
        "<p>x</p>", css="@font-face { font-family: X; src: url(fonts/missing.otf) }"
    )
    report = renderer.render_with_report(html, base_dir=TESTS, strict_resources=False)
    assert any("missing.otf" in warning for warning in report.warnings), report.warnings


def test_allowed_roots_confine_file_access(renderer: Renderer, tmp_path: Path) -> None:
    with pytest.raises(ResourceError) as raised:
        renderer.render(document("<p>x</p>"), base_dir=TESTS, allowed_roots=[tmp_path])
    assert "DejaVuSans.ttf" in raised.value.url


def test_conformance_error_lists_violations(renderer: Renderer) -> None:
    html = (
        "<!doctype html><html><head><style>"
        f"{BASE_CSS}</style></head><body><img src='fonts/missing.png'><p>x</p></body></html>"
    )
    with pytest.raises(ConformanceError) as raised:
        renderer.render(html, base_dir=TESTS, pdf_variant="pdf/ua-1", strict_resources=False)
    error = raised.value
    assert error.variant == "PDF/UA-1"
    assert isinstance(error.violations, list) and error.violations
    assert any("title" in violation.lower() for violation in error.violations), error.violations


def test_conformance_with_a_creation_date(renderer: Renderer) -> None:
    html = document("<p>Archived</p>")
    for date in ("2026-11-14", datetime.date(2026, 11, 14), datetime.datetime(2026, 11, 14, 9, 30)):
        pdf = renderer.render(html, base_dir=TESTS, pdf_variant="pdf/a-2b", creation_date=date)
        assert pdf.startswith(b"%PDF-")
    with pytest.raises(ConformanceError):
        renderer.render(html, base_dir=TESTS, pdf_variant="pdf/a-2b")


@pytest.mark.parametrize(
    "options",
    [
        {"pdf_variant": "pdf/x-9"},
        {"creation_date": "yesterday"},
        {"creation_date": 20261114},
        {"compression": "fast"},
        {"max_pages": 0},
    ],
)
def test_invalid_options_raise_value_error(renderer: Renderer, options: dict) -> None:
    with pytest.raises(ValueError):
        renderer.render(document("<p>x</p>"), base_dir=TESTS, **options)


def test_uncompressed_content_streams_are_larger(renderer: Renderer) -> None:
    html = document("<h1>Title</h1>" + "<p>Some text.</p>" * 40)
    default = renderer.render(html, base_dir=TESTS)
    assert renderer.render(html, base_dir=TESTS, compression="default") == default
    raw = renderer.render(html, base_dir=TESTS, compression="none")
    assert raw.startswith(b"%PDF-")
    assert len(raw) > len(default)
    assert renderer.render(html, base_dir=TESTS, compression="none") == raw


def test_page_limit(renderer: Renderer) -> None:
    html = document(
        "<section>One</section><section>Two</section><section>Three</section>",
        css="section + section { break-before: page }",
    )
    free = renderer.render(html, base_dir=TESTS)
    assert renderer.render(html, base_dir=TESTS, max_pages=3) == free
    with pytest.raises(PageLimitError) as raised:
        renderer.render_with_report(html, base_dir=TESTS, max_pages=2)
    assert raised.value.limit == 2
    assert isinstance(raised.value, ReasyprintError)


def test_options_are_keyword_only(renderer: Renderer) -> None:
    with pytest.raises(TypeError):
        renderer.render(document("<p>x</p>"), TESTS)  # type: ignore[misc]


def long_document() -> str:
    paragraph = "<p>" + "Lorem ipsum dolor sit amet, consectetur adipiscing elit. " * 12 + "</p>"
    return document(paragraph * 1500)


def test_renders_release_the_gil(renderer: Renderer) -> None:
    html = long_document()
    render_time = renderer.render_with_report(html, base_dir=TESTS).timings.total
    if render_time < 0.05:
        pytest.skip(f"render too fast to observe ({render_time * 1000:.1f} ms)")

    go = threading.Event()
    finished = threading.Event()

    def work() -> None:
        go.wait()
        renderer.render(html, base_dir=TESTS)
        finished.set()

    thread = threading.Thread(target=work)
    # `start` itself waits for the new thread, so the render only begins once
    # this thread is already in the measuring loop below.
    thread.start()
    # While the render runs, this thread must keep running: with the GIL
    # held for the whole render, it would stall for the render's duration.
    last = time.perf_counter()
    longest_stall = 0.0
    go.set()
    while not finished.is_set():
        now = time.perf_counter()
        longest_stall = max(longest_stall, now - last)
        last = now
    thread.join()
    assert longest_stall < render_time / 2, (longest_stall, render_time)


def test_one_renderer_serves_several_threads(renderer: Renderer) -> None:
    html = document("<h1>Shared</h1>" + "<p>Paragraph of text.</p>" * 50)
    expected = renderer.render(html, base_dir=TESTS)
    results: list[bytes] = []
    errors: list[BaseException] = []
    lock = threading.Lock()

    def work() -> None:
        try:
            for _ in range(5):
                pdf = renderer.render(html, base_dir=TESTS)
                with lock:
                    results.append(pdf)
        except BaseException as error:  # noqa: BLE001 - reported below
            with lock:
                errors.append(error)

    threads = [threading.Thread(target=work) for _ in range(4)]
    for thread in threads:
        thread.start()
    for thread in threads:
        thread.join()
    assert not errors, errors
    assert len(results) == 20
    assert all(pdf == expected for pdf in results)


def cli() -> Path | None:
    configured = os.environ.get("REASYPRINT_CLI")
    if configured:
        return Path(configured)
    for profile in ("release", "debug"):
        candidate = REPO / "target" / profile / "reasyprint"
        if candidate.exists():
            return candidate
    found = shutil.which("reasyprint")
    return Path(found) if found else None


def test_bytes_match_the_cli(renderer: Renderer, tmp_path: Path) -> None:
    binary = cli()
    if binary is None:
        pytest.skip("no reasyprint CLI built (set REASYPRINT_CLI or cargo build)")
    source = TESTS / "conformance" / "report.html"
    output = tmp_path / "report.pdf"
    subprocess.run(
        [str(binary), str(source), str(output), "--quiet", "--pdf-variant", "pdf/a-2b"],
        check=True,
    )
    pdf = renderer.render(
        source.read_text(encoding="utf-8"), base_dir=source.parent, pdf_variant="pdf/a-2b"
    )
    assert pdf == output.read_bytes()
