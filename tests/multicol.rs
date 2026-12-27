//! Multi-column layout: used column count and width, balancing, column
//! breaks, spanners and rules.
//!
//! Geometry is read from the layout trace, in points from the page's
//! top-left corner. The base stylesheet gives 20mm page margins and a
//! 10pt/20pt text grid, so a one-line paragraph is 20pt tall.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output, TextTrace};

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

fn text(output: &Output, needle: &str) -> TextTrace {
    pages(output)
        .iter()
        .find_map(|page| page.find(needle))
        .unwrap_or_else(|| panic!("no text `{needle}` in the trace"))
        .clone()
}

/// One-line paragraphs `L1`..`L<count>`.
fn lines(count: usize) -> String {
    (1..=count).map(|i| format!("<p>L{i}.</p>")).collect()
}

/// Zero-based (column, row) of line `L<index>`, for columns `pitch` apart.
fn cell(output: &Output, index: usize, pitch: f32) -> (usize, usize) {
    let first = text(output, "L1.");
    let run = text(output, &format!("L{index}."));
    (
        ((run.x - first.x) / pitch).round() as usize,
        ((run.baseline - first.baseline) / 20.0).round() as usize,
    )
}

/// Line counts per column, for lines `L1`..`L<count>`.
fn distribution(output: &Output, count: usize, pitch: f32) -> Vec<usize> {
    let mut columns = Vec::new();
    for index in 1..=count {
        let (column, row) = cell(output, index, pitch);
        if columns.len() <= column {
            columns.resize(column + 1, 0);
        }
        assert_eq!(row, columns[column], "L{index} follows the previous line");
        columns[column] += 1;
    }
    columns
}

// ---- used columns ----

#[test]
fn content_is_balanced_over_two_columns() {
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!("<div id=m>{}</div><p>after</p>", lines(8)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 8, 220.0), [4, 4]);
    let m = element(&out, "m");
    assert_close(m.height, 80.0, "as tall as its columns");
    assert_close(
        text(&out, "L1.").x,
        MARGIN,
        "first column at the content edge",
    );
    assert_close(
        text(&out, "L5.").x,
        MARGIN + 220.0,
        "second column after the gap",
    );
    assert_close(
        text(&out, "L5.").baseline,
        text(&out, "L1.").baseline,
        "columns start at the same height",
    );
    assert_close(
        text(&out, "after").baseline,
        text(&out, "L1.").baseline + 80.0,
        "the flow continues below the columns",
    );
}

#[test]
fn three_columns_fill_in_order() {
    let out = render(
        "#m { column-count: 3; column-gap: 15pt; width: 330pt }",
        &format!("<div id=m>{}</div>", lines(7)),
    );
    // The smallest height holding seven lines in three columns is three lines.
    assert_eq!(distribution(&out, 7, 115.0), [3, 3, 1]);
    assert_close(element(&out, "m").height, 60.0, "three lines tall");
}

#[test]
fn column_width_sets_the_number_of_columns() {
    let css = |width: f32| {
        format!(
            "#m {{ column-width: 100pt; column-gap: 10pt; width: {width}pt }} #m div {{ height: 20pt }}"
        )
    };
    let body = "<div id=m><div id=a></div><div id=b></div><div id=c></div><div id=d></div><div id=e></div><div id=f></div></div>";
    // 320pt holds three 100pt columns and two gaps exactly.
    let out = render(&css(320.0), body);
    let (a, c, e) = (element(&out, "a"), element(&out, "c"), element(&out, "e"));
    assert_close(a.width, 100.0, "column width");
    assert_close(c.x, a.x + 110.0, "second column");
    assert_close(e.x, a.x + 220.0, "third column");
    // 300pt holds only two, which widen to share the space.
    let out = render(&css(300.0), body);
    let (a, d) = (element(&out, "a"), element(&out, "d"));
    assert_close(a.width, 145.0, "columns grow to fill the container");
    assert_close(d.x, a.x + 155.0, "second column");
    assert_close(d.y, a.y, "second column starts at the top");
    // `columns` sets both: the count is then a maximum.
    let out = render(
        "#m { columns: 100pt 2; column-gap: 10pt; width: 430pt } #m div { height: 20pt }",
        body,
    );
    assert_close(element(&out, "a").width, 210.0, "two columns at most");
}

#[test]
fn normal_gap_is_one_em() {
    let body = format!("<div id=m>{}</div>", lines(2));
    let out = render(
        "#m { columns: 2; width: 410pt; orphans: 1; widows: 1 }",
        &body,
    );
    assert_close(
        text(&out, "L2.").x,
        MARGIN + 210.0,
        "200pt columns and a 10pt (1em) gap",
    );
    let out = render("#m { columns: 2; width: 410pt; column-gap: 0 }", &body);
    assert_close(text(&out, "L2.").x, MARGIN + 205.0, "no gap");
    // In a flex container `normal` stays zero.
    let out = render(
        "#f { display: flex; width: 410pt } #f div { width: 100pt; height: 10pt }",
        "<div id=f><div id=a></div><div id=b></div></div>",
    );
    assert_close(element(&out, "b").x, MARGIN + 100.0, "flex items touch");
}

#[test]
fn column_rule_takes_no_space() {
    let body = format!("<div id=m>{}</div>", lines(6));
    let plain = render("#m { columns: 3; column-gap: 12pt; width: 324pt }", &body);
    let ruled = render(
        "#m { columns: 3; column-gap: 12pt; width: 324pt; column-rule: 2pt dotted red }",
        &body,
    );
    assert!(ruled.warnings.is_empty(), "{:?}", ruled.warnings);
    assert_eq!(distribution(&ruled, 6, 112.0), [2, 2, 2]);
    assert_eq!(
        pages(&plain)[0].texts,
        pages(&ruled)[0].texts,
        "the rule does not move the content"
    );
    assert_ne!(plain.pdf, ruled.pdf, "the rule is painted");
    // `column-rule-style: none` paints nothing.
    let none = render(
        "#m { columns: 3; column-gap: 12pt; width: 324pt; column-rule: 2pt none red }",
        &body,
    );
    assert_eq!(plain.pdf, none.pdf);
}

// ---- breaks ----

#[test]
fn a_spanner_separates_two_balanced_rows() {
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt } h2 { column-span: all; font: 10pt/30pt Test; margin: 0 }",
        "<div id=m><p>L1.</p><p>L2.</p><p>L3.</p><p>L4.</p><h2 id=h>Heading</h2><p>M1.</p><p>M2.</p><p>M3.</p><p>M4.</p></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 4, 220.0), [2, 2]);
    let (m, h) = (element(&out, "m"), element(&out, "h"));
    assert_close(h.x, m.x, "the spanner starts at the container edge");
    assert_close(h.width, 420.0, "and spans every column");
    assert_close(h.y, m.y + 40.0, "below the first row");
    assert_close(m.height, 40.0 + 30.0 + 40.0, "two rows around the spanner");
    let (first, third) = (text(&out, "M1."), text(&out, "M3."));
    assert_close(
        first.x,
        MARGIN,
        "the second row restarts in the first column",
    );
    assert_close(third.x, MARGIN + 220.0, "and is balanced on its own");
    assert_close(third.baseline, first.baseline, "second row columns align");
    assert_close(
        first.baseline,
        text(&out, "L1.").baseline + 40.0 + 30.0,
        "the second row is below the spanner",
    );
}

#[test]
fn break_inside_avoid_keeps_a_block_in_one_column() {
    let body = "<div id=m><p>L1.</p><p>L2.</p><div class=keep><p>L3.</p><p>L4.</p><p>L5.</p></div><p>L6.</p></div>";
    let out = render("#m { columns: 2; column-gap: 20pt; width: 420pt }", body);
    assert_eq!(
        distribution(&out, 6, 220.0),
        [3, 3],
        "split evenly by default"
    );
    for value in ["avoid", "avoid-column"] {
        let out = render(
            &format!(
                "#m {{ columns: 2; column-gap: 20pt; width: 420pt }} .keep {{ break-inside: {value} }}"
            ),
            body,
        );
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        assert_eq!(distribution(&out, 6, 220.0), [2, 4], "{value}");
    }
}

#[test]
fn break_before_column_starts_a_new_column() {
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt } .next { break-before: column }",
        "<div id=m><p>L1.</p><p class=next>L2.</p><p>L3.</p><p>L4.</p></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 4, 220.0), [1, 3]);
    assert_close(
        element(&out, "m").height,
        60.0,
        "as tall as the longest column",
    );

    // Outside a multi-column container a column break does nothing.
    let out = render(
        ".next { break-before: column }",
        "<p>L1.</p><p class=next>L2.</p>",
    );
    assert_eq!(out.page_count, 1);
    assert_eq!(cell(&out, 2, 220.0), (0, 1));
}

#[test]
fn orphans_and_widows_apply_to_columns() {
    // The container's own inline content: one five-line paragraph.
    let body = "<div id=m>L1.<br>L2.<br>L3.<br>L4.<br>L5.</div>";
    let out = render("#m { columns: 2; column-gap: 20pt; width: 420pt }", body);
    assert_eq!(distribution(&out, 5, 220.0), [3, 2]);
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt; widows: 3 }",
        body,
    );
    assert_eq!(
        distribution(&out, 5, 220.0),
        [2, 3],
        "three lines must follow the break"
    );
    // Four lines cannot leave two on each side of two breaks: they need
    // only two of the three columns.
    let out = render(
        "#m { columns: 3; column-gap: 20pt; width: 640pt }",
        "<div id=m>L1.<br>L2.<br>L3.<br>L4.</div>",
    );
    assert_eq!(distribution(&out, 4, 220.0), [2, 2]);
    // Three lines cannot be split at all: balancing leaves them together.
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt }",
        "<div id=m>L1.<br>L2.<br>L3.</div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 3, 220.0), [3]);
}

#[test]
fn balancing_keeps_the_smallest_height_the_rules_allow() {
    // The shape of the second article of the `newsletter` corpus document:
    // an 18-line paragraph, a 6pt gap, a 10-line paragraph, three columns.
    // 28 lines need columns at least 10 lines (200pt) tall. At that height
    // the second column holds the last 8 lines of the first paragraph and
    // has 40pt left: not enough for the gap and the two lines orphans ask
    // for, so the second paragraph starts the third column. WeasyPrint 69
    // grows its column height from the average in coarse steps and stops at
    // 206pt or more, where two lines of the second paragraph fit in the
    // second column ([10, 10, 8]). Balancing asks for columns as short as
    // the break rules allow, so 200pt it is.
    let first: Vec<String> = (1..=18).map(|i| format!("L{i}.")).collect();
    let second: Vec<String> = (19..=28).map(|i| format!("L{i}.")).collect();
    let out = render(
        "#m { columns: 3; column-gap: 20pt; width: 420pt } #m p + p { margin-top: 6pt }",
        &format!(
            "<div id=m><p>{}</p><p>{}</p></div>",
            first.join("<br>"),
            second.join("<br>")
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let pitch = (420.0 - 40.0) / 3.0 + 20.0;
    assert_eq!(distribution(&out, 28, pitch), [10, 8, 10]);
    assert_close(element(&out, "m").height, 200.0, "ten lines tall");
}

// ---- constrained heights ----

#[test]
fn column_fill_auto_fills_columns_in_turn() {
    let body = format!("<div id=m>{}</div><p>after</p>", lines(4));
    let css = |fill: &str| {
        format!(
            "#m {{ columns: 3; column-gap: 15pt; width: 330pt; height: 60pt; column-fill: {fill} }}"
        )
    };
    let out = render(&css("auto"), &body);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 4, 115.0), [3, 1]);
    let out = render(&css("balance"), &body);
    assert_eq!(distribution(&out, 4, 115.0), [2, 2]);
    assert_close(element(&out, "m").height, 60.0, "the height is kept");
    assert_close(
        text(&out, "after").baseline,
        text(&out, "L1.").baseline + 60.0,
        "the flow continues below the container",
    );
}

#[test]
fn content_beyond_the_height_overflows_in_extra_columns() {
    for css in [
        "#m { columns: 2; column-gap: 20pt; width: 420pt; height: 40pt; column-fill: auto }",
        "#m { columns: 2; column-gap: 20pt; width: 420pt; max-height: 40pt }",
    ] {
        let out = render(css, &format!("<div id=m>{}</div>", lines(6)));
        assert_eq!(distribution(&out, 6, 220.0), [2, 2, 2], "{css}");
        assert_close(element(&out, "m").height, 40.0, "the height is capped");
        assert!(
            out.warnings
                .iter()
                .any(|w| w.contains("1 column(s) overflow")),
            "{:?}",
            out.warnings
        );
    }
}

#[test]
fn a_box_cut_by_a_column_break_continues_in_the_next_column() {
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt } #card { border: 2pt solid black; padding: 4pt }",
        &format!("<div id=m><div id=card>{}</div></div>", lines(6)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 6, 220.0), [3, 3]);
    let parts: Vec<&BoxTrace> = pages(&out)[0]
        .boxes
        .iter()
        .filter(|b| b.id == "card")
        .collect();
    assert_eq!(parts.len(), 2, "one fragment per column");
    assert_close(parts[0].x, MARGIN, "first fragment in the first column");
    assert_close(parts[1].x, MARGIN + 220.0, "second fragment in the second");
    assert_close(parts[1].y, parts[0].y, "continuing from the top");
    assert_close(parts[0].width, 200.0, "a column wide");
    // Border and padding: 6pt above the first line, 6pt below the last.
    assert_close(parts[0].height, 6.0 + 60.0, "top edge and three lines");
    assert_close(
        parts[1].height,
        60.0 + 6.0,
        "three lines and the bottom edge",
    );
    assert_close(element(&out, "m").height, 66.0, "the tallest column");
}

// ---- in context ----

#[test]
fn intrinsic_width_counts_every_column() {
    let cells: String = (0..4)
        .map(|i| format!("<div id=c{i} style='width: 80pt; height: 20pt'></div>"))
        .collect();
    // A flex item sized by its content: two 80pt columns and the gap.
    let out = render(
        "#f { display: flex } #m { columns: 2; column-gap: 10pt; flex: none }",
        &format!("<div id=f><div id=m>{cells}</div></div>"),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_close(element(&out, "m").width, 170.0, "max-content width");
    assert_close(
        element(&out, "c2").x,
        element(&out, "c0").x + 90.0,
        "second column",
    );
    assert_close(
        element(&out, "c2").y,
        element(&out, "c0").y,
        "balanced two by two",
    );
    // The same in a table cell.
    let out = render(
        "table { border-spacing: 0 } td { padding: 0 } #m { columns: 2; column-gap: 10pt }",
        &format!("<table><tr><td><div id=m>{cells}</div></td></tr></table>"),
    );
    assert_close(
        element(&out, "m").width,
        170.0,
        "max-content width in a cell",
    );
    assert_close(
        element(&out, "c3").x,
        element(&out, "c0").x + 90.0,
        "second column",
    );
}

#[test]
fn anchors_in_later_columns_keep_their_position() {
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt } nav a::after { content: ' p.' target-counter(attr(href), page) }",
        "<nav><a href='#target'>jump</a></nav>\
         <div id=m><p>L1.</p><p>L2.</p><p>L3.</p><p id=target>L4. <a id=out href='https://example.org/'>site</a></p></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let (m, target, link) = (
        element(&out, "m"),
        element(&out, "target"),
        element(&out, "out"),
    );
    assert_close(target.x, m.x + 220.0, "the target is in the second column");
    assert_close(target.y, m.y + 20.0, "on its second line");
    assert!(
        link.x > target.x && link.x < target.x + 200.0,
        "the link too"
    );
    assert!(
        pages(&out)[0].text().contains("jump p.1"),
        "target-counter resolves"
    );
    let pdf = String::from_utf8_lossy(&out.pdf);
    assert!(pdf.contains("/Annots"), "links become annotations");
}

#[test]
fn a_multicol_container_moves_whole_to_the_next_page() {
    // 13.5pt are left below the block, less than one 20pt line: the columns
    // cannot start there and move whole to the next page.
    let out = render(
        "#before { height: 715pt } #m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!("<div id=before></div><div id=m>{}</div>", lines(6)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let m = pages(&out)[1].element("m").expect("on the second page");
    assert_close(m.y, MARGIN, "at the top of the second page");
    assert_close(m.height, 60.0, "balanced as usual");
    assert_eq!(pages(&out)[1].texts.len(), 6, "with all its lines");
}

/// The indices of the lines `L1`..`L<count>` found on page `index`
/// (zero-based).
fn lines_on(output: &Output, index: usize, count: usize) -> Vec<usize> {
    (1..=count)
        .filter(|i| pages(output)[index].find(&format!("L{i}.")).is_some())
        .collect()
}

#[test]
fn columns_that_fit_on_a_page_start_in_the_room_left_on_the_current_one() {
    // 128.5pt are left below the block: six lines per column. The columns
    // (thirty lines, fifteen per column balanced) fit on a page but not in
    // that room, so they start there and continue on the next page instead
    // of moving whole and leaving the room empty.
    let out = render(
        "#before { height: 600pt } #m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!("<div id=before></div><div id=m>{}</div>", lines(30)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    assert_eq!(
        out.layout_passes, 2,
        "one pass to learn where the page ends"
    );
    assert_eq!(
        lines_on(&out, 0, 30),
        (1..=12).collect::<Vec<_>>(),
        "six lines in each column of the first page"
    );
    assert_eq!(
        lines_on(&out, 1, 30),
        (13..=30).collect::<Vec<_>>(),
        "the rest balanced on the next"
    );
    assert_eq!(placed(&out, 1, 220.0), (0, 0, 0));
    assert_eq!(placed(&out, 7, 220.0), (0, 1, 0));
    assert_eq!(placed(&out, 13, 220.0), (1, 0, 0));
    assert_eq!(placed(&out, 22, 220.0), (1, 1, 0));
    assert!(
        pages(&out)[0]
            .texts
            .iter()
            .all(|t| t.baseline < PAGE_HEIGHT - MARGIN),
        "nothing crosses the bottom margin"
    );
}

#[test]
fn columns_that_must_not_break_still_move_whole() {
    let out = render(
        "#before { height: 600pt } #m { columns: 2; column-gap: 20pt; width: 420pt; break-inside: avoid }",
        &format!("<div id=before></div><div id=m>{}</div>", lines(30)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    assert_eq!(out.layout_passes, 1, "nothing to measure");
    assert!(lines_on(&out, 0, 30).is_empty());
    assert_close(
        pages(&out)[1].element("m").expect("on the second page").y,
        MARGIN,
        "at the top of the second page",
    );
}

#[test]
fn columns_after_a_forced_break_stay_at_the_top_of_their_page() {
    // The page before ends at a forced break, not for lack of room: the
    // columns have nothing to fill there.
    let out = render(
        "#before { height: 100pt } #m { columns: 2; column-gap: 20pt; width: 420pt; break-before: page }",
        &format!("<div id=before></div><div id=m>{}</div>", lines(30)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    assert!(lines_on(&out, 0, 30).is_empty());
    assert_eq!(lines_on(&out, 1, 30), (1..=30).collect::<Vec<_>>());
}

// ---- across pages ----

/// Lines of 20pt that fit in the content area of the base page.
fn lines_per_page() -> usize {
    (CONTENT_HEIGHT / 20.0).floor() as usize
}

/// The page (zero-based) and the zero-based (column, row) of `L<index>` on
/// it, relative to the first line of that page.
fn placed(output: &Output, index: usize, pitch: f32) -> (usize, usize, usize) {
    let needle = format!("L{index}.");
    let (number, page) = pages(output)
        .iter()
        .enumerate()
        .find(|(_, page)| page.find(&needle).is_some())
        .unwrap_or_else(|| panic!("no text `{needle}` in the trace"));
    let run = page.find(&needle).expect("found above");
    let top = page
        .texts
        .iter()
        .filter(|t| t.text.starts_with('L'))
        .map(|t| t.baseline)
        .fold(f32::INFINITY, f32::min);
    (
        number,
        ((run.x - MARGIN) / pitch).round() as usize,
        ((run.baseline - top) / 20.0).round() as usize,
    )
}

#[test]
fn columns_taller_than_a_page_continue_on_the_next_page() {
    let per_page = lines_per_page();
    // One line of introduction leaves room for `per_page - 1` lines.
    let first = per_page - 1;
    let total = 2 * first + 30;
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!("<p>intro</p><div id=m>{}</div><p>after</p>", lines(total)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    assert_eq!(
        out.layout_passes, 2,
        "one pass to learn where the page ends"
    );

    // The first page is filled to the bottom, column after column.
    assert_eq!(placed(&out, 1, 220.0), (0, 0, 0));
    assert_eq!(placed(&out, first, 220.0), (0, 0, first - 1));
    assert_eq!(placed(&out, first + 1, 220.0), (0, 1, 0));
    assert_eq!(placed(&out, 2 * first, 220.0), (0, 1, first - 1));
    let pages = pages(&out);
    assert_close(
        text(&out, "L1.").baseline,
        pages[0].find("intro").expect("intro").baseline + 20.0,
        "the columns start right below the introduction",
    );
    assert!(
        pages[0]
            .texts
            .iter()
            .all(|t| t.baseline < PAGE_HEIGHT - MARGIN),
        "nothing crosses the bottom margin"
    );
    // The remaining 30 lines are balanced at the top of the second page.
    assert_eq!(placed(&out, 2 * first + 1, 220.0), (1, 0, 0));
    assert_eq!(placed(&out, 2 * first + 15, 220.0), (1, 0, 14));
    assert_eq!(placed(&out, 2 * first + 16, 220.0), (1, 1, 0));
    assert_eq!(placed(&out, total, 220.0), (1, 1, 14));
    let top = pages[1]
        .find(&format!("L{}.", 2 * first + 1))
        .expect("on page 2");
    assert!(top.baseline < MARGIN + 20.0, "at the top of the page");
    assert_close(
        pages[1].find("after").expect("after").baseline,
        top.baseline + 15.0 * 20.0,
        "the flow continues below the last row",
    );
    // The container is one box per page.
    let parts: Vec<f32> = pages
        .iter()
        .map(|p| p.element("m").expect("on both pages").height)
        .collect();
    assert_close(parts[0], first as f32 * 20.0, "first page part");
    assert_close(parts[1], 15.0 * 20.0, "second page part");
}

#[test]
fn full_pages_of_columns_follow_each_other() {
    let per_page = lines_per_page();
    let total = 2 * 3 * per_page + 8;
    let out = render(
        "#m { columns: 3; column-gap: 15pt; width: 330pt; border: 1pt solid black; padding: 14pt }",
        &format!("<div id=m>{}</div>", lines(total)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // The border and padding take 15pt of the first page: one line less per column.
    let first = per_page - 1;
    assert_eq!(out.page_count, 3);
    assert_eq!(placed(&out, 3 * first, 115.0), (0, 2, first - 1));
    assert_eq!(placed(&out, 3 * first + 1, 115.0), (1, 0, 0));
    assert_eq!(
        placed(&out, 3 * first + 3 * per_page, 115.0),
        (1, 2, per_page - 1)
    );
    assert_eq!(placed(&out, 3 * first + 3 * per_page + 1, 115.0), (2, 0, 0));
    for page in pages(&out) {
        assert!(
            page.texts.iter().all(|t| t.baseline < PAGE_HEIGHT - MARGIN),
            "nothing crosses the bottom margin"
        );
    }
}

#[test]
fn columns_move_to_the_next_page_when_no_line_fits() {
    let per_page = lines_per_page();
    // 15pt are left under the block: not enough for a line.
    let out = render(
        &format!(
            "#before {{ height: {}pt }} #m {{ columns: 2; column-gap: 20pt; width: 420pt }}",
            CONTENT_HEIGHT - 15.0
        ),
        &format!(
            "<div id=before></div><div id=m>{}</div>",
            lines(2 * per_page + 10)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 3);
    assert!(
        pages(&out)[0].texts.is_empty(),
        "nothing fits on the first page"
    );
    assert_eq!(placed(&out, 1, 220.0), (1, 0, 0));
    assert_eq!(placed(&out, 2 * per_page, 220.0), (1, 1, per_page - 1));
    assert_eq!(placed(&out, 2 * per_page + 10, 220.0), (2, 1, 4));
}

/// Every line `L1`..`L<count>` is painted exactly once, inside the page's
/// content area.
#[track_caller]
fn all_lines_once(output: &Output, count: usize) {
    for index in 1..=count {
        let needle = format!("L{index}.");
        let found: usize = pages(output)
            .iter()
            .map(|p| p.texts.iter().filter(|t| t.text == needle).count())
            .sum();
        assert_eq!(found, 1, "{needle} is painted once");
    }
    for page in pages(output) {
        assert!(
            page.texts
                .iter()
                .all(|t| t.baseline < PAGE_HEIGHT - MARGIN && t.baseline > MARGIN),
            "nothing crosses the page margins"
        );
    }
}

#[test]
fn tall_columns_inside_a_table_cell_continue_on_the_next_page() {
    let per_page = lines_per_page();
    let total = 2 * per_page + 10;
    let out = render(
        "table { border-spacing: 0 } td { padding: 0 } #m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!(
            "<table><tr><td><div id=m>{}</div></td></tr></table>",
            lines(total)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    // The first page is filled column after column, like a page of columns
    // outside a table; the rest is balanced at the top of the next page.
    assert_eq!(placed(&out, 1, 220.0), (0, 0, 0));
    assert_eq!(placed(&out, per_page, 220.0), (0, 0, per_page - 1));
    assert_eq!(placed(&out, per_page + 1, 220.0), (0, 1, 0));
    assert_eq!(placed(&out, 2 * per_page, 220.0), (0, 1, per_page - 1));
    assert_eq!(placed(&out, 2 * per_page + 1, 220.0), (1, 0, 0));
    assert_eq!(placed(&out, 2 * per_page + 6, 220.0), (1, 1, 0));
    all_lines_once(&out, total);
}

#[test]
fn tall_columns_in_a_cell_leave_room_for_the_repeated_header() {
    let per_page = lines_per_page();
    let total = 4 * per_page;
    let out = render(
        "table { border-spacing: 0 } td, th { padding: 0 } th { height: 40pt }
         #m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!(
            "<table><thead><tr><th>Header</th></tr></thead>\
             <tr><td><div id=m>{}</div></td></tr></table>",
            lines(total)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    // Under a 40pt header, two lines fewer per column on every page.
    let per_column = per_page - 2;
    assert_eq!(placed(&out, per_column, 220.0), (0, 0, per_column - 1));
    assert_eq!(placed(&out, per_column + 1, 220.0), (0, 1, 0));
    assert_eq!(placed(&out, 2 * per_column + 1, 220.0), (1, 0, 0));
    assert_eq!(placed(&out, 3 * per_column, 220.0), (1, 0, per_column - 1));
    for page in pages(&out) {
        assert!(page.find("Header").is_some(), "the header repeats");
    }
    all_lines_once(&out, total);
}

#[test]
fn tall_columns_inside_a_flex_item_continue_on_the_next_page() {
    let per_page = lines_per_page();
    let total = 2 * per_page + 10;
    let out = render(
        "#f { display: flex } #side { width: 60pt } #m { columns: 2; column-gap: 20pt; width: 420pt }",
        &format!(
            "<div id=f><div id=side>Side</div><div><div id=m>{}</div></div></div>",
            lines(total)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let first = text(&out, "L1.");
    let pitch = 220.0;
    let column = |index: usize| {
        let run = text(&out, &format!("L{index}."));
        ((run.x - first.x) / pitch).round() as usize
    };
    assert_eq!(column(per_page), 0);
    assert_eq!(
        column(per_page + 1),
        1,
        "the first page has two full columns"
    );
    assert!(
        pages(&out)[1]
            .find(&format!("L{}.", 2 * per_page + 1))
            .is_some(),
        "the rest continues on the next page"
    );
    all_lines_once(&out, total);
}

#[test]
fn nested_blocks_and_lists_flow_through_columns() {
    let items: String = (1..=6).map(|i| format!("<li>L{i}.</li>")).collect();
    let out = render(
        "#m { columns: 2; column-gap: 20pt; width: 420pt } ul { margin: 0; padding-left: 20pt }",
        &format!("<div id=m><ul id=list>{items}</ul></div>"),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(distribution(&out, 6, 220.0), [3, 3]);
    assert_close(
        text(&out, "L4.").x,
        MARGIN + 220.0 + 20.0,
        "indented in the second column",
    );
}

#[test]
fn columns_needing_more_rows_than_the_cap_overflow_one_row() {
    // Found by tests/fuzz.rs: a line set in a 1e9pt font made a
    // multi-column container about a million pages tall. It built the
    // 10 000 rows its cap allows, each cut copying the rest of the content:
    // 7.5 seconds of layout in release, about 24 in a debug build. The
    // document still runs to the page cap, whose painting is not at stake
    // here, so only the layout stage is timed.
    let out = render(
        "#m { columns: 3 } .huge { font-size: 1e9pt; line-height: normal }",
        "<div id=m><p>a</p><table><tr><td class=huge>b</td></tr></table><p>c</p></div>",
    );
    assert!(
        out.timings.layout < std::time::Duration::from_secs(10),
        "layout took {:?}",
        out.timings.layout
    );
    assert!(
        out.warnings
            .iter()
            .any(|w| w.contains("one row of columns")),
        "{:?}",
        out.warnings
    );
}

// ---- containers nested in columns ----

/// Outer columns 220pt apart, each holding two inner columns 110pt apart.
const NESTED: &str = "#outer { columns: 2; column-gap: 20pt; width: 420pt } \
                      #inner { columns: 2; column-gap: 20pt }";

#[test]
fn columns_nested_in_columns_continue_in_the_next_outer_column() {
    // Laid out whole, the inner container was one row of two 20-line
    // columns in the first outer column, leaving the second one empty. Its
    // columns now continue in the second outer column, all four balanced.
    let out = render(
        NESTED,
        &format!("<div id=outer><div id=inner>{}</div></div>", lines(40)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 1);
    assert_eq!(distribution(&out, 40, 110.0), [10, 10, 10, 10]);
    all_lines_once(&out, 40);
}

#[test]
fn columns_nested_in_columns_start_below_the_content_before_them() {
    // Six lines precede the inner container in the first outer column: its
    // first row fills the room left under them, the rest the next column.
    let before: String = (1..=6).map(|i| format!("<p>B{i}.</p>")).collect();
    let out = render(
        NESTED,
        &format!(
            "<div id=outer>{before}<div id=inner>{}</div></div>",
            lines(28)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let first = text(&out, "B1.");
    let l1 = text(&out, "L1.");
    assert_close(
        l1.x,
        first.x,
        "the inner columns start in the first outer column",
    );
    assert_close(
        l1.baseline - first.baseline,
        6.0 * 20.0,
        "right under the lines before them",
    );
    // 6 + 28 / 2 lines: 10-line outer columns, the first holding two inner
    // columns of 4 lines under the 6 others, the second two of 10.
    assert_close(text(&out, "L5.").x - first.x, 110.0, "second inner column");
    assert_close(text(&out, "L9.").x - first.x, 220.0, "second outer column");
    assert_close(text(&out, "L9.").baseline, first.baseline, "at its top");
    assert_close(text(&out, "L19.").x - first.x, 330.0, "fourth column");
    all_lines_once(&out, 28);
}

#[test]
fn columns_nested_in_columns_break_across_pages() {
    // Taller than a page, the inner container used to be one unsplittable
    // row: most of it overflowed the page and was lost. Each page now holds
    // four columns of it.
    let per_page = lines_per_page();
    let total = 8 * per_page + 8;
    let out = render(
        NESTED,
        &format!("<div id=outer><div id=inner>{}</div></div>", lines(total)),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 3);
    for column in 0..4 {
        assert_eq!(
            placed(&out, column * per_page + 1, 110.0),
            (0, column, 0),
            "column {column} of the first page"
        );
    }
    assert_eq!(placed(&out, 4 * per_page, 110.0), (0, 3, per_page - 1));
    assert_eq!(placed(&out, 4 * per_page + 1, 110.0), (1, 0, 0));
    assert_eq!(placed(&out, 8 * per_page + 1, 110.0), (2, 0, 0));
    all_lines_once(&out, total);
}
