"""Measure reasyprint in deployed AWS Lambda functions, cold and warm, at
several memory settings, then delete the functions.

    python3 scripts/lambda_deployed_bench.py \
        --role arn:aws:iam::<account>:role/<execution-role> \
        --rust-zip reasyprint-lambda-x86_64.zip \
        --python-wheel reasyprint-0.1.0-cp310-abi3-manylinux_2_17_x86_64.whl \
        [--region eu-west-3] [--profile name] [--cold 5] [--warm 20]

- `--rust-zip` is the `reasyprint-lambda-x86_64` artifact of CI's
  `lambda-native` job (`bootstrap` plus the public corpus), deployed on the
  `provided.al2023` runtime.
- `--python-wheel` is a manylinux wheel of the binding; the script packages
  it with `bench/lambda/python_handler.py` and the public corpus for the
  `python3.13` runtime.

Either may be left out. The functions are named `<prefix>-rs` and
`<prefix>-py` (default prefix `reasyprint-bench`), x86_64, and run with
`--role`, which needs nothing beyond writing its own logs. Choose an unused
prefix. Only functions created by this run are deleted at the end.

For each memory setting and document: `--cold` cold starts, each forced by
setting a new environment variable value (Lambda then discards its execution
environments), then `--warm` invocations of the last environment. Every
invocation asks for its log tail, whose REPORT line gives Init Duration (cold
only), Duration and Max Memory Used; the handler's own `times_ms` gives the
render time alone. Medians are reported. Client round trips are measured
around the AWS CLI, which starts a new process per call: they mostly measure
the CLI. Needs the AWS CLI v2. Writes `<out>.json` and `<out>.md`.
"""

from __future__ import annotations

import argparse
import base64
import json
import re
import shutil
import statistics
import subprocess
import tempfile
import time
import uuid
import zipfile
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
REPORT = re.compile(
    r"Duration: (?P<duration>[\d.]+) ms.*?Max Memory Used: (?P<memory>\d+) MB"
    r"(?:.*?Init Duration: (?P<init>[\d.]+) ms)?",
    re.S,
)


class Aws:
    def __init__(self, region: str | None, profile: str | None):
        self.extra = (["--region", region] if region else []) + (["--profile", profile] if profile else [])

    def __call__(self, *args: str, check: bool = True) -> dict:
        out = subprocess.run(
            ["aws", *args, *self.extra, "--output", "json"], capture_output=True, text=True
        )
        if check and out.returncode != 0:
            raise RuntimeError(f"aws {' '.join(args[:2])}: {out.stderr.strip()}")
        return json.loads(out.stdout) if out.stdout.strip() else {}


def python_package(wheel: Path, workdir: Path) -> Path:
    """The wheel's contents, the handler and the corpus, zipped."""
    package = workdir / "python"
    with zipfile.ZipFile(wheel) as archive:
        archive.extractall(package)
    shutil.copy(REPO / "bench" / "lambda" / "python_handler.py", package / "handler.py")
    shutil.copytree(REPO / "bench" / "corpus", package / "bench" / "corpus")
    shutil.copytree(REPO / "bench" / "fonts", package / "bench" / "fonts")
    (package / "tests" / "fonts").mkdir(parents=True)
    shutil.copy(REPO / "tests" / "fonts" / "DejaVuSans.ttf", package / "tests" / "fonts")
    return Path(shutil.make_archive(str(workdir / "python"), "zip", package))


def create(aws: Aws, name: str, runtime: str, handler: str, role: str, package: Path) -> None:
    aws(
        "lambda", "create-function", "--function-name", name, "--runtime", runtime,
        "--handler", handler, "--architectures", "x86_64", "--role", role,
        "--zip-file", f"fileb://{package}", "--timeout", "120",
        "--tags", "purpose=reasyprint-benchmark-temporary",
    )


def configure(aws: Aws, name: str, memory: int) -> None:
    aws(
        "lambda", "update-function-configuration", "--function-name", name,
        "--memory-size", str(memory),
        "--environment", json.dumps({"Variables": {"BENCH_NONCE": uuid.uuid4().hex}}),
    )
    aws("lambda", "wait", "function-updated-v2", "--function-name", name)


def invoke(aws: Aws, name: str, payload: dict) -> dict:
    with tempfile.NamedTemporaryFile(suffix=".json") as out:
        start = time.perf_counter()
        meta = aws(
            "lambda", "invoke", "--function-name", name, "--log-type", "Tail",
            "--cli-binary-format", "raw-in-base64-out", "--payload", json.dumps(payload), out.name,
        )
        roundtrip = (time.perf_counter() - start) * 1000
        body = json.loads(Path(out.name).read_text())
    if meta.get("FunctionError"):
        raise RuntimeError(f"{name}: {body}")
    report = REPORT.search(base64.b64decode(meta["LogResult"]).decode())
    return {
        "roundtrip_ms": roundtrip,
        "duration_ms": float(report["duration"]),
        "max_memory_mb": int(report["memory"]),
        "init_ms": float(report["init"]) if report["init"] else None,
        "body": body,
    }


def measure(aws: Aws, engine: str, name: str, memories, documents, cold: int, warm: int) -> list[dict]:
    rows = []
    for memory in memories:
        for doc in documents:
            payload = {"document": f"bench/corpus/{doc}", "runs": 1}
            colds = []
            for _ in range(cold):
                configure(aws, name, memory)
                colds.append(invoke(aws, name, payload))
            warms = [invoke(aws, name, payload) for _ in range(warm)]
            row = {
                "engine": engine, "memory": memory, "document": doc,
                "pages": colds[0]["body"]["page_count"],
                "cold_init_ms": statistics.median(c["init_ms"] or 0 for c in colds),
                "cold_duration_ms": statistics.median(c["duration_ms"] for c in colds),
                "cold_roundtrip_ms": statistics.median(c["roundtrip_ms"] for c in colds),
                "warm_duration_ms": statistics.median(w["duration_ms"] for w in warms),
                "warm_render_ms": statistics.median(w["body"]["times_ms"][0] for w in warms),
                "warm_roundtrip_ms": statistics.median(w["roundtrip_ms"] for w in warms),
                "max_memory_mb": max(c["max_memory_mb"] for c in colds + warms),
                "all_cold": all(c["init_ms"] is not None for c in colds),
            }
            rows.append(row)
            print(json.dumps(row), flush=True)
    return rows


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--role", required=True, help="execution role ARN (logs only is enough)")
    parser.add_argument("--rust-zip", type=Path)
    parser.add_argument("--python-wheel", type=Path)
    parser.add_argument("--python-runtime", default="python3.13")
    parser.add_argument("--prefix", default="reasyprint-bench")
    parser.add_argument("--region")
    parser.add_argument("--profile")
    parser.add_argument("--memory", type=int, nargs="+", default=[512, 1024, 1769])
    parser.add_argument("--documents", nargs="+", default=["invoice.html", "report.html", "ledger.html"])
    parser.add_argument("--cold", type=int, default=5)
    parser.add_argument("--warm", type=int, default=20)
    parser.add_argument("--out", type=Path, default=Path("lambda-deployed"))
    args = parser.parse_args()
    if not (args.rust_zip or args.python_wheel):
        parser.error("give --rust-zip, --python-wheel or both")

    aws = Aws(args.region, args.profile)
    results: list[dict] = []
    created: list[str] = []
    with tempfile.TemporaryDirectory() as workdir:
        targets = []
        if args.rust_zip:
            targets.append(("rust", f"{args.prefix}-rs", "provided.al2023", "bootstrap", args.rust_zip))
        if args.python_wheel:
            package = python_package(args.python_wheel, Path(workdir))
            targets.append(("python", f"{args.prefix}-py", args.python_runtime, "handler.handler", package))
        try:
            for engine, name, runtime, handler, package in targets:
                create(aws, name, runtime, handler, args.role, package)
                created.append(name)
                aws("lambda", "wait", "function-active-v2", "--function-name", name)
                results += measure(aws, engine, name, args.memory, args.documents, args.cold, args.warm)
        finally:
            for name in created:
                aws("lambda", "delete-function", "--function-name", name, check=False)

    args.out.with_suffix(".json").write_text(json.dumps(results, indent=1))
    lines = [
        "| engine | memory | document | pages | cold: init | cold: invocation | warm: invocation "
        "| warm: render | max memory |",
        "|---|--:|---|--:|--:|--:|--:|--:|--:|",
    ]
    for r in results:
        lines.append(
            f"| {r['engine']} | {r['memory']} MB | `{r['document']}` | {r['pages']} | {r['cold_init_ms']:.0f} ms "
            f"| {r['cold_duration_ms']:.0f} ms | {r['warm_duration_ms']:.1f} ms | {r['warm_render_ms']:.1f} ms "
            f"| {r['max_memory_mb']} MB |"
        )
    args.out.with_suffix(".md").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))


if __name__ == "__main__":
    main()
