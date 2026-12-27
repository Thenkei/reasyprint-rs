//! Features that meet: each of these combines two mechanisms that are
//! implemented separately (fragmentation of side-by-side boxes with grid,
//! wrapped flex lines and columns; math functions in grid track lists).

mod common;

use common::*;
use reasyprint::Output;

/// `count` blocks of 20pt, labelled `[<prefix><index>]`.
fn blocks(prefix: &str, count: usize) -> String {
    (0..count)
        .map(|i| format!("<div class=l>[{prefix}{i}]</div>"))
        .collect()
}

/// The page (from 0) each label is on, failing if one is missing or repeated.
fn label_pages(output: &Output, prefix: &str, count: usize) -> Vec<usize> {
    (0..count)
        .map(|i| {
            let label = format!("[{prefix}{i}]");
            let found: Vec<usize> = pages(output)
                .iter()
                .enumerate()
                .filter(|(_, page)| page.text().contains(&label))
                .map(|(index, _)| index)
                .collect();
            assert_eq!(found.len(), 1, "{label} is on pages {found:?}");
            found[0]
        })
        .collect()
}

const LINES: &str = ".l { height: 20pt; line-height: 20pt; font-size: 10pt }";

#[test]
fn a_grid_row_taller_than_a_page_splits_its_items_side_by_side() {
    // 60 blocks of 20pt per column: 1200pt, more than one page.
    let out = render(
        &format!("{LINES} #g {{ display: grid; grid-template-columns: 1fr 1fr }}"),
        &format!(
            "<div id=g><div>{}</div><div>{}</div></div>",
            blocks("a", 60),
            blocks("b", 60)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    let (a, b) = (label_pages(&out, "a", 60), label_pages(&out, "b", 60));
    // Both columns are cut at the same block, and continue on page 2.
    assert_eq!(a, b);
    assert_eq!((a[0], a[59]), (0, 1));
    let per_page = (CONTENT_HEIGHT / 20.0).floor() as usize;
    assert_eq!(a.iter().filter(|page| **page == 0).count(), per_page);
    // The continuation starts at the top of the page, side by side.
    let first = format!("[a{per_page}]");
    let (left, right) = (
        pages(&out)[1].find(&first).expect("first block of page 2"),
        pages(&out)[1]
            .find(&format!("[b{per_page}]"))
            .expect("its neighbour"),
    );
    assert_close(left.baseline, right.baseline, "same line on page 2");
    assert!(
        left.baseline < MARGIN + 20.0,
        "top of page 2: {}",
        left.baseline
    );
    assert!(right.x > left.x + CONTENT_WIDTH / 2.0 - 1.0);
}

#[test]
fn a_wrapped_flex_line_splits_its_items_side_by_side() {
    // Two lines of two items, 500pt each: the second line starts at 500pt
    // and runs past the end of the page.
    let out = render(
        &format!(
            "{LINES} #f {{ display: flex; flex-wrap: wrap }} #f > div {{ width: 50%; box-sizing: border-box }}"
        ),
        &format!(
            "<div id=f><div>{}</div><div>{}</div><div>{}</div><div>{}</div></div>",
            blocks("a", 25),
            blocks("b", 25),
            blocks("c", 25),
            blocks("d", 25)
        ),
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert_eq!(out.page_count, 2);
    assert!(label_pages(&out, "a", 25).iter().all(|page| *page == 0));
    assert!(label_pages(&out, "b", 25).iter().all(|page| *page == 0));
    let (c, d) = (label_pages(&out, "c", 25), label_pages(&out, "d", 25));
    assert_eq!(c, d);
    assert_eq!((c[0], c[24]), (0, 1));
}

#[test]
fn a_column_break_never_cuts_a_table_row() {
    // Three rows of four lines. Balancing two columns on lines alone would
    // cut the second row in half (6 + 6 lines); rows stay whole instead.
    let row = |r: usize| {
        let lines = |cell: &str| {
            (1..=4)
                .map(|l| format!("[{cell}{r}-{l}]"))
                .collect::<Vec<_>>()
                .join("<br>")
        };
        format!("<tr><td>{}</td><td>{}</td></tr>", lines("x"), lines("y"))
    };
    let out = render(
        "#m { column-count: 2; column-gap: 20pt }
         table { border-collapse: collapse; width: 100% }
         td { padding: 0; line-height: 20pt; font-size: 8pt; orphans: 1; widows: 1 }",
        &format!(
            "<div id=m><table>{}{}{}</table></div>",
            row(1),
            row(2),
            row(3)
        ),
    );
    assert_eq!(out.page_count, 1);
    let page = &pages(&out)[0];
    let column_width = (CONTENT_WIDTH - 20.0) / 2.0;
    for r in 1..=3 {
        let first = page.find(&format!("[x{r}-1]")).expect("first line");
        let last = page.find(&format!("[x{r}-4]")).expect("last line");
        assert_close(first.x, last.x, "one row, one column");
        assert_close(
            last.baseline - first.baseline,
            60.0,
            "four consecutive lines",
        );
        let neighbour = page.find(&format!("[y{r}-1]")).expect("second cell");
        assert_close(
            neighbour.baseline,
            first.baseline,
            "cells of a row stay level",
        );
        assert!(neighbour.x - first.x < column_width, "same column");
    }
    // The table does continue in the second column.
    let (top, bottom) = (
        page.find("[x1-1]").expect("row 1"),
        page.find("[x3-1]").expect("row 3"),
    );
    assert!(bottom.x > top.x + column_width - 1.0, "row 3 in column 2");
}

#[test]
fn math_functions_size_grid_tracks() {
    let out = render(
        "#g { display: grid; grid-template-columns: calc(100% - 100pt) minmax(calc(40pt + 60pt), 1fr) }
         #g > div { height: 10pt }",
        "<div id=g><div id=a></div><div id=b></div></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let page = &pages(&out)[0];
    let (a, b) = (page.element("a").unwrap(), page.element("b").unwrap());
    assert_close(a.width, CONTENT_WIDTH - 100.0, "calc() column");
    assert_close(b.width, 100.0, "minmax() column");
    assert_close(b.x, a.x + a.width, "second column follows the first");
}

// ---- tagged PDF over every layout mode and effect ----

/// A two-page document that uses grid, wrapped flex, columns, a table row
/// split across pages with a repeated footer, the paint effects,
/// hyphenation and right-to-left text.
fn everything() -> String {
    let cell = |name: &str| {
        (1..=30)
            .map(|i| format!("[{name}{i}]"))
            .collect::<Vec<_>>()
            .join("<br>")
    };
    format!(
        "<!doctype html><html lang=\"en\"><head><title>Everything</title><style>{BASE_CSS}
         #grid {{ display: grid; grid-template-columns: 1fr calc(50% - 10pt); gap: 10pt }}
         #wrap {{ display: flex; flex-wrap: wrap }} #wrap > div {{ width: 60% }}
         #cols {{ column-count: 2 }}
         #fx {{ transform: rotate(2deg); opacity: 0.5; overflow: hidden; box-shadow: 2pt 2pt 4pt #0008;
                border-radius: 4pt; background: #eef }}
         #fx span {{ background: #fc0 }}
         #hy {{ width: 60pt; hyphens: auto }}
         td {{ border: 1pt solid #888; line-height: 20pt; vertical-align: top }}
         </style></head><body>
         <h1>[title]</h1>
         <div id=grid><p>[g1]</p><p>[g2]</p><p>[g3]</p></div>
         <div id=wrap><div>[w1]</div><div>[w2]</div></div>
         <div id=cols><p>[c1]</p><p>[c2]</p><p>[c3]</p><p>[c4]</p></div>
         <div id=fx><p>[fx1] <span>[fx2]</span></p></div>
         <p id=hy>[hy] extraordinarily</p>
         <p dir=rtl>[rtl] \u{5e9}\u{5dc}\u{5d5}\u{5dd}</p>
         <table><tbody><tr><td>{}</td><td>{}</td></tr></tbody>
         <tfoot><tr><td>[foot]</td><td></td></tr></tfoot></table>
         </body></html>",
        cell("x"),
        cell("y"),
    )
}

#[test]
fn a_tagged_pdf_holds_every_layout_mode_and_effect() {
    use reasyprint::{DateTime, Options, PdfA, PdfVariant, Renderer, TagTrace};

    let options = Options {
        pdf_variant: PdfVariant::archival(PdfA::A2a).with_ua1(),
        creation_date: Some(DateTime {
            year: 2026,
            month: 3,
            day: 1,
            hour: 9,
            minute: 30,
            second: 0,
            utc_offset_minutes: Some(0),
        }),
        ..options()
    };
    let out = Renderer::new()
        .render(&everything(), &options)
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(out.page_count >= 2, "the table row runs over a page end");
    // A transparency group cannot hold tagged content: the renderer says
    // how it painted the opacity instead. Nothing else is reported.
    assert_eq!(out.warnings.len(), 1, "{:?}", out.warnings);
    assert!(out.warnings[0].contains("opacity"), "{:?}", out.warnings);

    // Every piece of text is in the structure tree exactly once, in
    // document order, whatever lays it out and wherever it is painted.
    let structure = out.structure.as_deref().expect("structure with trace");
    let text: String = structure
        .iter()
        .flat_map(TagTrace::walk)
        .map(|element| element.text.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let mut labels: Vec<String> = [
        "title", "g1", "g2", "g3", "w1", "w2", "c1", "c2", "c3", "c4", "fx1", "fx2", "hy", "rtl",
    ]
    .iter()
    .map(|label| format!("[{label}]"))
    .collect();
    // Table cells are read one after the other.
    labels.extend((1..=30).map(|i| format!("[x{i}]")));
    labels.extend((1..=30).map(|i| format!("[y{i}]")));
    labels.push("[foot]".to_string());
    let mut from = 0;
    for label in &labels {
        assert_eq!(
            text.matches(label.as_str()).count(),
            1,
            "{label} in: {text}"
        );
        let at = text[from..]
            .find(label.as_str())
            .unwrap_or_else(|| panic!("{label} is out of order in: {text}"));
        from += at;
    }
}

#[test]
fn the_same_document_renders_untagged_without_warnings() {
    let out = reasyprint::Renderer::new()
        .render(&everything(), &options())
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    assert!(out.page_count >= 2);
}
