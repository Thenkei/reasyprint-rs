import datetime
import os
from collections.abc import Sequence
from typing import Literal, Optional, Union, final

__version__: str

_Path = Union[str, os.PathLike[str]]
_Date = Union[str, datetime.date, datetime.datetime]

class ReasyprintError(Exception):
    """Base class of every error raised by a render."""

class ResourceError(ReasyprintError):
    """A font, stylesheet or image could not be loaded, decoded or was not allowed."""

    url: str
    reason: str

class ConformanceError(ReasyprintError):
    """The document cannot claim the requested PDF standard."""

    variant: str
    violations: list[str]

class PageLimitError(ReasyprintError):
    """The document needs more pages than ``max_pages`` allows; no page was painted."""

    limit: int

@final
class Timings:
    """Wall-clock time per stage of a render, in seconds."""

    @property
    def parse(self) -> float: ...
    @property
    def style(self) -> float: ...
    @property
    def layout(self) -> float: ...
    @property
    def paint(self) -> float: ...
    @property
    def total(self) -> float: ...

@final
class Report:
    """The PDF and what the render reported about it."""

    @property
    def pdf(self) -> bytes: ...
    @property
    def page_count(self) -> int: ...
    @property
    def layout_passes(self) -> int: ...
    @property
    def warnings(self) -> list[str]:
        """Everything ignored or approximated, deduplicated."""
    @property
    def timings(self) -> Timings: ...

@final
class Renderer:
    """A reusable renderer: parsed fonts are cached for its lifetime."""

    def __init__(self) -> None: ...
    def render(
        self,
        html: str,
        *,
        base_dir: Optional[_Path] = None,
        allowed_roots: Optional[Sequence[_Path]] = None,
        strict_resources: bool = True,
        pdf_variant: Optional[str] = None,
        tagged: bool = False,
        creation_date: Optional[_Date] = None,
        compression: Optional[Literal["default", "none"]] = None,
        max_pages: Optional[int] = None,
    ) -> bytes:
        """Renders an HTML document and returns the PDF bytes.

        ``base_dir`` is the directory relative URLs resolve against;
        ``allowed_roots`` confines local file access; ``pdf_variant`` is
        ``"pdf/a-2b"``, ``"pdf/ua-1"``, both joined by ``+``, etc.;
        ``compression="none"`` leaves page content streams uncompressed
        (faster renders, larger files); ``max_pages`` fails the render,
        before any page is painted, when the document needs more pages.
        Raises :class:`ResourceError`, :class:`ConformanceError`,
        :class:`PageLimitError` or :class:`ReasyprintError`, and
        :class:`ValueError` for invalid options.
        """
    def render_with_report(
        self,
        html: str,
        *,
        base_dir: Optional[_Path] = None,
        allowed_roots: Optional[Sequence[_Path]] = None,
        strict_resources: bool = True,
        pdf_variant: Optional[str] = None,
        tagged: bool = False,
        creation_date: Optional[_Date] = None,
        compression: Optional[Literal["default", "none"]] = None,
        max_pages: Optional[int] = None,
    ) -> Report:
        """Like :meth:`render`, with the page count, warnings and timings."""
