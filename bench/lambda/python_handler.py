"""Benchmark handler for the `python3.x` Lambda runtimes, used by
`scripts/lambda_deployed_bench.py`: renders one public corpus document
`runs` times with a Renderer created once per execution environment, and
reports timings in the same shape as the native handler's document request.

Event: {"document": "bench/corpus/report.html", "runs": 1}
"""

import os
import time

_start = time.perf_counter()
import reasyprint  # noqa: E402

RENDERER = reasyprint.Renderer()
INIT_MS = (time.perf_counter() - _start) * 1000
ROOT = os.environ.get("LAMBDA_TASK_ROOT", os.path.dirname(os.path.abspath(__file__)))
CORPUS = os.path.join(ROOT, "bench", "corpus")
_first = [True]


def _peak_mb():
    # VmHWM: this process's resident high-water mark (ru_maxrss would not
    # reset across exec on Linux).
    with open("/proc/self/status", encoding="ascii") as status:
        for line in status:
            if line.startswith("VmHWM:"):
                return int(line.split()[1]) / 1024
    return None


def handler(event, context):
    # Only corpus documents: the name is reduced to its last component.
    name = os.path.basename(str(event.get("document", "report.html")))
    runs = int(event.get("runs", 1))
    if not 1 <= runs <= 1000:
        raise ValueError("runs must be between 1 and 1000")
    path = os.path.join(CORPUS, name)
    with open(path, encoding="utf-8") as f:
        html = f.read()
    times, pages, size = [], 0, 0
    for _ in range(runs):
        start = time.perf_counter()
        report = RENDERER.render_with_report(html, base_dir=CORPUS)
        times.append((time.perf_counter() - start) * 1000)
        pages, size = report.page_count, len(report.pdf)
    first, _first[0] = _first[0], False
    return {
        "first_invocation": first,
        "init_ms": INIT_MS,
        "times_ms": times,
        "page_count": pages,
        "bytes": size,
        "peak_mb": _peak_mb(),
    }
