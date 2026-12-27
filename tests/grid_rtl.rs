//! CSS Grid under `direction: rtl`: column line 1 is on the right, and
//! placement, areas, spans, `justify-content` and `justify-self` all run
//! from the inline start, while `left` and `right` stay physical (CSS Grid 1
//! §7 and §10, CSS Box Alignment 3 §6).
//!
//! Geometry is read from the layout trace, in points from the page's
//! top-left corner. The base stylesheet gives 20mm page margins.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output};

/// The right edge of the page's content box, where an `rtl` grid starts.
const RIGHT: f32 = MARGIN + CONTENT_WIDTH;

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

fn page_of(output: &Output, id: &str) -> usize {
    pages(output)
        .iter()
        .position(|page| page.element(id).is_some())
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
}

#[track_caller]
fn assert_x(output: &Output, id: &str, x: f32, width: f32) {
    let b = element(output, id);
    assert_close(b.x, x, &format!("#{id} x"));
    assert_close(b.width, width, &format!("#{id} width"));
}

#[track_caller]
fn assert_no_warnings(output: &Output) {
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

fn items(ids: &str) -> String {
    ids.chars()
        .map(|id| format!("<div id={id}></div>"))
        .collect()
}

#[test]
fn columns_start_on_the_right() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 100pt 50pt 1fr; column-gap: 10pt }
         #g > div { height: 20pt }",
        &format!("<div id=g>{}</div>", items("abc")),
    );
    assert_no_warnings(&out);
    assert_x(&out, "a", RIGHT - 100.0, 100.0);
    assert_x(&out, "b", RIGHT - 160.0, 50.0);
    let rest = CONTENT_WIDTH - 170.0;
    assert_x(&out, "c", MARGIN, rest);
}

#[test]
fn auto_placement_fills_rows_from_the_right() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: repeat(3, 60pt) }
         #g > div { height: 20pt }",
        &format!("<div id=g>{}</div>", items("abcd")),
    );
    assert_x(&out, "a", RIGHT - 60.0, 60.0);
    assert_x(&out, "b", RIGHT - 120.0, 60.0);
    assert_x(&out, "c", RIGHT - 180.0, 60.0);
    // The second row starts again at the inline start, on the right.
    assert_x(&out, "d", RIGHT - 60.0, 60.0);
    assert!(element(&out, "d").y > element(&out, "a").y);
}

#[test]
fn line_numbers_and_spans_count_from_the_right() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: repeat(4, 40pt) }
         #g > div { height: 20pt }
         #a { grid-column: 2 / span 2 }
         #b { grid-column: -2 }",
        &format!("<div id=g>{}</div>", items("ab")),
    );
    assert_no_warnings(&out);
    assert_x(&out, "a", RIGHT - 120.0, 80.0);
    // Line -2 is the start of the last track, the leftmost one.
    assert_x(&out, "b", RIGHT - 160.0, 40.0);
}

#[test]
fn template_areas_read_from_the_right() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 100pt 1fr;
              grid-template-areas: 'side main' }
         #g > div { height: 20pt }
         #s { grid-area: side } #m { grid-area: main }",
        "<div id=g><div id=m></div><div id=s></div></div>",
    );
    assert_no_warnings(&out);
    assert_x(&out, "s", RIGHT - 100.0, 100.0);
    assert_x(&out, "m", MARGIN, CONTENT_WIDTH - 100.0);
}

#[test]
fn justify_content_start_and_end_follow_the_direction_left_and_right_do_not() {
    let grid = |justify: &str| {
        render(
            &format!(
                "#g {{ display: grid; direction: rtl; grid-template-columns: 100pt;
                       justify-content: {justify} }}
                 #g > div {{ height: 20pt }}"
            ),
            &format!("<div id=g>{}</div>", items("a")),
        )
    };
    assert_x(&grid("start"), "a", RIGHT - 100.0, 100.0);
    assert_x(&grid("normal"), "a", RIGHT - 100.0, 100.0);
    assert_x(&grid("end"), "a", MARGIN, 100.0);
    assert_x(&grid("right"), "a", RIGHT - 100.0, 100.0);
    assert_x(&grid("left"), "a", MARGIN, 100.0);
    let center = grid("center");
    assert_x(&center, "a", MARGIN + (CONTENT_WIDTH - 100.0) / 2.0, 100.0);
}

#[test]
fn justify_self_start_and_end_follow_the_direction_left_and_right_do_not() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 200pt }
         #g > div { height: 10pt; width: 50pt }
         #s { justify-self: start } #e { justify-self: end }
         #l { justify-self: left } #r { justify-self: right }
         #c { justify-self: center }",
        "<div id=g><div id=s></div><div id=e></div><div id=l></div><div id=r></div><div id=c></div></div>",
    );
    assert_no_warnings(&out);
    assert_x(&out, "s", RIGHT - 50.0, 50.0);
    assert_x(&out, "e", RIGHT - 200.0, 50.0);
    assert_x(&out, "l", RIGHT - 200.0, 50.0);
    assert_x(&out, "r", RIGHT - 50.0, 50.0);
    assert_x(&out, "c", RIGHT - 125.0, 50.0);
}

#[test]
fn left_and_right_are_physical_in_a_left_to_right_grid_too() {
    let out = render(
        "#g { display: grid; grid-template-columns: 200pt; justify-items: right }
         #g > div { height: 10pt; width: 50pt }
         #l { justify-self: left }",
        "<div id=g><div id=r></div><div id=l></div></div>",
    );
    assert_no_warnings(&out);
    assert_x(&out, "r", MARGIN + 150.0, 50.0);
    assert_x(&out, "l", MARGIN, 50.0);
}

#[test]
fn place_self_accepts_physical_inline_keywords() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 200pt }
         #g > div { height: 10pt; width: 50pt }
         #a { place-self: center left }",
        &format!("<div id=g>{}</div>", items("a")),
    );
    assert_no_warnings(&out);
    assert_x(&out, "a", RIGHT - 200.0, 50.0);
}

#[test]
fn stretched_items_and_margins_are_mirrored() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 120pt 120pt }
         #g > div { height: 10pt }
         #a { margin-inline-start: 10pt }
         #b { margin-left: auto; width: 40pt }",
        &format!("<div id=g>{}</div>", items("ab")),
    );
    assert_no_warnings(&out);
    // The inline-start margin is on the right under rtl.
    assert_x(&out, "a", RIGHT - 120.0, 110.0);
    // An automatic left margin pushes the item to the area's right edge.
    assert_x(&out, "b", RIGHT - 120.0 - 40.0, 40.0);
}

#[test]
fn rows_split_across_pages_keep_their_mirrored_columns() {
    let out = render(
        "#g { display: grid; direction: rtl; grid-template-columns: 100pt 100pt;
              grid-auto-rows: 400pt }",
        &format!("<div id=g>{}</div>", items("abcd")),
    );
    assert_no_warnings(&out);
    assert_eq!(page_of(&out, "a"), 0);
    assert_eq!(page_of(&out, "c"), 1);
    assert_x(&out, "a", RIGHT - 100.0, 100.0);
    assert_x(&out, "b", RIGHT - 200.0, 100.0);
    assert_x(&out, "c", RIGHT - 100.0, 100.0);
    assert_x(&out, "d", RIGHT - 200.0, 100.0);
}
