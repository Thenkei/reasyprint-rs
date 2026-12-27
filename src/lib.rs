//! reasyprint renders HTML and CSS paged media to PDF.
//!
//! It is a Rust take on [WeasyPrint](https://weasyprint.org): the same job
//! (print-quality documents from HTML templates), built for services that
//! render many documents and care about latency and memory.
//!
//! ```no_run
//! let renderer = reasyprint::Renderer::new();
//! let html = "<h1>Hello</h1><p>Printed from HTML.</p>";
//! let output = renderer.render(html, &reasyprint::Options::default())?;
//! std::fs::write("hello.pdf", &output.pdf)?;
//! for warning in &output.warnings {
//!     eprintln!("warning: {warning}");
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! Keep one [`Renderer`] per worker: it caches parsed fonts between renders.
//!
//! # Archival and accessible PDF
//!
//! [`Options::pdf_variant`] asks for PDF/A, PDF/UA-1 or both. The document
//! then either satisfies the PDF backend's validator for those standards or
//! the render fails with [`Error::Conformance`], which lists every violation
//! and the element it comes from:
//!
//! ```no_run
//! use reasyprint::{Error, Options, PdfA, PdfVariant, Renderer};
//!
//! let options = Options {
//!     pdf_variant: PdfVariant::archival(PdfA::A2a).with_ua1(),
//!     creation_date: Some("2026-03-01T09:30:00Z".parse()?),
//!     ..Options::default()
//! };
//! match Renderer::new().render("<html lang=en><title>Report</title><p>…</p>", &options) {
//!     Ok(output) => std::fs::write("report.pdf", &output.pdf)?,
//!     Err(Error::Conformance { violations, .. }) => {
//!         for violation in violations {
//!             eprintln!("{violation}");
//!         }
//!     }
//!     Err(other) => return Err(other.into()),
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! The validator is the backend's own. It checks what a program can check;
//! run an independent validator (veraPDF) before relying on a claim, and
//! remember that PDF/UA also has requirements only a person can judge
//! (meaningful alternative texts, a sensible heading hierarchy).

mod boxes;
mod conformance;
mod css;
mod diag;
mod dom;
mod effects;
mod error;
mod layout;
mod pages;
mod paginate;
mod paint;
mod render;
mod resources;
mod style;
mod tagging;
mod text;

pub use conformance::{DateTime, ParseError, PdfA, PdfVariant};
pub use error::{Error, Result};
pub use render::{
    BoxTrace, ClipTrace, Compression, EffectTrace, Options, Output, PageTrace, Renderer,
    ShadowTrace, TextTrace, Timings,
};
pub use resources::ResourcePolicy;
pub use tagging::TagTrace;
