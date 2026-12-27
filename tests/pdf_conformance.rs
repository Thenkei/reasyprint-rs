//! PDF/A and PDF/UA output: what the file declares, how the content is
//! tagged, and how a document that cannot conform is refused.
//!
//! Conformance is checked by the PDF backend's built-in validator. These
//! tests do not run an external validator: CI validates the documents in
//! `tests/conformance/` with veraPDF through `scripts/verapdf.sh`.

mod common;

use common::*;
use reasyprint::{
    Compression, DateTime, Error, Options, Output, PdfA, PdfVariant, Renderer, TagTrace,
};

/// A 2×2 opaque PNG.
const OPAQUE_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mM4Y2wMRAwQCgAj6gTJMR+zyAAAAABJRU5ErkJggg==";
/// A 2×2 half-transparent PNG.
const TRANSLUCENT_PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAEUlEQVR42mMwTjvTAMIMMAYAQawHlVy1OJkAAAAASUVORK5CYII=";

const DATE: DateTime = DateTime {
    year: 2026,
    month: 3,
    day: 1,
    hour: 9,
    minute: 30,
    second: 0,
    utc_offset_minutes: Some(60),
};

/// A document with a language and a title, which every accessible variant needs.
fn page(css: &str, body: &str) -> String {
    format!(
        "<!doctype html><html lang=\"en\"><head><title>Quarterly report</title>\
         <style>{BASE_CSS}{css}</style></head><body>{body}</body></html>"
    )
}

/// Headings, paragraphs, a list, a table with a header, a link, an image
/// with a text alternative and an inline SVG.
fn representative() -> String {
    page(
        "th, td { border: 1pt solid #888; padding: 2pt } h1 { font-size: 16pt }",
        &format!(
            "<h1>Results</h1>\
             <p>Revenue grew, see <a href=\"https://example.org/report\">the report</a>.</p>\
             <h2>Details</h2>\
             <ul><li>First point</li><li>Second point</li></ul>\
             <table><thead><tr><th>Quarter</th><th>Revenue</th></tr></thead>\
             <tbody><tr><th>Q1</th><td>10</td></tr><tr><th>Q2</th><td>12</td></tr></tbody></table>\
             <p><img src=\"{OPAQUE_PNG}\" alt=\"Revenue chart\" width=\"40\" height=\"40\"></p>\
             <svg width=\"40\" height=\"20\" role=\"img\" aria-label=\"Trend line\">\
             <rect width=\"40\" height=\"20\" fill=\"#3366cc\"/></svg>"
        ),
    )
}

fn options_for(variant: PdfVariant) -> Options {
    Options {
        pdf_variant: variant,
        creation_date: Some(DATE),
        ..options()
    }
}

fn render_as(html: &str, variant: PdfVariant) -> Output {
    Renderer::new()
        .render(html, &options_for(variant))
        .unwrap_or_else(|error| panic!("{variant}: {error}"))
}

/// The violations a render is refused for.
#[track_caller]
fn violations(html: &str, options: &Options) -> Vec<String> {
    match Renderer::new().render(html, options) {
        Err(Error::Conformance {
            variant,
            violations,
        }) => {
            assert_eq!(variant, options.pdf_variant.to_string());
            violations
        }
        Err(other) => panic!("expected a conformance error, got: {other}"),
        Ok(_) => panic!("expected a conformance error, the render succeeded"),
    }
}

fn contains(pdf: &[u8], needle: &str) -> bool {
    pdf.windows(needle.len()).any(|w| w == needle.as_bytes())
}

/// The value of an XMP property, which the backend writes as an element.
fn xmp(pdf: &[u8], property: &str) -> Option<String> {
    let text = String::from_utf8_lossy(pdf);
    let open = format!("<{property}>");
    let start = text.find(&open)? + open.len();
    let end = start + text[start..].find('<')?;
    Some(text[start..end].to_string())
}

fn structure(output: &Output) -> Vec<&TagTrace> {
    output
        .structure
        .as_deref()
        .expect("a tagged render with trace reports its structure")
        .iter()
        .flat_map(TagTrace::walk)
        .collect()
}

fn roles(output: &Output) -> Vec<&str> {
    structure(output).iter().map(|e| e.role.as_str()).collect()
}

fn element<'a>(output: &'a Output, id: &str) -> &'a TagTrace {
    structure(output)
        .into_iter()
        .find(|e| e.id.as_deref() == Some(id))
        .unwrap_or_else(|| panic!("no structure element for #{id}"))
}

/// Indented outline of a structure tree, for failure messages.
fn outline(elements: &[TagTrace], depth: usize, out: &mut String) {
    for element in elements {
        out.push_str(&format!(
            "{}{} {:?} pages={:?}\n",
            "  ".repeat(depth),
            element.role,
            element.text,
            element.pages
        ));
        outline(&element.children, depth + 1, out);
    }
}

fn describe(output: &Output) -> String {
    let mut out = String::new();
    outline(output.structure.as_deref().unwrap_or_default(), 0, &mut out);
    out
}

const ALL_LEVELS: [(PdfA, &str, Option<&str>); 9] = [
    (PdfA::A1b, "1", Some("B")),
    (PdfA::A1a, "1", Some("A")),
    (PdfA::A2b, "2", Some("B")),
    (PdfA::A2u, "2", Some("U")),
    (PdfA::A2a, "2", Some("A")),
    (PdfA::A3b, "3", Some("B")),
    (PdfA::A3u, "3", Some("U")),
    (PdfA::A3a, "3", Some("A")),
    (PdfA::A4, "4", None),
];

#[test]
fn every_variant_renders_a_representative_document() {
    let html = representative();
    let plain = render_as(&html, PdfVariant::PDF);
    for (level, part, conformance) in ALL_LEVELS {
        let output = render_as(&html, PdfVariant::archival(level));
        assert_eq!(output.page_count, plain.page_count);
        assert_eq!(
            xmp(&output.pdf, "pdfaid:part").as_deref(),
            Some(part),
            "{level:?}"
        );
        assert_eq!(
            xmp(&output.pdf, "pdfaid:conformance").as_deref(),
            conformance,
            "{level:?}"
        );
        assert_eq!(xmp(&output.pdf, "pdfuaid:part"), None, "{level:?}");
        // The sRGB output intent PDF/A requires.
        assert!(contains(&output.pdf, "/OutputIntents"), "{level:?}");
    }
    let ua = render_as(&html, PdfVariant::UA1);
    assert_eq!(xmp(&ua.pdf, "pdfuaid:part").as_deref(), Some("1"));
    assert_eq!(xmp(&ua.pdf, "pdfaid:part"), None);
    assert!(contains(&ua.pdf, "/DisplayDocTitle true"));
    assert!(output_is_tagged(&ua));
}

fn output_is_tagged(output: &Output) -> bool {
    contains(&output.pdf, "/StructTreeRoot") && contains(&output.pdf, "/Marked true")
}

#[test]
fn archival_and_accessible_standards_combine() {
    let variant = PdfVariant::archival(PdfA::A2a).with_ua1();
    let output = render_as(&representative(), variant);
    assert_eq!(xmp(&output.pdf, "pdfaid:part").as_deref(), Some("2"));
    assert_eq!(xmp(&output.pdf, "pdfaid:conformance").as_deref(), Some("A"));
    assert_eq!(xmp(&output.pdf, "pdfuaid:part").as_deref(), Some("1"));
    assert!(output_is_tagged(&output));

    // PDF/A-4 is PDF 2.0, PDF/UA-1 stops at PDF 1.7.
    let impossible = PdfVariant::archival(PdfA::A4).with_ua1();
    let found = violations(&representative(), &options_for(impossible));
    assert!(found[0].contains("cannot be combined"), "{found:?}");
}

#[test]
fn tagging_follows_the_variant_or_the_option() {
    let html = representative();
    // Levels "b" and "u" do not need a structure tree; "a" levels and PDF/UA do.
    for (level, tagged) in [
        (PdfA::A2b, false),
        (PdfA::A2u, false),
        (PdfA::A3b, false),
        (PdfA::A1a, true),
        (PdfA::A2a, true),
        (PdfA::A3a, true),
    ] {
        let output = render_as(&html, PdfVariant::archival(level));
        assert_eq!(output_is_tagged(&output), tagged, "{level:?}");
        assert_eq!(output.structure.is_some(), tagged, "{level:?}");
    }
    // `tagged` adds the structure to any variant, without claiming a standard.
    let plain = Renderer::new()
        .render(
            &html,
            &Options {
                tagged: true,
                ..options()
            },
        )
        .unwrap();
    assert!(output_is_tagged(&plain));
    assert_eq!(xmp(&plain.pdf, "pdfuaid:part"), None);
    let archived = Renderer::new()
        .render(
            &html,
            &Options {
                tagged: true,
                ..options_for(PdfVariant::archival(PdfA::A2b))
            },
        )
        .unwrap();
    assert!(output_is_tagged(&archived));
}

#[test]
fn default_output_carries_no_trace_of_the_feature() {
    let html = representative();
    let renderer = Renderer::new();
    let default = renderer.render(&html, &options()).unwrap();
    assert!(!contains(&default.pdf, "/StructTreeRoot"));
    assert!(!contains(&default.pdf, "/MarkInfo"));
    assert!(!contains(&default.pdf, "pdfaid"));
    assert!(!contains(&default.pdf, "/OutputIntents"));
    assert!(default.structure.is_none());
    // Spelling the defaults out changes nothing, and neither does rendering
    // a conforming variant in between with the same renderer.
    let explicit = Options {
        pdf_variant: PdfVariant::PDF,
        tagged: false,
        creation_date: None,
        ..options()
    };
    render_as(&html, PdfVariant::archival(PdfA::A2a).with_ua1());
    assert_eq!(renderer.render(&html, &explicit).unwrap().pdf, default.pdf);
}

#[test]
fn tagged_output_is_deterministic() {
    let html = representative();
    let variant = PdfVariant::archival(PdfA::A2a).with_ua1();
    assert_eq!(render_as(&html, variant).pdf, render_as(&html, variant).pdf);
}

#[test]
fn structure_maps_html_semantics() {
    let output = render_as(&representative(), PdfVariant::UA1);
    assert_eq!(
        roles(&output),
        [
            "H1", "P", "Link", "H2", "L", "LI", "Lbl", "LBody", "LI", "Lbl", "LBody", "Table",
            "THead", "TR", "TH", "TH", "TBody", "TR", "TH", "TD", "TR", "TH", "TD", "P", "Figure",
            "Figure",
        ],
        "{}",
        describe(&output)
    );
    let all = structure(&output);
    assert_eq!(all[0].text, "Results");
    // Text around an inline element stays in the paragraph, in order.
    assert_eq!(all[1].text, "Revenue grew, see .");
    assert_eq!(all[2].text, "the report");
    // A list item is its marker and its body.
    assert_eq!(all[6].text.trim(), "•");
    assert_eq!(all[7].text, "First point");
    let figures: Vec<_> = all.iter().filter(|e| e.role == "Figure").collect();
    assert_eq!(figures[0].alt.as_deref(), Some("Revenue chart"));
    assert_eq!(figures[1].alt.as_deref(), Some("Trend line"));
}

#[test]
fn reading_order_is_document_order_not_paint_order() {
    // The float is painted beside the following paragraph and the absolutely
    // positioned box at the bottom of the page; both stay where the author
    // wrote them.
    let output = Renderer::new()
        .render(
            &page(
                ".aside { float: right; width: 100pt } \
                 .note { position: absolute; top: 400pt; left: 0 }",
                "<p id=a>Alpha</p>\
                 <div class=note id=b>Bravo</div>\
                 <div class=aside id=c>Charlie</div>\
                 <p id=d>Delta</p>\
                 <p id=e>Echo</p>",
            ),
            &options_for(PdfVariant::UA1),
        )
        .unwrap();
    let order: Vec<String> = output
        .structure
        .as_deref()
        .unwrap()
        .iter()
        .map(TagTrace::full_text)
        .collect();
    assert_eq!(
        order,
        ["Alpha", "Bravo", "Charlie", "Delta", "Echo"],
        "{}",
        describe(&output)
    );
    // Paint order differs: the positioned box comes last on the page.
    let painted = pages(&output)[0].text();
    assert!(painted.ends_with("Bravo"), "{painted}");
    // Loose text in a block is a paragraph inside its group.
    assert_eq!(element(&output, "b").role, "Div");
    assert_eq!(element(&output, "b").children[0].role, "P");
}

#[test]
fn an_element_split_across_pages_is_one_structure_element() {
    let lines = (0..60)
        .map(|i| format!("Line {i:02}"))
        .collect::<Vec<_>>()
        .join("<br>");
    let output = render_as(
        &page("", &format!("<p id=long>{lines}</p><p id=after>After</p>")),
        PdfVariant::UA1,
    );
    assert_eq!(output.page_count, 2);
    let paragraphs: Vec<_> = structure(&output)
        .into_iter()
        .filter(|e| e.role == "P")
        .collect();
    assert_eq!(paragraphs.len(), 2, "{}", describe(&output));
    let long = element(&output, "long");
    assert_eq!(long.pages, [0, 1]);
    assert!(long.text.starts_with("Line 00") && long.text.ends_with("Line 59"));
    assert_eq!(element(&output, "after").pages, [1]);
}

#[test]
fn words_stay_apart_across_line_breaks() {
    // The space a soft wrap consumed is not painted; the structure must
    // still read as separate words.
    let output = render_as(
        &page(
            "p { width: 80pt }",
            "<p id=wrapped>alpha beta gamma delta epsilon zeta eta theta</p>\
             <p id=broken>one<br>two</p><p id=hyphen style='width: 30pt'>well-known</p>",
        ),
        PdfVariant::UA1,
    );
    let lines = pages(&output)[0]
        .texts
        .iter()
        .filter(|t| t.text.contains("alpha") || t.text.contains("theta"))
        .count();
    assert_eq!(lines, 2, "the paragraph wraps");
    assert_eq!(
        element(&output, "wrapped").text,
        "alpha beta gamma delta epsilon zeta eta theta"
    );
    assert_eq!(element(&output, "broken").text, "one two");
    // A word broken at its hyphen is still one word.
    assert_eq!(element(&output, "hyphen").text, "well-known");
}

#[test]
fn page_furniture_and_decoration_are_artifacts() {
    let output = render_as(
        &page(
            "@page { @top-center { content: 'Running head' } \
                     @bottom-right { content: 'Page ' counter(page) } } \
             .fixed { position: fixed; bottom: 0; left: 0 } \
             p { background: #eee; border: 1pt solid #333 }",
            "<p>Body text</p><div class=fixed>Confidential</div>",
        ),
        PdfVariant::UA1,
    );
    let painted = pages(&output)[0].text();
    for furniture in ["Running head", "Page 1", "Confidential"] {
        assert!(painted.contains(furniture), "{painted}");
    }
    // Only the paragraph is content.
    assert_eq!(roles(&output), ["P"]);
    assert_eq!(structure(&output)[0].text, "Body text");
}

#[test]
fn a_repeated_table_header_is_content_once() {
    let rows = (0..50)
        .map(|i| format!("<tr><td>Row {i:02}</td></tr>"))
        .collect::<String>();
    let output = render_as(
        &page(
            "",
            &format!(
                "<table><thead><tr><th>Heading</th></tr></thead><tbody>{rows}</tbody></table>"
            ),
        ),
        PdfVariant::UA1,
    );
    assert_eq!(output.page_count, 2);
    // Painted at the top of both pages…
    for page in pages(&output) {
        assert!(page.text().starts_with("Heading"), "{}", page.text());
    }
    // …but one header cell in the structure, attached to the first page.
    let headers: Vec<_> = structure(&output)
        .into_iter()
        .filter(|e| e.role == "TH")
        .collect();
    assert_eq!(headers.len(), 1);
    assert_eq!(
        (headers[0].text.as_str(), &headers[0].pages[..]),
        ("Heading", &[0][..])
    );
    let cells = structure(&output).iter().filter(|e| e.role == "TD").count();
    assert_eq!(cells, 50);
}

#[test]
fn generated_content_and_hidden_subtrees() {
    let output = render_as(
        &page(
            "h1::before { content: 'Part ' } h1::after { content: ' (draft)' }",
            &format!(
                "<h1 id=h>One</h1>\
                 <p id=p>Seen <span aria-hidden=true>unseen</span></p>\
                 <p id=deco><img src=\"{OPAQUE_PNG}\" alt=\"\" width=10 height=10>\
                 <img src=\"{OPAQUE_PNG}\" role=presentation width=10 height=10>text</p>\
                 <div aria-hidden=true><p>Hidden block</p></div>"
            ),
        ),
        PdfVariant::UA1,
    );
    // `::before` and `::after` belong to their element, in order.
    assert_eq!(element(&output, "h").text, "Part One (draft)");
    assert_eq!(element(&output, "p").text.trim(), "Seen");
    // Decorative images are artifacts: no figure, and no alt text demanded.
    assert_eq!(roles(&output), ["H1", "P", "P"], "{}", describe(&output));
    assert!(pages(&output)[0].text().contains("Hidden block"));
}

#[test]
fn accessible_output_requires_title_language_and_alternatives() {
    let ua = options_for(PdfVariant::UA1);

    let untitled = "<!doctype html><html lang=en><body><p>Text</p></body></html>";
    let found = violations(untitled, &ua);
    assert!(found.iter().any(|v| v.contains("<title>")), "{found:?}");

    let no_language =
        "<!doctype html><html><head><title>T</title></head><body><p>Text</p></body></html>";
    for variant in [
        PdfVariant::UA1,
        PdfVariant::archival(PdfA::A2a),
        PdfVariant::archival(PdfA::A2a).with_ua1(),
        PdfVariant::archival(PdfA::A2b).with_ua1(),
    ] {
        let found = violations(no_language, &options_for(variant));
        assert_eq!(found.len(), 1, "{variant}: {found:?}");
        assert!(found[0].contains("lang attribute"), "{variant}: {found:?}");
    }

    // Every violation is reported at once, naming the element to fix.
    let html = format!(
        "<!doctype html><html><body><div id=charts><p>\
         <img src=\"{OPAQUE_PNG}\" width=10 height=10></p></div>\
         <svg id=spark width=10 height=10><rect width=10 height=10/></svg></body></html>"
    );
    let found = violations(&html, &ua);
    assert_eq!(found.len(), 4, "{found:?}");
    assert!(
        found.iter().any(|v| v.contains("alternative text")
            && v.contains("<img src=")
            && v.contains("div#charts")),
        "{found:?}"
    );
    assert!(
        found
            .iter()
            .any(|v| v.contains("alternative text") && v.contains("<svg id=\"spark\">")),
        "{found:?}"
    );

    // The same documents are fine as plain or untagged archival PDFs.
    assert!(Renderer::new().render(untitled, &options()).is_ok());
    assert!(
        Renderer::new()
            .render(&html, &options_for(PdfVariant::archival(PdfA::A2b)))
            .is_ok()
    );
}

#[test]
fn archival_output_requires_a_creation_date() {
    let html = representative();
    let undated = Options {
        creation_date: None,
        ..options_for(PdfVariant::archival(PdfA::A2b))
    };
    let found = violations(&html, &undated);
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("creation date"), "{found:?}");

    // The document can carry its own date; the option wins over it.
    let dated = html.replace(
        "<title>",
        "<meta name=\"dcterms.created\" content=\"2025-12-31T23:00:00Z\"><title>",
    );
    let output = Renderer::new().render(&dated, &undated).unwrap();
    assert_eq!(
        xmp(&output.pdf, "xmp:CreateDate").as_deref(),
        Some("2025-12-31T23:00:00+00:00")
    );
    let output = render_as(&dated, PdfVariant::archival(PdfA::A2b));
    assert_eq!(
        xmp(&output.pdf, "xmp:CreateDate").as_deref(),
        Some("2026-03-01T09:30:00+01:00")
    );

    // A date the document gets wrong is reported, not guessed.
    let invalid = html.replace(
        "<title>",
        "<meta name=\"date\" content=\"yesterday\"><title>",
    );
    let output = Renderer::new().render(&invalid, &options()).unwrap();
    assert!(
        output.warnings.iter().any(|w| w.contains("yesterday")),
        "{:?}",
        output.warnings
    );
}

#[test]
fn pdf_a_1_refuses_transparency() {
    let translucent = page(
        "p { background: rgba(0, 0, 255, 0.5) }",
        "<p id=tint>Tinted</p>",
    );
    // The offending element is named even though PDF/A-1b is not tagged.
    let found = violations(&translucent, &options_for(PdfVariant::archival(PdfA::A1b)));
    assert!(
        found
            .iter()
            .any(|v| v.contains("transparency") && v.contains("<p id=\"tint\">")),
        "{found:?}"
    );
    let image = page(
        "",
        &format!("<p><img id=logo src=\"{TRANSLUCENT_PNG}\" alt=\"Logo\" width=10 height=10></p>"),
    );
    let found = violations(&image, &options_for(PdfVariant::archival(PdfA::A1a)));
    assert!(
        found
            .iter()
            .any(|v| v.contains("transparency") && v.contains("<img id=\"logo\"")),
        "{found:?}"
    );
    // PDF/A-2 allows both.
    render_as(&translucent, PdfVariant::archival(PdfA::A2b));
    render_as(&image, PdfVariant::archival(PdfA::A2a));
}

#[test]
fn archival_images_do_not_ask_for_interpolation() {
    let html = page(
        "",
        &format!("<p><img src=\"{OPAQUE_PNG}\" alt=\"Chart\" width=40 height=40></p>"),
    );
    // Smoothing is left to the viewer by default and forbidden by PDF/A.
    assert!(contains(
        &render_as(&html, PdfVariant::PDF).pdf,
        "/Interpolate true"
    ));
    let archived = render_as(&html, PdfVariant::archival(PdfA::A2b));
    assert!(!contains(&archived.pdf, "/Interpolate true"));
}

#[test]
fn document_information_comes_from_meta_elements() {
    let html = representative().replace(
        "<title>",
        "<meta name=author content=\"Ada Lovelace\"><meta name=author content=\"Alan Turing\">\
         <meta name=description content=\"Yearly  figures\">\
         <meta name=keywords content=\"finance, yearly\">\
         <meta name=generator content=\"report-builder 3\"><title>",
    );
    let output = render_as(&html, PdfVariant::archival(PdfA::A2b));
    let text = String::from_utf8_lossy(&output.pdf);
    for expected in [
        "Ada Lovelace, Alan Turing",
        "Yearly figures",
        "finance, yearly",
        "report-builder 3",
        "Quarterly report",
    ] {
        assert!(text.contains(expected), "missing {expected}");
    }
    assert_eq!(
        xmp(&output.pdf, "pdf:Keywords").as_deref(),
        Some("finance, yearly")
    );
}

#[test]
fn links_are_structure_elements_with_their_annotation() {
    let output = render_as(
        &page(
            "",
            "<p>See <a id=ext href=\"https://example.org\">the <b>full</b> site</a> or \
             <a id=int href=\"#target\" aria-label=\"Jump to the target\">below</a>.</p>\
             <nav id=toc><a id=row href=\"#target\" style=\"display: block\">Row one</a>\
             <a href=\"#target\" style=\"display: block\">Row two</a></nav>\
             <p id=target>Target</p>",
        ),
        PdfVariant::UA1,
    );
    let link = element(&output, "ext");
    assert_eq!(link.role, "Link");
    assert_eq!(link.full_text(), "the full site");
    assert_eq!(element(&output, "int").role, "Link");
    // A link displayed as a block is a paragraph of its own.
    let toc = element(&output, "toc");
    let rows: Vec<_> = toc
        .children
        .iter()
        .map(|p| (p.role.as_str(), p.children[0].role.as_str(), p.full_text()))
        .collect();
    assert_eq!(
        rows,
        [
            ("P", "Link", "Row one".to_string()),
            ("P", "Link", "Row two".to_string())
        ]
    );
    // A link whose text alternative cannot be derived from its content
    // still gets one (PDF/UA requires it): the label, else the address.
    let bare = page(
        "",
        &format!(
            "<p><a id=bare href=\"https://example.org/x\">\
             <img src=\"{OPAQUE_PNG}\" alt=\"\" width=10 height=10></a></p>"
        ),
    );
    render_as(&bare, PdfVariant::UA1);
}

#[test]
fn description_lists_and_table_spans() {
    let output = render_as(
        &page(
            "",
            "<dl><dt>Term</dt><dd>Meaning</dd><dt>Other</dt><dd>One</dd><dd>Two</dd></dl>\
             <table><tr><th scope=row>R</th><td colspan=2>wide</td></tr>\
             <tr><td></td><td>b</td><td>c</td></tr></table>\
             <ol><li>Numbered</li></ol>",
        ),
        PdfVariant::UA1,
    );
    assert_eq!(
        roles(&output),
        [
            "L", "LI", "Lbl", "LBody", "LI", "Lbl", "LBody", "LBody", "Table", "TBody", "TR", "TH",
            "TD", "TR", "TD", "TD", "TD", "L", "LI", "Lbl", "LBody",
        ],
        "{}",
        describe(&output)
    );
    let all = structure(&output);
    // An empty cell keeps its place, so the others stay in their columns.
    let cells: Vec<&str> = all
        .iter()
        .filter(|e| e.role == "TD")
        .map(|e| e.text.as_str())
        .collect();
    assert_eq!(cells, ["wide", "", "b", "c"]);
    assert_eq!(all.last().unwrap().text, "Numbered");
    assert_eq!(all[all.len() - 2].text.trim(), "1.");
}

/// The documents `scripts/verapdf.sh` validates with veraPDF in CI render as
/// PDF/A-2b + PDF/UA-1, without warnings and with the bundled font only (a
/// system fallback font would make the CI output machine-dependent), so a
/// change that breaks them fails here first, without veraPDF.
#[test]
fn conformance_documents_render_cleanly() {
    let dir = tests_dir().join("conformance");
    let mut documents: Vec<_> = std::fs::read_dir(&dir)
        .expect("tests/conformance exists")
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "html"))
        .collect();
    documents.sort();
    assert!(!documents.is_empty(), "no documents in {}", dir.display());
    for path in documents {
        let html = std::fs::read_to_string(&path).unwrap();
        let options = Options {
            base_dir: Some(dir.clone()),
            pdf_variant: PdfVariant::archival(PdfA::A2b).with_ua1(),
            ..Options::default()
        };
        let output = Renderer::new()
            .render(&html, &options)
            .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
        // Uncompressed content streams do not change conformance.
        Renderer::new()
            .render(
                &html,
                &Options {
                    compression: Compression::None,
                    ..options.clone()
                },
            )
            .unwrap_or_else(|error| panic!("{} uncompressed: {error}", path.display()));
        assert!(
            output.warnings.is_empty(),
            "{}: {:?}",
            path.display(),
            output.warnings
        );
        let fonts = base_fonts(&output.pdf);
        assert!(
            !fonts.is_empty() && fonts.iter().all(|name| name.ends_with("+DejaVuSans")),
            "{}: embedded fonts {fonts:?}, expected only DejaVu Sans",
            path.display()
        );
    }
}

/// The `/BaseFont` names of the fonts a PDF embeds.
fn base_fonts(pdf: &[u8]) -> Vec<String> {
    const KEY: &[u8] = b"/BaseFont/";
    let mut names: Vec<String> = pdf
        .windows(KEY.len())
        .enumerate()
        .filter(|(_, window)| *window == KEY)
        .map(|(start, _)| {
            let name = &pdf[start + KEY.len()..];
            let end = name
                .iter()
                .position(|b| !(b.is_ascii_alphanumeric() || b"+-_".contains(b)))
                .unwrap_or(name.len());
            String::from_utf8_lossy(&name[..end]).into_owned()
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

#[test]
fn accessible_output_requires_a_heading_sequence_without_gaps() {
    let ua = options_for(PdfVariant::UA1);
    // ISO 14289-1 §7.4.2: the first heading is an h1.
    let found = violations(&page("", "<h2 id=first>Billed to</h2><p>x</p>"), &ua);
    assert!(
        found
            .iter()
            .any(|v| v.contains("first heading") && v.contains("#first")),
        "{found:?}"
    );
    // Going down a level never skips one.
    let found = violations(&page("", "<h1>Title</h1><h3 id=deep>Deep</h3>"), &ua);
    assert!(
        found
            .iter()
            .any(|v| v.contains("#deep") && v.contains("follows an h1")),
        "{found:?}"
    );
    // Going back up to any level is allowed, and so is repeating one.
    render_as(
        &page(
            "",
            "<h1>A</h1><h2>B</h2><h3>C</h3><h3>D</h3><h1>E</h1><h2>F</h2>",
        ),
        PdfVariant::UA1,
    );
    // The rule is PDF/UA's: PDF/A alone does not check it.
    render_as(
        &page("", "<h2>Billed to</h2><p>x</p>"),
        PdfVariant::archival(PdfA::A2b),
    );
}
