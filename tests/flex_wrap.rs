//! Multi-line flexbox: `flex-wrap`, `align-content`, reversed directions
//! and `order`.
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

/// `count` items `<div id=iN>` (numbered from 1) inside `<div id=f>`.
fn items(count: usize) -> String {
    let inner: String = (1..=count)
        .map(|i| format!("<div id=i{i}></div>"))
        .collect();
    format!("<div id=f>{inner}</div>")
}

fn item(output: &Output, index: usize) -> BoxTrace {
    element(output, &format!("i{index}"))
}

// ---- wrapping rows ----

#[test]
fn items_wrap_onto_lines_separated_by_the_row_gap() {
    // Three 100pt items and two 10pt gaps need 320pt: only two fit in 250pt.
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 250pt; gap: 6pt 10pt } #f div { width: 100pt; height: 30pt }",
        &items(5),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    for (index, column, row) in [(1, 0, 0), (2, 1, 0), (3, 0, 1), (4, 1, 1), (5, 0, 2)] {
        let it = item(&out, index);
        assert_close(it.x, f.x + column as f32 * 110.0, "column position");
        assert_close(it.y, f.y + row as f32 * 36.0, "line position");
    }
    assert_close(f.height, 3.0 * 30.0 + 2.0 * 6.0, "three lines and two gaps");
}

#[test]
fn an_item_that_exactly_fits_stays_on_the_line() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 300pt } #f div { width: 100pt; height: 10pt }",
        &items(4),
    );
    let f = element(&out, "f");
    assert_close(item(&out, 3).y, f.y, "the third item fills the first line");
    assert_close(item(&out, 4).y, f.y + 10.0, "the fourth starts a line");
}

#[test]
fn free_space_is_shared_per_line() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 300pt } #f div { flex: 1 1 120pt; height: 10pt }",
        &items(3),
    );
    // Two 120pt bases fit in 300pt and grow to 150pt; the third is alone and takes it all.
    assert_close(item(&out, 1).width, 150.0, "first line shares 300pt in two");
    assert_close(item(&out, 2).width, 150.0, "first line shares 300pt in two");
    assert_close(
        item(&out, 3).width,
        300.0,
        "a lone item grows to the full line",
    );
}

#[test]
fn each_line_is_as_tall_as_its_tallest_item() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 200pt; align-items: flex-end } #f div { width: 100pt }
         #i1 { height: 40pt } #i2 { height: 10pt } #i3 { height: 20pt } #i4 { height: 60pt }",
        &items(4),
    );
    let f = element(&out, "f");
    assert_close(f.height, 100.0, "a 40pt line then a 60pt line");
    assert_close(
        item(&out, 2).y,
        f.y + 30.0,
        "aligned to the end of its 40pt line",
    );
    assert_close(
        item(&out, 3).y,
        f.y + 40.0 + 40.0,
        "aligned to the end of its 60pt line",
    );
}

#[test]
fn items_stretch_to_their_own_line() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 200pt } #f div { width: 100pt }
         #i1 { height: 40pt } #i3 { height: 70pt }",
        &items(4),
    );
    assert_close(item(&out, 2).height, 40.0, "stretched to the first line");
    assert_close(item(&out, 4).height, 70.0, "stretched to the second line");
}

#[test]
fn wrap_reverse_stacks_lines_from_the_bottom() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap-reverse; width: 200pt } #f div { width: 100pt }
         #i1 { height: 40pt } #i2 { height: 10pt; align-self: flex-start } #i3 { height: 20pt }",
        &items(3),
    );
    let f = element(&out, "f");
    assert_close(f.height, 60.0, "a 40pt line and a 20pt line");
    assert_close(item(&out, 3).y, f.y, "the second line comes first");
    assert_close(
        item(&out, 1).y,
        f.y + 20.0,
        "the first line is at the bottom",
    );
    assert_close(item(&out, 1).x, f.x, "the main axis is not reversed");
    // The cross-start edge of a line is its bottom.
    let second = item(&out, 2);
    assert_close(
        second.y + second.height,
        f.y + 60.0,
        "flex-start is the bottom",
    );
}

// ---- align-content ----

/// Positions of two 20pt lines in a 100pt-tall container.
fn line_tops(align_content: &str) -> (f32, f32, f32) {
    let out = render(
        &format!(
            "#f {{ display: flex; flex-wrap: wrap; width: 100pt; height: 100pt; align-content: {align_content} }}
             #f div {{ width: 100pt }} #i1 {{ height: 20pt }} #i2 {{ min-height: 20pt }}"
        ),
        &items(2),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    assert_close(f.height, 100.0, "the container keeps its height");
    (
        item(&out, 1).y - f.y,
        item(&out, 2).y - f.y,
        item(&out, 2).height,
    )
}

#[test]
fn align_content_packs_lines() {
    for (value, first, second) in [
        ("flex-start", 0.0, 20.0),
        ("flex-end", 60.0, 80.0),
        ("center", 30.0, 50.0),
        ("space-between", 0.0, 80.0),
        ("space-around", 15.0, 65.0),
        ("space-evenly", 20.0, 60.0),
    ] {
        let (a, b, height) = line_tops(value);
        assert_close(a, first, value);
        assert_close(b, second, value);
        assert_close(height, 20.0, "packed lines keep their size");
    }
}

#[test]
fn align_content_stretch_grows_lines_equally() {
    for value in ["stretch", "normal"] {
        let (a, b, height) = line_tops(value);
        assert_close(a, 0.0, value);
        // 60pt of free space: each line becomes 50pt tall.
        assert_close(b, 50.0, value);
        assert_close(
            height,
            50.0,
            "the auto-height item fills its stretched line",
        );
    }
}

#[test]
fn a_single_line_of_a_wrapping_container_obeys_align_content() {
    // Unlike a nowrap container, whose only line takes the full cross size.
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 300pt; height: 100pt; align-content: center }
         #f div { width: 100pt; height: 20pt }",
        &items(2),
    );
    assert_close(
        item(&out, 1).y,
        element(&out, "f").y + 40.0,
        "centered line",
    );
}

// ---- wrapping columns ----

#[test]
fn a_column_container_wraps_against_a_definite_height() {
    let out = render(
        "#f { display: flex; flex-flow: column wrap; height: 100pt; width: 300pt; gap: 10pt 20pt; align-content: flex-start }
         #f div { width: 80pt; height: 40pt }",
        &items(5),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    // 40 + 10 + 40 = 90pt fits; a third item would need 140pt.
    for (index, column, row) in [(1, 0, 0), (2, 0, 1), (3, 1, 0), (4, 1, 1), (5, 2, 0)] {
        let it = item(&out, index);
        assert_close(it.x, f.x + column as f32 * 100.0, "line position");
        assert_close(it.y, f.y + row as f32 * 50.0, "position in the line");
    }
}

#[test]
fn column_lines_stretch_across_the_container_by_default() {
    let out = render(
        "#f { display: flex; flex-flow: column wrap; height: 50pt; width: 300pt } #f div { height: 40pt }",
        &items(3),
    );
    let f = element(&out, "f");
    // Empty items have no width: three lines share the 300pt equally.
    for index in 1..=3 {
        let it = item(&out, index);
        assert_close(it.x, f.x + (index - 1) as f32 * 100.0, "line position");
        assert_close(it.width, 100.0, "stretched to the line");
    }
}

#[test]
fn a_column_container_without_a_height_never_wraps() {
    let out = render(
        "#f { display: flex; flex-flow: column wrap; width: 300pt } #f div { height: 40pt }",
        &items(3),
    );
    let f = element(&out, "f");
    assert_close(f.height, 120.0, "one column");
    assert_close(item(&out, 3).y, f.y + 80.0, "stacked");
    assert_close(item(&out, 3).width, 300.0, "stretched to the only line");
}

// ---- reversed directions and order ----

#[test]
fn row_reverse_runs_from_the_right_edge() {
    let out = render(
        "#f { display: flex; flex-direction: row-reverse; width: 300pt; gap: 10pt } #f div { width: 50pt; height: 10pt }
         #i1 { margin-left: 5pt }",
        &items(3),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    assert_close(item(&out, 1).x, f.x + 250.0, "first item at the right edge");
    // Margins stay physical: the left margin of the first item is on its left.
    assert_close(
        item(&out, 2).x,
        f.x + 250.0 - 5.0 - 10.0 - 50.0,
        "second to its left",
    );
    assert_close(
        item(&out, 3).x,
        f.x + 250.0 - 5.0 - 10.0 - 50.0 - 10.0 - 50.0,
        "third",
    );

    // justify-content is mirrored too, and auto margins still absorb space.
    let out = render(
        "#f { display: flex; flex-direction: row-reverse; justify-content: flex-end; width: 300pt } #f div { width: 50pt; height: 10pt }",
        &items(2),
    );
    let f = element(&out, "f");
    assert_close(item(&out, 2).x, f.x, "main-end is the left edge");
    assert_close(item(&out, 1).x, f.x + 50.0, "packed towards the left");
    let out = render(
        "#f { display: flex; flex-direction: row-reverse; width: 300pt } #f div { width: 50pt; height: 10pt } #i2 { margin-right: auto }",
        &items(2),
    );
    let f = element(&out, "f");
    assert_close(item(&out, 1).x, f.x + 250.0, "first item at the right edge");
    assert_close(item(&out, 2).x, f.x, "pushed left by its auto margin");
}

#[test]
fn column_reverse_runs_from_the_bottom_edge() {
    let out = render(
        "#f { display: flex; flex-direction: column-reverse; height: 200pt; width: 100pt } #f div { height: 30pt }",
        &items(2),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    assert_close(item(&out, 1).y, f.y + 170.0, "first item at the bottom");
    assert_close(item(&out, 2).y, f.y + 140.0, "second above it");

    // Without a height the container shrinks to its items, still reversed.
    let out = render(
        "#f { display: flex; flex-direction: column-reverse; width: 100pt } #f div { height: 30pt }",
        &items(3),
    );
    let f = element(&out, "f");
    assert_close(f.height, 90.0, "three items");
    assert_close(item(&out, 1).y, f.y + 60.0, "first item last");
    assert_close(item(&out, 3).y, f.y, "last item first");
}

#[test]
fn row_reverse_wraps_each_line_from_the_right() {
    let out = render(
        "#f { display: flex; flex-flow: row-reverse wrap; width: 250pt } #f div { width: 100pt; height: 10pt }",
        &items(3),
    );
    let f = element(&out, "f");
    assert_close(item(&out, 1).x, f.x + 150.0, "first line, from the right");
    assert_close(item(&out, 2).x, f.x + 50.0, "first line, second item");
    assert_close(
        item(&out, 3).x,
        f.x + 150.0,
        "second line starts at the right again",
    );
    assert_close(item(&out, 3).y, f.y + 10.0, "second line below the first");
}

#[test]
fn order_rearranges_items_before_wrapping() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 200pt } #f div { width: 100pt; height: 10pt }
         #i1 { order: 2 } #i3 { order: -1 }",
        &items(4),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let f = element(&out, "f");
    // Visual order: i3 (-1), i2, i4 (0, document order), i1 (2).
    for (index, column, row) in [(3, 0, 0), (2, 1, 0), (4, 0, 1), (1, 1, 1)] {
        let it = item(&out, index);
        assert_close(it.x, f.x + column as f32 * 100.0, "column position");
        assert_close(it.y, f.y + row as f32 * 10.0, "line position");
    }
}

// ---- intrinsic sizes and pagination ----

#[test]
fn a_wrapping_container_can_shrink_to_its_widest_item() {
    // In a table cell squeezed by a wide sibling, a nowrap container keeps
    // its items side by side while a wrapping one stacks them.
    let table = |wrap: &str| {
        format!(
            "table {{ width: 200pt; border-spacing: 0 }} td {{ padding: 0 }}
             #f {{ display: flex; flex-wrap: {wrap} }} #f div {{ width: 60pt; height: 10pt; flex: none }}
             #wide {{ width: 150pt; height: 10pt }}"
        )
    };
    let body = format!(
        "<table><tr><td>{}</td><td><div id=wide></div></td></tr></table>",
        items(3)
    );
    let out = render(&table("wrap"), &body);
    let f = element(&out, "f");
    assert!(
        f.width < 180.0 - 0.05,
        "the cell shrinks below three items: {}",
        f.width
    );
    assert!(
        f.width >= 60.0 - 0.05,
        "but not below one item: {}",
        f.width
    );
    assert!(item(&out, 3).y > item(&out, 1).y, "items wrapped");

    let out = render(&table("nowrap"), &body);
    assert_close(
        element(&out, "f").width,
        180.0,
        "nowrap needs all three items",
    );
}

#[test]
fn a_wrapping_container_breaks_between_lines_across_pages() {
    // 12 lines of 100pt (two 250pt-wide cards per line): only whole lines
    // fit in the 729.6pt content area.
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 500pt } #f div { width: 250pt; height: 100pt }",
        &items(24),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    let per_page = (CONTENT_HEIGHT / 100.0).floor() as usize;
    // Both items of the last line that fits are on the first page.
    for index in [per_page * 2 - 1, per_page * 2] {
        let it = pages[0].element(&format!("i{index}")).expect("on page 1");
        assert!(
            it.y + it.height <= PAGE_HEIGHT - MARGIN + 0.05,
            "inside the page"
        );
    }
    // The next line starts the second page, whole.
    for index in [per_page * 2 + 1, per_page * 2 + 2] {
        let it = pages[1].element(&format!("i{index}")).expect("on page 2");
        assert_close(it.y, MARGIN, "at the top of the second page");
    }
    assert!(pages[0].element("i24").is_none() && pages[1].element("i24").is_some());
}

#[test]
fn break_inside_avoid_keeps_a_wrapping_container_whole() {
    let out = render(
        "#f { display: flex; flex-wrap: wrap; width: 500pt; break-inside: avoid } #f div { width: 250pt; height: 100pt }
         #before { height: 600pt }",
        &format!("<div id=before></div>{}", items(4)),
    );
    assert_eq!(out.page_count, 2);
    let f = pages(&out)[1].element("f").expect("moved to page 2");
    assert_close(f.y, MARGIN, "the container starts the second page");
    assert_close(f.height, 200.0, "in one piece");
}

#[test]
fn a_right_to_left_wrapped_column_container_keeps_its_columns_mirrored_on_every_page() {
    // The same two columns in a right-to-left container: the first column
    // is on the right, on the page it starts on and on the next.
    let out = render(
        "#f { display: flex; flex-flow: column wrap; height: 1000pt; width: 400pt;
              align-content: flex-start; direction: rtl }
         #f div { width: 150pt; height: 300pt }",
        &items(6),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    let right_edge = MARGIN + 400.0;
    for (index, page, column) in [
        (1, 0, 0),
        (2, 0, 0),
        (3, 1, 0),
        (4, 0, 1),
        (5, 0, 1),
        (6, 1, 1),
    ] {
        let id = format!("i{index}");
        let it = pages[page]
            .element(&id)
            .unwrap_or_else(|| panic!("#{id} on page {}", page + 1));
        assert_close(
            it.x + it.width,
            right_edge - column as f32 * 150.0,
            "its column, counted from the right",
        );
    }
}

#[test]
fn a_wrapped_column_container_breaks_its_columns_across_pages() {
    // Two columns of three 300pt items in a 1000pt container: each column
    // breaks before its third item, which no longer fits on the page.
    let out = render(
        "#f { display: flex; flex-flow: column wrap; height: 1000pt; width: 400pt; align-content: flex-start }
         #f div { width: 150pt; height: 300pt }",
        &items(6),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    for (index, page, column, top) in [
        (1, 0, 0, MARGIN),
        (2, 0, 0, MARGIN + 300.0),
        (3, 1, 0, MARGIN),
        (4, 0, 1, MARGIN),
        (5, 0, 1, MARGIN + 300.0),
        (6, 1, 1, MARGIN),
    ] {
        let id = format!("i{index}");
        let it = pages[page]
            .element(&id)
            .unwrap_or_else(|| panic!("#{id} on page {}", page + 1));
        assert_close(it.x, MARGIN + column as f32 * 150.0, "its column");
        assert_close(it.y, top, "its position on the page");
        let other = pages[1 - page].element(&id);
        assert!(other.is_none(), "#{id} is drawn on one page only");
    }
}

#[test]
fn a_wrapped_column_container_breaks_each_column_where_it_allows() {
    // Items with content: an empty box with a height is a strut, which
    // pagination never breaks before.
    let inner: String = (1..=6)
        .map(|i| format!("<div id=i{i}>Item {i}</div>"))
        .collect();
    let out = render(
        "#f { display: flex; flex-flow: column wrap; height: 1000pt; width: 400pt; align-content: flex-start }
         #f div { width: 150pt; height: 300pt } #i3 { break-before: avoid }",
        &format!("<div id=f>{inner}</div>"),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    // The first column cannot break before its third item: it breaks
    // before the second, while the other column breaks as it can.
    let pages = pages(&out);
    assert!(
        pages[1].element("i2").is_some(),
        "the avoided pair moves together"
    );
    assert!(pages[1].element("i3").is_some());
    assert!(
        pages[0].element("i5").is_some(),
        "the other column is unaffected"
    );
    assert!(pages[1].element("i6").is_some());
}
