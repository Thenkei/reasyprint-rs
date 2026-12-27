"""Smoke test and latency of the native Lambda package, in the Lambda image.

    python3 scripts/lambda_native_bench.py <package dir> <document>... [--runs 10]
        [--image public.ecr.aws/lambda/provided:al2023]

<package dir> holds `bootstrap` and the files the documents need, laid out
as in the deployment zip (`bench/corpus/…`, `bench/fonts/…`, `tests/fonts/…`);
documents are paths relative to it.

For each document, a new container of the AWS Lambda `provided.al2023` base
image runs the package under the image's Runtime Interface Emulator: the
first invocation renders the document once (what an invocation right after
a cold start pays, the process start excluded), the second renders it
`--runs` times in the same execution environment (warm). Then one `html`
request checks the production shape (HTML in, PDF in base64 out).

Any handler error, or a PDF that does not start with `%PDF-`, fails with
exit code 1. Prints a Markdown table, ready for $GITHUB_STEP_SUMMARY.
Needs Docker and nothing else.
"""

from __future__ import annotations

import argparse
import base64
import json
import statistics
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

PORT = 9000
URL = f"http://localhost:{PORT}/2015-03-31/functions/function/invocations"


def invoke(payload: dict) -> dict:
    request = urllib.request.Request(URL, data=json.dumps(payload).encode(), method="POST")
    with urllib.request.urlopen(request, timeout=300) as response:
        body = json.loads(response.read())
    if isinstance(body, dict) and "errorMessage" in body:
        raise SystemExit(f"handler error for {payload.get('document', 'html')}: {body['errorMessage']}")
    return body


def start(image: str, package: Path) -> str:
    container = subprocess.run(
        [
            "docker", "run", "-d", "--rm", "-p", f"{PORT}:8080",
            "-v", f"{package}:/var/task:ro",
            "-v", f"{package / 'bootstrap'}:/var/runtime/bootstrap:ro",
            image, "bootstrap",
        ],
        check=True, capture_output=True, text=True,
    ).stdout.strip()
    # The emulator accepts connections within a second or two.
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        try:
            urllib.request.urlopen(f"http://localhost:{PORT}/", timeout=1)
            return container
        except urllib.error.HTTPError:
            return container
        except OSError:
            time.sleep(0.2)
    stop(container)
    raise SystemExit("the Lambda emulator did not start")


def stop(container: str) -> None:
    subprocess.run(["docker", "stop", "-t", "1", container], check=False, capture_output=True)


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("package", type=Path)
    parser.add_argument("documents", nargs="+")
    parser.add_argument("--runs", type=int, default=10)
    parser.add_argument("--image", default="public.ecr.aws/lambda/provided:al2023")
    args = parser.parse_args()
    package = args.package.resolve()

    rows = []
    for document in args.documents:
        container = start(args.image, package)
        try:
            first = invoke({"document": document})
            warm = invoke({"document": document, "runs": args.runs})
        finally:
            stop(container)
        if not first["first_invocation"] or warm["first_invocation"]:
            raise SystemExit(f"{document}: the two invocations did not share one environment")
        rows.append(
            (
                Path(document).name,
                warm["page_count"],
                first["times_ms"][0],
                statistics.median(warm["times_ms"]),
                warm["peak_mb"],
                first["init_ms"],
            )
        )

    container = start(args.image, package)
    try:
        letter = (package / "bench" / "corpus" / "letter.html").read_text(encoding="utf-8")
        response = invoke({"html": letter, "base_dir": "bench/corpus"})
    finally:
        stop(container)
    pdf = base64.b64decode(response["pdf_base64"])
    if not pdf.startswith(b"%PDF-") or len(pdf) != response["bytes"]:
        raise SystemExit("the html request did not return the PDF")
    if response["warnings"]:
        raise SystemExit(f"the html request rendered with warnings: {response['warnings']}")

    print(f"Native `bootstrap` in `{args.image}` (Runtime Interface Emulator), times in ms:\n")
    print("| document | pages | first invocation | warm median | peak memory | renderer init |")
    print("|---|--:|--:|--:|--:|--:|")
    for name, pages, cold, warm_ms, peak, init in rows:
        print(f"| `{name}` | {pages} | {cold:.2f} | {warm_ms:.2f} | {peak:.0f} MB | {init:.2f} |")
    print(
        f"\n`html` request (`letter.html` inline): {response['page_count']} page(s), "
        f"{response['bytes']} bytes in base64, {response['render_ms']:.2f} ms."
    )


if __name__ == "__main__":
    sys.exit(main())
