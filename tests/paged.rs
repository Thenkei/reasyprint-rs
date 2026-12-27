//! Paged media: page breaks, margin boxes, named pages and page counters.

mod common;

use common::*;

/// `count` one-line paragraphs on the 20pt grid.
fn paragraphs(count: usize) -> String {
    (1..=count).map(|i| format!("<p>line {i}</p>")).collect()
}

/// Lines of 20pt that fit in the content area of the base page.
fn lines_per_page() -> usize {
    (CONTENT_HEIGHT / 20.0).floor() as usize
}

// ---- breaking ----

#[test]
fn content_flows_onto_as_many_pages_as_needed() {
    let per_page = lines_per_page();
    let out = render("", &paragraphs(per_page * 2 + 5));
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_eq!(pages[0].texts.len(), per_page, "a full first page");
    assert_eq!(pages[2].texts.len(), 5, "the remainder on the last page");
    // Every page starts at the top margin and nothing crosses the bottom one.
    for page in pages {
        let first = &page.texts[0];
        assert!(first.baseline > MARGIN && first.baseline < MARGIN + 20.0);
        assert!(page.texts.iter().all(|t| t.baseline < PAGE_HEIGHT - MARGIN));
    }
    assert!(pages[1].find(&format!("line {}", per_page + 1)).is_some());
}

#[test]
fn forced_breaks_start_new_pages() {
    let out = render(
        ".before { break-before: page } .after { break-after: page } .legacy { page-break-before: always }",
        "<p>one</p><p class=before>two</p><p class=after>three</p><p>four</p><p class=legacy>five</p>",
    );
    let texts: Vec<String> = pages(&out).iter().map(|p| p.text()).collect();
    assert_eq!(texts, ["one", "two three", "four", "five"]);
}

#[test]
fn a_forced_break_at_the_end_adds_no_blank_page() {
    let out = render(
        ".after { break-after: page }",
        "<p>one</p><p class=after>two</p>",
    );
    assert_eq!(out.page_count, 1);
}

#[test]
fn adjacent_forced_breaks_make_one_break() {
    // A break after one box and a break before the next combine into one
    // (css-break-3 §3.1), whatever the margins between them.
    for css in [
        ".a { break-after: page } .b { break-before: page }",
        ".a { break-after: page; margin-bottom: 12pt } .b { break-before: page }",
        ".a { break-after: page } .b { break-before: page; margin-top: 8pt }",
        ".a { break-after: page; margin-bottom: 20pt } .b { break-before: page; margin-top: 6pt }",
    ] {
        let out = render(css, "<p>zero</p><p class=a>one</p><p class=b>two</p>");
        let texts: Vec<String> = pages(&out).iter().map(|p| p.text()).collect();
        assert_eq!(texts, ["zero one", "two"], "{css}");
    }
}

#[test]
fn a_break_after_a_last_child_combines_with_the_next_break_before() {
    for (css, body) in [
        (
            ".a { break-after: page } .b { break-before: page } li { margin-bottom: 6pt }",
            "<p>zero</p><div><ul><li class=a>one</li></ul></div><p class=b>two</p>",
        ),
        (
            ".a { break-after: page } .b { break-before: page }",
            "<p>zero</p><div class=a>one</div><div style='height:0'></div><p class=b>two</p>",
        ),
    ] {
        let out = render(css, body);
        let texts: Vec<String> = pages(&out).iter().map(|p| p.text()).collect();
        assert_eq!(texts.len(), 2, "{css}: {texts:?}");
        assert!(
            texts[1].ends_with("two") && !texts[1].contains("one"),
            "{texts:?}"
        );
    }
}

#[test]
fn margins_after_a_forced_break_are_kept() {
    let out = render(
        "h2 { break-before: page; margin: 30pt 0 0; font: 10pt/20pt Test }",
        "<p>one</p><h2 id=h>two</h2>",
    );
    let h = pages(&out)[1]
        .element("h")
        .expect("heading on page 2")
        .clone();
    assert_close(h.y, MARGIN + 30.0, "margin-top survives the forced break");
}

#[test]
fn margins_are_dropped_at_an_unforced_break() {
    let per_page = lines_per_page();
    let out = render(
        ".gap { margin-top: 50pt }",
        &format!("{}<p class=gap id=g>next</p>", paragraphs(per_page)),
    );
    assert_eq!(out.page_count, 2);
    let g = pages(&out)[1]
        .element("g")
        .expect("moved to page 2")
        .clone();
    assert_close(g.y, MARGIN, "margin-top is truncated at the break");
}

#[test]
fn widows_and_orphans_are_respected() {
    let per_page = lines_per_page();
    // A five-line paragraph starting one line before the bottom: one orphan
    // line is not allowed, so the whole paragraph moves.
    let body = format!(
        "{}<p id=para>a<br>b<br>c<br>d<br>e</p>",
        paragraphs(per_page - 1)
    );
    let out = render("", &body);
    assert_eq!(
        pages(&out)[0].texts.len(),
        per_page - 1,
        "the paragraph left page 1 entirely"
    );
    assert_eq!(pages(&out)[1].text(), "a b c d e");

    // Starting four lines before the bottom, four lines fit but that would
    // leave a single widow: one more line goes to the next page.
    let body = format!("{}<p>a<br>b<br>c<br>d<br>e</p>", paragraphs(per_page - 4));
    let out = render("", &body);
    assert!(pages(&out)[0].text().ends_with("a b c"));
    assert_eq!(pages(&out)[1].text(), "d e");

    // With widows and orphans at 1 the paragraph breaks wherever it has to.
    let body = format!("{}<p>a<br>b<br>c<br>d<br>e</p>", paragraphs(per_page - 1));
    let out = render("p { orphans: 1; widows: 1 }", &body);
    assert!(pages(&out)[0].text().ends_with(" a"));
    assert_eq!(pages(&out)[1].text(), "b c d e");
}

#[test]
fn break_inside_avoid_moves_the_whole_block() {
    let per_page = lines_per_page();
    let card = "<div class=card><p>c1</p><p>c2</p><p>c3</p></div>";
    let out = render(
        ".card { break-inside: avoid }",
        &format!("{}{card}", paragraphs(per_page - 1)),
    );
    assert_eq!(pages(&out)[1].text(), "c1 c2 c3");
    // Without it the block is split.
    let out = render("", &format!("{}{card}", paragraphs(per_page - 1)));
    assert!(pages(&out)[0].text().ends_with("c1"));
}

#[test]
fn break_after_avoid_keeps_a_heading_with_its_text() {
    let per_page = lines_per_page();
    let body = format!(
        "{}<h2>Heading</h2><p>t1</p><p>t2</p>",
        paragraphs(per_page - 1)
    );
    let out = render(
        "h2 { break-after: avoid; font: 10pt/20pt Test; margin: 0 }",
        &body,
    );
    assert_eq!(pages(&out)[1].text(), "Heading t1 t2");
    let out = render("h2 { font: 10pt/20pt Test; margin: 0 }", &body);
    assert!(
        pages(&out)[0].text().ends_with("Heading"),
        "without `avoid` the heading is stranded"
    );
}

#[test]
fn an_empty_strut_reserves_space_after_a_heading() {
    let per_page = lines_per_page();
    // The heading and five lines must stay together: 100pt reserved, of
    // which only 80pt are left on the page.
    let css = "h2 { font: 10pt/20pt Test; margin: 0; break-after: avoid }
               h2::after { content: ''; display: block; height: 100pt; margin-bottom: -100pt }";
    let body = format!(
        "{}<h2 id=h>Heading</h2>{}",
        paragraphs(per_page - 5),
        paragraphs(8)
    );
    let out = render(css, &body);
    assert!(pages(&out)[1].text().starts_with("Heading line 1 line 2"));
    // With enough room it stays put and the text follows directly.
    let body = format!(
        "{}<h2 id=h>Heading</h2>{}",
        paragraphs(per_page - 10),
        paragraphs(3)
    );
    let out = render(css, &body);
    assert_eq!(out.page_count, 1);
    let page = &pages(&out)[0];
    let heading = page.find("Heading").unwrap().baseline;
    let next = page
        .texts
        .iter()
        .rev()
        .find(|t| t.text == "line 1")
        .unwrap()
        .baseline;
    assert_close(next - heading, 20.0, "the strut takes no space in the flow");
}

#[test]
fn oversized_content_does_not_hang() {
    let out = render(
        "#tall { height: 3000pt }",
        "<div id=tall></div><p>after</p>",
    );
    assert!(out.page_count >= 2);
    assert!(pages(&out).last().unwrap().text().contains("after"));
}

// ---- tables across pages ----

#[test]
fn table_rows_stay_whole_and_headers_repeat() {
    let per_page = lines_per_page();
    let rows: String = (1..=per_page * 2)
        .map(|i| format!("<tr><td>row {i}<br>more {i}</td></tr>"))
        .collect();
    let out = render(
        "table { border-spacing: 0; width: 100% } td, th { padding: 0; text-align: left; font-weight: normal }",
        &format!("<table><thead><tr><th>HEAD</th></tr></thead><tbody>{rows}</tbody></table>"),
    );
    assert!(out.page_count >= 4);
    for (index, page) in pages(&out).iter().enumerate() {
        assert_eq!(
            page.texts.iter().filter(|t| t.text == "HEAD").count(),
            1,
            "page {} shows the header once",
            index + 1
        );
        assert_close(
            page.find("HEAD").unwrap().baseline,
            MARGIN + 13.46,
            "header at the top",
        );
        // Rows are never split: both of their lines are on the same page.
        let rows = page
            .texts
            .iter()
            .filter(|t| t.text.starts_with("row "))
            .count();
        let mores = page
            .texts
            .iter()
            .filter(|t| t.text.starts_with("more "))
            .count();
        assert_eq!(rows, mores, "page {} splits a row", index + 1);
    }
    let all: String = pages(&out)
        .iter()
        .map(|p| p.text())
        .collect::<Vec<_>>()
        .join(" ");
    for i in [1, per_page, per_page * 2] {
        assert_eq!(
            all.matches(&format!("row {i} ")).count(),
            1,
            "row {i} appears exactly once"
        );
    }
}

// ---- pages of different widths ----

/// `count` numbered words, distinct so that each can be found once.
fn words(from: usize, count: usize) -> String {
    (from..from + count)
        .map(|i| format!("word{i}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Text runs as comparable tuples: text, x, baseline, width.
fn runs(page: &reasyprint::PageTrace) -> Vec<(String, i32, i32, i32)> {
    page.texts
        .iter()
        .map(|t| {
            let q = |v: f32| (v * 100.0).round() as i32;
            (t.text.clone(), q(t.x), q(t.baseline), q(t.width))
        })
        .collect()
}

fn distinct_baselines(page: &reasyprint::PageTrace) -> usize {
    let mut baselines: Vec<i32> = page
        .texts
        .iter()
        .map(|t| (t.baseline * 10.0).round() as i32)
        .collect();
    baselines.sort_unstable();
    baselines.dedup();
    baselines.len()
}

#[test]
fn a_cover_page_without_margins_is_laid_out_at_its_full_width() {
    let css = ".cover { break-after: page; padding: 0 20pt; font-size: 20pt; line-height: 30pt }";
    let body = format!(
        "<div class=cover>{}</div><p id=after>after</p>",
        words(1, 40)
    );
    let out = render(&format!("@page :first {{ margin: 0 }} {css}"), &body);
    // The same cover on pages that all have no margins.
    let reference = render(&format!("@page {{ margin: 0 }} {css}"), &body);
    let narrow = render(css, &body);
    let cover = &pages(&out)[0];
    assert_eq!(
        runs(cover),
        runs(&pages(&reference)[0]),
        "wrapped at the page's full width"
    );
    assert!(
        distinct_baselines(cover) < distinct_baselines(&pages(&narrow)[0]),
        "the full width holds more per line than the default page"
    );
    // The next page keeps the document's margins.
    let after = pages(&out)[1]
        .element("after")
        .expect("after the cover")
        .clone();
    assert_close(after.x, MARGIN, "page 2 keeps its margin");
    assert_close(after.width, CONTENT_WIDTH, "and its width");
    assert!(out.layout_passes <= 4, "{} passes", out.layout_passes);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn a_named_landscape_page_lays_its_content_at_the_landscape_width() {
    let css = "@page wide { size: A4 landscape } .l { page: wide }";
    let out = render(
        css,
        &format!(
            "<p>{}</p><p class=l>{}</p><p>{}</p>",
            words(1, 10),
            words(100, 120),
            words(300, 10)
        ),
    );
    assert_eq!(out.page_count, 3);
    let reference = render(
        "@page { size: A4 landscape }",
        &format!("<p>{}</p>", words(100, 120)),
    );
    assert_eq!(runs(&pages(&out)[1]), runs(&pages(&reference)[0]));
    assert_close(pages(&out)[1].width, PAGE_HEIGHT, "a landscape page");
}

#[test]
fn left_and_right_margins_move_the_content_but_keep_its_width() {
    let css = "@page :left { margin-left: 30mm; margin-right: 10mm }
               @page :right { margin-left: 10mm; margin-right: 30mm }";
    let out = render(css, &paragraphs(lines_per_page() + 3));
    let trace = pages(&out);
    assert_eq!(trace.len(), 2);
    let (one, two) = (trace[0].texts[0].x, trace[1].texts[0].x);
    assert_close((one - two).abs(), 20.0 * MM, "mirrored margins shift x");
    assert!(
        out.layout_passes == 1,
        "same widths: one pass, {}",
        out.layout_passes
    );
}

#[test]
fn content_flowing_from_a_narrow_first_page_rewraps_on_wider_pages() {
    let css = "@page :first { margin: 20mm 60mm }";
    let body: String = (0..30)
        .map(|i| format!("<p>{}</p>", words(i * 40, 40)))
        .collect();
    let out = render(css, &body);
    let trace = pages(&out);
    assert!(trace.len() >= 2);
    let (narrow_left, narrow_right) = (60.0 * MM, PAGE_WIDTH - 60.0 * MM);
    for text in &trace[0].texts {
        assert!(
            text.x >= narrow_left - 0.05 && text.x + text.width <= narrow_right + 0.05,
            "page 1 keeps its narrow width: {text:?}"
        );
    }
    let widest = trace[1..]
        .iter()
        .flat_map(|page| &page.texts)
        .map(|t| t.x + t.width)
        .fold(0.0f32, f32::max);
    assert!(
        widest > narrow_right + 20.0,
        "later pages use their full width: {widest}"
    );
    // Every word once.
    let all: Vec<String> = trace
        .iter()
        .flat_map(|page| {
            page.text()
                .split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    assert_eq!(all.len(), 30 * 40);
    let mut unique = all.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), all.len(), "no word lost or repeated");
    assert!(out.layout_passes <= 4, "{} passes", out.layout_passes);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

// ---- page boxes ----

#[test]
fn page_size_and_margins_come_from_at_page() {
    let out = render(
        "@page { size: 100mm 50mm; margin: 5mm 10mm } p { font-size: 5pt; line-height: 10pt }",
        "<p>x</p>",
    );
    let page = &pages(&out)[0];
    assert_close(page.width, 100.0 * MM, "page width");
    assert_close(page.height, 50.0 * MM, "page height");
    assert_close(page.find("x").unwrap().x, 10.0 * MM, "left margin");
    let landscape = render("@page { size: A4 landscape }", "<p>x</p>");
    assert_close(
        pages(&landscape)[0].width,
        PAGE_HEIGHT,
        "landscape swaps the sides",
    );
}

#[test]
fn margin_boxes_show_page_counters() {
    let per_page = lines_per_page();
    let out = render(
        "@page { @bottom-right { content: 'Page ' counter(page) ' sur ' counter(pages); font: 8pt/10pt Test }
                 @top-left { content: 'Confidentiel'; font: 8pt/10pt Test }
                 @top-center { content: counter(page, upper-roman); font: 8pt/10pt Test } }",
        &paragraphs(per_page * 2 + 1),
    );
    assert_eq!(out.page_count, 3);
    for (index, page) in pages(&out).iter().enumerate() {
        let folio = page.find("Page").expect("folio on every page");
        assert_eq!(folio.text, format!("Page {} sur 3", index + 1));
        assert!(
            folio.baseline > PAGE_HEIGHT - MARGIN,
            "in the bottom margin"
        );
        assert_close(folio.x + folio.width, PAGE_WIDTH - MARGIN, "right-aligned");
        let header = page.find("Confidentiel").unwrap();
        assert_close(header.x, MARGIN, "left-aligned");
        assert!(header.baseline < MARGIN, "in the top margin");
        let roman = ["I", "II", "III"][index];
        let center = page
            .texts
            .iter()
            .find(|t| t.text == roman)
            .expect("roman numeral");
        assert_close(center.x + center.width / 2.0, PAGE_WIDTH / 2.0, "centered");
    }
}

#[test]
fn named_strings_follow_the_content() {
    let per_page = lines_per_page();
    let out = render(
        "h2 { string-set: chapter content(); break-before: page; font: 10pt/20pt Test; margin: 0 }
         @page { @top-right { content: string(chapter); font: 8pt/10pt Test } }",
        &format!(
            "<h2>Alpha</h2>{}<h2>Beta</h2><p>end</p>",
            paragraphs(per_page + 3)
        ),
    );
    let headers: Vec<String> = pages(&out)
        .iter()
        .map(|page| {
            page.texts
                .iter()
                .find(|t| t.baseline < MARGIN)
                .map(|t| t.text.clone())
                .unwrap_or_default()
        })
        .collect();
    // The page where a string is set shows the new value; later pages keep it.
    assert_eq!(headers, ["Alpha", "Alpha", "Beta"]);
}

#[test]
fn running_elements_move_into_margin_boxes() {
    let per_page = lines_per_page();
    let out = render(
        "footer { position: running(legal); font: 8pt/10pt Test }
         .folio::after { content: ' - ' counter(page) }
         @page { @bottom-left { content: element(legal); vertical-align: top } }",
        &format!(
            "<footer><div class=folio>Mentions</div>Acme SAS</footer>{}",
            paragraphs(per_page + 2)
        ),
    );
    assert_eq!(out.page_count, 2);
    for (index, page) in pages(&out).iter().enumerate() {
        let text = page.text();
        assert!(
            text.contains(&format!("Mentions - {}", index + 1)),
            "{text}"
        );
        assert!(text.contains("Acme SAS"));
        let legal = page.find("Acme SAS").unwrap();
        assert!(
            legal.baseline > PAGE_HEIGHT - MARGIN,
            "the footer is in the bottom margin"
        );
        // It no longer takes space in the flow.
        assert_close(
            page.find("line").unwrap().baseline,
            MARGIN + 13.46,
            "flow starts at the top",
        );
    }
}

#[test]
fn fixed_boxes_repeat_on_every_page() {
    let per_page = lines_per_page();
    let out = render(
        "#stamp { position: fixed; top: -10mm; right: 0; font: 8pt/10pt Test }",
        &format!("<div id=stamp>DRAFT</div>{}", paragraphs(per_page + 1)),
    );
    assert_eq!(out.page_count, 2);
    for page in pages(&out) {
        let stamp = page.find("DRAFT").expect("on every page");
        assert_close(stamp.x + stamp.width, PAGE_WIDTH - MARGIN, "right: 0");
        assert!(
            stamp.baseline < MARGIN,
            "negative top reaches into the margin"
        );
    }
}

#[test]
fn named_pages_have_their_own_geometry_and_numbering() {
    let out = render(
        "@page { @bottom-center { content: counter(page); font: 8pt/10pt Test } }
         @page cover { margin: 0; counter-reset: page 0; @bottom-center { content: none } }
         .cover { page: cover; height: 100pt } p { break-before: page }",
        "<div class=cover id=cover>Cover</div><p>first</p><p>second</p>",
    );
    assert_eq!(out.page_count, 3);
    let pages = pages(&out);
    assert_eq!(
        pages.iter().map(|p| p.number).collect::<Vec<_>>(),
        [0, 1, 2]
    );
    let cover = pages[0].element("cover").unwrap();
    assert_close(cover.x, 0.0, "the cover page has no margin");
    assert_close(cover.width, PAGE_WIDTH, "and uses the full width");
    assert_eq!(pages[0].text(), "Cover", "no folio on the cover");
    assert_eq!(pages[1].text(), "first 1");
    assert_eq!(pages[2].text(), "second 2");
    assert_close(
        pages[1].find("first").unwrap().x,
        MARGIN,
        "default margins after the cover",
    );
}

#[test]
fn first_page_selector_overrides() {
    let out = render(
        "@page { @top-center { content: 'running head'; font: 8pt/10pt Test } }
         @page :first { margin-top: 60mm; @top-center { content: none } }",
        &paragraphs(lines_per_page()),
    );
    assert_eq!(
        out.page_count, 2,
        "the taller first margin leaves less room"
    );
    let pages = pages(&out);
    assert!(pages[0].find("running head").is_none());
    assert!(pages[1].find("running head").is_some());
    assert_close(
        pages[0].find("line 1").unwrap().baseline,
        60.0 * MM + 13.46,
        "first page margin",
    );
}

#[test]
fn target_counter_resolves_page_numbers() {
    let per_page = lines_per_page();
    let out = render(
        "nav a { display: block } nav a::after { content: ' p.' target-counter(attr(href), page) }
         h2 { break-before: page; font: 10pt/20pt Test; margin: 0 }
         .total::after { content: target-counter(url('#end'), page, decimal-leading-zero) }",
        &format!(
            "<nav><a href='#a'>Alpha</a><a href='#b'>Beta</a></nav><p class=total>Total </p>\
             <h2 id=a>A</h2>{}<h2 id=b>B</h2><p id=end>end</p>",
            paragraphs(per_page + 2)
        ),
    );
    assert_eq!(out.page_count, 4);
    let toc = pages(&out)[0].text();
    assert!(toc.contains("Alpha p.2"), "{toc}");
    assert!(toc.contains("Beta p.4"), "{toc}");
    assert!(toc.contains("Total 04"), "{toc}");
    assert!(
        out.layout_passes >= 2,
        "page references need a second layout pass"
    );
    // A document without page references is laid out once.
    assert_eq!(render("", "<p>x</p>").layout_passes, 1);
}

#[test]
fn links_and_bookmarks_are_written() {
    let out = render(
        "",
        "<h1>Chapter</h1><p><a href='#target'>jump</a> <a href='https://example.org/'>site</a></p><p id=target>here</p>",
    );
    let pdf = String::from_utf8_lossy(&out.pdf);
    assert!(pdf.contains("/Outlines"), "headings become bookmarks");
    assert!(pdf.contains("/Annots"), "links become annotations");
    assert!(pdf.contains("https://example.org/"), "external URI is kept");
}

#[test]
fn page_margins_that_leave_no_room_do_not_explode_into_pages() {
    // Found by tests/fuzz.rs: margins larger than the page left a page area
    // of zero or less, which pagination clamped to one point, cutting the
    // content a point at a time: 26 pages for one word, the 100 000-page cap
    // for a few kilobytes of HTML.
    for page in [
        "@page { margin: 1e9em }",
        "@page { size: A5; margin: 200mm }",
        "@page { margin-top: 1e9px }",
    ] {
        let out = render(page, &paragraphs(30));
        assert_eq!(out.page_count, 1, "{page}");
        assert!(
            out.warnings.iter().any(|w| w.contains("leave no room")),
            "{page}: {:?}",
            out.warnings
        );
    }
    // A small page that still has room paginates as before.
    let out = render("@page { size: 60mm 40mm; margin: 5mm }", &paragraphs(30));
    assert!(out.page_count > 1);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}
