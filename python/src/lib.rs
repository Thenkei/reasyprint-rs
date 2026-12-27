//! Python binding for reasyprint.
//!
//! The extension module is `reasyprint._native`; the `reasyprint` package
//! re-exports it with type stubs. A [`Renderer`] keeps parsed fonts warm for
//! its lifetime, so a worker should create one and reuse it. Renders release
//! the GIL: one renderer can serve several Python threads at once, each
//! render staying single-threaded.

use std::path::PathBuf;

use pyo3::create_exception;
use pyo3::exceptions::{PyException, PyValueError};
use pyo3::prelude::*;
use pyo3::types::PyBytes;

create_exception!(
    reasyprint,
    ReasyprintError,
    PyException,
    "Base class of every error raised by a render."
);
create_exception!(
    reasyprint,
    ResourceError,
    ReasyprintError,
    "A font, stylesheet or image could not be loaded, decoded or was not allowed. \
     `url` names it."
);
create_exception!(
    reasyprint,
    ConformanceError,
    ReasyprintError,
    "The document cannot claim the requested PDF standard. `variant` names the \
     standard and `violations` lists every problem."
);
create_exception!(
    reasyprint,
    PageLimitError,
    ReasyprintError,
    "The document needs more pages than `max_pages` allows. `limit` is that \
     limit; no page was painted."
);

/// Converts a renderer error to the matching Python exception, with the
/// structured fields as attributes so callers need not parse the message.
fn to_py_err(py: Python<'_>, error: reasyprint::Error) -> PyErr {
    use reasyprint::Error;
    let message = error.to_string();
    let with = |err: PyErr, attrs: &[(&str, Py<PyAny>)]| -> PyErr {
        let value = err.value(py);
        for (name, attr) in attrs {
            // Setting an attribute on a fresh exception instance cannot fail
            // in practice; if it did, the message still carries the facts.
            let _ = value.setattr(*name, attr);
        }
        err
    };
    let text = |s: &str| -> Py<PyAny> { s.into_pyobject(py).unwrap().into_any().unbind() };
    match error {
        Error::Resource { url, reason }
        | Error::Forbidden { url, reason }
        | Error::Image { url, reason } => with(
            ResourceError::new_err(message),
            &[("url", text(&url)), ("reason", text(&reason))],
        ),
        Error::Font { path } => with(
            ResourceError::new_err(message),
            &[("url", text(&path)), ("reason", text("not a usable font"))],
        ),
        Error::Conformance {
            variant,
            violations,
        } => {
            let violations: Py<PyAny> = violations
                .into_pyobject(py)
                .map(|list| list.into_any().unbind())
                .unwrap_or_else(|_| py.None());
            with(
                ConformanceError::new_err(message),
                &[("variant", text(&variant)), ("violations", violations)],
            )
        }
        Error::TooManyPages { limit } => {
            let limit: Py<PyAny> = limit.into_pyobject(py).unwrap().into_any().unbind();
            with(PageLimitError::new_err(message), &[("limit", limit)])
        }
        // Exhaustive on purpose: a new variant must be mapped here.
        Error::NoFonts | Error::Pdf(_) | Error::Io { .. } => ReasyprintError::new_err(message),
    }
}

/// Wall-clock time per stage of a render, in seconds.
#[pyclass(frozen, get_all, module = "reasyprint")]
#[derive(Clone)]
struct Timings {
    parse: f64,
    style: f64,
    layout: f64,
    paint: f64,
    total: f64,
}

#[pymethods]
impl Timings {
    fn __repr__(&self) -> String {
        format!(
            "Timings(parse={:.6}, style={:.6}, layout={:.6}, paint={:.6}, total={:.6})",
            self.parse, self.style, self.layout, self.paint, self.total
        )
    }
}

/// The PDF and what the render reported about it.
#[pyclass(frozen, get_all, module = "reasyprint")]
struct Report {
    pdf: Py<PyBytes>,
    page_count: usize,
    layout_passes: u32,
    /// Everything that was ignored or approximated, deduplicated. Treat a
    /// non-empty list as a failed check for templates you control.
    warnings: Vec<String>,
    timings: Py<Timings>,
}

#[pymethods]
impl Report {
    fn __repr__(&self, py: Python<'_>) -> String {
        format!(
            "Report(pdf=<{} bytes>, page_count={}, layout_passes={}, warnings={:?})",
            self.pdf.bind(py).as_bytes().len(),
            self.page_count,
            self.layout_passes,
            self.warnings
        )
    }
}

/// A reusable renderer. Parsed fonts are cached for its lifetime: keep one
/// per worker process rather than one per document.
#[pyclass(frozen, module = "reasyprint")]
struct Renderer {
    inner: reasyprint::Renderer,
}

/// Builds the render options from the keyword arguments.
// One parameter per keyword of `render`: the Python signature is the API.
#[allow(clippy::too_many_arguments)]
fn options(
    base_dir: Option<PathBuf>,
    allowed_roots: Option<Vec<PathBuf>>,
    strict_resources: bool,
    pdf_variant: Option<&str>,
    tagged: bool,
    creation_date: Option<&Bound<'_, PyAny>>,
    compression: Option<&str>,
    max_pages: Option<u32>,
) -> PyResult<reasyprint::Options> {
    let max_pages = match max_pages {
        None => None,
        Some(n) => Some(
            std::num::NonZeroU32::new(n)
                .ok_or_else(|| PyValueError::new_err("max_pages must be at least 1"))?,
        ),
    };
    let compression = match compression {
        Some(name) => name
            .parse::<reasyprint::Compression>()
            .map_err(|e| PyValueError::new_err(format!("compression: {e}")))?,
        None => reasyprint::Compression::Default,
    };
    let pdf_variant = match pdf_variant {
        Some(name) => name
            .parse::<reasyprint::PdfVariant>()
            .map_err(|e| PyValueError::new_err(format!("pdf_variant: {e}")))?,
        None => reasyprint::PdfVariant::PDF,
    };
    let creation_date = match creation_date {
        None => None,
        Some(value) if value.is_none() => None,
        Some(value) => {
            // A `str` is parsed as is; a `datetime.date` or
            // `datetime.datetime` goes through its ISO form, which the
            // parser accepts (fractions of a second are ignored).
            let text: String = if let Ok(text) = value.extract::<String>() {
                text
            } else if value.hasattr("isoformat")? {
                value.call_method0("isoformat")?.extract()?
            } else {
                return Err(PyValueError::new_err(
                    "creation_date must be a str, a datetime.date or a datetime.datetime",
                ));
            };
            Some(
                text.parse::<reasyprint::DateTime>()
                    .map_err(|e| PyValueError::new_err(format!("creation_date: {e}")))?,
            )
        }
    };
    Ok(reasyprint::Options {
        base_dir,
        policy: reasyprint::ResourcePolicy {
            allowed_roots: allowed_roots.unwrap_or_default(),
        },
        strict_resources,
        pdf_variant,
        tagged,
        creation_date,
        compression,
        max_pages,
        ..reasyprint::Options::default()
    })
}

impl Renderer {
    fn run(
        &self,
        py: Python<'_>,
        html: String,
        options: reasyprint::Options,
    ) -> PyResult<reasyprint::Output> {
        // The render touches no Python object: release the GIL so other
        // threads run, including other renders on this same renderer.
        py.detach(|| self.inner.render(&html, &options))
            .map_err(|error| to_py_err(py, error))
    }
}

#[pymethods]
impl Renderer {
    #[new]
    fn new() -> Self {
        Renderer {
            inner: reasyprint::Renderer::new(),
        }
    }

    /// Renders an HTML document and returns the PDF bytes.
    #[pyo3(signature = (
        html, *, base_dir=None, allowed_roots=None, strict_resources=true,
        pdf_variant=None, tagged=false, creation_date=None, compression=None,
        max_pages=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn render<'py>(
        &self,
        py: Python<'py>,
        html: String,
        base_dir: Option<PathBuf>,
        allowed_roots: Option<Vec<PathBuf>>,
        strict_resources: bool,
        pdf_variant: Option<&str>,
        tagged: bool,
        creation_date: Option<&Bound<'py, PyAny>>,
        compression: Option<&str>,
        max_pages: Option<u32>,
    ) -> PyResult<Bound<'py, PyBytes>> {
        let options = options(
            base_dir,
            allowed_roots,
            strict_resources,
            pdf_variant,
            tagged,
            creation_date,
            compression,
            max_pages,
        )?;
        let output = self.run(py, html, options)?;
        Ok(PyBytes::new(py, &output.pdf))
    }

    /// Renders an HTML document and returns the PDF with the page count,
    /// the warnings and the time spent per stage.
    #[pyo3(signature = (
        html, *, base_dir=None, allowed_roots=None, strict_resources=true,
        pdf_variant=None, tagged=false, creation_date=None, compression=None,
        max_pages=None
    ))]
    #[allow(clippy::too_many_arguments)]
    fn render_with_report(
        &self,
        py: Python<'_>,
        html: String,
        base_dir: Option<PathBuf>,
        allowed_roots: Option<Vec<PathBuf>>,
        strict_resources: bool,
        pdf_variant: Option<&str>,
        tagged: bool,
        creation_date: Option<&Bound<'_, PyAny>>,
        compression: Option<&str>,
        max_pages: Option<u32>,
    ) -> PyResult<Report> {
        let options = options(
            base_dir,
            allowed_roots,
            strict_resources,
            pdf_variant,
            tagged,
            creation_date,
            compression,
            max_pages,
        )?;
        let output = self.run(py, html, options)?;
        let t = &output.timings;
        let timings = Timings {
            parse: t.parse.as_secs_f64(),
            style: t.style.as_secs_f64(),
            layout: t.layout.as_secs_f64(),
            paint: t.paint.as_secs_f64(),
            total: t.total.as_secs_f64(),
        };
        Ok(Report {
            pdf: PyBytes::new(py, &output.pdf).unbind(),
            page_count: output.page_count,
            layout_passes: output.layout_passes,
            warnings: output.warnings,
            timings: Py::new(py, timings)?,
        })
    }

    fn __repr__(&self) -> &'static str {
        "Renderer()"
    }
}

#[pymodule]
fn _native(m: &Bound<'_, PyModule>) -> PyResult<()> {
    let py = m.py();
    m.add_class::<Renderer>()?;
    m.add_class::<Report>()?;
    m.add_class::<Timings>()?;
    m.add("ReasyprintError", py.get_type::<ReasyprintError>())?;
    m.add("ResourceError", py.get_type::<ResourceError>())?;
    m.add("ConformanceError", py.get_type::<ConformanceError>())?;
    m.add("PageLimitError", py.get_type::<PageLimitError>())?;
    m.add("__version__", env!("CARGO_PKG_VERSION"))?;
    Ok(())
}
