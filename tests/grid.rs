//! CSS Grid layout: track sizing, placement, alignment and pagination.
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

/// Index of the page showing element `id`.
fn page_of(output: &Output, id: &str) -> usize {
    pages(output)
        .iter()
        .position(|page| page.element(id).is_some())
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
}

#[track_caller]
fn assert_box(actual: &BoxTrace, x: f32, y: f32, width: f32, height: f32) {
    let id = &actual.id;
    assert_close(actual.x, x, &format!("#{id} x"));
    assert_close(actual.y, y, &format!("#{id} y"));
    assert_close(actual.width, width, &format!("#{id} width"));
    assert_close(actual.height, height, &format!("#{id} height"));
}

#[track_caller]
fn assert_no_warnings(output: &Output) {
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
}

/// `count` empty items with ids `a`, `b`, `c`...
fn items(count: usize) -> String {
    (0..count)
        .map(|i| format!("<div id={}></div>", (b'a' + i as u8) as char))
        .collect()
}

// ---- track sizing ----

#[test]
fn fixed_and_flexible_columns_with_gaps() {
    let out = render(
        "#g { display: grid; grid-template-columns: 100pt 1fr 2fr; gap: 10pt 20pt }
         #g > div { height: 30pt }",
        &format!("<div id=g>{}</div>", items(4)),
    );
    assert_no_warnings(&out);
    let fr = (CONTENT_WIDTH - 100.0 - 2.0 * 20.0) / 3.0;
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 100.0, 30.0);
    assert_box(&element(&out, "b"), MARGIN + 120.0, MARGIN, fr, 30.0);
    assert_box(
        &element(&out, "c"),
        MARGIN + 140.0 + fr,
        MARGIN,
        2.0 * fr,
        30.0,
    );
    // The fourth item wraps to an implicit row, one row gap below.
    assert_box(&element(&out, "d"), MARGIN, MARGIN + 40.0, 100.0, 30.0);
    assert_box(&element(&out, "g"), MARGIN, MARGIN, CONTENT_WIDTH, 70.0);
}

#[test]
fn repeat_makes_equal_columns() {
    let out = render(
        "#g { display: grid; grid-template-columns: repeat(3, 1fr); width: 300pt }
         #g > div { height: 20pt }",
        &format!("<div id=g>{}</div>", items(4)),
    );
    for (index, id) in ["a", "b", "c"].iter().enumerate() {
        assert_box(
            &element(&out, id),
            MARGIN + 100.0 * index as f32,
            MARGIN,
            100.0,
            20.0,
        );
    }
    assert_box(&element(&out, "d"), MARGIN, MARGIN + 20.0, 100.0, 20.0);
}

#[test]
fn minmax_holds_a_flexible_track_at_its_minimum() {
    // 300pt shared 1:3 would give the first track 75pt, below its minimum.
    let out = render(
        "#g { display: grid; grid-template-columns: minmax(100pt, 1fr) 3fr; width: 300pt }
         #g > div { height: 20pt }",
        &format!("<div id=g>{}</div>", items(2)),
    );
    assert_close(element(&out, "a").width, 100.0, "clamped track");
    assert_close(element(&out, "b").width, 200.0, "the rest");
}

#[test]
fn intrinsic_tracks_are_sized_by_their_content() {
    // Each item holds two 40pt boxes that may wrap between them.
    let cell = "<i></i> <i></i>";
    let out = render(
        "#g { display: grid; grid-template-columns: min-content max-content auto fit-content(60pt);
              justify-content: start }
         i { display: inline-block; width: 40pt; height: 10pt }",
        &format!(
            "<div id=g><div id=a>{cell}</div><div id=b>{cell}</div><div id=c>{cell}</div><div id=d>{cell}</div></div>"
        ),
    );
    assert_no_warnings(&out);
    let (a, b, c, d) = (
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
        element(&out, "d"),
    );
    assert_close(a.width, 40.0, "min-content: one box per line");
    assert_close(a.height, 40.0, "two lines of 20pt");
    assert!(
        b.width > 80.0 && b.width < 90.0,
        "max-content: both boxes and a space, got {}",
        b.width
    );
    assert_close(
        c.width,
        b.width,
        "auto grows to max-content when there is room",
    );
    assert_close(d.width, 60.0, "fit-content clamps at its argument");
    assert_close(b.x, a.x + 40.0, "tracks are packed at the start");
}

#[test]
fn auto_tracks_stretch_unless_content_is_packed() {
    let css = "#g { display: grid; grid-template-columns: auto auto; width: 300pt }
               #a, #b { height: 20pt } #a > div { width: 50pt } #b > div { width: 150pt }";
    let body = "<div id=g><div id=a><div></div></div><div id=b><div></div></div></div>";
    // `justify-content: normal` shares the 100pt left over.
    let out = render(css, body);
    assert_close(element(&out, "a").width, 100.0, "stretched a");
    assert_close(element(&out, "b").width, 200.0, "stretched b");
    let out = render(&format!("{css} #g {{ justify-content: end }}"), body);
    assert_box(&element(&out, "a"), MARGIN + 100.0, MARGIN, 50.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN + 150.0, MARGIN, 150.0, 20.0);
}

#[test]
fn auto_fill_keeps_empty_tracks_and_auto_fit_collapses_them() {
    // Three 100pt tracks fit in 350pt with 10pt gaps; two items fill two.
    let css = "#g { display: grid; gap: 10pt; width: 350pt }
               #g > div { height: 20pt }";
    let body = format!("<div id=g>{}</div>", items(2));
    let fill = render(
        &format!("{css} #g {{ grid-template-columns: repeat(auto-fill, minmax(100pt, 1fr)) }}"),
        &body,
    );
    assert_close(element(&fill, "a").width, 110.0, "auto-fill: three tracks");
    assert_close(
        element(&fill, "b").x,
        MARGIN + 120.0,
        "auto-fill: second track",
    );
    let fit = render(
        &format!("{css} #g {{ grid-template-columns: repeat(auto-fit, minmax(100pt, 1fr)) }}"),
        &body,
    );
    assert_close(element(&fit, "a").width, 170.0, "auto-fit: two tracks");
    assert_close(
        element(&fit, "b").x,
        MARGIN + 180.0,
        "auto-fit: second track",
    );
}

#[test]
fn flexible_tracks_respect_content_unless_the_minimum_is_zero() {
    let css = "#g { display: grid; width: 200pt } #g > div { height: 20pt }
               #wide { width: 150pt; height: 10pt }";
    let body = "<div id=g><div id=a><div id=wide></div></div><div id=b></div></div>";
    let out = render(
        &format!("{css} #g {{ grid-template-columns: 1fr 1fr }}"),
        body,
    );
    assert_close(element(&out, "a").width, 150.0, "1fr keeps its content");
    assert_close(
        element(&out, "b").width,
        50.0,
        "the other track gets the rest",
    );
    let out = render(
        &format!("{css} #g {{ grid-template-columns: minmax(0, 1fr) minmax(0, 1fr) }}"),
        body,
    );
    assert_close(element(&out, "a").width, 100.0, "minmax(0, 1fr) is strict");
    assert_close(element(&out, "b").width, 100.0, "equal halves");
    // So is an item that gives up its automatic minimum size.
    let out = render(
        &format!("{css} #g {{ grid-template-columns: 1fr 1fr }} #a {{ min-width: 0 }}"),
        body,
    );
    assert_close(element(&out, "a").width, 100.0, "min-width: 0");
}

#[test]
fn percentage_tracks_resolve_against_the_container() {
    let out = render(
        "#g { display: grid; grid-template-columns: 25% 15% auto; width: 400pt;
              grid-template-rows: 50% auto; height: 120pt }",
        &format!("<div id=g>{}</div>", items(4)),
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 100.0, 60.0);
    assert_box(&element(&out, "b"), MARGIN + 100.0, MARGIN, 60.0, 60.0);
    assert_box(&element(&out, "c"), MARGIN + 160.0, MARGIN, 240.0, 60.0);
    // The `auto` row takes what the definite height leaves.
    assert_box(&element(&out, "d"), MARGIN, MARGIN + 60.0, 100.0, 60.0);
}

#[test]
fn rows_share_a_definite_height() {
    let out = render(
        "#g { display: grid; grid-template-rows: 40pt 1fr 2fr; height: 250pt; row-gap: 15pt }",
        &format!("<div id=g>{}</div>", items(3)),
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, CONTENT_WIDTH, 40.0);
    assert_box(
        &element(&out, "b"),
        MARGIN,
        MARGIN + 55.0,
        CONTENT_WIDTH,
        60.0,
    );
    assert_box(
        &element(&out, "c"),
        MARGIN,
        MARGIN + 130.0,
        CONTENT_WIDTH,
        120.0,
    );
}

#[test]
fn a_spanning_item_grows_the_tracks_it_crosses() {
    let out = render(
        "#g { display: grid; grid-template-columns: auto auto; justify-content: start }
         #a { grid-column: 1 / 3 } #a > div { width: 200pt; height: 10pt }
         #b > div { width: 60pt; height: 10pt }",
        "<div id=g><div id=a><div></div></div><div id=b><div></div></div><div id=c></div></div>",
    );
    // 200pt over a 60pt track and an empty one: the extra 140pt is shared.
    assert_close(element(&out, "a").width, 200.0, "spanning item");
    assert_close(element(&out, "b").width, 130.0, "first track");
    assert_close(element(&out, "c").width, 70.0, "second track");
}

// ---- placement ----

#[test]
fn items_are_placed_by_line_numbers_and_spans() {
    let out = render(
        "#g { display: grid; grid-template-columns: repeat(4, 50pt); grid-auto-rows: 20pt }
         #a { grid-column: 2 / 4; grid-row: 1 }
         #b { grid-column: 1 / span 2; grid-row: 2 / span 2 }
         #c { grid-column-start: 4; grid-row-start: 3 }",
        &format!("<div id=g>{}</div>", items(3)),
    );
    assert_no_warnings(&out);
    assert_box(&element(&out, "a"), MARGIN + 50.0, MARGIN, 100.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN, MARGIN + 20.0, 100.0, 40.0);
    assert_box(
        &element(&out, "c"),
        MARGIN + 150.0,
        MARGIN + 40.0,
        50.0,
        20.0,
    );
}

#[test]
fn negative_lines_count_from_the_end() {
    let out = render(
        "#g { display: grid; grid-template-columns: repeat(3, 60pt); grid-auto-rows: 20pt }
         #a { grid-column: 1 / -1 } #b { grid-column: -2 } #c { grid-column: -3 / span 2 }",
        &format!("<div id=g>{}</div>", items(3)),
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 180.0, 20.0);
    assert_box(
        &element(&out, "b"),
        MARGIN + 120.0,
        MARGIN + 20.0,
        60.0,
        20.0,
    );
    assert_box(
        &element(&out, "c"),
        MARGIN + 60.0,
        MARGIN + 40.0,
        120.0,
        20.0,
    );
}

#[test]
fn named_areas_place_items() {
    let out = render(
        "#g { display: grid; width: 400pt; column-gap: 10pt;
              grid-template-columns: 100pt 1fr; grid-template-rows: 30pt 50pt 20pt;
              grid-template-areas: 'head head' 'side main' 'foot foot' }
         #main { grid-area: main } #head { grid-area: head }
         #side { grid-area: side } #foot { grid-area: foot }",
        "<div id=g><div id=main></div><div id=head></div><div id=foot></div><div id=side></div></div>",
    );
    assert_no_warnings(&out);
    assert_box(&element(&out, "head"), MARGIN, MARGIN, 400.0, 30.0);
    assert_box(&element(&out, "side"), MARGIN, MARGIN + 30.0, 100.0, 50.0);
    assert_box(
        &element(&out, "main"),
        MARGIN + 110.0,
        MARGIN + 30.0,
        290.0,
        50.0,
    );
    assert_box(&element(&out, "foot"), MARGIN, MARGIN + 80.0, 400.0, 20.0);
}

#[test]
fn the_grid_template_shorthand_and_named_lines() {
    let out = render(
        "#g { display: grid; width: 300pt;
              grid-template: [top] 'a b' 30pt [middle] 'c c' 40pt [bottom] / [left] 100pt [split] 1fr [right] }
         #x { grid-area: c } #y { grid-column: split / right; grid-row: top / middle }
         #z { grid-column: left; grid-row: top }",
        "<div id=g><div id=x></div><div id=y></div><div id=z></div></div>",
    );
    assert_no_warnings(&out);
    assert_box(&element(&out, "x"), MARGIN, MARGIN + 30.0, 300.0, 40.0);
    assert_box(&element(&out, "y"), MARGIN + 100.0, MARGIN, 200.0, 30.0);
    assert_box(&element(&out, "z"), MARGIN, MARGIN, 100.0, 30.0);
}

#[test]
fn sparse_packing_leaves_holes_that_dense_packing_fills() {
    let css = "#g { display: grid; grid-template-columns: repeat(3, 50pt); grid-auto-rows: 20pt }
               #b { grid-column: span 3 }";
    let body = format!("<div id=g>{}</div>", items(3));
    let sparse = render(css, &body);
    assert_box(&element(&sparse, "b"), MARGIN, MARGIN + 20.0, 150.0, 20.0);
    assert_box(&element(&sparse, "c"), MARGIN, MARGIN + 40.0, 50.0, 20.0);
    let dense = render(&format!("{css} #g {{ grid-auto-flow: dense }}"), &body);
    assert_box(&element(&dense, "b"), MARGIN, MARGIN + 20.0, 150.0, 20.0);
    assert_box(&element(&dense, "c"), MARGIN + 50.0, MARGIN, 50.0, 20.0);
}

#[test]
fn column_flow_fills_columns_first() {
    let out = render(
        "#g { display: grid; grid-auto-flow: column; grid-template-rows: 20pt 30pt;
              grid-auto-columns: 60pt 90pt; justify-content: start }",
        &format!("<div id=g>{}</div>", items(5)),
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 60.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN, MARGIN + 20.0, 60.0, 30.0);
    assert_box(&element(&out, "c"), MARGIN + 60.0, MARGIN, 90.0, 20.0);
    assert_box(
        &element(&out, "d"),
        MARGIN + 60.0,
        MARGIN + 20.0,
        90.0,
        30.0,
    );
    // The pattern of implicit column sizes repeats.
    assert_box(&element(&out, "e"), MARGIN + 150.0, MARGIN, 60.0, 20.0);
}

#[test]
fn implicit_rows_cycle_through_grid_auto_rows() {
    let out = render(
        "#g { display: grid; grid-template-columns: 1fr; grid-template-rows: 10pt;
              grid-auto-rows: 25pt 40pt }",
        &format!("<div id=g>{}</div>", items(4)),
    );
    let heights = [10.0, 25.0, 40.0, 25.0];
    let mut y = MARGIN;
    for (id, height) in ["a", "b", "c", "d"].iter().zip(heights) {
        assert_box(&element(&out, id), MARGIN, y, CONTENT_WIDTH, height);
        y += height;
    }
    assert_close(element(&out, "g").height, 100.0, "grid height");
}

#[test]
fn lines_before_the_explicit_grid_create_implicit_tracks() {
    // Ending at line 1 puts the item in an implicit column before the grid.
    let out = render(
        "#g { display: grid; grid-template-columns: 100pt; grid-auto-columns: 40pt;
              grid-auto-rows: 20pt; justify-content: start }
         #a { grid-column-end: 1; grid-row: 1 } #b { grid-column: 1; grid-row: 1 }",
        &format!("<div id=g>{}</div>", items(2)),
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 40.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN + 40.0, MARGIN, 100.0, 20.0);
}

// ---- alignment ----

#[test]
fn items_stretch_by_default_and_align_on_request() {
    let out = render(
        "#g { display: grid; grid-template-columns: repeat(4, 100pt); grid-template-rows: 80pt }
         #b, #c, #d { width: 40pt; height: 20pt }
         #b { justify-self: center; align-self: center }
         #c { justify-self: end; align-self: end }
         #d { place-self: start end }",
        &format!("<div id=g>{}</div>", items(4)),
    );
    assert_no_warnings(&out);
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 100.0, 80.0);
    assert_box(
        &element(&out, "b"),
        MARGIN + 130.0,
        MARGIN + 30.0,
        40.0,
        20.0,
    );
    assert_box(
        &element(&out, "c"),
        MARGIN + 260.0,
        MARGIN + 60.0,
        40.0,
        20.0,
    );
    assert_box(&element(&out, "d"), MARGIN + 360.0, MARGIN, 40.0, 20.0);
}

#[test]
fn container_alignment_applies_to_all_items() {
    let out = render(
        "#g { display: grid; grid-template-columns: 100pt 100pt; grid-template-rows: 60pt;
              place-items: end center }
         #a { width: 30pt; height: 10pt }
         #b { margin: auto; width: 30pt; height: 10pt }",
        &format!("<div id=g>{}</div>", items(2)),
    );
    assert_box(
        &element(&out, "a"),
        MARGIN + 35.0,
        MARGIN + 50.0,
        30.0,
        10.0,
    );
    // Automatic margins win over the alignment properties.
    assert_box(
        &element(&out, "b"),
        MARGIN + 135.0,
        MARGIN + 25.0,
        30.0,
        10.0,
    );
}

#[test]
fn content_distribution_spreads_the_columns() {
    let css = "#g { display: grid; grid-template-columns: 50pt 50pt 50pt; width: 300pt;
                    grid-auto-rows: 20pt }";
    let body = format!("<div id=g>{}</div>", items(3));
    let xs = |out: &Output| ["a", "b", "c"].map(|id| element(out, id).x - MARGIN);
    let out = render(&format!("{css} #g {{ justify-content: center }}"), &body);
    assert_eq!(xs(&out).map(f32::round), [75.0, 125.0, 175.0]);
    let out = render(
        &format!("{css} #g {{ justify-content: space-between }}"),
        &body,
    );
    assert_eq!(xs(&out).map(f32::round), [0.0, 125.0, 250.0]);
    let out = render(
        &format!("{css} #g {{ justify-content: space-evenly }}"),
        &body,
    );
    assert_eq!(xs(&out).map(f32::round), [38.0, 125.0, 213.0]);
}

#[test]
fn margins_padding_and_percentages_resolve_against_the_grid_area() {
    let out = render(
        "#g { display: grid; grid-template-columns: 200pt 100pt; grid-template-rows: 100pt }
         #a { margin: 10pt 20pt; padding: 5pt; border: 1pt solid }
         #b { width: 50%; height: 50%; margin-left: 10% }",
        &format!("<div id=g>{}</div>", items(2)),
    );
    // Stretched into the area, margins excluded.
    assert_box(
        &element(&out, "a"),
        MARGIN + 20.0,
        MARGIN + 10.0,
        160.0,
        80.0,
    );
    assert_box(&element(&out, "b"), MARGIN + 210.0, MARGIN, 50.0, 50.0);
}

#[test]
fn text_items_wrap_in_their_column_and_size_the_row() {
    let out = render(
        "#g { display: grid; grid-template-columns: 60pt 1fr; gap: 0 10pt }",
        "<div id=g><div id=a>one two three four five six</div><div id=b>short</div>\
         <div id=c>next</div></div>",
    );
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert!(a.height >= 40.0, "the text wraps in 60pt, got {}", a.height);
    assert_close(b.height, a.height, "items of a row stretch to its height");
    assert_close(c.y, a.y + a.height, "the next row starts below");
    let first = pages(&out)[0].find("short").expect("text of #b");
    assert_close(first.x, MARGIN + 70.0, "text starts in the second column");
}

// ---- nesting and intrinsic sizes ----

#[test]
fn grids_nest() {
    let out = render(
        "#g { display: grid; grid-template-columns: 100pt 300pt }
         #inner { display: grid; grid-template-columns: 1fr 2fr; gap: 30pt }
         #x, #y { height: 20pt }",
        "<div id=g><div id=a></div><div id=inner><div id=x></div><div id=y></div></div></div>",
    );
    assert_box(&element(&out, "inner"), MARGIN + 100.0, MARGIN, 300.0, 20.0);
    assert_box(&element(&out, "x"), MARGIN + 100.0, MARGIN, 90.0, 20.0);
    assert_box(&element(&out, "y"), MARGIN + 220.0, MARGIN, 180.0, 20.0);
    assert_close(element(&out, "a").height, 20.0, "siblings stretch");
}

#[test]
fn a_grid_sizes_the_flex_item_that_contains_it() {
    let out = render(
        "#f { display: flex } #g { display: grid; grid-template-columns: 40pt auto; column-gap: 5pt }
         #b > div { width: 60pt; height: 10pt } #rest { flex: 1; height: 10pt }",
        "<div id=f><div id=g><div id=a></div><div id=b><div></div></div></div><div id=rest></div></div>",
    );
    // Max-content width: 40 + 5 + 60.
    assert_close(element(&out, "g").width, 105.0, "grid width");
    assert_close(
        element(&out, "rest").x,
        MARGIN + 105.0,
        "the next flex item",
    );
    assert_close(
        element(&out, "rest").width,
        CONTENT_WIDTH - 105.0,
        "it takes the rest",
    );
}

#[test]
fn inline_grids_shrink_to_fit_and_sit_on_a_line() {
    let out = render(
        "#g { display: inline-grid; grid-template-columns: 30pt 50pt; grid-auto-rows: 20pt }",
        // `<span>` items: a `<div>` would close the paragraph.
        "<p>before <span id=g><span id=a></span><span id=b></span></span> after</p>",
    );
    assert_no_warnings(&out);
    let g = element(&out, "g");
    assert_close(g.width, 80.0, "shrink-to-fit width");
    let before = pages(&out)[0].find("before").expect("text before");
    assert!(
        g.x > before.x + before.width - 0.05,
        "the grid follows the text"
    );
    assert_close(element(&out, "b").x, g.x + 30.0, "second column");
    let after = pages(&out)[0].find("after").expect("text after");
    assert!(
        after.x > g.x + 80.0 - 0.05,
        "the text continues after the grid"
    );
    assert_close(after.baseline, before.baseline, "on the same line");
}

#[test]
fn positioned_children_use_the_grid_container() {
    let out = render(
        "#g { display: grid; grid-template-columns: 100pt 100pt; grid-auto-rows: 40pt;
              position: relative; width: 200pt; padding: 10pt }
         #abs { position: absolute; right: 0; bottom: 0; width: 20pt; height: 20pt }",
        "<div id=g><div id=a></div><div id=abs></div><div id=b></div></div>",
    );
    assert_no_warnings(&out);
    // The positioned box takes no cell: #b sits next to #a.
    assert_box(
        &element(&out, "b"),
        MARGIN + 110.0,
        MARGIN + 10.0,
        100.0,
        40.0,
    );
    assert_box(
        &element(&out, "abs"),
        MARGIN + 200.0,
        MARGIN + 40.0,
        20.0,
        20.0,
    );
}

// ---- pagination ----

#[test]
fn a_tall_grid_breaks_between_rows() {
    // Two columns of 100pt cells: seven rows fit on a page.
    let per_page = (CONTENT_HEIGHT / 100.0).floor() as usize;
    assert_eq!(per_page, 7);
    let cells: String = (0..30)
        .map(|i| format!("<div id=i{i}>cell {i}</div>"))
        .collect();
    let out = render(
        "#g { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 100pt }",
        &format!("<div id=g>{cells}</div>"),
    );
    assert_no_warnings(&out);
    assert_eq!(out.page_count, 3);
    // Row 8 (items 14 and 15) opens the second page, side by side.
    for (id, page) in [("i13", 0), ("i14", 1), ("i15", 1), ("i27", 1), ("i28", 2)] {
        assert_eq!(page_of(&out, id), page, "page of #{id}");
    }
    assert_close(element(&out, "i14").y, MARGIN, "row at the top of page 2");
    assert_close(element(&out, "i15").y, MARGIN, "its neighbour too");
    assert_close(
        element(&out, "i15").x,
        MARGIN + CONTENT_WIDTH / 2.0,
        "second column",
    );
    assert!(pages(&out)[2].find("cell 29").is_some());
}

#[test]
fn a_spanning_item_is_cut_at_the_row_boundary_it_crosses() {
    // Six rows of 100pt fit before the pair of rows #tall spans, and so
    // does the first of the pair: the page ends between the two rows,
    // through the item that spans them.
    let filler: String = (0..6).map(|i| format!("<div id=f{i}></div>")).collect();
    let out = render(
        "#g { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 100pt }
         .full { grid-column: 1 / -1 } #tall { grid-row: span 2 }",
        &format!(
            "<div id=g>{}<div id=tall></div><div id=x></div><div id=y></div></div>",
            filler.replace("<div", "<div class=full")
        ),
    );
    assert_eq!(out.page_count, 2);
    assert_eq!(page_of(&out, "x"), 0);
    assert_eq!(page_of(&out, "y"), 1);
    let slices: Vec<f32> = pages(&out)
        .iter()
        .map(|page| page.element("tall").map_or(0.0, |b| b.height))
        .collect();
    assert_close(slices[0], 100.0, "first half of #tall");
    assert_close(slices[1], 100.0, "second half of #tall");
    assert_close(element(&out, "y").y, MARGIN, "row at the top of page 2");
}

#[test]
fn rows_tied_by_an_unbreakable_spanning_item_stay_together() {
    // As above, but #tall may not be split: both rows move to the next page.
    let filler: String = (0..6).map(|i| format!("<div id=f{i}></div>")).collect();
    let out = render(
        "#g { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 100pt }
         .full { grid-column: 1 / -1 } #tall { grid-row: span 2; break-inside: avoid }",
        &format!(
            "<div id=g>{}<div id=tall></div><div id=x></div><div id=y></div></div>",
            filler.replace("<div", "<div class=full")
        ),
    );
    assert_eq!(out.page_count, 2);
    assert_eq!(page_of(&out, "f5"), 0);
    for id in ["tall", "x", "y"] {
        assert_eq!(page_of(&out, id), 1, "page of #{id}");
    }
    assert_box(
        &element(&out, "tall"),
        MARGIN,
        MARGIN,
        CONTENT_WIDTH / 2.0,
        200.0,
    );
    assert_close(
        element(&out, "y").y,
        MARGIN + 100.0,
        "second row of the band",
    );
}

#[test]
fn forced_and_avoided_breaks_apply_between_rows() {
    let out = render(
        "#g { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 50pt }
         #c { break-before: page }
         #solo { display: grid; grid-auto-rows: 50pt } #q { break-before: page }",
        "<div id=g><div id=a></div><div id=b></div><div id=c></div><div id=d></div></div>\
         <div id=solo><div id=p></div><div id=q></div></div>",
    );
    assert_eq!(out.page_count, 3);
    assert_eq!(page_of(&out, "b"), 0);
    // The whole row moves, not only the item asking for the break.
    assert_eq!(page_of(&out, "c"), 1);
    assert_eq!(page_of(&out, "d"), 1);
    assert_close(element(&out, "d").y, MARGIN, "row at the top of page 2");
    // A single-column grid breaks like a stack of blocks.
    assert_eq!(page_of(&out, "p"), 1);
    assert_eq!(page_of(&out, "q"), 2);

    let out = render(
        "#g { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 100pt;
              break-inside: avoid }
         #spacer { height: 600pt }",
        &format!("<div id=spacer></div><div id=g>{}</div>", items(4)),
    );
    assert_eq!(out.page_count, 2);
    assert_eq!(page_of(&out, "a"), 1, "the grid moves whole");
}

#[test]
fn a_single_column_grid_breaks_inside_its_items() {
    let lines: String = (1..=50).map(|i| format!("<p>line {i}</p>")).collect();
    let out = render(
        "#g { display: grid; row-gap: 10pt }",
        &format!("<div id=g><div id=a><p>intro</p></div><div id=b>{lines}</div></div>"),
    );
    assert_no_warnings(&out);
    assert_eq!(out.page_count, 2);
    // #b starts on the first page, below #a and the gap, and continues.
    assert_close(element(&out, "b").y, MARGIN + 30.0, "start of #b");
    assert!(pages(&out)[0].find("line 1").is_some());
    assert!(pages(&out)[1].find("line 50").is_some());
}

#[test]
fn a_grid_body_paginates() {
    let cells: String = (0..40)
        .map(|i| format!("<div id=i{i}>cell {i}</div>"))
        .collect();
    let out = render(
        "body { display: grid; grid-template-columns: 1fr 1fr; grid-auto-rows: 100pt }",
        &cells,
    );
    assert_no_warnings(&out);
    // Twenty rows, seven to a page.
    assert_eq!(out.page_count, 3);
    assert_eq!(page_of(&out, "i14"), 1);
    assert_eq!(page_of(&out, "i39"), 2);
}

// ---- what becomes a grid item ----

#[test]
fn text_runs_and_contents_children_become_items() {
    let out = render(
        "#g { display: grid; grid-template-columns: repeat(3, 100pt); grid-auto-rows: 20pt }
         .through { display: contents }",
        "<div id=g>loose text<div class=through><div id=a></div><div id=b></div></div></div>",
    );
    assert_no_warnings(&out);
    let text = pages(&out)[0].find("loose text").expect("anonymous item");
    assert_close(text.x, MARGIN, "the text run is the first item");
    assert_box(&element(&out, "a"), MARGIN + 100.0, MARGIN, 100.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN + 200.0, MARGIN, 100.0, 20.0);
}

#[test]
fn running_elements_leave_no_item_behind() {
    let out = render(
        "#h { position: running(header) }
         @page { @top-center { content: element(header) } }
         #g { display: grid; grid-template-columns: 100pt 100pt; grid-auto-rows: 20pt }",
        "<div id=g><div id=h>Running title</div><div id=a></div><div id=b></div></div>",
    );
    assert_no_warnings(&out);
    assert!(
        pages(&out)[0]
            .find("Running title")
            .is_some_and(|t| t.baseline < MARGIN),
        "the running element is in the top margin"
    );
    assert_box(&element(&out, "a"), MARGIN, MARGIN, 100.0, 20.0);
    assert_box(&element(&out, "b"), MARGIN + 100.0, MARGIN, 100.0, 20.0);
}

// ---- unsupported features degrade with a warning ----

#[test]
fn unsupported_grid_features_warn() {
    let out = render(
        "#g { display: grid; grid-template-columns: subgrid; align-items: baseline }",
        &format!("<div id=g>{}</div>", items(2)),
    );
    let warnings = out.warnings.join("\n");
    assert!(warnings.contains("subgrid"), "{warnings}");
    assert!(warnings.contains("baseline"), "{warnings}");
    // The declaration is dropped: one implicit column.
    assert_close(element(&out, "a").width, CONTENT_WIDTH, "fallback layout");
}

#[test]
fn align_content_distributes_rows_in_a_definite_height() {
    let output = render(
        "body { margin: 0 } \
         #g { display: grid; grid-template-rows: 20pt 20pt; height: 100pt; align-content: space-between } \
         #g > div { height: 20pt }",
        "<div id=g><div id=a>a</div><div id=b>b</div></div>",
    );
    let page = &pages(&output)[0];
    let (a, b) = (page.element("a").unwrap(), page.element("b").unwrap());
    assert!(
        (b.y - a.y - 80.0).abs() < 0.01,
        "a at {}, b at {}",
        a.y,
        b.y
    );
}
