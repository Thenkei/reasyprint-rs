//! Regression guard over the public benchmark corpus in `bench/corpus/`.
//!
//! The documents are synthetic and committed (see `bench/generate.py`); the
//! manifest `bench/corpus/manifest.txt` records their page counts and a few
//! checks on page text, in the format of `tests/common/manifest.rs`. Every
//! document must render without warnings.
//!
//! Documents marked `# slow` in the manifest are skipped by default, since
//! `cargo test` builds without full optimisation; run them with
//! `cargo test --release --test public_corpus -- --include-ignored`.

mod common;

use std::path::{Path, PathBuf};

use common::manifest::*;
use reasyprint::{Options, Renderer};

fn corpus_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("bench/corpus")
}

fn manifest() -> (String, Vec<String>) {
    let source = std::fs::read_to_string(corpus_dir().join("manifest.txt"))
        .expect("bench/corpus/manifest.txt is committed");
    let slow = source
        .lines()
        .filter(|line| line.contains("# slow"))
        .filter_map(|line| line.split_whitespace().next().map(str::to_string))
        .collect();
    (source, slow)
}

fn check(include_slow: bool) {
    let dir = corpus_dir();
    let (source, slow) = manifest();
    let documents = parse_manifest(&source);
    assert!(!documents.is_empty(), "the manifest lists no document");
    let renderer = Renderer::new();
    let options = Options {
        base_dir: Some(dir.clone()),
        trace: true,
        ..Options::default()
    };
    for document in &documents {
        if slow.contains(&document.file) != include_slow {
            continue;
        }
        let html = std::fs::read_to_string(dir.join(&document.file))
            .unwrap_or_else(|error| panic!("{}: {error}", document.file));
        let output = renderer
            .render(&html, &options)
            .unwrap_or_else(|error| panic!("{}: {error}", document.file));
        verify(document, &output);
    }
}

#[test]
fn public_corpus_renders_as_recorded() {
    check(false);
}

#[test]
#[ignore = "slow without optimisation: run with --release --include-ignored"]
fn public_corpus_slow_documents_render_as_recorded() {
    check(true);
}

#[test]
fn every_corpus_document_is_in_the_manifest() {
    let (source, _) = manifest();
    let listed: Vec<String> = parse_manifest(&source)
        .into_iter()
        .map(|document| document.file)
        .collect();
    let mut missing = Vec::new();
    for entry in std::fs::read_dir(corpus_dir()).expect("bench/corpus exists") {
        let name = entry.expect("readable entry").file_name();
        let name = name.to_string_lossy().into_owned();
        if name.ends_with(".html") && !listed.contains(&name) {
            missing.push(name);
        }
    }
    assert!(missing.is_empty(), "not in the manifest: {missing:?}");
}
