//! The public contract: inputs, outputs, errors and diagnostics.

mod common;

use std::num::NonZeroU32;

use common::*;
use reasyprint::{Compression, Error, Options, Renderer, ResourcePolicy};

#[test]
fn renders_a_minimal_document() {
    let output = Renderer::new()
        .render(
            "<p>Hello</p>",
            &Options {
                trace: true,
                ..Options::default()
            },
        )
        .expect("renders with a system font");
    assert!(output.pdf.starts_with(b"%PDF-"));
    assert!(output.pdf.windows(5).any(|w| w == b"%%EOF"));
    assert_eq!(output.page_count, 1);
    let page = &pages(&output)[0];
    assert_close(page.width, PAGE_WIDTH, "default page is A4");
    // Default page margin (75px) plus the body margin (8px).
    let hello = page.find("Hello").expect("text is painted");
    assert_close(hello.x, (75.0 + 8.0) * 0.75, "text starts at the margins");
}

#[test]
fn output_is_deterministic() {
    let html = document("", "<h1>Title</h1><p>Some text.</p>");
    let renderer = Renderer::new();
    let first = renderer.render(&html, &options()).unwrap();
    let second = renderer.render(&html, &options()).unwrap();
    assert_eq!(
        first.pdf, second.pdf,
        "the same input must give the same bytes"
    );
}

#[test]
fn metadata_comes_from_the_document() {
    let html =
        "<html lang=fr><head><title>  Rapport   annuel </title></head><body><p>x</p></body></html>";
    let output = Renderer::new().render(html, &Options::default()).unwrap();
    let pdf = String::from_utf8_lossy(&output.pdf);
    assert!(
        pdf.contains("Rapport annuel"),
        "title is written to the PDF"
    );
    assert!(pdf.contains("reasyprint"));
}

#[test]
fn an_empty_input_gives_one_blank_page() {
    let output = Renderer::new().render("", &Options::default()).unwrap();
    assert_eq!(output.page_count, 1);
    assert!(output.pdf.starts_with(b"%PDF-"));
}

#[test]
fn a_missing_font_fails_by_default() {
    let html = "<style>@font-face{font-family:X;src:url(fonts/missing.otf)} p{font-family:X}</style><p>x</p>";
    let error = Renderer::new().render(html, &options()).unwrap_err();
    assert!(matches!(error, Error::Resource { .. }), "{error}");
    assert!(error.to_string().contains("missing.otf"), "{error}");
}

#[test]
fn lenient_mode_reports_missing_resources_as_warnings() {
    let html = "<style>@font-face{font-family:X;src:url(fonts/missing.otf)}</style>\
                <link rel=stylesheet href=missing.css><p>x <img src=missing.png alt='[logo]'></p>";
    let lenient = Options {
        strict_resources: false,
        ..options()
    };
    let output = Renderer::new().render(html, &lenient).unwrap();
    let warnings = output.warnings.join("\n");
    assert!(warnings.contains("missing.otf"), "{warnings}");
    assert!(warnings.contains("missing.css"), "{warnings}");
    assert!(warnings.contains("missing.png"), "{warnings}");
    // The alternative text stands in for the image.
    assert!(pages(&output)[0].text().contains("[logo]"));
}

#[test]
fn a_missing_image_fails_by_default() {
    let error = Renderer::new()
        .render("<img src=missing.png>", &options())
        .unwrap_err();
    assert!(matches!(error, Error::Resource { .. }), "{error}");
}

#[test]
fn resources_outside_the_allowed_roots_are_refused() {
    let confined = Options {
        policy: ResourcePolicy {
            allowed_roots: vec![tests_dir().join("fonts")],
        },
        ..options()
    };
    // Inside the root: fine.
    let ok = "<style>@font-face{font-family:T;src:url(fonts/DejaVuSans.ttf)} p{font-family:T}</style><p>x</p>";
    Renderer::new()
        .render(ok, &confined)
        .expect("font under the allowed root");
    // Outside, including through `..`: refused.
    for url in [
        "../Cargo.toml",
        "file:///etc/hosts",
        "fonts/../../Cargo.toml",
    ] {
        let html = format!("<link rel=stylesheet href='{url}'><p>x</p>");
        let error = Renderer::new().render(&html, &confined).unwrap_err();
        assert!(matches!(error, Error::Forbidden { .. }), "{url}: {error}");
    }
}

#[test]
fn network_resources_are_never_fetched() {
    let error = Renderer::new()
        .render("<img src='https://example.org/logo.png'>", &options())
        .unwrap_err();
    assert!(matches!(error, Error::Forbidden { .. }), "{error}");
}

#[test]
fn unsupported_css_is_reported_not_fatal() {
    let output = render(
        "p { display: grid; grid-template-columns: subgrid; filter: blur(2pt); colour: red; width: banana }",
        "<p>Still rendered</p>",
    );
    let warnings = output.warnings.join(
        "
",
    );
    assert!(warnings.contains("subgrid"), "{warnings}");
    assert!(warnings.contains("filter"), "{warnings}");
    assert!(warnings.contains("colour"), "{warnings}");
    assert!(warnings.contains("banana"), "{warnings}");
    assert!(pages(&output)[0].text().contains("Still rendered"));
    // Each problem is reported once, however many elements it affects.
    let repeated = render("p { colour: red }", "<p>a</p><p>b</p><p>c</p>");
    assert_eq!(repeated.warnings.len(), 1, "{:?}", repeated.warnings);
}

#[test]
fn a_clean_document_has_no_warnings() {
    let output = render("h1 { font-size: 18pt }", "<h1>Title</h1><p>Body</p>");
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

#[test]
fn data_uri_images_are_embedded() {
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 2 1'%3E%3Crect width='2' height='1'/%3E%3C/svg%3E";
    let output = render(
        "img { display: block; width: 100pt }",
        &format!("<img id=pic src=\"{svg}\">"),
    );
    let pic = pages(&output)[0].element("pic").expect("image box").clone();
    assert_close(pic.width, 100.0, "width from CSS");
    assert_close(pic.height, 50.0, "height from the intrinsic ratio");
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

// ---- compression ----

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[test]
fn default_compression_is_the_default() {
    let html = document("", "<h1>Title</h1><p>Some text.</p>");
    let renderer = Renderer::new();
    let implicit = renderer.render(&html, &options()).unwrap();
    let explicit = renderer
        .render(
            &html,
            &Options {
                compression: Compression::Default,
                ..options()
            },
        )
        .unwrap();
    assert_eq!(Options::default().compression, Compression::Default);
    assert_eq!(
        implicit.pdf, explicit.pdf,
        "same bytes as before the option"
    );
}

#[test]
fn uncompressed_content_streams_are_readable_and_reproducible() {
    let html = document("", "<h1>Title</h1><p>Some text.</p>");
    let renderer = Renderer::new();
    let none = Options {
        compression: Compression::None,
        ..options()
    };
    let compressed = renderer.render(&html, &options()).unwrap();
    let first = renderer.render(&html, &none).unwrap();
    let second = renderer.render(&html, &none).unwrap();
    assert_eq!(
        first.pdf, second.pdf,
        "the same input must give the same bytes"
    );
    assert!(first.pdf.len() > compressed.pdf.len());
    // The page's text operators are stored in clear.
    assert!(contains(&first.pdf, b"\nBT "), "uncompressed text object");
    assert!(!contains(&compressed.pdf, b"\nBT "), "deflated text object");
    assert_eq!(first.page_count, compressed.page_count);
}

#[test]
fn compression_modes_parse() {
    assert_eq!("default".parse(), Ok(Compression::Default));
    assert_eq!("none".parse(), Ok(Compression::None));
    assert!("fast".parse::<Compression>().is_err());
}

fn with_max_pages(max: u32) -> Options {
    Options {
        max_pages: NonZeroU32::new(max),
        ..options()
    }
}

/// Three pages of text, one per forced break.
fn three_pages() -> String {
    document(
        "section + section { break-before: page }",
        "<section>One</section><section>Two</section><section>Three</section>",
    )
}

#[test]
fn a_page_limit_that_is_not_reached_changes_nothing() {
    let renderer = Renderer::new();
    let html = three_pages();
    let free = renderer.render(&html, &options()).unwrap();
    assert_eq!(free.page_count, 3);
    for max in [3, 4, 1000] {
        let limited = renderer.render(&html, &with_max_pages(max)).unwrap();
        assert_eq!(limited.pdf, free.pdf, "max_pages {max} changes the output");
    }
}

#[test]
fn a_document_over_the_page_limit_fails() {
    match Renderer::new().render(&three_pages(), &with_max_pages(2)) {
        Err(Error::TooManyPages { limit }) => assert_eq!(limit, 2),
        Err(other) => panic!("expected TooManyPages, got {other}"),
        Ok(output) => panic!("rendered {} pages over a limit of 2", output.page_count),
    }
}

#[test]
fn the_page_limit_counts_every_section() {
    // Named pages split the document into sections paginated one by one:
    // the limit applies to their total.
    let html = document(
        "@page wide { size: A4 landscape } .wide { page: wide }",
        "<section>One</section><section>Two</section><section class=wide>Three</section>",
    );
    let renderer = Renderer::new();
    assert_eq!(renderer.render(&html, &options()).unwrap().page_count, 2);
    assert!(renderer.render(&html, &with_max_pages(2)).is_ok());
    assert!(matches!(
        renderer.render(&html, &with_max_pages(1)),
        Err(Error::TooManyPages { limit: 1 })
    ));
}

#[test]
fn a_runaway_document_fails_fast_under_a_page_limit() {
    // About 135 000 pages tall: without a limit it would run to the
    // built-in cap of 100 000 pages and paint them all.
    let html = document("", "<div style=\"height: 100000000px\"></div>");
    let start = std::time::Instant::now();
    let result = Renderer::new().render(&html, &with_max_pages(10));
    let elapsed = start.elapsed();
    assert!(matches!(result, Err(Error::TooManyPages { limit: 10 })));
    // Generous for a debug build on a loaded machine: the 100 000 pages
    // take seconds even in release.
    assert!(
        elapsed < std::time::Duration::from_secs(5),
        "failing at the limit took {elapsed:?}"
    );
}
