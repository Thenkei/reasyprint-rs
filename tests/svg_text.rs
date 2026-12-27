//! Text in SVG images is set in the document's `@font-face` fonts.
//!
//! usvg sets SVG `<text>` itself and finds its fonts by family name. The
//! renderer gives it the document's declared faces under their CSS family
//! names, on top of the system fonts, so a chart labelled with the report's
//! font family uses the report's font.

mod common;

use common::*;

/// The `/BaseFont` names of the fonts a PDF embeds (subset prefix kept).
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

const FACES: &str = "
    @font-face { font-family: Chart Mono; src: url(../bench/fonts/DejaVuSansMono.ttf) }
    @font-face { font-family: Chart; src: url(fonts/DejaVuSans.ttf) }
    @font-face { font-family: Chart; font-weight: bold; src: url(../bench/fonts/DejaVuSans-Bold.ttf) }
";

fn svg(text: &str) -> String {
    format!(r#"<svg width="200" height="40" role="img" aria-label="chart">{text}</svg>"#)
}

#[test]
fn svg_text_uses_a_face_declared_with_font_face() {
    let out = render(
        FACES,
        &svg(r#"<text x="0" y="20" font-family="Chart Mono" font-size="12">Q3 1,250</text>"#),
    );
    let fonts = base_fonts(&out.pdf);
    assert!(
        fonts.iter().any(|name| name.ends_with("+DejaVuSansMono")),
        "SVG text should be set in the declared Chart Mono face: {fonts:?}"
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn svg_text_matches_the_weight_of_the_declared_faces() {
    let out = render(
        FACES,
        &svg(r#"<text x="0" y="20" font-family="Chart" font-weight="bold">Total</text>"#),
    );
    let fonts = base_fonts(&out.pdf);
    assert!(
        fonts.iter().any(|name| name.ends_with("+DejaVuSans-Bold")),
        "bold SVG text should use the bold Chart face: {fonts:?}"
    );
}

#[test]
fn svg_text_renders_the_same_bytes_on_a_reused_renderer() {
    let renderer = reasyprint::Renderer::new();
    let html = document(
        FACES,
        &svg(r#"<text x="0" y="20" font-family="Chart Mono">Q4</text>"#),
    );
    let first = renderer.render(&html, &options()).unwrap();
    let second = renderer.render(&html, &options()).unwrap();
    assert!(
        first.pdf == second.pdf,
        "the shared SVG fonts change the output"
    );
}

#[test]
fn inline_svg_text_inherits_the_font_of_the_html_around_it() {
    // No font-family on the text: it takes the body's (the bundled Test
    // face), not the SVG renderer's default serif.
    let out = render(FACES, &svg(r#"<text x="0" y="20">Revenue</text>"#));
    let fonts = base_fonts(&out.pdf);
    assert!(
        !fonts.is_empty() && fonts.iter().all(|name| name.ends_with("+DejaVuSans")),
        "inline SVG text should inherit the body font: {fonts:?}"
    );
}

#[test]
fn svg_text_in_declared_fonts_does_not_scan_the_installed_fonts() {
    // The scan costs tens to hundreds of milliseconds in a new process: a
    // chart whose text is set in the document's own fonts must not pay it,
    // whether the family is inherited or named on the text.
    let renderer = reasyprint::Renderer::new();
    let body = format!(
        "<p>Quarterly volume</p>{}{}",
        svg(r#"<text x="0" y="20">Q1</text>"#),
        svg(r#"<text x="0" y="20" font-family="Chart" font-weight="bold">Total</text>"#),
    );
    let out = renderer
        .render(&document(FACES, &body), &options())
        .unwrap();
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert!(
        !renderer.system_fonts_scanned(),
        "SVG text set in declared fonts scanned the installed fonts"
    );
    let fonts = base_fonts(&out.pdf);
    assert!(
        fonts.iter().any(|name| name.ends_with("+DejaVuSans-Bold")),
        "the bold declared face should still be used: {fonts:?}"
    );
}

#[test]
fn svg_text_in_an_undeclared_family_still_finds_installed_fonts() {
    // A family the document does not declare is looked up among the
    // installed fonts, as before.
    let renderer = reasyprint::Renderer::new();
    let html = document(
        FACES,
        &svg(r#"<text x="0" y="20" font-family="No Such Family">Q2</text>"#),
    );
    let out = renderer.render(&html, &options()).unwrap();
    assert!(
        renderer.system_fonts_scanned(),
        "an undeclared family must fall back to the installed fonts"
    );
    assert!(!base_fonts(&out.pdf).is_empty(), "the SVG text was dropped");
}

#[test]
fn inline_svg_text_inherits_the_font_size_in_css_pixels() {
    // 15pt is 20 CSS pixels, the SVG user unit.
    let sized = |text: &str| {
        render(
            FACES,
            &format!(r#"<div style="font-size: 15pt">{}</div>"#, svg(text)),
        )
    };
    let inherited = sized(r#"<text x="0" y="30">Size</text>"#);
    let explicit = sized(r#"<text x="0" y="30" font-size="20">Size</text>"#);
    assert!(
        inherited.pdf == explicit.pdf,
        "the inherited size is not 20px"
    );
}
