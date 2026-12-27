//! Bidirectional text: `direction`, `unicode-bidi`, the `dir` attribute and
//! the reordering of right-to-left runs (UAX #9).
//!
//! The bundled DejaVu Sans covers Hebrew and Arabic. A text run of the trace
//! holds its characters in logical order whatever its direction; what the
//! tests read is where runs and boxes end up. Glyph order inside a run and
//! Arabic joining are covered by unit tests next to the code.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output, TextTrace};

const RIGHT_EDGE: f32 = MARGIN + CONTENT_WIDTH;

/// The runs of the first page in paint order.
fn runs(output: &Output) -> &[TextTrace] {
    &pages(output)[0].texts
}

fn run<'o>(output: &'o Output, text: &str) -> &'o TextTrace {
    runs(output)
        .iter()
        .find(|run| run.text == text)
        .unwrap_or_else(|| panic!("no run `{text}` among {:?}", texts(output)))
}

fn texts(output: &Output) -> Vec<&str> {
    runs(output).iter().map(|run| run.text.as_str()).collect()
}

fn right(run: &TextTrace) -> f32 {
    run.x + run.width
}

fn boxes(output: &Output, id: &str) -> Vec<BoxTrace> {
    pages(output)[0]
        .boxes
        .iter()
        .filter(|b| b.id == id)
        .cloned()
        .collect()
}

fn element(output: &Output, id: &str) -> BoxTrace {
    let found = boxes(output, id);
    assert_eq!(found.len(), 1, "one fragment for #{id}");
    found[0].clone()
}

// ---- reordering ----

#[test]
fn a_hebrew_phrase_keeps_its_place_in_an_english_sentence() {
    let out = render("", "<p>abc שלום עולם def</p>");
    // Three runs, in reading order and from left to right.
    assert_eq!(texts(&out), ["abc ", "שלום עולם", " def"]);
    let (before, hebrew, after) = (&runs(&out)[0], &runs(&out)[1], &runs(&out)[2]);
    assert_close(before.x, MARGIN, "the sentence starts at the left");
    assert_close(hebrew.x, right(before), "Hebrew follows `abc `");
    assert_close(after.x, right(hebrew), "`def` follows the Hebrew");
}

#[test]
fn right_to_left_words_run_leftwards() {
    // Each word in its own box to see where it lands: the first word of the
    // phrase is the rightmost.
    let out = render(
        "",
        "<p>abc <span id=a>שלום</span> <span id=b>עולם</span> def</p>",
    );
    let (first, second) = (element(&out, "a"), element(&out, "b"));
    assert!(first.x > second.x + second.width, "{first:?} {second:?}");
    assert!(second.x > run(&out, "abc ").x);
    assert!(first.x + first.width < run(&out, " def").x + 0.01);
}

#[test]
fn a_right_to_left_paragraph_starts_at_the_right() {
    let out = render("", "<p dir=rtl>שלום עולם, abc 123!</p>");
    // Reading order is kept in the page content.
    assert_eq!(texts(&out), ["שלום עולם, ", "abc 123", "!"]);
    assert_eq!(pages(&out)[0].text(), "שלום עולם, abc 123 !");
    let (hebrew, latin, mark) = (&runs(&out)[0], &runs(&out)[1], &runs(&out)[2]);
    assert_close(right(hebrew), RIGHT_EDGE, "right-aligned by default");
    assert_close(right(latin), hebrew.x, "Latin to the left of the Hebrew");
    // The final punctuation takes the paragraph's direction: far left.
    assert_close(right(mark), latin.x, "`!` at the left end");
}

#[test]
fn european_numbers_stay_left_to_right() {
    let out = render("", "<p dir=rtl>מחיר 1,234.50 שקל</p>");
    assert_eq!(texts(&out), ["מחיר ", "1,234.50", " שקל"]);
    let (label, number, unit) = (&runs(&out)[0], &runs(&out)[1], &runs(&out)[2]);
    assert_close(right(label), RIGHT_EDGE, "label at the right");
    assert_close(right(number), label.x, "number in the middle, as one run");
    assert_close(right(unit), number.x, "unit at the left");

    // The same digits measure the same in a left-to-right paragraph: the
    // run was not reversed.
    let plain = render("", "<p>1,234.50</p>");
    assert_close(number.width, runs(&plain)[0].width, "number width");
}

#[test]
fn arabic_is_shaped_as_joined_text() {
    // Joined forms are narrower than the isolated letters set side by side.
    let joined = render("", "<p dir=rtl>بببب</p>");
    let apart = render("", "<p dir=rtl>ب ب ب ب</p>");
    let space = {
        let two = render("", "<p>a a</p>");
        let one = render("", "<p>a</p>");
        runs(&two)[0].width - 2.0 * runs(&one)[0].width
    };
    let isolated = runs(&apart)[0].width - 3.0 * space;
    assert!(
        runs(&joined)[0].width < isolated - 1.0,
        "{} vs {isolated}",
        runs(&joined)[0].width
    );
}

#[test]
fn long_right_to_left_text_wraps_in_reading_order() {
    let words = "אחת שתיים שלוש ארבע חמש שש שבע שמונה תשע עשר";
    let out = render("p { width: 100pt }", &format!("<p dir=rtl>{words}</p>"));
    let lines = runs(&out);
    assert_eq!(lines.len(), 3);
    for (index, line) in lines.iter().enumerate() {
        assert_close(
            right(line),
            MARGIN + 100.0,
            "every line ends at the right edge",
        );
        assert_close(
            line.baseline,
            lines[0].baseline + 20.0 * index as f32,
            "line grid",
        );
        assert!(line.x >= MARGIN - 0.01);
    }
    let read: Vec<&str> = lines.iter().map(|line| line.text.trim()).collect();
    assert_eq!(read.join(" "), words);
}

#[test]
fn justified_right_to_left_lines_fill_the_measure() {
    let words = "אחת שתיים שלוש ארבע חמש שש שבע שמונה תשע עשר";
    let out = render(
        "p { width: 100pt; text-align: justify }",
        &format!("<p dir=rtl>{words}</p>"),
    );
    let lines = runs(&out);
    assert_close(lines[0].x, MARGIN, "first line reaches the left edge");
    assert_close(right(&lines[0]), MARGIN + 100.0, "and the right edge");
    // The last line is not justified: it is aligned to the start, the right.
    let last = lines.last().unwrap();
    assert_close(right(last), MARGIN + 100.0, "last line at the right");
    assert!(last.x > MARGIN + 5.0);
}

// ---- direction and alignment ----

#[test]
fn start_and_end_follow_the_direction() {
    let css = "p { width: 200pt } .rtl { direction: rtl }";
    let at = |style: &str, class: &str| {
        let out = render(css, &format!("<p class='{class}' style='{style}'>abc</p>"));
        let run = runs(&out)[0].clone();
        (run.x - MARGIN, right(&run) - MARGIN)
    };
    assert_close(at("", "").0, 0.0, "ltr default: left");
    assert_close(at("", "rtl").1, 200.0, "rtl default: right");
    assert_close(at("text-align: start", "rtl").1, 200.0, "rtl start: right");
    assert_close(at("text-align: end", "rtl").0, 0.0, "rtl end: left");
    assert_close(at("text-align: end", "").1, 200.0, "ltr end: right");
    assert_close(at("text-align: left", "rtl").0, 0.0, "left is physical");
    assert_close(at("text-align: right", "").1, 200.0, "right is physical");
    let centered = at("text-align: center", "rtl");
    assert_close(centered.0, 200.0 - centered.1, "centered");
}

#[test]
fn text_indent_applies_at_the_start_of_the_line() {
    let out = render(
        "p { width: 200pt; text-indent: 30pt }",
        "<p dir=rtl>אחת שתיים</p>",
    );
    assert_close(
        right(&runs(&out)[0]),
        MARGIN + 170.0,
        "indented from the right",
    );
}

#[test]
fn unbreakable_right_to_left_text_overflows_to_the_left() {
    let out = render(
        "p { width: 40pt; white-space: nowrap }",
        "<p dir=rtl>אחת שתיים שלוש ארבע</p>",
    );
    let line = &runs(&out)[0];
    assert_close(right(line), MARGIN + 40.0, "anchored at the right");
    assert!(line.x < MARGIN);
}

#[test]
fn dir_auto_takes_the_direction_of_the_first_strong_character() {
    let out = render("", "<p dir=auto>שלום abc</p><p dir=auto>abc שלום</p>");
    assert_close(
        right(run(&out, "שלום ")),
        RIGHT_EDGE,
        "Hebrew first: right-to-left",
    );
    assert_close(run(&out, "abc ").x, MARGIN, "Latin first: left-to-right");
}

#[test]
fn plaintext_resolves_the_paragraph_direction_from_its_text() {
    let out = render(
        "p { unicode-bidi: plaintext }",
        "<p>שלום abc</p><p>abc שלום</p>",
    );
    assert_close(right(run(&out, "שלום ")), RIGHT_EDGE, "Hebrew first");
    assert_close(run(&out, "abc ").x, MARGIN, "Latin first");
}

// ---- unicode-bidi on inline boxes ----

#[test]
fn bidi_override_reverses_a_span_in_place() {
    let plain = render("", "<p>abc <span>def</span> ghi</p>");
    let out = render(
        "span { unicode-bidi: bidi-override; direction: rtl }",
        "<p>abc <span>def</span> ghi</p>",
    );
    // Same runs at the same places as without the override: only the glyphs
    // inside `def` are mirrored, and the text is still read `def`.
    assert_eq!(texts(&out), ["abc ", "def", " ghi"]);
    assert_close(
        run(&out, "def").x,
        right(run(&out, "abc ")),
        "def after abc",
    );
    assert_close(
        run(&out, " ghi").x,
        run(&plain, " ghi").x,
        "ghi at the same place",
    );
    // `<bdo dir=rtl>` is the HTML spelling of the same thing.
    let bdo = render("", "<p>abc <bdo dir=rtl>def</bdo> ghi</p>");
    assert_eq!(texts(&bdo), ["abc ", "def", " ghi"]);
}

#[test]
fn an_embedding_sets_the_direction_of_its_neutral_characters() {
    // Inside a right-to-left embedding the Latin words keep their order but
    // the trailing punctuation moves to the left of them.
    let out = render(
        "span { unicode-bidi: embed; direction: rtl }",
        "<p>abc <span>def ghi!</span> jkl</p>",
    );
    assert_eq!(texts(&out), ["abc ", "def ghi", "!", " jkl"]);
    let (words, mark) = (run(&out, "def ghi"), run(&out, "!"));
    assert_close(mark.x, right(run(&out, "abc ")), "`!` comes first visually");
    assert_close(words.x, right(mark), "then the words");
    assert_close(run(&out, " jkl").x, right(words), "then the rest");
}

#[test]
fn an_isolate_does_not_leak_its_direction() {
    // Without isolation the number would join the Hebrew before it and move
    // to its left; `<bdi>` keeps it after, where the sentence puts it.
    let out = render("", "<p>User <bdi>שלום</bdi> 3 posts</p>");
    let (name, count) = (run(&out, "שלום"), run(&out, " 3 posts"));
    assert_close(count.x, right(name), "the count follows the name");

    let leaking = render("", "<p>User שלום 3 posts</p>");
    let count = runs(&leaking)
        .iter()
        .find(|run| run.text.contains('3'))
        .unwrap();
    let name = runs(&leaking)
        .iter()
        .find(|run| run.text.contains("שלום"))
        .unwrap();
    assert!(
        count.x < name.x,
        "plain text: the number is drawn before the name"
    );
}

// ---- boxes ----

#[test]
fn an_inline_box_follows_its_reordered_content() {
    let out = render(
        "span { padding: 0 4pt; background: yellow }",
        "<p dir=rtl>טקסט <span id=s>קופסה English בפנים</span> סוף</p>",
    );
    let s = element(&out, "s");
    // The box wraps its three runs, padding included, between its neighbours.
    let inside: Vec<&TextTrace> = runs(&out)
        .iter()
        .filter(|run| ["קופסה ", "English", " בפנים"].contains(&run.text.as_str()))
        .collect();
    assert_eq!(inside.len(), 3);
    let left = inside.iter().map(|run| run.x).fold(f32::MAX, f32::min);
    let right_most = inside.iter().map(|run| right(run)).fold(f32::MIN, f32::max);
    assert_close(s.x, left - 4.0, "left padding");
    assert_close(s.x + s.width, right_most + 4.0, "right padding");
    assert_close(
        right(run(&out, "טקסט ")),
        RIGHT_EDGE,
        "text before, at the right",
    );
    assert_close(
        run(&out, "טקסט ").x,
        s.x + s.width,
        "the box is to its left",
    );
}

#[test]
fn reordering_can_split_an_inline_box() {
    // The span holds `def ` and the first Hebrew word; the second Hebrew
    // word, outside the span, is drawn between them.
    let out = render("", "<p>abc <span id=s>def שלום</span> עולם ghi</p>");
    let fragments = boxes(&out, "s");
    assert_eq!(fragments.len(), 2, "{fragments:?}");
    let outside = run(&out, " עולם");
    let (first, second) = (&fragments[0], &fragments[1]);
    assert!(first.x + first.width <= outside.x + 0.01);
    assert!(second.x >= right(outside) - 0.01);
}

#[test]
fn atomic_boxes_take_part_in_the_reordering() {
    let out = render(
        "i { display: inline-block; width: 20pt; height: 10pt }",
        "<p dir=rtl>אחת <i id=box></i> שתיים</p>",
    );
    let atomic = element(&out, "box");
    assert!(atomic.x + atomic.width <= run(&out, "אחת ").x + 0.01);
    assert!(atomic.x >= right(run(&out, " שתיים")) - 0.01);
}

#[test]
fn list_markers_sit_on_the_right_of_right_to_left_items() {
    let out = render("", "<ul dir=rtl><li id=item>אחת</li></ul>");
    let item = element(&out, "item");
    // The list's start padding is on the right, the marker beyond it.
    assert_close(item.x, MARGIN, "no padding on the left");
    assert_close(item.x + item.width, RIGHT_EDGE - 30.0, "40px on the right");
    assert_close(
        right(run(&out, "אחת")),
        item.x + item.width,
        "text at the item's right",
    );
    let marker = runs(&out)
        .iter()
        .find(|run| run.text.contains('•'))
        .unwrap();
    assert_close(
        marker.x,
        item.x + item.width,
        "marker outside, on the right",
    );
}

// ---- tables and flex rows ----

#[test]
fn right_to_left_table_columns_start_at_the_right() {
    let out = render(
        "td { padding: 0 } table { border-spacing: 0 }",
        "<div dir=rtl><table id=t><tr><td id=a>אחת</td><td id=b>שתיים</td><td id=c>x</td></tr>\
         <tr><td id=d colspan=2>ארבע</td><td id=e>y</td></tr></table></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let (t, a, b, c) = (
        element(&out, "t"),
        element(&out, "a"),
        element(&out, "b"),
        element(&out, "c"),
    );
    // The shrink-to-fit table itself sits at the right of its
    // right-to-left container.
    assert_close(t.x + t.width, RIGHT_EDGE, "table against the right edge");
    assert_close(a.x + a.width, t.x + t.width, "first cell on the right");
    assert_close(b.x + b.width, a.x, "second cell to its left");
    assert_close(c.x + c.width, b.x, "third cell further left");
    let (d, e) = (element(&out, "d"), element(&out, "e"));
    assert_close(d.x, b.x, "the span covers the first two columns");
    assert_close(d.x + d.width, a.x + a.width, "from the right");
    assert_close(e.x, c.x, "the last cell under the third column");
}

#[test]
fn a_right_to_left_table_mirrors_its_left_to_right_twin() {
    // The same table, written in the other order, gives the same geometry
    // when its columns are declared in reverse: widths, spacing, collapsed
    // borders with different widths on each side, and fixed layout.
    // (Text in a right-to-left cell aligns right: the fixed table, whose
    // cells are wider than their text, centers it to compare columns only.)
    for css in [
        "table { border-spacing: 3pt } td { border: 1pt solid; padding: 2pt 6pt }",
        "table { border-collapse: collapse } td { border: 1pt solid; padding: 2pt 6pt }
         .w { border-left-width: 3pt; border-right-width: 2pt }",
        "table { table-layout: fixed; width: 300pt; border-collapse: collapse }
         td { border: 1pt solid; text-align: center } col.n { width: 40pt }",
    ] {
        let rtl = render(
            css,
            "<div dir=rtl><table><col class=n><col>\
             <tr><td class=w>alpha</td><td>be</td></tr></table></div>",
        );
        let ltr = render(
            css,
            "<table style='margin-left: auto'><col><col class=n>\
             <tr><td>be</td><td class=w>alpha</td></tr></table>",
        );
        let boxes = |out: &Output| -> Vec<(f32, f32)> {
            pages(out)[0]
                .texts
                .iter()
                .map(|run| (run.x, run.width))
                .collect()
        };
        let (mut r, mut l) = (boxes(&rtl), boxes(&ltr));
        r.sort_by(|p, q| p.0.total_cmp(&q.0));
        l.sort_by(|p, q| p.0.total_cmp(&q.0));
        assert_eq!(r.len(), l.len(), "{css}");
        for (p, q) in r.iter().zip(&l) {
            assert_close(p.0, q.0, css);
        }
    }
}

#[test]
fn equal_collapsed_borders_go_to_the_cell_nearer_the_row_start() {
    // css-tables-3: between two borders of the same width and style, the
    // one of the cell nearer the start wins; in rtl that is the right one.
    let rtl = render(
        "table { border-collapse: collapse } td { border: 2pt solid }
         #a { border-left-color: red } #b { border-right-color: blue }",
        "<table dir=rtl><tr><td id=a>a</td><td id=b>b</td></tr></table>",
    );
    let red_wins = render(
        "table { border-collapse: collapse } td { border: 2pt solid }
         #a { border-left-color: red } #b { border-right-color: red }",
        "<table dir=rtl><tr><td id=a>a</td><td id=b>b</td></tr></table>",
    );
    assert!(rtl.pdf == red_wins.pdf, "the first cell's border is drawn");
}

#[test]
fn right_to_left_flex_rows_start_at_the_right() {
    let out = render(
        ".f { display: flex; gap: 4pt } .f div { width: 30pt; height: 10pt }",
        "<div class=f dir=rtl><div id=a></div><div id=b></div><div id=c style='order: -1'></div></div>",
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert_close(
        c.x + c.width,
        RIGHT_EDGE,
        "order -1 comes first, at the right",
    );
    assert_close(a.x + a.width, c.x - 4.0, "then a, with the gap");
    assert_close(b.x + b.width, a.x - 4.0, "then b");
}

#[test]
fn row_reverse_in_rtl_runs_left_to_right() {
    let out = render(
        ".f { display: flex; flex-direction: row-reverse } .f div { width: 30pt; height: 10pt }",
        "<div class=f dir=rtl><div id=a></div><div id=b></div></div>",
    );
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.x, MARGIN, "first item at the left");
    assert_close(b.x, a.x + a.width, "second to its right");
}

#[test]
fn justify_content_keywords_in_rtl_rows() {
    let x = |justify: &str, direction: &str, reverse: bool| -> f32 {
        let out = render(
            &format!(
                ".f {{ display: flex; justify-content: {justify}; flex-direction: {} }}
                 #a {{ width: 30pt; height: 10pt }}",
                if reverse { "row-reverse" } else { "row" }
            ),
            &format!("<div class=f dir={direction}><div id=a></div></div>"),
        );
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        element(&out, "a").x
    };
    let (left, right) = (MARGIN, RIGHT_EDGE - 30.0);
    // flex-start follows the main axis, start the text direction, left the page.
    for (justify, direction, reverse, expected) in [
        ("flex-start", "rtl", false, right),
        ("flex-end", "rtl", false, left),
        ("start", "rtl", false, right),
        ("end", "rtl", false, left),
        ("left", "rtl", false, left),
        ("right", "rtl", false, right),
        ("normal", "rtl", false, right),
        ("flex-start", "rtl", true, left),
        ("start", "rtl", true, right),
        ("left", "rtl", true, left),
        ("start", "ltr", true, left),
        ("flex-start", "ltr", true, right),
        ("right", "ltr", true, right),
    ] {
        let reverse_name = if reverse { "row-reverse" } else { "row" };
        let got = x(justify, direction, reverse);
        assert!(
            (got - expected).abs() < 0.05,
            "{justify} in {direction} {reverse_name}: expected {expected}, got {got}"
        );
    }
}

#[test]
fn wrapped_rtl_flex_lines_each_start_at_the_right() {
    let out = render(
        ".f { display: flex; flex-wrap: wrap; width: 70pt; margin-left: auto }
         .f div { width: 30pt; height: 10pt }",
        "<div class=f dir=rtl><div id=a></div><div id=b></div><div id=c></div></div>",
    );
    let (a, b, c) = (element(&out, "a"), element(&out, "b"), element(&out, "c"));
    assert_close(a.x + a.width, RIGHT_EDGE, "a first, at the right");
    assert_close(b.x + b.width, a.x, "b to its left");
    assert_close(
        c.x + c.width,
        RIGHT_EDGE,
        "c starts the second line at the right",
    );
    assert!(c.y > a.y);
}

#[test]
fn rtl_flex_columns_align_items_to_the_right() {
    let out = render(
        ".f { display: flex; flex-direction: column; align-items: flex-start }
         .f div { width: 30pt; height: 10pt }",
        "<div class=f dir=rtl><div id=a></div></div>",
    );
    let a = element(&out, "a");
    assert_close(a.x + a.width, RIGHT_EDGE, "cross start is the right");
}

#[test]
fn grids_under_dir_rtl_are_mirrored_without_warning() {
    let out = render(
        ".g { display: grid; grid-template-columns: 30pt 30pt }",
        "<div class=g dir=rtl><div id=a>a</div><div id=b>b</div></div>",
    );
    assert!(element(&out, "a").x > element(&out, "b").x);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

// ---- limits ----

#[test]
fn vertical_writing_modes_are_reported() {
    let out = render("p { writing-mode: vertical-rl }", "<p>abc</p>");
    let warnings = out.warnings.join("\n");
    assert!(warnings.contains("vertical writing modes"), "{warnings}");
    let out = render("p { writing-mode: horizontal-tb }", "<p>abc</p>");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn left_to_right_documents_are_untouched() {
    // Accents, typographic punctuation and spaces beyond U+0590 do not
    // switch a paragraph to the bidi path: one run, placed as ever.
    let out = render("", "<p>Résumé — «\u{202f}12\u{a0}€\u{202f}» “fin”</p>");
    assert_eq!(runs(&out).len(), 1);
    assert_close(runs(&out)[0].x, MARGIN, "at the left");
}

// ---- robustness ----

/// Renders arbitrary mixtures of scripts, digits, bidi controls, soft
/// hyphens, line breaks and nested inline boxes at several widths. Nothing
/// is asserted about the geometry: the point is that no input, however
/// unbalanced its controls, breaks the layout.
#[test]
fn arbitrary_mixtures_render() {
    const PIECES: &[&str] = &[
        "abc",
        "internationalisation",
        "שלום",
        "עולם",
        "مرحبا",
        "العالم",
        "123",
        "1,5",
        " ",
        " ",
        ", ",
        "(",
        ")",
        "!",
        "-",
        "\u{ad}",
        "\u{200f}",
        "\u{200e}",
        "\u{202a}",
        "\u{202b}",
        "\u{202c}",
        "\u{202d}",
        "\u{202e}",
        "\u{2066}",
        "\u{2067}",
        "\u{2068}",
        "\u{2069}",
        "<br>",
        "<span dir=rtl>",
        "<span dir=ltr>",
        "<b style='padding: 0 2pt; border: 1pt solid'>",
        "<bdo dir=rtl>",
        "<bdi>",
        "<i style='display: inline-block; width: 8pt; height: 8pt'></i>",
        "<span style='unicode-bidi: embed; direction: rtl'>",
        "<span style='unicode-bidi: plaintext'>",
    ];
    const CLOSERS: &[&str] = &["</span>", "</b>", "</bdo>", "</bdi>"];
    // A linear congruential generator: the same documents on every run.
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut next = |bound: usize| {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((state >> 33) as usize) % bound
    };
    for round in 0..150 {
        let mut body = String::new();
        let mut open: Vec<&str> = Vec::new();
        for _ in 0..(5 + next(40)) {
            let piece = PIECES[next(PIECES.len())];
            body.push_str(piece);
            if let Some(tag) = piece.strip_prefix('<')
                && !piece.contains("</")
                && piece != "<br>"
            {
                let name = tag.split([' ', '>']).next().unwrap_or("span");
                open.push(CLOSERS.iter().find(|c| c.contains(name)).unwrap());
            } else if !open.is_empty() && next(4) == 0 {
                body.push_str(open.pop().unwrap());
            }
        }
        while let Some(closer) = open.pop() {
            body.push_str(closer);
        }
        let direction = ["ltr", "rtl", "auto"][round % 3];
        let width = [15, 60, 140, 400][round % 4];
        let align = ["start", "justify", "end", "center"][(round / 4) % 4];
        let css = format!("p {{ width: {width}pt; hyphens: auto; text-align: {align} }}");
        let out = render(&css, &format!("<p lang=fr dir={direction}>{body}</p>"));
        let page = &pages(&out)[0];
        for run in &page.texts {
            assert!(
                run.x.is_finite() && run.width.is_finite() && run.width >= 0.0,
                "round {round}: {run:?} in {body}"
            );
        }
    }
}
