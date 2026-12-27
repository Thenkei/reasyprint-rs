//! Shared helpers for the integration tests.
//!
//! Tests render with the bundled DejaVu Sans so that results do not depend
//! on the fonts installed on the machine running them.
#![allow(dead_code)]

pub mod manifest;

use std::path::PathBuf;

use reasyprint::{Options, Output, PageTrace, Renderer};

/// CSS every test document starts from: a known font, a 10pt/20pt text
/// grid, and an A4 page with 20mm margins.
pub const BASE_CSS: &str = "
    @font-face { font-family: Test; src: url(fonts/DejaVuSans.ttf) }
    @page { size: A4; margin: 20mm }
    html, body { margin: 0; padding: 0 }
    body { font: 10pt/20pt Test }
    p { margin: 0 }
";

pub const MM: f32 = 72.0 / 25.4;
pub const PAGE_WIDTH: f32 = 210.0 * MM;
pub const PAGE_HEIGHT: f32 = 297.0 * MM;
pub const MARGIN: f32 = 20.0 * MM;
/// Height of the page content area with the base margins.
pub const CONTENT_HEIGHT: f32 = PAGE_HEIGHT - 2.0 * MARGIN;
pub const CONTENT_WIDTH: f32 = PAGE_WIDTH - 2.0 * MARGIN;

pub fn tests_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests")
}

pub fn options() -> Options {
    Options {
        base_dir: Some(tests_dir()),
        trace: true,
        ..Options::default()
    }
}

pub fn document(css: &str, body: &str) -> String {
    format!(
        "<!doctype html><html><head><style>{BASE_CSS}{css}</style></head><body>{body}</body></html>"
    )
}

/// Renders `body` with the base CSS plus `css`, failing the test on error.
pub fn render(css: &str, body: &str) -> Output {
    Renderer::new()
        .render(&document(css, body), &options())
        .unwrap_or_else(|error| panic!("render failed: {error}"))
}

pub fn pages(output: &Output) -> &[PageTrace] {
    output.trace.as_deref().expect("trace was requested")
}

#[track_caller]
pub fn assert_close(actual: f32, expected: f32, what: &str) {
    assert!(
        (actual - expected).abs() < 0.05,
        "{what}: expected {expected:.3}, got {actual:.3}"
    );
}
