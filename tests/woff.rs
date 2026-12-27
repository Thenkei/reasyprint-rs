//! WOFF and WOFF2 fonts in `@font-face`.
//!
//! The WOFF files are built here from the bundled DejaVu Sans, so that no
//! second copy of the font is checked in. WOFF2 needs a real encoder:
//! `fonts/DejaVuSans-subset.woff2` is a Latin subset made with fontTools
//! (`pyftsubset --flavor=woff2`), with its glyph tables transformed.

mod common;

use std::path::PathBuf;

use common::*;
use reasyprint::{Error, Options, Output, Renderer};

const SAMPLE: &str = "Hamburgefonstiv AVATAR Wolf, To. fi ffl 0123456789";

fn be32(bytes: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// Wraps an sfnt in a WOFF 1.0 container, compressing every table that
/// shrinks, as the format prescribes.
fn encode_woff1(sfnt: &[u8]) -> Vec<u8> {
    let table_count = u16::from_be_bytes([sfnt[4], sfnt[5]]) as usize;
    let header = 44;
    let mut directory = Vec::new();
    let mut payload = Vec::new();
    let data_start = header + table_count * 20;
    for index in 0..table_count {
        let record = 12 + index * 16;
        let (offset, length) = (be32(sfnt, record + 8), be32(sfnt, record + 12));
        let table = &sfnt[offset as usize..(offset + length) as usize];
        let mut compressed = vec![0u8; table.len() + 64];
        let mut stream = flate2::Compress::new(flate2::Compression::default(), true);
        stream
            .compress(table, &mut compressed, flate2::FlushCompress::Finish)
            .expect("in-memory compression");
        compressed.truncate(stream.total_out() as usize);
        let stored = if compressed.len() < table.len() {
            &compressed[..]
        } else {
            table
        };
        directory.extend_from_slice(&sfnt[record..record + 4]);
        directory.extend_from_slice(&((data_start + payload.len()) as u32).to_be_bytes());
        directory.extend_from_slice(&(stored.len() as u32).to_be_bytes());
        directory.extend_from_slice(&length.to_be_bytes());
        directory.extend_from_slice(&sfnt[record + 4..record + 8]);
        payload.extend_from_slice(stored);
        payload.resize(payload.len().next_multiple_of(4), 0);
    }
    let mut woff = Vec::new();
    woff.extend_from_slice(b"wOFF");
    woff.extend_from_slice(&sfnt[0..4]);
    woff.extend_from_slice(&((data_start + payload.len()) as u32).to_be_bytes());
    woff.extend_from_slice(&(table_count as u16).to_be_bytes());
    woff.extend_from_slice(&[0; 2]);
    woff.extend_from_slice(&(sfnt.len() as u32).to_be_bytes());
    woff.resize(header, 0);
    woff.extend_from_slice(&directory);
    woff.extend_from_slice(&payload);
    woff
}

/// Writes a generated font where the test binary may, and returns its path.
fn generated(name: &str, bytes: &[u8]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("woff");
    std::fs::create_dir_all(&dir).expect("temporary directory");
    let path = dir.join(name);
    std::fs::write(&path, bytes).expect("temporary font file");
    path
}

fn dejavu() -> Vec<u8> {
    std::fs::read(tests_dir().join("fonts/DejaVuSans.ttf")).expect("bundled font")
}

fn dejavu_woff1(name: &str) -> PathBuf {
    generated(name, &encode_woff1(&dejavu()))
}

/// Renders the sample text once in the reference TrueType font and once in
/// the font declared by `src`, and returns both runs' widths.
fn widths(src: &str, options: &Options) -> (f32, f32, Output) {
    let css = format!(
        "@font-face {{ font-family: Web; src: {src} }}
         p {{ white-space: nowrap }} #web {{ font-family: Web }}"
    );
    let body = format!("<p>{SAMPLE}</p><p id=web>{SAMPLE}</p>");
    let output = Renderer::new()
        .render(&document(&css, &body), options)
        .unwrap_or_else(|error| panic!("render failed: {error}"));
    let page = &pages(&output)[0];
    let runs: Vec<f32> = page
        .texts
        .iter()
        .filter(|t| t.text.contains("Hamburgefonstiv"))
        .map(|t| t.width)
        .collect();
    assert_eq!(
        runs.len(),
        2,
        "both paragraphs are one run: {:?}",
        page.texts
    );
    (runs[0], runs[1], output)
}

#[track_caller]
fn assert_same_advances(src: &str) {
    let (reference, web, output) = widths(src, &options());
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    assert!(reference > 100.0, "the sample was shaped: {reference}");
    assert!(
        (reference - web).abs() < 0.001,
        "{src}: {web} differs from the TrueType width {reference}"
    );
}

#[test]
fn woff1_shapes_like_the_original() {
    let path = dejavu_woff1("DejaVuSans.woff");
    let original = dejavu();
    let size = std::fs::metadata(&path).unwrap().len() as usize;
    assert!(
        size < original.len() * 3 / 4,
        "tables are compressed: {size}"
    );
    assert_same_advances(&format!("url('{}') format('woff')", path.display()));
}

#[test]
fn woff2_shapes_like_the_original() {
    assert_same_advances("url(fonts/DejaVuSans-subset.woff2) format('woff2')");
}

#[test]
fn the_container_is_told_from_the_content_not_the_name() {
    // A WOFF file behind a TrueType name and hint, and a WOFF2 one with
    // no hint at all.
    let path = dejavu_woff1("misnamed.ttf");
    assert_same_advances(&format!("url('{}') format('truetype')", path.display()));
    let bytes = std::fs::read(tests_dir().join("fonts/DejaVuSans-subset.woff2")).unwrap();
    let path = generated("misnamed.otf", &bytes);
    assert_same_advances(&format!("url('{}')", path.display()));
}

#[test]
fn woff_text_is_embedded_in_the_pdf() {
    let css = "@font-face { font-family: Web; src: url(fonts/DejaVuSans-subset.woff2) }
               p { font-family: Web }";
    let output = render(css, "<p>Web font</p>");
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    assert!(output.pdf.starts_with(b"%PDF-"));
    assert_eq!(pages(&output)[0].text(), "Web font");
}

#[test]
fn unreadable_formats_are_skipped_without_touching_the_file() {
    assert_same_advances(
        "url(fonts/missing.eot), url(fonts/missing.eot?#iefix) format('embedded-opentype'),
         url(fonts/missing.svg#Web) format('svg'), local('No Such Font'),
         url(fonts/DejaVuSans-subset.woff2) format('woff2'),
         url(fonts/DejaVuSans.ttf) format('truetype')",
    );
}

#[test]
fn a_failing_source_falls_back_to_the_next_one() {
    let (reference, web, output) = widths(
        "url(fonts/missing.woff2) format('woff2'), url(fonts/DejaVuSans.ttf) format('truetype')",
        &options(),
    );
    assert_eq!(reference, web);
    // Strict mode still renders: the declared fallback loaded.
    let warnings = output.warnings.join("\n");
    assert!(warnings.contains("missing.woff2"), "{warnings}");
    assert_eq!(output.warnings.len(), 1, "{warnings}");
}

#[test]
fn a_corrupt_font_fails_by_default() {
    let mut bytes = encode_woff1(&dejavu());
    let middle = bytes.len() / 2;
    bytes[middle..middle + 64].fill(0x55);
    let path = generated("corrupt.woff", &bytes);
    let html = document(
        &format!(
            "@font-face {{ font-family: Web; src: url('{}') }}",
            path.display()
        ),
        "<p>x</p>",
    );
    let error = Renderer::new().render(&html, &options()).unwrap_err();
    assert!(matches!(error, Error::Resource { .. }), "{error}");
    let message = error.to_string();
    assert!(message.contains("corrupt.woff"), "{message}");
    assert!(message.contains("invalid WOFF font"), "{message}");

    // Truncated WOFF2: the same contract.
    let bytes = std::fs::read(tests_dir().join("fonts/DejaVuSans-subset.woff2")).unwrap();
    let path = generated("truncated.woff2", &bytes[..bytes.len() / 2]);
    let html = document(
        &format!(
            "@font-face {{ font-family: Web; src: url('{}') }}",
            path.display()
        ),
        "<p>x</p>",
    );
    let error = Renderer::new().render(&html, &options()).unwrap_err();
    assert!(error.to_string().contains("invalid WOFF2 font"), "{error}");
}

#[test]
fn lenient_mode_reports_a_corrupt_font_and_carries_on() {
    let bytes = encode_woff1(&dejavu());
    let path = generated("short.woff", &bytes[..1000]);
    let lenient = Options {
        strict_resources: false,
        ..options()
    };
    // Alone, the family is unavailable and the text falls back to the
    // body font; followed by a good source, that one is used.
    for (src, falls_back) in [
        (format!("url('{}')", path.display()), true),
        (
            format!("url('{}'), url(fonts/DejaVuSans.ttf)", path.display()),
            false,
        ),
    ] {
        let css =
            format!("@font-face {{ font-family: Web; src: {src} }} p {{ font-family: Web, Test }}");
        let output = Renderer::new()
            .render(&document(&css, "<p>still here</p>"), &lenient)
            .unwrap();
        let warnings = output.warnings.join("\n");
        assert!(warnings.contains("short.woff"), "{warnings}");
        assert!(warnings.contains("truncated"), "{warnings}");
        // Without any usable source the family itself is reported missing,
        // as for a file that does not exist.
        assert_eq!(
            warnings.contains("`web` not found"),
            falls_back,
            "{warnings}"
        );
        assert_eq!(
            output.warnings.len(),
            1 + usize::from(falls_back),
            "{warnings}"
        );
        assert_eq!(pages(&output)[0].text(), "still here");
    }
}
