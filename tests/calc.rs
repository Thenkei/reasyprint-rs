//! CSS math functions: `calc()`, `min()`, `max()` and `clamp()`.
//!
//! Geometry is read from the layout trace, in points from the page's
//! top-left corner. The base stylesheet gives 20mm page margins and a
//! 10pt/20pt text grid.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output};

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

#[track_caller]
fn assert_no_warnings(output: &Output) {
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

// ---- lengths and percentages ----

#[test]
fn width_mixes_a_percentage_and_a_length() {
    let out = render(
        "#box { width: 400pt } #a, #b, #c { height: 10pt }
         #a { width: calc(100% - 40pt) }
         #b { width: calc((100% - 40pt) / 2) }
         #c { width: calc(25% + 2em + 1in) }",
        "<div id=box><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").width, 360.0, "100% - 40pt");
    assert_close(element(&out, "b").width, 180.0, "(100% - 40pt) / 2");
    // 25% of 400pt, two 10pt ems and an inch.
    assert_close(
        element(&out, "c").width,
        100.0 + 20.0 + 72.0,
        "25% + 2em + 1in",
    );
}

#[test]
fn margins_padding_and_insets_accept_calc() {
    let out = render(
        "#box { width: 400pt; position: relative; height: 200pt }
         #a { height: 10pt; margin-left: calc(10% + 5pt); margin-top: calc(2 * 6pt);
              padding: calc(1pt + 2pt) calc(5% - 4pt) }
         #abs { position: absolute; left: calc(50% - 30pt); top: calc(100% - 20pt);
                width: 60pt; height: calc(4pt * 5) }",
        "<div id=box><div id=a></div><div id=abs></div></div>",
    );
    assert_no_warnings(&out);
    let (a, abs) = (element(&out, "a"), element(&out, "abs"));
    assert_close(a.x, MARGIN + 45.0, "margin-left: 10% + 5pt");
    assert_close(a.y, MARGIN + 12.0, "margin-top");
    // Horizontal padding is 5% of 400pt less 4pt on each side; the width
    // is what remains of the container after the left margin.
    assert_close(a.width, 400.0 - 45.0, "the box still fills its container");
    assert_close(a.height, 10.0 + 2.0 * 3.0, "vertical padding");
    // The first child's top margin collapses through the container.
    let container = element(&out, "box");
    assert_close(abs.x, container.x + 200.0 - 30.0, "left: 50% - 30pt");
    assert_close(abs.y, container.y + 200.0 - 20.0, "top: 100% - 20pt");
    assert_close(abs.height, 20.0, "height");
}

#[test]
fn nested_functions_and_parentheses() {
    let out = render(
        "#box { width: 300pt } div div { height: 10pt }
         #a { width: calc(calc(100% - 20pt) - calc(2 * (5pt + 5pt))) }
         #b { width: calc(100% - (20pt + (4 * 5pt))) }
         #c { width: calc(max(10pt, 30pt) + min(50%, 20%)) }",
        "<div id=box><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").width, 260.0, "nested calc");
    assert_close(element(&out, "b").width, 260.0, "nested parentheses");
    assert_close(
        element(&out, "c").width,
        30.0 + 60.0,
        "min and max inside calc",
    );
}

#[test]
fn min_max_and_clamp() {
    let out = render(
        "#box { width: 300pt } div div { height: 10pt }
         #a { width: min(120pt, 20em, 4in) }
         #b { width: max(10%, 25%) }
         #c { width: clamp(50pt, 10pt, 90pt) }
         #d { width: clamp(50pt, 400pt, 90pt) }
         #e { width: clamp(50pt, 6em, none) }",
        "<div id=box><div id=a></div><div id=b></div><div id=c></div><div id=d></div>
         <div id=e></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").width, 120.0, "min of lengths");
    assert_close(element(&out, "b").width, 75.0, "max of percentages");
    assert_close(element(&out, "c").width, 50.0, "clamped up");
    assert_close(element(&out, "d").width, 90.0, "clamped down");
    assert_close(element(&out, "e").width, 60.0, "no upper bound");
}

#[test]
fn custom_properties_are_substituted_inside_calc() {
    let out = render(
        ":root { --gutter: 12pt; --columns: 4; --inner: calc(var(--gutter) * 2) }
         #box { width: 300pt } div div { height: 10pt }
         #a { width: calc((100% - var(--gutter) * (var(--columns) - 1)) / var(--columns)) }
         #b { width: calc(100% - var(--inner)) }
         #c { width: calc(100% - var(--missing, 30pt)) }",
        "<div id=box><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(
        element(&out, "a").width,
        (300.0 - 36.0) / 4.0,
        "column width",
    );
    assert_close(element(&out, "b").width, 276.0, "calc in a custom property");
    assert_close(element(&out, "c").width, 270.0, "var() fallback");
}

// ---- properties computed to plain lengths and numbers ----

#[test]
fn font_size_and_line_height() {
    let out = render(
        "#a { font-size: calc(1em + 2pt); line-height: calc(1.5 * 1) }
         #b { font-size: calc(50% + 3pt); line-height: calc(1em + 4pt) }
         #c { font: calc(2 * 7pt)/calc(1em + 6pt) Test }
         #d { font-size: 20pt; line-height: calc(100% + 5pt) }",
        "<p id=a>one</p><p id=b>two</p><p id=c>three</p><p id=d>four</p>",
    );
    assert_no_warnings(&out);
    let page = &pages(&out)[0];
    // The base font size is 10pt.
    assert_close(page.find("one").unwrap().font_size, 12.0, "1em + 2pt");
    assert_close(element(&out, "a").height, 18.0, "unit-less line height");
    assert_close(page.find("two").unwrap().font_size, 8.0, "50% + 3pt");
    assert_close(element(&out, "b").height, 12.0, "1em + 4pt of its own size");
    assert_close(
        page.find("three").unwrap().font_size,
        14.0,
        "font shorthand",
    );
    assert_close(element(&out, "c").height, 20.0, "shorthand line height");
    assert_close(element(&out, "d").height, 25.0, "100% + 5pt");
}

#[test]
fn borders_gaps_and_spacing() {
    let out = render(
        "#a { width: 100pt; height: 10pt; border: 1pt solid;
              border-width: calc(1pt + 2pt) 3pt 3pt calc(2 * 4pt) }
         #flex { display: flex; gap: calc(4pt + 0.6em); width: 200pt }
         #flex div { width: 50pt; height: 10pt }
         #t { letter-spacing: calc(1pt * 2) }  #u { letter-spacing: 2pt }",
        "<div id=a></div><div id=flex><div id=f1></div><div id=f2></div></div>
         <p><span id=t>spaced</span></p><p><span id=u>spaced</span></p>",
    );
    assert_no_warnings(&out);
    let a = element(&out, "a");
    assert_close(a.width, 100.0 + 8.0 + 3.0, "border widths");
    assert_close(a.height, 10.0 + 6.0, "border heights");
    let (f1, f2) = (element(&out, "f1"), element(&out, "f2"));
    assert_close(f2.x - (f1.x + f1.width), 10.0, "gap");
    assert_close(
        element(&out, "t").width,
        element(&out, "u").width,
        "letter-spacing",
    );
}

#[test]
fn page_size_and_margins() {
    let out = render(
        "@page { size: calc(100mm + 50mm) calc(2 * 100mm); margin: calc(5mm * 3) }",
        "<div id=a style='height: 10pt'></div>",
    );
    assert_no_warnings(&out);
    let page = &pages(&out)[0];
    assert_close(page.width, 150.0 * MM, "page width");
    assert_close(page.height, 200.0 * MM, "page height");
    let a = element(&out, "a");
    assert_close(a.x, 15.0 * MM, "page margin");
    assert_close(a.width, 120.0 * MM, "content width");
}

#[test]
fn table_columns_and_flex_basis() {
    let out = render(
        "table { width: 300pt; table-layout: fixed; border-collapse: collapse }
         td { padding: 0; height: 10pt } #c1 { width: calc(100% - 100pt) }
         #flex { display: flex; width: 300pt } #flex div { height: 10pt }
         #f1 { flex: 0 0 calc(50% - 30pt) } #f2 { flex: 1 }",
        "<table><tr><td id=c1></td><td id=c2></td></tr></table>
         <div id=flex><div id=f1></div><div id=f2></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "c1").width, 200.0, "fixed table column");
    assert_close(element(&out, "c2").width, 100.0, "remaining column");
    assert_close(element(&out, "f1").width, 120.0, "flex-basis");
    assert_close(
        element(&out, "f2").width,
        180.0,
        "the other item takes the rest",
    );
}

#[test]
fn percentages_of_an_indefinite_height_behave_as_auto() {
    let out = render(
        "#a { height: calc(50% + 10pt) } #inner { height: 30pt }",
        "<div id=a><div id=inner></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").height, 30.0, "height falls back to auto");
}

// ---- range and validity ----

#[test]
fn results_are_clamped_to_the_allowed_range() {
    let out = render(
        "#box { width: 300pt } div div { height: 10pt }
         #a { width: 80pt; padding-left: calc(5pt - 20pt) }
         #b { width: calc(10pt - 50pt) }
         #c { width: calc(10% - 100pt) }",
        "<div id=box><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(
        element(&out, "a").width,
        80.0,
        "negative padding is clamped to zero",
    );
    assert_close(
        element(&out, "b").width,
        0.0,
        "negative width is clamped to zero",
    );
    assert_close(
        element(&out, "c").width,
        0.0,
        "resolved at layout, then clamped",
    );
}

#[test]
fn invalid_expressions_drop_the_declaration() {
    for (invalid, reason) in [
        ("calc(10pt * 10pt)", "length times length"),
        ("calc(100pt / 2pt)", "division by a length"),
        ("calc(100pt / 0)", "division by zero"),
        ("calc(100pt + 5)", "number plus length"),
        ("calc(100pt -5pt)", "missing whitespace around the operator"),
        ("calc(100pt +)", "dangling operator"),
        ("calc(5)", "a number is not a length"),
        ("calc(10pt + 1bogus)", "unknown unit"),
        ("min(100%, 5)", "percentage compared with a number"),
        ("calc(min(100%, 500pt) * 2pt)", "comparison times a length"),
    ] {
        let out = render(
            &format!("#a {{ height: 10pt; width: 77pt; width: {invalid} }}"),
            "<div id=a></div>",
        );
        assert_close(element(&out, "a").width, 77.0, reason);
        let warnings = out.warnings.join("\n");
        assert!(warnings.contains(invalid), "{reason}: {warnings}");
    }
}

// ---- comparing a percentage with a length ----

/// Renders `item` in containers of each width, `#item` being given `css`,
/// and returns each item's box.
fn in_widths(css: &str, widths: &[f32]) -> Vec<BoxTrace> {
    let body: String = widths
        .iter()
        .enumerate()
        .map(|(i, w)| format!("<div style='width: {w}pt'><div id=i{i} class=item></div></div>"))
        .collect();
    let out = render(&format!(".item {{ height: 10pt; {css} }}"), &body);
    assert_no_warnings(&out);
    (0..widths.len())
        .map(|i| element(&out, &format!("i{i}")))
        .collect()
}

#[test]
fn min_max_and_clamp_compare_a_percentage_with_a_length_at_layout() {
    let widths = |css: &str, containers: &[f32]| -> Vec<f32> {
        in_widths(css, containers).iter().map(|b| b.width).collect()
    };
    let check = |what: &str, got: Vec<f32>, expected: &[f32]| {
        for (got, expected) in got.into_iter().zip(expected) {
            assert_close(got, *expected, what);
        }
    };
    check(
        "min(100%, 120mm)",
        widths("width: min(100%, 120mm)", &[200.0, 400.0]),
        &[200.0, 120.0 * MM],
    );
    check(
        "max(50%, 200px)",
        widths("width: max(50%, 200px)", &[200.0, 400.0]),
        &[150.0, 200.0],
    );
    // 10em is 100pt with the 10pt base font.
    check(
        "clamp(10em, 40%, 300pt)",
        widths("width: clamp(10em, 40%, 300pt)", &[200.0, 500.0, 900.0]),
        &[100.0, 200.0, 300.0],
    );
    // When the bounds cross, the minimum wins.
    check(
        "clamp(50%, 10pt, 20pt)",
        widths("width: clamp(50%, 10pt, 20pt)", &[10.0, 100.0]),
        &[10.0, 50.0],
    );
    check(
        "nested in calc()",
        widths("width: calc(min(50%, 100pt) + 10pt)", &[100.0, 400.0]),
        &[60.0, 110.0],
    );
    check(
        "subtracted",
        widths("width: calc(100% - max(25%, 50pt))", &[100.0, 400.0]),
        &[50.0, 300.0],
    );
    check(
        "min-width",
        widths("width: 10%; min-width: min(50%, 120pt)", &[100.0, 400.0]),
        &[50.0, 120.0],
    );
    check(
        "max-width",
        widths("width: 100%; max-width: max(20%, 40pt)", &[100.0, 400.0]),
        &[40.0, 80.0],
    );
}

#[test]
fn padding_margin_and_flex_basis_compare_at_layout() {
    let boxes = in_widths(
        "width: 50pt; padding-left: min(10%, 15pt); margin-left: max(10%, 20pt)",
        &[100.0, 400.0],
    );
    // The box's x is its border edge: the margin is outside it, the padding
    // inside its width.
    assert_close(boxes[0].x, MARGIN + 20.0, "margin max(10%, 20pt) of 100pt");
    assert_close(boxes[1].x, MARGIN + 40.0, "margin max(10%, 20pt) of 400pt");
    assert_close(boxes[0].width, 60.0, "padding min(10%, 15pt) of 100pt");
    assert_close(boxes[1].width, 65.0, "padding min(10%, 15pt) of 400pt");

    let out = render(
        "#flex { display: flex; width: 300pt } #flex div { height: 10pt }
         #f1 { flex: 0 0 min(50%, 100pt) } #f2 { flex: 1 }",
        "<div id=flex><div id=f1></div><div id=f2></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "f1").width, 100.0, "flex-basis");
    assert_close(element(&out, "f2").width, 200.0, "the rest");
}

#[test]
fn heights_compare_against_a_definite_height_only() {
    let out = render(
        "#short { height: 100pt } #tall { height: 400pt } .inner { height: 30pt }
         .item { height: min(50%, 100pt) }",
        "<div id=short><div id=a class=item></div></div>
         <div id=tall><div id=b class=item></div></div>
         <div><div id=c class=item><div class=inner></div></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").height, 50.0, "50% of 100pt");
    assert_close(element(&out, "b").height, 100.0, "capped at 100pt");
    assert_close(
        element(&out, "c").height,
        30.0,
        "a percentage of an indefinite height behaves as auto",
    );
}

#[test]
fn font_size_percentages_compare_at_computed_time() {
    // Percentages of font-size are of the parent's font size, known when
    // the style is computed; `1em` boxes reveal the result.
    let out = render(
        ".em { width: 1em; height: 1em; font-size: min(150%, 24pt) }",
        "<div style='font-size: 10pt'><div id=a class=em></div></div>
         <div style='font-size: 20pt'><div id=b class=em></div></div>",
    );
    assert_no_warnings(&out);
    assert_close(element(&out, "a").width, 15.0, "150% of 10pt");
    assert_close(element(&out, "b").width, 24.0, "capped at 24pt");
}

#[test]
fn comparisons_are_clamped_where_negative_values_are_invalid() {
    let boxes = in_widths(
        "width: 80pt; padding-left: min(100% - 300pt, 50pt)",
        &[200.0, 400.0],
    );
    assert_close(
        boxes[0].width,
        80.0,
        "negative padding is clamped at layout",
    );
    assert_close(boxes[1].width, 130.0, "positive padding is kept");
    // Margins may be negative.
    let boxes = in_widths(
        "width: 80pt; margin-left: min(100% - 300pt, 50pt)",
        &[200.0],
    );
    assert_close(boxes[0].x, MARGIN - 100.0, "negative margin");
}

#[test]
fn a_renderer_resolves_comparisons_in_every_render() {
    let renderer = reasyprint::Renderer::new();
    for container in [100.0, 400.0] {
        let html = document(
            "#a { height: 10pt; width: min(100%, 200pt) }",
            &format!("<div style='width: {container}pt'><div id=a></div></div>"),
        );
        let out = renderer.render(&html, &options()).expect("renders");
        assert_close(
            element(&out, "a").width,
            f32::min(container, 200.0),
            "width",
        );
    }
}

#[test]
fn background_position_reports_an_unsupported_comparison() {
    let out = render(
        "#a { height: 10pt; background-position: min(100%, 10pt) 0 }",
        "<div id=a></div>",
    );
    assert!(
        out.warnings.join("\n").contains("background-position"),
        "{:?}",
        out.warnings
    );
}

#[test]
fn percentages_are_rejected_where_the_property_takes_none() {
    let out = render(
        "#a { height: 10pt; width: 50pt; border: 2pt solid; border-width: calc(1pt + 10%) }",
        "<div id=a></div>",
    );
    assert_close(element(&out, "a").width, 54.0, "border-width keeps 2pt");
    assert!(
        out.warnings.join("\n").contains("border-width"),
        "{:?}",
        out.warnings
    );
}
