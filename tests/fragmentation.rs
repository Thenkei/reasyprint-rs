//! Fragmentation of side-by-side content: table rows, repeated table
//! footers and flex containers split across pages.

mod common;

use common::*;
use reasyprint::PageTrace;

/// Tables without the default spacing and padding, cells aligned to the top.
const TABLE_CSS: &str = "
    table { border-spacing: 0; width: 100% }
    td, th { padding: 0; vertical-align: top; text-align: left; font-weight: normal }
";

/// Lines of 20pt that fit in the content area of the base page.
fn lines_per_page() -> usize {
    (CONTENT_HEIGHT / 20.0).floor() as usize
}

/// `count` one-line paragraphs `<label> 1` to `<label> count`, 20pt each.
fn paragraphs(label: &str, count: usize) -> String {
    (1..=count).map(|i| format!("<p>{label} {i}</p>")).collect()
}

/// `count` lines `<label> 1` to `<label> count` of one paragraph.
fn lines(label: &str, count: usize) -> String {
    let lines: Vec<String> = (1..=count).map(|i| format!("{label} {i}")).collect();
    format!("<p>{}</p>", lines.join("<br>"))
}

/// Numbers of the `<label> n` texts a page shows, in painting order.
fn shown(page: &PageTrace, label: &str) -> Vec<usize> {
    let prefix = format!("{label} ");
    page.texts
        .iter()
        .filter_map(|t| t.text.strip_prefix(&prefix)?.parse().ok())
        .collect()
}

fn range(first: usize, last: usize) -> Vec<usize> {
    (first..=last).collect()
}

/// Baseline of the first 20pt line of a page.
const FIRST_BASELINE: f32 = MARGIN + 13.46;

#[track_caller]
fn assert_nothing_overflows(pages: &[PageTrace]) {
    for (index, page) in pages.iter().enumerate() {
        for text in &page.texts {
            assert!(
                text.baseline > MARGIN && text.baseline < PAGE_HEIGHT - MARGIN,
                "page {}: `{}` at {} is outside the page area",
                index + 1,
                text.text,
                text.baseline
            );
        }
    }
}

// ---- table rows ----

#[test]
fn a_row_splits_between_the_lines_of_its_cells() {
    let per_page = lines_per_page();
    // Thirty lines of text, then a row with a long cell and a short one.
    let out = render(
        TABLE_CSS,
        &format!(
            "{}<table><tr><td id=long>{}</td><td id=short>{}</td></tr></table>",
            paragraphs("before", per_page - 6),
            paragraphs("long", 20),
            paragraphs("short", 2),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "long"), range(1, 6), "what fits stays");
    assert_eq!(shown(&pages[1], "long"), range(7, 20), "the rest continues");
    assert_eq!(shown(&pages[0], "short"), range(1, 2));
    assert!(shown(&pages[1], "short").is_empty(), "the short cell ended");
    assert_close(
        pages[1].find("long 7").unwrap().baseline,
        FIRST_BASELINE,
        "the continuation starts at the top of the page",
    );
    assert_nothing_overflows(pages);

    // Both cells are sliced at the cut, whatever their content.
    let top = MARGIN + (per_page - 6) as f32 * 20.0;
    for id in ["long", "short"] {
        let first = pages[0].element(id).unwrap();
        assert_close(first.y, top, "first slice top");
        assert_close(first.height, 120.0, "first slice height");
        let second = pages[1].element(id).unwrap();
        assert_close(second.y, MARGIN, "second slice top");
        assert_close(second.height, 280.0, "second slice height");
    }
}

#[test]
fn a_row_taller_than_a_page_spans_as_many_as_it_needs() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><tr><td>{}</td><td>{}</td></tr></table><p>after</p>",
            paragraphs("long", per_page * 2 + 8),
            paragraphs("short", 3),
        ),
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "long"), range(1, per_page));
    assert_eq!(shown(&pages[1], "long"), range(per_page + 1, per_page * 2));
    assert_eq!(
        shown(&pages[2], "long"),
        range(per_page * 2 + 1, per_page * 2 + 8)
    );
    for page in &pages[1..] {
        assert_close(page.texts[0].baseline, FIRST_BASELINE, "top of the page");
    }
    assert_eq!(shown(&pages[0], "short"), range(1, 3));
    // What follows the row comes right under its last fragment.
    assert_close(
        pages[2].find("after").unwrap().baseline,
        FIRST_BASELINE + 8.0 * 20.0,
        "text after the row",
    );
    assert_nothing_overflows(pages);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn the_header_repeats_above_the_rest_of_a_split_row() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><thead><tr><th>HEAD</th></tr></thead><tbody><tr><td>{}</td></tr></tbody></table>",
            paragraphs("long", per_page + 10),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "long"), range(1, per_page - 1));
    assert_eq!(shown(&pages[1], "long"), range(per_page, per_page + 10));
    for page in pages {
        assert_close(
            page.find("HEAD").unwrap().baseline,
            FIRST_BASELINE,
            "header",
        );
    }
    assert_close(
        pages[1].find(&format!("long {per_page}")).unwrap().baseline,
        FIRST_BASELINE + 20.0,
        "the row resumes under the repeated header",
    );
}

#[test]
fn break_inside_avoid_keeps_a_row_whole() {
    let per_page = lines_per_page();
    let body = format!(
        "{}<table><tr><td>{}</td><td>{}</td></tr></table>",
        paragraphs("before", per_page - 6),
        paragraphs("long", 20),
        paragraphs("short", 2),
    );
    for selector in ["tr", "td"] {
        let out = render(
            &format!("{TABLE_CSS} {selector} {{ break-inside: avoid }}"),
            &body,
        );
        assert_eq!(out.page_count, 2);
        let pages = pages(&out);
        assert!(
            shown(&pages[0], "long").is_empty(),
            "`{selector}`: the row moves to the next page whole"
        );
        assert_eq!(shown(&pages[1], "long"), range(1, 20));
        assert_eq!(shown(&pages[1], "short"), range(1, 2));
    }
}

#[test]
fn orphans_and_widows_hold_inside_a_split_cell() {
    let per_page = lines_per_page();
    let document = |before: usize| {
        format!(
            "{}<table><tr><td>{}</td><td><p>side</p></td></tr></table>",
            paragraphs("before", before),
            lines("cell", 10),
        )
    };
    // Two lines fit: the default `orphans: 2` allows the split.
    let out = render(TABLE_CSS, &document(per_page - 2));
    assert_eq!(shown(&pages(&out)[0], "cell"), range(1, 2));
    assert_eq!(shown(&pages(&out)[1], "cell"), range(3, 10));
    // One line fits: it would be an orphan, so the row moves whole.
    let out = render(TABLE_CSS, &document(per_page - 1));
    assert!(shown(&pages(&out)[0], "cell").is_empty());
    assert_eq!(shown(&pages(&out)[1], "cell"), range(1, 10));
    assert!(pages(&out)[1].find("side").is_some());
    // Nine lines fit: the tenth would be a widow, so one more moves with it.
    let out = render(TABLE_CSS, &document(per_page - 9));
    assert_eq!(shown(&pages(&out)[0], "cell"), range(1, 8));
    assert_eq!(shown(&pages(&out)[1], "cell"), range(9, 10));
    // Asking for three lines on each side changes both.
    let css = format!("{TABLE_CSS} td p {{ orphans: 3; widows: 3 }}");
    let out = render(&css, &document(per_page - 2));
    assert!(shown(&pages(&out)[0], "cell").is_empty());
    let out = render(&css, &document(per_page - 9));
    assert_eq!(shown(&pages(&out)[0], "cell"), range(1, 7));
}

#[test]
fn columns_on_different_line_grids_resume_at_the_top_of_the_page() {
    let per_page = lines_per_page();
    // 20pt lines next to 32pt lines: the page ends after 36 lines of the
    // first column (720pt), where the second has room for 22 (704pt).
    let css = format!("{TABLE_CSS} .wide p {{ line-height: 32pt }}");
    let document = |wide: usize| {
        format!(
            "<table><tr><td id=a>{}</td><td id=b class=wide>{}</td></tr></table><p>after</p>",
            paragraphs("narrow", 50),
            paragraphs("wide", wide),
        )
    };

    // The second column is shorter by more than what it carries over: the
    // row keeps its height.
    let out = render(&css, &document(30));
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "narrow"), range(1, per_page));
    assert_eq!(shown(&pages[0], "wide"), range(1, 22));
    assert_eq!(shown(&pages[1], "wide"), range(23, 30));
    assert_close(
        pages[1].find("narrow 37").unwrap().baseline,
        FIRST_BASELINE,
        "first column at the top",
    );
    assert_close(
        pages[1].find("wide 23").unwrap().baseline,
        FIRST_BASELINE + 6.0,
        "second column at the top",
    );
    assert_close(
        pages[1].find("after").unwrap().baseline,
        FIRST_BASELINE + 14.0 * 20.0,
        "the row is as tall as its first column",
    );
    assert_nothing_overflows(pages);
    // The cells end together on both pages.
    for page in pages {
        let (a, b) = (page.element("a").unwrap(), page.element("b").unwrap());
        assert_close(a.y, b.y, "cell tops");
        assert_close(a.height, b.height, "cell heights");
    }
    assert_close(pages[0].element("a").unwrap().height, 720.0, "first slice");
    assert_close(pages[1].element("a").unwrap().height, 280.0, "second slice");

    // One more line and the carried 16pt no longer fit under the second
    // column: the row grows by the 8pt that are missing.
    let out = render(&css, &document(31));
    assert_eq!(out.page_count, 2);
    let pages = common::pages(&out);
    assert_eq!(shown(&pages[1], "wide"), range(23, 31));
    assert_close(
        pages[1].find("wide 31").unwrap().baseline,
        FIRST_BASELINE + 6.0 + 8.0 * 32.0,
        "last line of the second column",
    );
    assert_close(
        pages[1].find("after").unwrap().baseline,
        FIRST_BASELINE + 288.0,
        "the row grew",
    );
    for id in ["a", "b"] {
        assert_close(pages[1].element(id).unwrap().height, 288.0, "second slice");
    }
}

#[test]
fn columns_on_different_line_grids_never_overflow_a_page() {
    // A row over three pages: on the middle one the second column resumes
    // 16pt above the page break, so it has that much less room at the end.
    let out = render(
        &format!("{TABLE_CSS} .wide p {{ line-height: 32pt }}"),
        &format!(
            "<table><tr><td id=a>{}</td><td id=b class=wide>{}</td></tr></table><p>after</p>",
            paragraphs("narrow", 100),
            paragraphs("wide", 60),
        ),
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_nothing_overflows(pages);
    for label in ["narrow", "wide"] {
        let all: Vec<usize> = pages.iter().flat_map(|p| shown(p, label)).collect();
        let count = if label == "narrow" { 100 } else { 60 };
        assert_eq!(all, range(1, count), "every `{label}` line once, in order");
    }
    assert_eq!(shown(&pages[1], "wide"), range(23, 44));
    for page in pages {
        let (a, b) = (page.element("a").unwrap(), page.element("b").unwrap());
        assert_close(a.y, b.y, "cell tops");
        assert_close(a.height, b.height, "cell heights");
        // The slices cover the lines they hold.
        let last = page
            .texts
            .iter()
            .filter(|t| t.text != "after")
            .map(|t| t.baseline)
            .fold(0.0, f32::max);
        assert!(a.y + a.height > last, "the cells cover their last line");
        assert!(a.y + a.height <= PAGE_HEIGHT - MARGIN + 0.05);
    }
    let after = pages[2].find("after").unwrap();
    let cell = pages[2].element("a").unwrap();
    assert!(
        after.baseline > cell.y + cell.height,
        "text after the row is under it"
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn an_unbreakable_cell_taller_than_a_page_is_split_anyway() {
    let per_page = lines_per_page();
    let out = render(
        &format!("{TABLE_CSS} td {{ break-inside: avoid }}"),
        &format!(
            "<p>before</p><table><tr><td>{}</td></tr></table>",
            paragraphs("long", per_page + 10),
        ),
    );
    // It first moves to a page of its own, then breaks where it must.
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_eq!(pages[0].text(), "before");
    assert_eq!(shown(&pages[1], "long"), range(1, per_page));
    assert_eq!(shown(&pages[2], "long"), range(per_page + 1, per_page + 10));
    assert_nothing_overflows(pages);
}

#[test]
fn a_box_that_cannot_be_sliced_moves_with_the_rest_of_its_cell() {
    let per_page = lines_per_page();
    let out = render(
        &format!("{TABLE_CSS} .mono {{ display: inline-block; width: 50pt; height: 200pt }}"),
        &format!(
            "{}<table><tr><td>{}</td>\
             <td><p>head 1</p><p>head 2</p><p><span id=mono class=mono></span></p><p>tail</p></td>\
             </tr></table>",
            paragraphs("before", per_page - 6),
            paragraphs("long", 30),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "long"), range(1, 6));
    assert_eq!(shown(&pages[0], "head"), range(1, 2));
    assert!(pages[0].element("mono").is_none());
    let mono = pages[1].element("mono").expect("the box is on page 2");
    assert!(
        mono.y >= MARGIN - 0.05 && mono.y < MARGIN + 20.0,
        "{mono:?}"
    );
    assert_close(mono.height, 200.0, "the box is whole");
    let tail = pages[1].find("tail").unwrap();
    assert!(tail.baseline > mono.y + 200.0, "the cell goes on under it");
    assert_close(
        pages[1].find("long 7").unwrap().baseline,
        FIRST_BASELINE,
        "the other cell resumes at the top too",
    );
}

#[test]
fn a_cell_spanning_rows_is_cut_with_the_row_it_crosses() {
    let per_page = lines_per_page();
    // The spanning cell has 30pt lines; the page ends between the two rows
    // it spans, inside its fourth line.
    let out = render(
        &format!("{TABLE_CSS} .span p {{ line-height: 30pt }}"),
        &format!(
            "{}<table>\
             <tr><td rowspan=2 class=span id=span>{}</td><td>{}</td></tr>\
             <tr><td>{}</td></tr>\
             </table><p>after</p>",
            paragraphs("before", per_page - 5),
            paragraphs("span", 7),
            paragraphs("one", 5),
            paragraphs("two", 5),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "one"), range(1, 5));
    assert_eq!(shown(&pages[1], "two"), range(1, 5));
    assert_eq!(shown(&pages[0], "span"), range(1, 3), "three lines fit");
    assert_eq!(shown(&pages[1], "span"), range(4, 7));
    assert_close(
        pages[1].find("span 4").unwrap().baseline,
        FIRST_BASELINE + 5.0,
        "the spanning cell resumes at the top",
    );
    assert_close(
        pages[1].find("two 1").unwrap().baseline,
        FIRST_BASELINE,
        "next to the second row",
    );
    // Four 30pt lines need 120pt where the galley had 110pt left.
    assert_close(
        pages[1].find("after").unwrap().baseline,
        FIRST_BASELINE + 120.0,
        "the table grew by the carried part",
    );
    assert_close(
        pages[0].element("span").unwrap().height,
        100.0,
        "first slice",
    );
    assert_close(
        pages[1].element("span").unwrap().height,
        120.0,
        "second slice",
    );
    assert_nothing_overflows(pages);
}

#[test]
fn a_table_nested_in_a_split_row_splits_with_it() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><tr><td>{}</td><td><table><tr><td>{}</td><td>{}</td></tr></table></td></tr></table>",
            paragraphs("outer", per_page + 10),
            paragraphs("left", per_page + 4),
            paragraphs("right", per_page + 2),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    for (label, extra) in [("outer", 10), ("left", 4), ("right", 2)] {
        assert_eq!(shown(&pages[0], label), range(1, per_page), "{label}");
        assert_eq!(
            shown(&pages[1], label),
            range(per_page + 1, per_page + extra),
            "{label}"
        );
        assert_close(
            pages[1]
                .find(&format!("{label} {}", per_page + 1))
                .unwrap()
                .baseline,
            FIRST_BASELINE,
            "top of the page",
        );
    }
}

#[test]
fn a_split_cell_aligns_to_the_top() {
    let css = "table { border-spacing: 0; width: 100% } td { padding: 0 }";
    let row = |long: usize| {
        format!(
            "<table><tr><td>{}</td><td>{}</td></tr></table>",
            paragraphs("long", long),
            paragraphs("short", 2),
        )
    };
    // On one page the default `vertical-align: middle` centers the cell.
    let out = render(css, &row(10));
    assert_close(
        pages(&out)[0].find("short 1").unwrap().baseline,
        FIRST_BASELINE + 80.0,
        "centered in the row",
    );
    // Split, the row would center it across the page break: its fragments
    // align to the top instead.
    let out = render(css, &row(lines_per_page() + 10));
    assert_eq!(out.page_count, 2);
    assert_close(
        pages(&out)[0].find("short 1").unwrap().baseline,
        FIRST_BASELINE,
        "at the top of the row",
    );
    assert!(shown(&pages(&out)[1], "short").is_empty());
}

// ---- table footers ----

#[test]
fn the_footer_repeats_on_every_page_of_a_table() {
    let per_page = lines_per_page();
    let rows: String = (1..=80)
        .map(|i| format!("<tr><td>row {i}</td></tr>"))
        .collect();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table id=t><thead><tr><th>HEAD</th></tr></thead>\
             <tfoot><tr><td>FOOT</td></tr></tfoot><tbody>{rows}</tbody></table><p>after</p>"
        ),
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    let body = per_page - 2;
    let mut next = 1;
    for (index, page) in pages.iter().enumerate() {
        let rows = shown(page, "row");
        let count = if index < 2 { body } else { 80 - 2 * body };
        assert_eq!(rows, range(next, next + count - 1), "page {}", index + 1);
        next += count;
        let foots: Vec<_> = page.texts.iter().filter(|t| t.text == "FOOT").collect();
        assert_eq!(foots.len(), 1, "page {} shows the footer once", index + 1);
        assert_close(
            page.find("HEAD").unwrap().baseline,
            FIRST_BASELINE,
            "header",
        );
        // Right under the last row of the page.
        assert_close(
            foots[0].baseline,
            FIRST_BASELINE + (count + 1) as f32 * 20.0,
            "footer",
        );
    }
    // The table's box covers its footer on every page.
    assert_close(
        pages[0].element("t").unwrap().height,
        per_page as f32 * 20.0,
        "table slice",
    );
    assert_close(
        pages[2].find("after").unwrap().baseline,
        FIRST_BASELINE + (80 - 2 * body + 2) as f32 * 20.0,
        "text after the table",
    );
    assert_nothing_overflows(pages);
}

#[test]
fn the_footer_follows_each_fragment_of_a_split_row() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><thead><tr><th>HEAD</th></tr></thead><tfoot><tr><td>FOOT</td></tr></tfoot>\
             <tbody><tr><td>{}</td></tr></tbody></table>",
            paragraphs("long", per_page * 2),
        ),
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    let body = per_page - 2;
    assert_eq!(shown(&pages[0], "long"), range(1, body));
    assert_eq!(shown(&pages[1], "long"), range(body + 1, 2 * body));
    assert_eq!(shown(&pages[2], "long"), range(2 * body + 1, per_page * 2));
    for page in pages {
        let foot = page.find("FOOT").expect("every page has the footer");
        let last_row = page
            .texts
            .iter()
            .filter(|t| t.text.starts_with("long "))
            .map(|t| t.baseline)
            .fold(0.0, f32::max);
        assert_close(foot.baseline, last_row + 20.0, "under the row");
    }
    assert_nothing_overflows(pages);
}

#[test]
fn a_table_on_one_page_shows_its_footer_once() {
    let out = render(
        TABLE_CSS,
        "<table><tfoot><tr><td>FOOT</td></tr></tfoot><tbody><tr><td>row</td></tr></tbody></table>",
    );
    assert_eq!(out.page_count, 1);
    let page = &pages(&out)[0];
    assert_eq!(page.texts.iter().filter(|t| t.text == "FOOT").count(), 1);
    assert_close(
        page.find("FOOT").unwrap().baseline,
        FIRST_BASELINE + 20.0,
        "footer",
    );
}

// ---- flex containers ----

const FLEX_CSS: &str = "
    .column { display: flex; flex-direction: column }
    .row { display: flex }
    .row > div { flex: 1 }
";

#[test]
fn a_column_container_breaks_between_its_items() {
    let items: String = (1..=5)
        .map(|i| {
            format!(
                "<div class=item>{}</div>",
                paragraphs(&format!("item{i}"), 10)
            )
        })
        .collect();
    let out = render(
        &format!("{FLEX_CSS} .item {{ break-inside: avoid }}"),
        &format!("<div class=column id=c>{items}</div>"),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    for item in 1..=3 {
        assert_eq!(shown(&pages[0], &format!("item{item}")), range(1, 10));
    }
    assert!(
        shown(&pages[0], "item4").is_empty(),
        "the fourth does not fit"
    );
    assert_eq!(shown(&pages[1], "item4"), range(1, 10));
    assert_eq!(shown(&pages[1], "item5"), range(1, 10));
    assert_close(
        pages[1].find("item4 1").unwrap().baseline,
        FIRST_BASELINE,
        "top of the page",
    );
    // The container is sliced where its items break.
    assert_close(pages[0].element("c").unwrap().height, 600.0, "first slice");
    assert_close(pages[1].element("c").unwrap().height, 400.0, "second slice");
}

#[test]
fn a_column_item_splits_between_its_lines() {
    let per_page = lines_per_page();
    let out = render(
        FLEX_CSS,
        &format!(
            "<div class=column><div><p>first</p></div><div>{}</div></div>",
            lines("line", per_page + 12)
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "line"), range(1, per_page - 1));
    assert_eq!(shown(&pages[1], "line"), range(per_page, per_page + 12));
    assert_nothing_overflows(pages);
}

#[test]
fn forced_and_avoided_breaks_apply_between_column_items() {
    let out = render(
        &format!("{FLEX_CSS} .new {{ break-before: page }} .card {{ break-inside: avoid }}"),
        &format!(
            "<div class=column><div><p>one</p></div><div class=new>{}</div>\
             <div class=card id=card>{}</div></div>",
            paragraphs("filler", lines_per_page() - 4),
            paragraphs("card", 8),
        ),
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_eq!(pages[0].text(), "one");
    assert!(pages[1].find("filler 1").is_some());
    // Four lines of the card would fit: `break-inside: avoid` moves it whole.
    assert!(shown(&pages[1], "card").is_empty());
    assert_eq!(shown(&pages[2], "card"), range(1, 8));
    assert_close(
        pages[2].element("card").unwrap().height,
        160.0,
        "whole card",
    );
}

#[test]
fn the_items_of_a_row_container_split_side_by_side() {
    let per_page = lines_per_page();
    let out = render(
        FLEX_CSS,
        &format!(
            "<p>title</p><div class=row id=r><div id=left>{}</div><div id=right>{}</div></div><p>after</p>",
            paragraphs("left", per_page + 14),
            paragraphs("right", per_page + 9),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    for (label, extra) in [("left", 14), ("right", 9)] {
        assert_eq!(shown(&pages[0], label), range(1, per_page - 1), "{label}");
        assert_eq!(
            shown(&pages[1], label),
            range(per_page, per_page + extra),
            "{label}"
        );
        assert_close(
            pages[1]
                .find(&format!("{label} {per_page}"))
                .unwrap()
                .baseline,
            FIRST_BASELINE,
            "top of the page",
        );
    }
    assert_close(
        pages[1].find("after").unwrap().baseline,
        FIRST_BASELINE + 15.0 * 20.0,
        "text after the container",
    );
    // The stretched item ends with the container on both pages.
    for id in ["r", "left", "right"] {
        assert_close(
            pages[0].element(id).unwrap().height,
            (per_page - 1) as f32 * 20.0,
            "first slice",
        );
        assert_close(pages[1].element(id).unwrap().height, 300.0, "second slice");
    }
    assert_nothing_overflows(pages);
}

#[test]
fn an_item_that_cannot_be_sliced_moves_to_the_next_page_whole() {
    let per_page = lines_per_page();
    let svg = "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 1 2'%3E%3Crect width='1' height='2'/%3E%3C/svg%3E";
    let out = render(
        &format!(
            "{FLEX_CSS} .row {{ align-items: flex-start }} img {{ flex: none; width: 100pt; height: 200pt }}"
        ),
        &format!(
            "{}<div class=row id=r><div>{}</div><img id=pic src=\"{svg}\"></div><p>after</p>",
            paragraphs("before", per_page - 6),
            paragraphs("text", 9),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "text"), range(1, 6));
    assert_eq!(shown(&pages[1], "text"), range(7, 9));
    assert!(pages[0].element("pic").is_none(), "the image does not fit");
    let pic = pages[1].element("pic").expect("the image is on page 2");
    assert_close(pic.y, MARGIN, "at the top of the page");
    assert_close(pic.height, 200.0, "whole");
    // The container makes room for the image it carried over.
    assert_close(pages[1].element("r").unwrap().height, 200.0, "container");
    assert_close(
        pages[1].find("after").unwrap().baseline,
        FIRST_BASELINE + 200.0,
        "text after the container",
    );
}

#[test]
fn an_unstretched_item_grows_for_what_it_carries() {
    // Two items aligned to the top, on different line grids: the shorter
    // one carries a line over and its own box grows for it.
    let out = render(
        &format!("{FLEX_CSS} .row {{ align-items: flex-start }} .wide p {{ line-height: 32pt }}"),
        &format!(
            "<div class=row><div id=a>{}</div><div id=b class=wide>{}</div></div>",
            paragraphs("narrow", 50),
            paragraphs("wide", 24),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "wide"), range(1, 22));
    assert_eq!(shown(&pages[1], "wide"), range(23, 24));
    assert_close(
        pages[1].find("wide 23").unwrap().baseline,
        FIRST_BASELINE + 6.0,
        "top of the page",
    );
    // 768pt of lines: 48pt past the break, plus the 16pt it carried.
    assert_close(pages[1].element("b").unwrap().height, 64.0, "short item");
    assert_close(pages[1].element("a").unwrap().height, 280.0, "tall item");
    assert_nothing_overflows(pages);
}

#[test]
fn break_inside_avoid_keeps_a_row_container_whole() {
    let per_page = lines_per_page();
    let out = render(
        &format!("{FLEX_CSS} .row {{ break-inside: avoid }}"),
        &format!(
            "{}<div class=row><div>{}</div><div>{}</div></div>",
            paragraphs("before", per_page - 6),
            paragraphs("left", 12),
            paragraphs("right", 3),
        ),
    );
    assert_eq!(out.page_count, 2);
    assert!(shown(&pages(&out)[0], "left").is_empty());
    assert_eq!(shown(&pages(&out)[1], "left"), range(1, 12));
    assert_eq!(shown(&pages(&out)[1], "right"), range(1, 3));
}

// ---- invariants ----

#[test]
fn no_line_is_lost_repeated_or_cut_whatever_the_line_grids() {
    // Rows and flex rows of three columns on unrelated line grids, one of
    // them nesting a flex row, starting at every third line of the page.
    let grids = [(20, 26, 32), (32, 20, 26), (26, 32, 20), (20, 20, 44)];
    let mut renders = 0;
    for (a, b, c) in grids {
        for before in (0..lines_per_page()).step_by(3) {
            for container in ["table", "flex"] {
                let css = format!(
                    "{TABLE_CSS} {FLEX_CSS}
                     .a p {{ line-height: {a}pt }} .b p {{ line-height: {b}pt }}
                     .c p {{ line-height: {c}pt }}"
                );
                let columns = [
                    format!("<div class=a>{}</div>", paragraphs("a", 70)),
                    format!("<div class=b>{}</div>", paragraphs("b", 45)),
                    format!(
                        "<div class=row><div class=c>{}</div><div class=a>{}</div></div>",
                        paragraphs("c", 30),
                        paragraphs("d", 52)
                    ),
                ];
                let row = match container {
                    "table" => format!(
                        "<table><tr>{}</tr></table>",
                        columns.map(|c| format!("<td>{c}</td>")).concat()
                    ),
                    _ => format!("<div class=row>{}</div>", columns.concat()),
                };
                let out = render(
                    &css,
                    &format!("{}{row}<p>after 1</p>", paragraphs("before", before)),
                );
                renders += 1;
                let what = format!("{container}, grids {a}/{b}/{c}, {before} lines before");
                let pages = pages(&out);
                for (label, count) in [("a", 70), ("b", 45), ("c", 30), ("d", 52), ("after", 1)] {
                    let all: Vec<usize> = pages.iter().flat_map(|p| shown(p, label)).collect();
                    assert_eq!(all, range(1, count), "{what}: lines `{label}`");
                }
                // Every line box lies within the page area: the baseline of
                // a line of height h sits (h - 20) / 2 + 13.46 below its top.
                for (index, page) in pages.iter().enumerate() {
                    for text in &page.texts {
                        let height = match text.text.split(' ').next() {
                            Some("a" | "d") => a,
                            Some("b") => b,
                            Some("c") => c,
                            _ => 20,
                        } as f32;
                        let top = text.baseline - 13.46 - (height - 20.0) / 2.0;
                        assert!(
                            top > MARGIN - 0.05 && top + height < PAGE_HEIGHT - MARGIN + 0.05,
                            "{what}: `{}` on page {} spans {top}..{}",
                            text.text,
                            index + 1,
                            top + height
                        );
                    }
                }
                assert!(out.warnings.is_empty(), "{what}: {:?}", out.warnings);
            }
        }
    }
    assert!(renders > 50);
}

// ---- what depends on the page of a fragment ----

#[test]
fn links_and_page_references_follow_carried_content() {
    // The second column has 32pt lines: its 23rd line does not fit on the
    // first page although it starts above the page break (see above).
    let wide: String = (1..=30)
        .map(|i| match i {
            23 => "<p id=carried><a id=jump href='#top'>wide 23</a></p>".to_string(),
            _ => format!("<p>wide {i}</p>"),
        })
        .collect();
    let out = render(
        &format!(
            "{TABLE_CSS} .wide p {{ line-height: 32pt }}
             .ref::after {{ content: target-counter(attr(href), page) }}"
        ),
        &format!(
            "<table id=top><tr><td>{}</td><td class=wide>{wide}</td>\
             <td><a class=ref href='#carried'>see page </a></td></tr></table>",
            paragraphs("narrow", 50),
        ),
    );
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert!(pages[0].element("jump").is_none());
    let jump = pages[1].element("jump").expect("the link is on page 2");
    assert!(
        jump.y >= MARGIN - 0.05 && jump.y < MARGIN + 32.0,
        "{jump:?}"
    );
    assert!(pages[1].element("carried").is_some());
    assert!(
        pages[0].text().contains("see page 2"),
        "{}",
        pages[0].text()
    );
}
