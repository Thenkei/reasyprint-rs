//! Box layout: block flow, inline content, flexbox, tables and positioning.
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

// ---- block flow ----

#[test]
fn blocks_fill_their_container_and_stack() {
    let out = render(
        "div { height: 30pt } #b { width: 50%; margin-left: 10pt; padding: 5pt; border: 2pt solid }",
        "<div id=a></div><div id=b></div><div id=c></div>",
    );
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert_close(a.x, MARGIN, "a starts at the page margin");
    assert_close(a.y, MARGIN, "a starts at the top");
    assert_close(a.width, CONTENT_WIDTH, "a fills the content width");
    assert_close(b.x, MARGIN + 10.0, "b margin-left");
    assert_close(b.y, MARGIN + 30.0, "b below a");
    // Content-box sizing: 50% + padding + border.
    assert_close(b.width, CONTENT_WIDTH / 2.0 + 14.0, "b width");
    assert_close(b.height, 30.0 + 14.0, "b height");
    assert_close(c.y, b.y + b.height, "c below b");
}

#[test]
fn border_box_sizing_includes_padding_and_border() {
    let out = render(
        "#a { box-sizing: border-box; width: 200pt; height: 60pt; padding: 10pt; border: 5pt solid }",
        "<div id=a></div>",
    );
    let a = element(&out, "a");
    assert_close(a.width, 200.0, "width");
    assert_close(a.height, 60.0, "height");
}

#[test]
fn vertical_margins_collapse() {
    let out = render(
        "div { height: 10pt } #a { margin-bottom: 30pt } #b { margin-top: 12pt }
         #wrap { height: auto; margin-top: 8pt } #inner { margin-top: 25pt } #neg { margin-top: -4pt }",
        "<div id=a></div><div id=b></div><div id=wrap><div id=inner></div></div><div id=neg></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(
        b.y - (a.y + a.height),
        30.0,
        "siblings: the larger margin wins",
    );
    // The first child's margin collapses through its parent.
    let (wrap, inner) = (element(&out, "wrap"), element(&out, "inner"));
    assert_close(
        wrap.y,
        inner.y,
        "parent and first child share their top edge",
    );
    assert_close(
        wrap.y - (b.y + b.height),
        25.0,
        "parent/child: the larger margin wins",
    );
    let neg = element(&out, "neg");
    assert_close(
        neg.y - (inner.y + inner.height),
        -4.0,
        "negative margins pull up",
    );
}

#[test]
fn padding_prevents_margin_collapse() {
    let out = render(
        "#wrap { padding-top: 1pt; margin-top: 8pt } #inner { margin-top: 25pt; height: 10pt }",
        "<div id=wrap><div id=inner></div></div>",
    );
    let (wrap, inner) = (element(&out, "wrap"), element(&out, "inner"));
    assert_close(wrap.y, MARGIN + 8.0, "own margin only");
    assert_close(inner.y, wrap.y + 1.0 + 25.0, "child margin stays inside");
}

#[test]
fn auto_margins_center_a_block() {
    let out = render(
        "#a { width: 100pt; height: 10pt; margin: 0 auto }",
        "<div id=a></div>",
    );
    assert_close(
        element(&out, "a").x,
        MARGIN + (CONTENT_WIDTH - 100.0) / 2.0,
        "centered",
    );
}

#[test]
fn min_and_max_sizes_clamp() {
    let out = render(
        "#a { width: 500pt; max-width: 120pt; height: 5pt; min-height: 40pt } #b { width: 10pt; min-width: 60pt; height: 5pt }",
        "<div id=a></div><div id=b></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.width, 120.0, "max-width");
    assert_close(a.height, 40.0, "min-height");
    assert_close(b.width, 60.0, "min-width");
}

// ---- inline content ----

#[test]
fn text_sits_on_a_line_grid() {
    let out = render("", "<p>first</p><p>second</p>");
    let page = &pages(&out)[0];
    let (first, second) = (page.find("first").unwrap(), page.find("second").unwrap());
    assert_close(first.x, MARGIN, "starts at the left margin");
    assert_close(
        second.baseline - first.baseline,
        20.0,
        "one line-height apart",
    );
    assert_close(first.font_size, 10.0, "font size");
    // The baseline is centered in the line box by half-leading: with DejaVu's
    // ascent of 0.928em and descent of 0.236em, (20 - 11.64) / 2 + 9.28.
    assert_close(first.baseline, MARGIN + 4.18 + 9.28, "baseline position");
}

#[test]
fn text_wraps_and_aligns() {
    let words = "word ".repeat(60);
    let out = render(
        "#l { text-align: left } #c { text-align: center } #r { text-align: right } div { width: 200pt }",
        &format!("<div id=l>{words}</div><div id=c>abc</div><div id=r>abc</div>"),
    );
    let page = &pages(&out)[0];
    let lines: Vec<_> = page
        .texts
        .iter()
        .filter(|t| t.text.contains("word"))
        .collect();
    assert!(lines.len() > 3, "long text wraps onto several lines");
    assert!(
        lines.iter().all(|t| t.width <= 200.05),
        "no line exceeds the box"
    );
    assert!(
        lines.iter().all(|t| !t.text.ends_with(' ')),
        "trailing spaces are dropped"
    );
    let centered = page
        .texts
        .iter()
        .filter(|t| t.text == "abc")
        .collect::<Vec<_>>();
    assert_close(
        centered[0].x + centered[0].width / 2.0,
        MARGIN + 100.0,
        "centered text",
    );
    assert_close(
        centered[1].x + centered[1].width,
        MARGIN + 200.0,
        "right-aligned text",
    );
}

#[test]
fn justified_lines_fill_the_measure_except_the_last() {
    let words = "lorem ipsum dolor sit amet ".repeat(12);
    let out = render(
        "p { width: 220pt; text-align: justify }",
        &format!("<p>{words}</p>"),
    );
    let lines: Vec<_> = pages(&out)[0].texts.iter().collect();
    assert!(lines.len() >= 3);
    for line in &lines[..lines.len() - 1] {
        assert_close(line.width, 220.0, "justified line width");
    }
    assert!(
        lines.last().unwrap().width < 219.0,
        "the last line keeps its natural width"
    );
}

#[test]
fn forced_breaks_nowrap_and_emergency_wrapping() {
    let out = render(
        "div { width: 60pt } #nowrap { white-space: nowrap } #any { overflow-wrap: anywhere }",
        "<div id=br>one<br>two</div><div id=nowrap>aaaa bbbb cccc dddd</div><div id=any>abcdefghijklmnopqrstuvwxyz</div>",
    );
    let page = &pages(&out)[0];
    let (one, two) = (page.find("one").unwrap(), page.find("two").unwrap());
    assert_close(two.baseline - one.baseline, 20.0, "<br> starts a new line");
    assert_close(
        element(&out, "nowrap").height,
        20.0,
        "nowrap keeps one line",
    );
    let pieces: Vec<_> = page
        .texts
        .iter()
        .filter(|t| "abcdefghijklmnopqrstuvwxyz".contains(t.text.as_str()) && !t.text.is_empty())
        .collect();
    assert!(
        pieces.len() >= 3,
        "an unbreakable word is split when allowed: {pieces:?}"
    );
    assert!(pieces.iter().all(|t| t.width <= 60.05));
    assert_eq!(
        pieces.iter().map(|t| t.text.as_str()).collect::<String>(),
        "abcdefghijklmnopqrstuvwxyz"
    );
}

#[test]
fn white_space_collapses_across_elements() {
    let out = render("", "<p>  a   <b> b </b>\n  c  </p>");
    assert_eq!(pages(&out)[0].text(), "a b c");
    let pre = render(
        "pre { font: 10pt/20pt Test; margin: 0 }",
        "<pre>a  b\n  c</pre>",
    );
    let page = &pages(&pre)[0];
    assert_eq!(page.texts[0].text, "a  b");
    assert_eq!(page.texts[1].text, "  c");
}

#[test]
fn text_transform_letter_spacing_and_font_size() {
    let out = render(
        "#u { text-transform: uppercase } #s { letter-spacing: 2pt } #big { font-size: 20pt }",
        "<p id=u>shout</p><p><span id=n>abcd</span></p><p><span id=s>abcd</span></p><p id=big>big</p>",
    );
    let page = &pages(&out)[0];
    assert!(page.find("SHOUT").is_some());
    let texts: Vec<_> = page.texts.iter().filter(|t| t.text == "abcd").collect();
    assert_close(
        texts[1].width - texts[0].width,
        4.0 * 2.0,
        "letter-spacing after each letter",
    );
    assert_close(page.find("big").unwrap().font_size, 20.0, "font-size");
}

#[test]
fn inline_blocks_and_vertical_align() {
    let out = render(
        "span { display: inline-block; width: 30pt; height: 40pt } #m { vertical-align: middle; height: 10pt }",
        "<p id=p>x<span id=a></span><span id=m></span></p>",
    );
    let (p, a, m) = (element(&out, "p"), element(&out, "a"), element(&out, "m"));
    // A 40pt box on the baseline makes the line taller than the 20pt grid.
    assert!(
        p.height > 40.0,
        "line grows to hold the inline-block: {}",
        p.height
    );
    let baseline = pages(&out)[0].find("x").unwrap().baseline;
    assert_close(
        a.y + a.height,
        baseline,
        "an empty inline-block sits on the baseline",
    );
    assert!(
        m.x >= a.x + a.width - 0.05,
        "inline-blocks flow left to right"
    );
    // `middle` centers the box half an x-height above the baseline
    // (DejaVu Sans: x-height 0.547em, so 2.73pt at 10pt).
    assert_close(
        m.y + m.height / 2.0,
        baseline - 2.73,
        "vertical-align: middle",
    );
}

// ---- lists ----

#[test]
fn list_markers_sit_outside_the_content() {
    let out = render(
        "ul, ol { margin: 0; padding-left: 30pt }",
        "<ul><li>alpha</li></ul><ol start=4><li>beta</li><li value=9>gamma</li><li>delta</li></ol>",
    );
    let page = &pages(&out)[0];
    let alpha = page.find("alpha").unwrap();
    assert_close(
        alpha.x,
        MARGIN + 30.0,
        "item text starts after the list padding",
    );
    let bullet = page.find("\u{2022}").expect("disc marker");
    assert!(
        bullet.x + bullet.width <= alpha.x + 0.05,
        "marker ends before the text"
    );
    assert_close(
        bullet.baseline,
        alpha.baseline,
        "marker shares the first line",
    );
    let text = page.text();
    assert!(
        text.contains("4.") && text.contains("9.") && text.contains("10."),
        "{text}"
    );
}

// ---- flexbox ----

#[test]
fn pseudo_elements_of_a_flex_container_are_flex_items() {
    // A table-of-contents entry: the title at the start, the page number
    // generated by `::after` at the end (css-flexbox-1 §4).
    let out = render(
        "a { display: flex; justify-content: space-between; width: 200pt }
         a::before { content: '>' } a::after { content: '42' }",
        "<a id=a>Title</a>",
    );
    let page = &pages(&out)[0];
    let a = element(&out, "a");
    let number = page.find("42").expect("the page number is painted");
    assert_eq!(
        number.text, "42",
        "a text run of its own, not glued to the title"
    );
    assert_close(
        number.x + number.width,
        a.x + a.width,
        "the number ends at the right edge",
    );
    let before = page.find(">").expect("::before is painted");
    assert_close(before.x, a.x, "::before starts at the left edge");
    let title = page.find("Title").expect("the title");
    assert!(title.x > before.x + before.width - 0.05 && title.x + title.width < number.x);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn pseudo_elements_of_a_grid_container_are_grid_items() {
    let out = render(
        "div { display: grid; grid-template-columns: 50pt 50pt 50pt }
         div::before { content: 'A' } div::after { content: 'C' }",
        "<div id=g>B</div>",
    );
    let page = &pages(&out)[0];
    let g = element(&out, "g");
    for (text, column) in [("A", 0.0), ("B", 1.0), ("C", 2.0)] {
        let t = page.find(text).expect("painted");
        assert_close(t.x, g.x + 50.0 * column, text);
    }
}

#[test]
fn flex_items_share_space_by_factor() {
    let out = render(
        "#f { display: flex; width: 400pt } #a { flex: 1 } #b { flex: 3 } #c { flex: none; width: 40pt } #f div { height: 10pt }",
        "<div id=f><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert_close(a.width, 90.0, "1 share of 360");
    assert_close(b.width, 270.0, "3 shares of 360");
    assert_close(c.width, 40.0, "flex: none keeps its width");
    assert_close(b.x, a.x + 90.0, "items follow each other");
    assert_close(
        c.x + c.width,
        MARGIN + 400.0,
        "last item ends at the container edge",
    );
}

#[test]
fn flex_gap_justify_and_align() {
    let out = render(
        "#f { display: flex; width: 300pt; height: 100pt; gap: 10pt; justify-content: space-between; align-items: center }
         #f div { width: 50pt } #a { height: 20pt } #b { height: 60pt } #c { height: 20pt; align-self: flex-end }",
        "<div id=f><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    let (f, a, b, c) = (
        element(&out, "f"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    assert_close(a.x, f.x, "first item at the start");
    assert_close(c.x + c.width, f.x + 300.0, "last item at the end");
    assert_close(b.x + b.width / 2.0, f.x + 150.0, "middle item centered");
    assert_close(a.y, f.y + 40.0, "align-items: center");
    assert_close(b.y, f.y + 20.0, "align-items: center");
    assert_close(c.y + c.height, f.y + 100.0, "align-self: flex-end");
}

#[test]
fn flex_items_stretch_and_shrink() {
    let out = render(
        "#f { display: flex; width: 200pt } #a { width: 150pt; height: 50pt } #b { width: 150pt } #c { width: 150pt; flex-shrink: 0 }",
        "<div id=f><div id=a></div><div id=b></div></div><div id=f style='margin-top:5pt'><div id=c></div></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.width, 100.0, "items shrink equally to fit");
    assert_close(b.width, 100.0, "items shrink equally to fit");
    assert_close(b.height, 50.0, "items stretch to the line height");
    assert_close(
        element(&out, "c").width,
        150.0,
        "flex-shrink: 0 keeps the width",
    );
}

#[test]
fn flex_column_and_auto_margins() {
    let out = render(
        "#f { display: flex; flex-direction: column; height: 200pt; width: 100pt } #a { height: 30pt } #b { height: 40pt; margin: auto 0 } #c { height: 30pt }",
        "<div id=f><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    let (f, a, b, c) = (
        element(&out, "f"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    assert_close(a.y, f.y, "first item at the top");
    assert_close(
        c.y + c.height,
        f.y + 200.0,
        "auto margins push the last item down",
    );
    assert_close(
        b.y,
        f.y + 30.0 + 50.0,
        "the free space is split around the auto margins",
    );
    assert_close(a.width, 100.0, "column items stretch across");
}

// ---- tables ----

#[test]
fn fixed_table_layout_uses_declared_widths() {
    let out = render(
        "table { table-layout: fixed; width: 400pt; border-spacing: 0 } td { padding: 0 }",
        "<table><colgroup><col style='width:100pt'><col style='width:60pt'><col></colgroup>
         <tr><td id=a>a</td><td id=b>b</td><td id=c>c</td></tr><tr><td id=d colspan=2>d</td><td>e</td></tr></table>",
    );
    let (a, b, c, d) = (
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
        element(&out, "d"),
    );
    assert_close(a.width, 100.0, "first column");
    assert_close(b.width, 60.0, "second column");
    assert_close(c.width, 240.0, "the last column takes the rest");
    assert_close(d.width, 160.0, "a spanning cell covers both columns");
    assert_close(d.y, a.y + a.height, "second row below the first");
    assert_close(c.x + c.width, MARGIN + 400.0, "columns fill the table");
}

#[test]
fn auto_table_layout_follows_content() {
    let out = render(
        "table { border-spacing: 0 } td { padding: 0 2pt }",
        "<table id=t><tr><td id=a>short</td><td id=b>a considerably longer cell</td></tr></table>",
    );
    let (t, a, b) = (element(&out, "t"), element(&out, "a"), element(&out, "b"));
    assert!(b.width > 2.0 * a.width, "wider content gets a wider column");
    assert_close(
        t.width,
        a.width + b.width,
        "an auto table shrinks to its content",
    );
    assert_close(a.height, 20.0, "one line per row");
}

/// Max-content widths of the two cells of `collapsed_two_columns`, measured
/// with no border and no padding.
fn bare_cell_widths() -> (f32, f32) {
    let out = render(
        "table { border-spacing: 0 } td { padding: 0 }",
        "<table><tr><td id=a>Short label</td><td id=b>Another cell value</td></tr></table>",
    );
    (element(&out, "a").width, element(&out, "b").width)
}

const COLLAPSED: &str =
    "table { border-collapse: collapse } td { border: 1pt solid; padding: 4pt 8pt }";

#[test]
fn collapsed_auto_table_keeps_cells_that_fit_on_one_line() {
    let out = render(
        COLLAPSED,
        "<table id=t><tr><td id=a>Short label</td><td id=b>Another cell value</td></tr>
         <tr><td id=c>x</td><td id=d>y</td></tr></table>",
    );
    let (wa, wb) = bare_cell_widths();
    let (t, a, b, c) = (
        element(&out, "t"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    // One line: 20pt line + 2 × 4pt padding + the top and bottom borders.
    assert_close(a.height, 30.0, "first cell on one line");
    assert_close(b.height, 30.0, "second cell on one line");
    // One border per shared edge: the second column and the second row do
    // not repeat the border their neighbour already draws.
    assert_close(
        a.width,
        wa + 16.0 + 2.0,
        "first column: content, padding, both borders",
    );
    assert_close(
        b.width,
        wb + 16.0 + 1.0,
        "second column: the shared border is not repeated",
    );
    assert_close(b.x, a.x + a.width, "columns abut");
    assert_close(c.y, a.y + a.height, "rows abut");
    assert_close(
        c.height,
        29.0,
        "second row: the shared top border is not repeated",
    );
    assert_close(
        t.width,
        wa + wb + 2.0 * 16.0 + 3.0,
        "the table shrinks to its content plus three vertical borders",
    );
}

#[test]
fn collapsed_fixed_table_lays_cells_out_at_their_column_width() {
    let (wa, _) = bare_cell_widths();
    // A content-box width exactly that of the text: fits on one line only if
    // layout counts the same borders as the column sizing.
    let css = format!(
        "{COLLAPSED} table {{ table-layout: fixed; width: 400pt }} td {{ width: {wa}pt }} #b {{ width: auto }}"
    );
    let out = render(
        &css,
        "<table><tr><td id=x>x</td><td id=b>y</td></tr>
         <tr><td>z</td><td id=a>Short label</td></tr></table>",
    );
    let (x, b, a) = (element(&out, "x"), element(&out, "b"), element(&out, "a"));
    assert_close(x.width, wa + 16.0 + 2.0, "first column from the first row");
    assert_close(b.width, 400.0 - x.width, "second column takes the rest");
    assert_close(a.height, 29.0, "text that fits stays on one line");
}

#[test]
fn collapsed_table_intrinsic_width_matches_its_layout() {
    // A float shrinks to the table's measured width; that must be the width
    // the table then lays itself out at.
    let out = render(
        &format!("{COLLAPSED} #f {{ float: left }}"),
        "<div id=f><table id=t><tr><td>Short label</td><td>Another cell value</td></tr></table></div>",
    );
    let (f, t) = (element(&out, "f"), element(&out, "t"));
    assert_close(f.width, t.width, "the float wraps the table exactly");
}

/// A 2×2 collapsed table, cells `a b` over `c d`, for the outer-border tests.
const GRID_2X2: &str = "<table id=t><tr><td id=a>a</td><td id=b>b</td></tr>\
                        <tr><td id=c>c</td><td id=d>d</td></tr></table>";

/// `css` with the table's border written on the outer cell edges instead,
/// as `outer` (a `border` value) on every side that touches the table edge.
fn with_outer_cell_borders(css: &str, outer: &str) -> String {
    format!(
        "{css} #a {{ border-top: {outer}; border-left: {outer} }}
         #b {{ border-top: {outer}; border-right: {outer} }}
         #c {{ border-bottom: {outer}; border-left: {outer} }}
         #d {{ border-bottom: {outer}; border-right: {outer} }}"
    )
}

/// Renders the same document twice and requires the same PDF bytes.
#[track_caller]
fn assert_same_pdf(css: &str, other: &str, what: &str) {
    let (one, two) = (render(css, GRID_2X2), render(other, GRID_2X2));
    assert!(one.pdf == two.pdf, "{what}: the PDFs differ");
}

#[test]
fn collapsed_table_border_is_drawn_once_by_the_outer_cells() {
    // The table's 2pt border wins over the cells' 1pt on the outer edges.
    let css = format!("{COLLAPSED} table {{ border: 2pt solid }}");
    let out = render(&css, GRID_2X2);
    let (t, a, b, c) = (
        element(&out, "t"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    // The table box takes no space for its own border: the cells start at
    // its edge, and its size is that of the cell grid.
    assert_close(a.x, t.x, "first column at the table's left edge");
    assert_close(a.y, t.y, "first row at the table's top edge");
    assert_close(t.width, a.width + b.width, "table as wide as its columns");
    assert_close(t.height, a.height + c.height, "table as tall as its rows");
    // Row 1: 2pt table border on top, 1pt shared border below.
    assert_close(a.height, 20.0 + 8.0 + 2.0 + 1.0, "first row");
    // Row 2: no top border (drawn by row 1), 2pt table border below.
    assert_close(c.height, 20.0 + 8.0 + 2.0, "second row");
    // What is painted: exactly the cells with the resolved borders, nothing
    // more for the table.
    assert_same_pdf(
        &css,
        &with_outer_cell_borders(COLLAPSED, "2pt solid"),
        "the table's border is painted by the cells only",
    );
}

#[test]
fn collapsed_table_border_of_equal_width_is_drawn_once() {
    let css = format!("{COLLAPSED} table {{ border: 1pt solid }}");
    let out = render(&css, GRID_2X2);
    let (t, a) = (element(&out, "t"), element(&out, "a"));
    assert_close(a.x, t.x, "no separate table border to the left");
    assert_close(a.height, 20.0 + 8.0 + 1.0 + 1.0, "one 1pt border on top");
    // On a tie the cell's border wins: the output is that of a table
    // without a border of its own.
    assert_same_pdf(&css, COLLAPSED, "a 1pt table border adds nothing");
}

#[test]
fn collapsed_border_conflicts_follow_width_then_style() {
    // Same width: double beats solid, so the table's style wins the outer
    // edges; solid beats dashed, so the cells' style does.
    let double = format!("{COLLAPSED} table {{ border: 1pt double }}");
    assert_same_pdf(
        &double,
        &with_outer_cell_borders(COLLAPSED, "1pt double"),
        "a double table border wins over solid cells",
    );
    let dashed = format!("{COLLAPSED} table {{ border: 1pt dashed }}");
    assert_same_pdf(&dashed, COLLAPSED, "solid cells win over a dashed table");
    // The wider border wins whichever box it comes from: a thin table
    // border loses to thicker cells.
    let thick = "table { border-collapse: collapse; border: 1pt solid }
                 td { border: 3pt solid; padding: 4pt 8pt }";
    let out = render(thick, GRID_2X2);
    assert_close(
        element(&out, "a").height,
        20.0 + 8.0 + 3.0 + 3.0,
        "3pt cell borders, no table border",
    );
}

#[test]
fn hidden_table_border_suppresses_the_outer_cell_borders() {
    let css = format!("{COLLAPSED} table {{ border-style: hidden }}");
    let out = render(&css, GRID_2X2);
    let (t, a, b, c) = (
        element(&out, "t"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    assert_close(a.height, 20.0 + 8.0 + 1.0, "only the shared border below");
    assert_close(c.height, 20.0 + 8.0, "no border at all on the second row");
    assert_close(a.x, t.x, "no border to the left of the first column");
    assert_close(t.width, a.width + b.width, "table as wide as its columns");
    assert_same_pdf(
        &css,
        &with_outer_cell_borders(COLLAPSED, "none"),
        "outer borders are suppressed, inner ones kept",
    );
}

#[test]
fn collapsed_shared_edge_keeps_the_wider_border() {
    // The cell below declares the wider border on the shared edge: it wins,
    // and is drawn by the cell above as before (one border per edge).
    let css = format!("{COLLAPSED} #c {{ border-top: 3pt solid }}");
    let out = render(&css, GRID_2X2);
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert_close(a.height, 20.0 + 8.0 + 1.0 + 3.0, "row 1 draws the 3pt edge");
    assert_close(b.height, a.height, "the row shares that height");
    assert_close(c.height, 20.0 + 8.0 + 1.0, "row 2 does not repeat it");
    // A hidden side suppresses the shared border on both cells: the same
    // output as removing it from both.
    assert_same_pdf(
        &format!("{COLLAPSED} #c {{ border-top-style: hidden }}"),
        &format!("{COLLAPSED} #a {{ border-bottom: none }} #c {{ border-top: none }}"),
        "no border between a and c",
    );
    // The row keeps its height from b, whose bottom border is not hidden;
    // c has no top border.
    let out = render(
        &format!("{COLLAPSED} #c {{ border-top-style: hidden }}"),
        GRID_2X2,
    );
    assert_close(element(&out, "c").height, 20.0 + 8.0 + 1.0, "c, no top");
}

/// A collapsed table with a 2pt border over 1pt cells, for the tests of
/// grid slots that no cell covers.
const BORDERED: &str = "table { border-collapse: collapse; border: 2pt solid }
     td { border: 1pt solid; padding: 4pt 8pt }
     td.hole { border: none; padding: 0 }";

/// Renders `html` (a table with missing slots) and `filled` (the same table
/// with an empty cell in each missing slot, carrying only the table's
/// border on its outer edges), and requires the same PDF bytes: the table's
/// border is drawn along the missing slots, once, where the cell would
/// have drawn it.
#[track_caller]
fn assert_holes_drawn_like(html: &str, filled: &str, what: &str) {
    let (one, two) = (render(BORDERED, html), render(BORDERED, filled));
    assert!(one.pdf == two.pdf, "{what}: the PDFs differ");
}

#[test]
fn collapsed_table_border_runs_along_short_rows() {
    // A short middle row: the table's right edge over the missing slot.
    assert_holes_drawn_like(
        "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr>
         <tr><td>d</td><td>e</td></tr></table>",
        "<table><tr><td>a</td><td>b</td></tr>
         <tr><td>c</td><td class=hole style='border-right: 2pt solid'></td></tr>
         <tr><td>d</td><td>e</td></tr></table>",
        "right edge of a short row",
    );
    // A short first row: top and right edges.
    assert_holes_drawn_like(
        "<table><tr><td>a</td></tr><tr><td>b</td><td>c</td></tr></table>",
        "<table><tr><td>a</td>
         <td class=hole style='border-top: 2pt solid; border-right: 2pt solid'></td></tr>
         <tr><td>b</td><td>c</td></tr></table>",
        "top and right edges over a short first row",
    );
}

#[test]
fn collapsed_table_border_runs_under_a_short_last_row() {
    // Two missing slots in the last row: one run along the bottom edge,
    // which also takes the right edge.
    assert_holes_drawn_like(
        "<table><tr><td>a</td><td>b</td><td>c</td></tr><tr><td>d</td></tr></table>",
        "<table><tr><td>a</td><td>b</td><td>c</td></tr>
         <tr><td>d</td><td class=hole style='border-bottom: 2pt solid'></td>
         <td class=hole style='border-bottom: 2pt solid; border-right: 2pt solid'></td></tr></table>",
        "bottom edge under the missing slots",
    );
    // Geometry: the table is exactly its grid, and the short row has the
    // height its cell gives it.
    let out = render(
        BORDERED,
        "<table id=t><tr><td id=a>a</td><td id=b>b</td></tr><tr><td id=c>c</td></tr></table>",
    );
    let (t, a, b, c) = (
        element(&out, "t"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    assert_close(t.width, a.width + b.width, "table as wide as its columns");
    assert_close(t.height, a.height + c.height, "table as tall as its rows");
    assert_close(c.height, 20.0 + 8.0 + 2.0, "c: 2pt bottom edge, no top");
}

#[test]
fn collapsed_table_border_runs_along_a_slot_left_by_a_row_span() {
    // `a` spans both rows; the second row has no cell, so its slot in the
    // last column touches the right and bottom edges.
    assert_holes_drawn_like(
        "<table><tr><td rowspan=2>a</td><td>b</td></tr><tr></tr></table>",
        "<table><tr><td rowspan=2>a</td><td>b</td></tr>
         <tr><td class=hole style='border-right: 2pt solid; border-bottom: 2pt solid'></td></tr></table>",
        "right and bottom edges of a slot next to a row span",
    );
}

#[test]
fn missing_slots_draw_nothing_without_a_table_border() {
    // Without a table border, or with a hidden one, a missing slot is an
    // empty cell without borders: nothing is drawn along it.
    let short = "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td></tr></table>";
    let filled =
        "<table><tr><td>a</td><td>b</td></tr><tr><td>c</td><td class=hole></td></tr></table>";
    let cells = "table { border-collapse: collapse }
                 td { border: 1pt solid; padding: 4pt 8pt } td.hole { border: none; padding: 0 }";
    for table in ["", "table { border: 2pt hidden }"] {
        let css = format!("{cells} {table}");
        let (one, two) = (render(&css, short), render(&css, filled));
        assert!(
            one.pdf == two.pdf,
            "`{table}`: nothing drawn along the slot"
        );
    }
}

#[test]
fn a_short_row_with_a_table_border_still_splits_across_pages() {
    // The border along the missing slot paginates like an empty cell: the
    // row splits, its cell's lines going on side by side with nothing else.
    let lines: String = (1..=60).map(|i| format!("line {i}<br>")).collect();
    let html =
        format!("<table><tr><td>a</td><td>b</td></tr><tr><td id=long>{lines}</td></tr></table>");
    let out = render(BORDERED, &html);
    assert_eq!(out.page_count, 2, "the short row splits");
    let pages = pages(&out);
    assert!(pages[0].text().contains("line 1 "), "{}", pages[0].text());
    assert!(pages[1].text().contains("line 60"), "{}", pages[1].text());
    let filled = format!(
        "<table><tr><td>a</td><td>b</td></tr>
         <tr><td>{lines}</td><td class=hole style='border-right: 2pt solid; border-bottom: 2pt solid'></td></tr></table>"
    );
    assert!(
        out.pdf == render(BORDERED, &filled).pdf,
        "split like the same row with an empty cell"
    );
}

/// Collapsed cells, `th` included, for the row and row group tests.
const COLLAPSED_CELLS: &str = "table { border-collapse: collapse }
     td, th { border: 1pt solid; padding: 4pt 8pt; font-weight: normal }";

/// Renders `html` with `css` and with `drawn` (the same borders written on
/// the cells that draw them), and requires the same PDF bytes: the borders
/// of rows and row groups reach the page through the cells only.
#[track_caller]
fn assert_drawn_by_cells(html: &str, css: &str, drawn: &str, what: &str) {
    let one = render(&format!("{COLLAPSED_CELLS} {css}"), html);
    let two = render(&format!("{COLLAPSED_CELLS} {drawn}"), html);
    assert!(one.pdf == two.pdf, "{what}: the PDFs differ");
}

const ROWS_2X2: &str = "<table id=t><tr id=r1><td id=a>a</td><td id=b>b</td></tr>\
                        <tr id=r2><td id=c>c</td><td id=d>d</td></tr></table>";

#[test]
fn collapsed_row_borders_are_drawn_by_their_cells() {
    // The row's 3pt bottom border wins over the cells' 1pt and is drawn by
    // the cells above the line; the row box itself draws nothing.
    let css = "#r1 { border-bottom: 3pt solid }";
    assert_drawn_by_cells(
        ROWS_2X2,
        css,
        "#a, #b { border-bottom: 3pt solid }",
        "row border on the shared line",
    );
    let out = render(&format!("{COLLAPSED_CELLS} {css}"), ROWS_2X2);
    let (a, c) = (element(&out, "a"), element(&out, "c"));
    assert_close(a.height, 20.0 + 8.0 + 1.0 + 3.0, "row 1 draws the 3pt line");
    assert_close(c.height, 20.0 + 8.0 + 1.0, "row 2 does not repeat it");
    // A thinner row border loses to the cells: nothing changes.
    assert_drawn_by_cells(
        ROWS_2X2,
        "#r1 { border: 0.5pt solid }",
        "",
        "thin row border",
    );
    // A row's left and right borders lie on the table's edges.
    assert_drawn_by_cells(
        ROWS_2X2,
        "#r2 { border-left: 2pt double; border-right: 2pt double }",
        "#c { border-left: 2pt double } #d { border-right: 2pt double }",
        "row border on the table's edges",
    );
}

#[test]
fn hidden_row_border_suppresses_the_cell_borders_along_it() {
    assert_drawn_by_cells(
        ROWS_2X2,
        "#r1 { border-bottom-style: hidden }",
        "#a, #b { border-bottom: none } #c, #d { border-top: none }",
        "hidden row border",
    );
}

#[test]
fn collapsed_row_group_borders_separate_header_and_body() {
    let html = "<table><thead><tr><th>Name</th><th>Value</th></tr></thead>\
                <tbody><tr><td>a</td><td>1</td></tr><tr><td>b</td><td>2</td></tr></tbody></table>";
    // The usual ways to rule the header off, all drawn by the header cells.
    for css in [
        "thead tr { border-bottom: 2pt solid }",
        "thead { border-bottom: 2pt solid }",
        "tbody { border-top: 2pt solid }",
    ] {
        assert_drawn_by_cells(html, css, "th { border-bottom: 2pt solid }", css);
    }
    // On the table's edge a row group border competes with the table's.
    assert_drawn_by_cells(
        html,
        "table { border: 1pt solid } tbody { border-left: 3pt solid }",
        "table { border: 1pt solid } td:first-child { border-left: 3pt solid }",
        "row group border wins over a thinner table border",
    );
    assert_drawn_by_cells(
        html,
        "table { border: 3pt solid } tbody { border-left: 2pt solid }",
        "table { border: 3pt solid }",
        "a wider table border wins over the row group's",
    );
}

#[test]
fn a_spanning_cell_resolves_its_border_against_each_column() {
    // `s` spans both columns above `c` (3pt top) and `d` (1pt): the line
    // resolves to 3pt over c and 1pt over d. A cell draws one border per
    // side, so c and d draw their own and s draws none below.
    let html = "<table><tr><td id=s colspan=2>s</td></tr>\
                <tr><td id=c>c</td><td id=d>d</td></tr></table>";
    let css = "#c { border-top: 3pt solid }";
    assert_drawn_by_cells(
        html,
        css,
        "#c { border-top: 3pt solid } #s { border-bottom: none }",
        "per-column line",
    );
    let out = render(&format!("{COLLAPSED_CELLS} {css}"), html);
    let (s, c, d) = (element(&out, "s"), element(&out, "c"), element(&out, "d"));
    assert_close(s.height, 20.0 + 8.0 + 1.0, "s draws only its top");
    assert_close(c.height, 20.0 + 8.0 + 3.0 + 1.0, "c draws its 3pt top");
    assert_close(d.height, c.height, "d shares the row height");
    // When the line resolves to one border all along, the spanning cell
    // draws it, as before.
    assert_drawn_by_cells(
        html,
        "#c, #d { border-top: 3pt solid }",
        "#s { border-bottom: 3pt solid }",
        "uniform line drawn by the spanning cell",
    );
}

#[test]
fn a_repeated_header_keeps_its_resolved_row_border() {
    let rows: String = (1..=60)
        .map(|i| format!("<tr><td>row {i}</td><td>{i}</td></tr>"))
        .collect();
    let html = format!(
        "<table><thead><tr><th>Name</th><th>Value</th></tr></thead><tbody>{rows}</tbody></table>"
    );
    let css = format!("{COLLAPSED_CELLS} thead tr {{ border-bottom: 2pt solid }}");
    let out = render(&css, &html);
    assert!(out.page_count >= 2, "the table splits");
    let pages = pages(&out);
    assert!(pages[1].text().contains("Name"), "the header repeats");
    assert_drawn_by_cells(
        &html,
        "thead tr { border-bottom: 2pt solid }",
        "th { border-bottom: 2pt solid }",
        "repeated header with its row border",
    );
}

#[test]
fn table_cells_align_vertically_and_share_row_height() {
    let out = render(
        "table { border-spacing: 0; width: 300pt } td { padding: 0 } #tall { height: 80pt } .m { vertical-align: middle } .b { vertical-align: bottom } .t { vertical-align: top }",
        "<table><tr><td id=tall class=t>T</td><td id=mid class=m>M</td><td id=bot class=b>B</td></tr></table>",
    );
    let page = &pages(&out)[0];
    let (tall, mid, bot) = (
        element(&out, "tall"),
        element(&out, "mid"),
        element(&out, "bot"),
    );
    assert_close(mid.height, 80.0, "cells share the row height");
    assert_close(bot.height, 80.0, "cells share the row height");
    let (t, m, b) = (
        page.find("T").unwrap(),
        page.find("M").unwrap(),
        page.find("B").unwrap(),
    );
    assert_close(
        m.baseline - t.baseline,
        30.0,
        "middle: half of the free 60pt",
    );
    assert_close(
        b.baseline - t.baseline,
        60.0,
        "bottom: all of the free 60pt",
    );
    assert_close(tall.y, mid.y, "same row");
}

#[test]
fn table_spans_are_clamped_as_html_does() {
    // Found by tests/fuzz.rs: `colspan=70000` built a 70 000-column grid,
    // and a one-page table took a second to lay out.
    let table = |colspan: &str, rowspan: &str| {
        format!(
            "<table><tr><td colspan={colspan} rowspan={rowspan}>a</td><td>b</td></tr>\
             <tr><td>c</td></tr></table>"
        )
    };
    let css = "table { border-collapse: collapse } td { border: 1pt solid }";
    let same = |one: &str, two: &str, what: &str| {
        assert!(render(css, one).pdf == render(css, two).pdf, "{what}");
    };
    same(
        &table("70000", "1"),
        &table("1000", "1"),
        "colspan stops at 1000",
    );
    same(
        &table("2", "999999"),
        &table("2", "65534"),
        "rowspan stops at 65534",
    );
    same(&table("0", "0"), &table("1", "1"), "zero spans one");
    same(&table("x", "-3"), &table("1", "1"), "invalid spans one");
    let started = std::time::Instant::now();
    render(css, &table("70000", "70000"));
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "a clamped span lays out quickly: {:?}",
        started.elapsed()
    );
}

// ---- positioning ----

#[test]
fn absolute_boxes_use_their_positioned_ancestor() {
    let out = render(
        "#rel { position: relative; width: 200pt; height: 100pt; margin: 30pt; border: 4pt solid }
         #br { position: absolute; right: 0; bottom: 0; width: 20pt; height: 10pt }
         #fill { position: absolute; inset: 10pt }
         #tl { position: absolute; top: 5pt; left: 7pt; width: 1pt; height: 1pt }",
        "<div id=rel><div id=br></div><div id=fill></div></div><div id=tl></div>",
    );
    let (rel, br, fill, tl) = (
        element(&out, "rel"),
        element(&out, "br"),
        element(&out, "fill"),
        element(&out, "tl"),
    );
    // The containing block is the padding box: inside the 4pt border.
    assert_close(br.x + br.width, rel.x + rel.width - 4.0, "right: 0");
    assert_close(br.y + br.height, rel.y + rel.height - 4.0, "bottom: 0");
    assert_close(fill.x, rel.x + 4.0 + 10.0, "inset left");
    assert_close(fill.width, 200.0 - 20.0, "inset stretches the width");
    assert_close(fill.height, 100.0 - 20.0, "inset stretches the height");
    // Without a positioned ancestor: the page content area.
    assert_close(tl.x, MARGIN + 7.0, "page-relative left");
    assert_close(tl.y, MARGIN + 5.0, "page-relative top");
}

#[test]
fn a_positioned_body_contains_its_absolute_descendants() {
    let out = render(
        "body { position: relative; padding: 10pt; border: 2pt solid }
         #flow { height: 100pt }
         #tr { position: absolute; top: 10pt; right: 0; width: 60pt; height: 12pt }
         #bl { position: absolute; bottom: 5pt; left: 3pt; width: 10pt; height: 10pt }
         #static { position: absolute; width: 4pt; height: 4pt }
         #rel { position: relative; margin-left: 50pt; height: 10pt }
         #nested { position: absolute; top: 1pt; left: 2pt; width: 3pt; height: 3pt }",
        "<div id=tr></div><div id=flow></div><div id=static></div><div id=bl></div>
         <div id=rel><div id=nested></div></div>",
    );
    // The containing block is the body's padding box, inside the 2pt border.
    let (left, top) = (MARGIN + 2.0, MARGIN + 2.0);
    let right = MARGIN + CONTENT_WIDTH - 2.0;
    // Body content: the 100pt block and the 10pt relative one.
    let bottom = top + 10.0 + 100.0 + 10.0 + 10.0;
    let tr = element(&out, "tr");
    assert_close(tr.x + tr.width, right, "right: 0");
    assert_close(tr.y, top + 10.0, "top: 10pt");
    let bl = element(&out, "bl");
    assert_close(bl.x, left + 3.0, "left: 3pt");
    assert_close(bl.y + bl.height, bottom - 5.0, "bottom: 5pt");
    let st = element(&out, "static");
    assert_close(st.x, left + 10.0, "static position: x");
    assert_close(st.y, top + 10.0 + 100.0, "static position: y");
    // A positioned descendant of the body stays the nearer containing block.
    let (rel, nested) = (element(&out, "rel"), element(&out, "nested"));
    assert_close(nested.x, rel.x + 2.0, "nested left");
    assert_close(nested.y, rel.y + 1.0, "nested top");
}

#[test]
fn a_positioned_root_contains_its_absolute_descendants() {
    let out = render(
        "html { position: relative; border: 3pt solid }
         #flow { height: 40pt }
         #a { position: absolute; top: 0; left: 0; width: 5pt; height: 5pt }
         #b { position: absolute; bottom: 0; right: 0; width: 5pt; height: 5pt }",
        "<div id=flow></div><div id=a></div><div id=b></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.x, MARGIN + 3.0, "inside the root border: x");
    assert_close(a.y, MARGIN + 3.0, "inside the root border: y");
    assert_close(b.x + b.width, MARGIN + CONTENT_WIDTH - 3.0, "right: 0");
    assert_close(b.y + b.height, MARGIN + 3.0 + 40.0, "bottom: 0");
}

#[test]
fn relative_offsets_do_not_move_siblings() {
    let out = render(
        "div { height: 20pt } #a { position: relative; top: 15pt; left: 9pt }",
        "<div id=a></div><div id=b></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.y, MARGIN + 15.0, "shifted down");
    assert_close(a.x, MARGIN + 9.0, "shifted right");
    assert_close(b.y, MARGIN + 20.0, "the next box ignores the offset");
}

#[test]
fn floats_sit_beside_the_line() {
    let out = render(
        "#f { float: right; width: 80pt; height: 20pt } p { width: 300pt }",
        "<p><span id=f></span>text</p>",
    );
    let f = element(&out, "f");
    assert_close(f.x + f.width, MARGIN + 300.0, "floated to the right edge");
    assert_close(f.y, MARGIN, "at the top of its line");
}

#[test]
fn a_float_before_a_block_does_not_push_it_down() {
    // A float followed by white space and a block: the float leaves the
    // flow, so the block starts at the top of the container, beside it.
    const PNG: &str = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR42mM4Y2wMRAwQCgAj6gTJMR+zyAAAAABJRU5ErkJggg==";
    for float in [
        "<div id=f style='float: right; width: 28pt; height: 28pt'></div>".to_string(),
        format!("<img id=f alt='' src='{PNG}' style='float: right; width: 28pt; height: 28pt'>"),
    ] {
        let out = render(
            "h1 { margin: 0; font: 10pt/20pt Test }",
            &format!(
                "<header id=h>{float}\n<h1 id=t>Title {}</h1>\n<p id=p>After</p></header>",
                "word ".repeat(40)
            ),
        );
        let (h, t, f) = (element(&out, "h"), element(&out, "t"), element(&out, "f"));
        assert_close(f.y, h.y, "the float is at the top");
        assert_close(f.x + f.width, h.x + h.width, "on the right");
        assert_close(
            t.y,
            h.y,
            &format!("the heading is not pushed down by {float}"),
        );
        for text in &pages(&out)[0].texts {
            if text.baseline < f.y + f.height {
                assert!(
                    text.x + text.width <= f.x + 0.05,
                    "{text:?} runs under the float"
                );
            }
        }
        // Text does not wrap around a float beyond the block it starts in
        // (a documented approximation): the next paragraph starts below the
        // heading, or at the float's bottom if the heading is shorter.
        let p = element(&out, "p");
        let below = (t.y + t.height).max(f.y + f.height);
        assert!(p.y >= t.y + t.height - 0.05 && p.y <= below + 0.05, "{p:?}");
    }
}

#[test]
fn a_float_does_not_grow_the_heading_beside_it() {
    // CSS 2.1 §10.6.3: a block that is not a formatting context root does
    // not grow to contain its floats. One line of 20pt beside a 28pt float
    // keeps a 20pt heading; the next box is kept clear of the float, at its
    // own margin when that is lower (the corpus form had both 1pt lower).
    for (margin, expected) in [(12.0, 20.0 + 12.0), (4.0, 28.0)] {
        let out = render(
            &format!(
                "h1 {{ margin: 0 0 {margin}pt; font: 10pt/20pt Test }} p {{ margin: 0; font: 10pt/20pt Test }}"
            ),
            "<header id=h><div id=f style='float: right; width: 28pt; height: 28pt'></div>\n\
             <h1 id=t>Title</h1><p id=p>After</p></header>",
        );
        let (h, t, p) = (element(&out, "h"), element(&out, "t"), element(&out, "p"));
        assert_close(t.height, 20.0, "the heading keeps the height of its line");
        assert_close(
            p.y - h.y,
            expected,
            &format!("next box, heading margin {margin}pt"),
        );
        assert_close(h.height, expected + 20.0, "the header holds both");
    }
    // A float taller than everything after it is still contained by the
    // block flow that holds it.
    let out = render(
        "h1 { margin: 0; font: 10pt/20pt Test } #after { margin: 0 }",
        "<header id=h><div id=f style='float: right; width: 28pt; height: 50pt'></div>\n\
         <h1 id=t>Title</h1></header><div id=after>x</div>",
    );
    let (h, after) = (element(&out, "h"), element(&out, "after"));
    assert_close(h.height, 50.0, "the header contains the float");
    assert_close(after.y, h.y + 50.0, "the next block starts below it");
}

#[test]
fn generated_content_and_counters() {
    let out = render(
        "body { counter-reset: section } h2 { counter-increment: section; font: 10pt/20pt Test; margin: 0 }
         h2::before { content: counter(section, upper-roman) \". \" } p::after { content: \" [\" attr(data-ref) \"]\" }",
        "<h2>One</h2><h2>Two</h2><h2>Three</h2><p data-ref=A7>See</p>",
    );
    let text = pages(&out)[0].text();
    assert!(
        text.contains("I. One") && text.contains("II. Two") && text.contains("III. Three"),
        "{text}"
    );
    assert!(text.contains("See [A7]"), "{text}");
}

#[test]
fn custom_properties_cascade() {
    let out = render(
        ":root { --w: 120pt } #a { width: var(--w); height: 10pt } #b { --w: 40pt } #b div { width: var(--w); height: 10pt } #c { width: var(--missing, 77pt); height: 10pt }",
        "<div id=a></div><div id=b><div id=inner></div></div><div id=c></div>",
    );
    assert_close(element(&out, "a").width, 120.0, "root value");
    assert_close(
        element(&out, "inner").width,
        40.0,
        "overridden on an ancestor",
    );
    assert_close(element(&out, "c").width, 77.0, "fallback value");
}

#[test]
fn border_longhands_apply_to_one_side() {
    let output = render(
        "#a { border: 1pt solid black; border-left-width: 10pt; border-top-style: none;
              border-bottom-width: 4pt; border-bottom-color: red; width: 100pt; height: 20pt }",
        "<div id=a></div>",
    );
    assert!(output.warnings.is_empty(), "{:?}", output.warnings);
    let a = pages(&output)[0].element("a").unwrap().clone();
    // Left 10pt + content 100pt + right 1pt; no top border, content 20pt, bottom 4pt.
    assert_close(a.width, 111.0, "width");
    assert_close(a.height, 24.0, "height");
}

#[test]
fn separated_tables_draw_no_row_or_row_group_borders() {
    // CSS 2.1 §17.6.1: in the separated model, rows, row groups, columns
    // and column groups cannot have borders.
    let html = "<table><thead><tr><th>h</th></tr></thead>\
                <tbody><tr><td>a</td></tr><tr><td>b</td></tr></tbody></table>";
    let plain = render("td, th { border: 1pt solid }", html);
    for css in [
        "tr { border: 3pt solid red }",
        "thead { border-bottom: 2pt solid }",
        "tbody { border: 2pt dashed blue }",
    ] {
        let out = render(&format!("td, th {{ border: 1pt solid }} {css}"), html);
        assert!(
            out.pdf == plain.pdf,
            "{css}: a row or group border was drawn"
        );
    }
}
