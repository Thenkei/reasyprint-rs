//! Optional regression tests for local HTML templates.
//!
//! This test renders the files listed in `fixtures/private/manifest.txt`.
//! Git ignores that directory. The test skips a missing manifest.
//!
//! The manifest lists one document per line with its expected page count,
//! optionally followed by indented checks on the text of a page:
//!
//! ```text
//! # file          pages
//! invoice.html    2
//! report.html     21
//!     passes 2
//!     page 1 lacks Page
//!     page 2 contains Contents
//!     every page from 3 contains Annual operations review 2026
//! ```
//!
//! Every document must also render without warnings.

mod common;

use std::path::{Path, PathBuf};

use common::manifest::*;
use reasyprint::{Options, Renderer};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/private")
}

#[test]
fn private_corpus_renders_as_recorded() {
    let dir = corpus_dir();
    let Ok(manifest) = std::fs::read_to_string(dir.join("manifest.txt")) else {
        eprintln!("skipped: no {}/manifest.txt", dir.display());
        return;
    };
    let renderer = Renderer::new();
    let options = Options {
        base_dir: Some(dir.clone()),
        trace: true,
        ..Options::default()
    };
    let documents = parse_manifest(&manifest);
    assert!(!documents.is_empty(), "the manifest lists no document");
    for document in &documents {
        let html = std::fs::read_to_string(dir.join(&document.file))
            .unwrap_or_else(|error| panic!("{}: {error}", document.file));
        let output = renderer
            .render(&html, &options)
            .unwrap_or_else(|error| panic!("{}: {error}", document.file));
        verify(document, &output);
    }
}

#[test]
fn manifest_format() {
    let documents = parse_manifest(
        "# comment\ninvoice.html 2\n\nreport.html 21  # trailing comment\n    passes 2\n    page 1 lacks Page\n\
         \tpage 2 contains Contents\n    every page from 3 contains Annual operations review 2026\n",
    );
    assert_eq!(documents.len(), 2);
    assert_eq!(
        (documents[0].file.as_str(), documents[0].pages),
        ("invoice.html", 2)
    );
    assert!(documents[0].checks.is_empty());
    let checks = &documents[1].checks;
    assert!(matches!(checks[0], Check::Passes(2)));
    assert!(matches!(&checks[1], Check::Page { page: 1, text, present: false } if text == "Page"));
    assert!(
        matches!(&checks[2], Check::Page { page: 2, text, present: true } if text == "Contents")
    );
    assert!(
        matches!(&checks[3], Check::EveryPageFrom { first: 3, text } if text == "Annual operations review 2026")
    );
}
