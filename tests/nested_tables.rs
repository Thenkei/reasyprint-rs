//! Headers and footers of tables nested in side-by-side boxes (a split
//! table row, a split flex item) repeated on the pages those boxes span.

mod common;

use common::*;
use reasyprint::PageTrace;

/// Tables without the default spacing and padding, cells aligned to the top.
const TABLE_CSS: &str = "
    table { border-spacing: 0; width: 100% }
    td, th { padding: 0; vertical-align: top; text-align: left; font-weight: normal }
";

/// Baseline of the first 20pt line of a page.
const FIRST_BASELINE: f32 = MARGIN + 13.46;

/// Lines of 20pt that fit in the content area of the base page.
fn lines_per_page() -> usize {
    (CONTENT_HEIGHT / 20.0).floor() as usize
}

/// `count` one-line paragraphs `<label> 1` to `<label> count`, 20pt each.
fn paragraphs(label: &str, count: usize) -> String {
    (1..=count).map(|i| format!("<p>{label} {i}</p>")).collect()
}

/// `count` rows `<tr><td><label> n</td></tr>`, 20pt each.
fn rows(label: &str, count: usize) -> String {
    (1..=count)
        .map(|i| format!("<tr><td>{label} {i}</td></tr>"))
        .collect()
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

/// Every `<label> n` for n in 1..=count is shown exactly once over the pages.
#[track_caller]
fn each_once(pages: &[PageTrace], label: &str, count: usize) {
    let mut seen: Vec<usize> = pages.iter().flat_map(|p| shown(p, label)).collect();
    seen.sort_unstable();
    assert_eq!(seen, range(1, count), "{label}: every text once");
}

/// How many times a page paints `text`.
fn times(page: &PageTrace, text: &str) -> usize {
    page.texts.iter().filter(|t| t.text == text).count()
}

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

#[test]
fn a_nested_table_repeats_its_header_under_the_outer_header() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><thead><tr><th>OUTER</th></tr></thead><tbody><tr>\
             <td>{}</td>\
             <td><table><thead><tr><th>INNER</th></tr></thead><tbody>{}</tbody></table></td>\
             </tr></tbody></table>",
            paragraphs("left", per_page + 10),
            rows("row", per_page + 10),
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    // Page 1: the outer header, then the inner header above the rows.
    assert_eq!(shown(&pages[0], "left"), range(1, per_page - 1));
    assert_eq!(shown(&pages[0], "row"), range(1, per_page - 2));
    // Both headers on every page, the outer one first.
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(times(page, "OUTER"), 1, "page {}", index + 1);
        assert_eq!(times(page, "INNER"), 1, "page {}", index + 1);
    }
    let second = &pages[1];
    assert_close(
        second.find("OUTER").unwrap().baseline,
        FIRST_BASELINE,
        "outer header",
    );
    assert_close(
        second.find("INNER").unwrap().baseline,
        FIRST_BASELINE + 20.0,
        "the inner header at the top of its cell, under the outer one",
    );
    assert_close(
        second
            .find(&format!("row {}", per_page - 1))
            .unwrap()
            .baseline,
        FIRST_BASELINE + 40.0,
        "the rows resume under the inner header",
    );
    assert_close(
        second.find(&format!("left {per_page}")).unwrap().baseline,
        FIRST_BASELINE + 20.0,
        "the other cell is not pushed down",
    );
    assert_eq!(shown(second, "row"), range(per_page - 1, per_page + 10));
    each_once(pages, "left", per_page + 10);
    each_once(pages, "row", per_page + 10);
    assert_nothing_overflows(pages);
}

#[test]
fn a_nested_table_repeats_its_header_in_a_split_flex_item() {
    let per_page = lines_per_page();
    let out = render(
        &format!("{TABLE_CSS} #f {{ display: flex }} #f > div {{ width: 50% }}"),
        &format!(
            "<div id=f><div>{}</div>\
             <div><table><thead><tr><th>INNER</th></tr></thead><tbody>{}</tbody></table></div></div>",
            paragraphs("side", per_page + 5),
            rows("row", per_page + 5),
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "row"), range(1, per_page - 1));
    let second = &pages[1];
    assert_eq!(times(second, "INNER"), 1);
    assert_close(
        second.find("INNER").unwrap().baseline,
        FIRST_BASELINE,
        "header",
    );
    assert_close(
        second.find(&format!("row {per_page}")).unwrap().baseline,
        FIRST_BASELINE + 20.0,
        "under the repeated header",
    );
    assert_close(
        second
            .find(&format!("side {}", per_page + 1))
            .unwrap()
            .baseline,
        FIRST_BASELINE,
        "the other item is not pushed down",
    );
    each_once(pages, "side", per_page + 5);
    each_once(pages, "row", per_page + 5);
    assert_nothing_overflows(pages);
}

#[test]
fn a_nested_table_without_a_header_repeats_nothing() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><tr><td>{}</td><td><table><tbody>{}</tbody></table></td></tr></table>",
            paragraphs("left", per_page + 6),
            rows("row", per_page + 6),
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let pages = pages(&out);
    assert_eq!(shown(&pages[0], "row"), range(1, per_page));
    assert_close(
        pages[1]
            .find(&format!("row {}", per_page + 1))
            .unwrap()
            .baseline,
        FIRST_BASELINE,
        "the rows resume at the top of the page",
    );
    each_once(pages, "row", per_page + 6);
    each_once(pages, "left", per_page + 6);
}

#[test]
fn a_nested_table_repeats_its_footer_under_its_break() {
    let per_page = lines_per_page();
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><tr><td>{}</td><td><table>\
             <tfoot><tr><td>FOOT</td></tr></tfoot><tbody>{}</tbody></table></td></tr></table>",
            paragraphs("left", per_page + 6),
            rows("row", per_page + 6),
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let pages = pages(&out);
    // The footer takes the last line of the first page in the inner cell.
    assert_eq!(shown(&pages[0], "row"), range(1, per_page - 1));
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(times(page, "FOOT"), 1, "page {}", index + 1);
    }
    assert_close(
        pages[0].find("FOOT").unwrap().baseline,
        FIRST_BASELINE + (per_page - 1) as f32 * 20.0,
        "right under the last row of the page",
    );
    let last_row = pages[1].find(&format!("row {}", per_page + 6)).unwrap();
    assert_close(
        pages[1].find("FOOT").unwrap().baseline,
        last_row.baseline + 20.0,
        "the footer ends the table",
    );
    each_once(pages, "row", per_page + 6);
    each_once(pages, "left", per_page + 6);
    assert_nothing_overflows(pages);
}

#[test]
fn a_nested_header_repeats_on_every_page_its_cell_spans() {
    let per_page = lines_per_page();
    let total = 2 * per_page + 5;
    let out = render(
        TABLE_CSS,
        &format!(
            "<table><tr><td>{}</td><td><table><thead><tr><th>INNER</th></tr></thead>\
             <tfoot><tr><td>FOOT</td></tr></tfoot><tbody>{}</tbody></table></td></tr></table>",
            paragraphs("left", total),
            rows("row", total),
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(times(page, "INNER"), 1, "page {}", index + 1);
        assert_eq!(times(page, "FOOT"), 1, "page {}", index + 1);
        assert_close(
            page.find("INNER").unwrap().baseline,
            FIRST_BASELINE,
            "header at the top",
        );
    }
    // Header and footer take two lines of every page but the last.
    assert_eq!(shown(&pages[0], "row"), range(1, per_page - 2));
    assert_eq!(
        shown(&pages[1], "row"),
        range(per_page - 1, 2 * per_page - 4)
    );
    each_once(pages, "row", total);
    each_once(pages, "left", total);
    assert_nothing_overflows(pages);
}

#[test]
fn a_nested_header_that_fills_a_page_is_not_repeated() {
    let per_page = lines_per_page();
    let out = render(
        &format!("{TABLE_CSS} th {{ height: {}pt }}", CONTENT_HEIGHT + 20.0),
        &format!(
            "<table><tr><td>{}</td><td><table><thead><tr><th>TALL</th></tr></thead>\
             <tbody>{}</tbody></table></td></tr></table>",
            paragraphs("left", 2 * per_page),
            rows("row", 10),
        ),
    );
    let pages = pages(&out);
    let painted: usize = pages.iter().map(|p| times(p, "TALL")).sum();
    assert_eq!(painted, 1, "a header taller than a page is shown once");
    each_once(pages, "row", 10);
    each_once(pages, "left", 2 * per_page);
}
