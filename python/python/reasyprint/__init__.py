"""HTML/CSS paged-media to PDF renderer.

Keep one :class:`Renderer` per worker: it caches parsed fonts across renders.
Renders release the GIL, so one renderer can serve several threads.

    >>> from reasyprint import Renderer
    >>> renderer = Renderer()
    >>> pdf = renderer.render("<p>Hello</p>", base_dir="templates")
"""

from __future__ import annotations

import threading
from typing import Any

from ._native import (
    ConformanceError,
    PageLimitError,
    ReasyprintError,
    Renderer,
    Report,
    ResourceError,
    Timings,
    __version__,
)

__all__ = [
    "ConformanceError",
    "PageLimitError",
    "ReasyprintError",
    "Renderer",
    "Report",
    "ResourceError",
    "Timings",
    "__version__",
    "render",
]

_default: Renderer | None = None
_default_lock = threading.Lock()


def render(html: str, **options: Any) -> bytes:
    """Renders with a process-wide :class:`Renderer`, created on first use.

    Takes the keyword arguments of :meth:`Renderer.render`.
    """
    global _default
    renderer = _default
    if renderer is None:
        with _default_lock:
            if _default is None:
                _default = Renderer()
            renderer = _default
    return renderer.render(html, **options)
