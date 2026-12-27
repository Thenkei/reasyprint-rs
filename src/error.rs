//! Errors a render can fail with.
//!
//! Unsupported CSS is reported through [`crate::diag`] warnings instead: a
//! render only fails when it cannot produce a faithful document at all.

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// A resource (font, image, stylesheet) could not be fetched.
    #[error("cannot load resource `{url}`: {reason}")]
    Resource { url: String, reason: String },

    /// A resource URL is outside what the resource policy allows.
    #[error("resource `{url}` is not allowed: {reason}")]
    Forbidden { url: String, reason: String },

    /// A font file was read but could not be parsed.
    #[error("`{path}` is not a usable font")]
    Font { path: String },

    /// No font at all could be found for the document.
    #[error("no usable font: declare one with @font-face or install system fonts")]
    NoFonts,

    /// An image was fetched but could not be decoded.
    #[error("cannot decode image `{url}`: {reason}")]
    Image { url: String, reason: String },

    /// The PDF backend rejected the document.
    #[error("PDF serialization failed: {0}")]
    Pdf(String),

    /// The document cannot claim the requested PDF standard. Every violation
    /// is listed, worded for whoever maintains the HTML. No file is produced:
    /// a PDF that claims a standard and breaks it is worse than none.
    #[error(
        "the document does not conform to {variant}:{}",
        violations.iter().map(|v| format!("\n  - {v}")).collect::<String>()
    )]
    Conformance {
        /// The requested standard, such as `PDF/UA-1`.
        variant: String,
        violations: Vec<String>,
    },

    /// The document needs more pages than [`Options::max_pages`] allows.
    /// Pagination stops at the limit, before any page is painted.
    ///
    /// [`Options::max_pages`]: crate::Options::max_pages
    #[error("the document needs more pages than the limit of {limit} (max_pages)")]
    TooManyPages { limit: u32 },

    /// Reading the input or writing the output failed.
    #[error("I/O error on `{path}`: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },
}

pub type Result<T> = std::result::Result<T, Error>;
