//! Flow-relative (logical) properties and the `:dir()` pseudo-class.
//!
//! Only the horizontal writing mode exists, so the block axis is always
//! top to bottom and `inline-start` is the left side in `ltr`, the right
//! side in `rtl`.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output};

const RIGHT_EDGE: f32 = MARGIN + CONTENT_WIDTH;

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

/// Renders a box `#b` with `css` applied to it, inside a body of the given
/// direction, and checks that nothing was reported.
fn logical_box(direction: &str, css: &str) -> BoxTrace {
    let out = render(
        &format!("body {{ direction: {direction} }} #b {{ height: 10pt; {css} }}"),
        "<div id=b></div>",
    );
    assert!(out.warnings.is_empty(), "{css}: {:?}", out.warnings);
    element(&out, "b")
}

#[test]
fn inline_start_is_left_in_ltr_and_right_in_rtl() {
    let ltr = logical_box("ltr", "width: 100pt; margin-inline-start: 30pt");
    assert_close(ltr.x, MARGIN + 30.0, "ltr: margin on the left");
    // An over-constrained block in rtl keeps its right margin.
    let rtl = logical_box("rtl", "width: 100pt; margin-inline-start: 30pt");
    assert_close(
        rtl.x + rtl.width,
        RIGHT_EDGE - 30.0,
        "rtl: margin on the right",
    );

    let padded = logical_box("rtl", "width: 100pt; padding-inline: 10pt 4pt");
    assert_close(padded.width, 114.0, "both inline paddings");
    let out = render(
        "body { direction: rtl } div { height: 10pt; width: 100pt }
         #b { padding-inline: 10pt 4pt } #c { padding-right: 10pt; padding-left: 4pt }",
        "<div id=b>x</div><div id=c>x</div>",
    );
    let pdf_logical = out.pdf.clone();
    let out_physical = render(
        "body { direction: rtl } div { height: 10pt; width: 100pt }
         #b { padding-right: 10pt; padding-left: 4pt } #c { padding-right: 10pt; padding-left: 4pt }",
        "<div id=b>x</div><div id=c>x</div>",
    );
    assert!(
        pdf_logical == out_physical.pdf,
        "padding-inline-start is padding-right in rtl"
    );
}

#[test]
fn sizes_and_block_sides_map_to_width_height_top_and_bottom() {
    let b = logical_box(
        "rtl",
        "inline-size: 80pt; block-size: 20pt; margin-block: 7pt 3pt;
         max-inline-size: 60pt; min-block-size: 25pt",
    );
    assert_close(b.width, 60.0, "max-inline-size caps inline-size");
    assert_close(b.height, 25.0, "min-block-size wins over block-size");
    assert_close(b.y, MARGIN + 7.0, "margin-block-start is the top margin");
}

#[test]
fn logical_and_physical_declarations_share_one_value() {
    // The later declaration wins, whichever name it uses.
    let physical_last = logical_box(
        "ltr",
        "width: 100pt; margin-inline-start: 30pt; margin-left: 10pt",
    );
    assert_close(physical_last.x, MARGIN + 10.0, "margin-left declared last");
    let logical_last = logical_box(
        "ltr",
        "width: 100pt; margin-left: 10pt; margin-inline-start: 30pt",
    );
    assert_close(
        logical_last.x,
        MARGIN + 30.0,
        "margin-inline-start declared last",
    );
    // In rtl the same logical name is the other physical side.
    let rtl = logical_box(
        "rtl",
        "width: 100pt; margin-right: 10pt; margin-inline-start: 30pt",
    );
    assert_close(
        rtl.x + rtl.width,
        RIGHT_EDGE - 30.0,
        "rtl: it overrides margin-right",
    );
    let rtl = logical_box(
        "rtl",
        "width: 100pt; margin-inline-start: 30pt; margin-right: 10pt",
    );
    assert_close(
        rtl.x + rtl.width,
        RIGHT_EDGE - 10.0,
        "rtl: margin-right declared last",
    );
}

#[test]
fn the_direction_declared_on_the_element_is_the_one_used() {
    // `direction` is resolved before logical properties, wherever it is
    // declared in the rule. The block fills its left-to-right container, so
    // only the mapping of the margin shows.
    let out = render(
        "#b { height: 10pt; margin-inline-start: 30pt; direction: rtl }",
        "<div id=b></div>",
    );
    let b = element(&out, "b");
    assert_close(b.x, MARGIN, "no margin on the left");
    assert_close(
        b.x + b.width,
        RIGHT_EDGE - 30.0,
        "the element's own rtl maps it to the right",
    );
}

#[test]
fn logical_insets() {
    let out = render(
        "body { direction: rtl } #wrap { position: relative; height: 50pt }
         #b { position: absolute; inset-inline-start: 5pt; inset-block-start: 6pt;
              width: 20pt; height: 10pt; border-inline-start: 3pt solid; border-block: 1pt solid }",
        "<div id=wrap><div id=b></div></div>",
    );
    let b = element(&out, "b");
    assert_close(
        b.x + b.width,
        RIGHT_EDGE - 5.0,
        "inset-inline-start is right",
    );
    assert_close(b.y, MARGIN + 6.0, "inset-block-start is top");
    assert_close(b.width, 23.0, "one 3pt inline border");
    assert_close(b.height, 12.0, "two 1pt block borders");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn logical_borders_draw_the_physical_ones() {
    let logical = render(
        "body { direction: rtl } div { height: 20pt; width: 50pt;
           border-inline: 2pt dashed red; border-block-start-width: 3pt;
           border-block-start-style: solid; border-inline-end-color: blue }",
        "<div></div>",
    );
    assert!(logical.warnings.is_empty(), "{:?}", logical.warnings);
    let physical = render(
        "body { direction: rtl } div { height: 20pt; width: 50pt;
           border-right: 2pt dashed red; border-left: 2pt dashed blue;
           border-top-width: 3pt; border-top-style: solid }",
        "<div></div>",
    );
    assert!(logical.pdf == physical.pdf, "same PDF bytes");
}

#[test]
fn a_shorthand_with_too_many_values_is_reported() {
    let out = render("div { margin-inline: 1pt 2pt 3pt }", "<div></div>");
    let warnings = out.warnings.join("\n");
    assert!(warnings.contains("margin-inline"), "{warnings}");
}

#[test]
fn float_inline_start_follows_the_direction() {
    let out = render(
        "body { direction: rtl } #f { float: inline-start; width: 20pt; height: 10pt }",
        "<div id=f></div>",
    );
    let f = element(&out, "f");
    assert_close(f.x + f.width, RIGHT_EDGE, "floats to the right in rtl");
}

#[test]
fn list_indentation_follows_the_css_direction_too() {
    // The user-agent sheet indents lists with padding-inline-start, so a
    // list made right-to-left by CSS, not by `dir`, is indented on the right.
    let out = render("ul { direction: rtl }", "<ul><li id=item>שלום</li></ul>");
    let item = element(&out, "item");
    assert_close(item.x, MARGIN, "no padding on the left");
    assert_close(item.x + item.width, RIGHT_EDGE - 30.0, "40px on the right");
}

#[test]
fn the_dir_pseudo_class_reads_the_dir_attribute() {
    let out = render(
        "p { height: 10pt } p:dir(rtl) { margin-left: 50pt } p:dir(ltr) { margin-left: 10pt }",
        "<p id=a>x</p><div dir=rtl><p id=b>x</p><p id=c dir=ltr>x</p></div>\
         <div dir=auto>שלום<p id=d>x</p></div>",
    );
    assert_close(element(&out, "a").x, MARGIN + 10.0, "no dir: ltr");
    assert_close(element(&out, "b").x, MARGIN + 50.0, "inherited rtl");
    assert_close(element(&out, "c").x, MARGIN + 10.0, "own ltr");
    assert_close(element(&out, "d").x, MARGIN + 50.0, "auto, from the text");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}
