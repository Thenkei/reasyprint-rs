//! Paint-time effects: `transform`, `overflow` clipping, group `opacity`
//! and `box-shadow`.
//!
//! None of them moves a box in the layout, so the box trace cannot see
//! them. The trace reports them separately, as the geometry the painter
//! applies: a matrix, a clip area, a group opacity, the shapes shadows are
//! cast from. A few tests also look at the PDF itself, where graphics
//! states are written uncompressed.

mod common;

use common::*;
use reasyprint::{BoxTrace, EffectTrace, Output};

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

fn effect(output: &Output, id: &str) -> EffectTrace {
    pages(output)
        .iter()
        .find_map(|page| page.effect(id))
        .unwrap_or_else(|| panic!("no effect on #{id} in the trace"))
        .clone()
}

fn has_effect(output: &Output, id: &str) -> bool {
    pages(output).iter().any(|page| page.effect(id).is_some())
}

fn matrix(output: &Output, id: &str) -> [f32; 6] {
    effect(output, id)
        .transform
        .unwrap_or_else(|| panic!("#{id} is not transformed"))
}

/// Where a point of the layout is painted.
fn map(m: &[f32; 6], x: f32, y: f32) -> (f32, f32) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

#[track_caller]
fn assert_point(actual: (f32, f32), expected: (f32, f32), what: &str) {
    assert_close(actual.0, expected.0, &format!("{what} (x)"));
    assert_close(actual.1, expected.1, &format!("{what} (y)"));
}

#[track_caller]
fn assert_matrix(actual: [f32; 6], expected: [f32; 6]) {
    for (index, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - e).abs() < 1e-3,
            "matrix[{index}]: expected {expected:?}, got {actual:?}"
        );
    }
}

/// How many graphics states of the PDF set the given fill alpha.
fn alpha_states(output: &Output, alpha: &str) -> usize {
    let needle = format!("/ca {alpha}");
    let pdf = String::from_utf8_lossy(&output.pdf);
    pdf.match_indices(&needle)
        // Not a prefix of a longer number.
        .filter(|(at, _)| {
            !pdf[at + needle.len()..].starts_with(|c: char| c.is_ascii_digit() || c == '.')
        })
        .count()
}

const BOX: &str = "#a { width: 100pt; height: 40pt; background: #ccc }";

// ---- transform ----

#[test]
fn translate_moves_the_painting_not_the_layout() {
    let out = render(
        &format!("{BOX} #a {{ transform: translate(10pt, 20pt) }} #b {{ height: 10pt }}"),
        "<div id=a></div><div id=b></div>",
    );
    assert_matrix(matrix(&out, "a"), [1.0, 0.0, 0.0, 1.0, 10.0, 20.0]);
    // The box trace is layout geometry: the box and what follows stay put.
    let (a, b) = (element(&out, "a"), element(&out, "b"));
    assert_close(a.x, MARGIN, "a.x");
    assert_close(a.y, MARGIN, "a.y");
    assert_close(b.y, MARGIN + 40.0, "b follows the untransformed box");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn translate_percentages_refer_to_the_border_box() {
    let out = render(
        &format!("{BOX} #a {{ padding: 5pt; transform: translate(50%, -100%) }}"),
        "<div id=a></div>",
    );
    // Border box: 110pt by 50pt.
    assert_matrix(matrix(&out, "a"), [1.0, 0.0, 0.0, 1.0, 55.0, -50.0]);
}

#[test]
fn rotation_turns_clockwise_about_the_center() {
    let out = render(
        &format!("{BOX} #a {{ transform: rotate(90deg) }}"),
        "<div id=a></div>",
    );
    let m = matrix(&out, "a");
    let (cx, cy) = (MARGIN + 50.0, MARGIN + 20.0);
    assert_point(map(&m, cx, cy), (cx, cy), "the center is fixed");
    // The top-left corner, 50pt left of and 20pt above the center, ends up
    // 20pt right of and 50pt above it.
    assert_point(
        map(&m, MARGIN, MARGIN),
        (cx + 20.0, cy - 50.0),
        "top-left corner",
    );
    // Other angle units.
    for angle in ["0.25turn", "100grad", "1.5707964rad"] {
        let other = render(
            &format!("{BOX} #a {{ transform: rotate({angle}) }}"),
            "<div id=a></div>",
        );
        assert_matrix(matrix(&other, "a"), m);
    }
}

#[test]
fn transform_origin_sets_the_fixed_point() {
    let origin = |value: &str| {
        let out = render(
            &format!("{BOX} #a {{ transform: scale(2); transform-origin: {value} }}"),
            "<div id=a></div>",
        );
        // The fixed point of a scaling by 2 is where the matrix maps a point to itself.
        let m = matrix(&out, "a");
        assert_close(m[0], 2.0, "scale");
        (-m[4] - MARGIN, -m[5] - MARGIN)
    };
    assert_point(origin("top left"), (0.0, 0.0), "top left");
    assert_point(origin("left top"), (0.0, 0.0), "left top");
    assert_point(origin("bottom right"), (100.0, 40.0), "bottom right");
    assert_point(origin("right"), (100.0, 20.0), "right");
    assert_point(origin("bottom"), (50.0, 40.0), "bottom");
    assert_point(origin("10pt 5pt"), (10.0, 5.0), "lengths");
    assert_point(origin("25% 75%"), (25.0, 30.0), "percentages");
    assert_point(origin("center"), (50.0, 20.0), "center");
    assert_point(origin("10pt 5pt 3pt"), (10.0, 5.0), "z is ignored");
}

#[test]
fn transform_functions_compose_left_to_right() {
    let point = |list: &str| {
        let out = render(
            &format!("{BOX} #a {{ transform: {list}; transform-origin: 0 0 }}"),
            "<div id=a></div>",
        );
        let (x, y) = map(&matrix(&out, "a"), MARGIN + 10.0, MARGIN);
        (x - MARGIN, y - MARGIN)
    };
    // The last function applies first: turn (10, 0) to (0, 10), then shift.
    assert_point(
        point("translate(100pt, 0) rotate(90deg)"),
        (100.0, 10.0),
        "translate rotate",
    );
    // Shift (10, 0) to (110, 0), then turn.
    assert_point(
        point("rotate(90deg) translate(100pt, 0)"),
        (0.0, 110.0),
        "rotate translate",
    );
}

#[test]
fn scale_skew_and_matrix_functions() {
    let m = |list: &str| {
        let out = render(
            &format!("{BOX} #a {{ transform: {list}; transform-origin: 0 0 }}"),
            "<div id=a></div>",
        );
        let mut m = matrix(&out, "a");
        // Relative to the box rather than the page.
        let (x, y) = map(&m, MARGIN, MARGIN);
        (m[4], m[5]) = (x - MARGIN, y - MARGIN);
        m
    };
    assert_matrix(m("scale(2, 0.5)"), [2.0, 0.0, 0.0, 0.5, 0.0, 0.0]);
    assert_matrix(m("scaleX(3)"), [3.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    assert_matrix(m("scaleY(50%)"), [1.0, 0.0, 0.0, 0.5, 0.0, 0.0]);
    assert_matrix(m("translateX(7pt)"), [1.0, 0.0, 0.0, 1.0, 7.0, 0.0]);
    assert_matrix(m("translateY(1in)"), [1.0, 0.0, 0.0, 1.0, 0.0, 72.0]);
    assert_matrix(m("skewX(45deg)"), [1.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    assert_matrix(m("skew(0, 45deg)"), [1.0, 1.0, 0.0, 1.0, 0.0, 0.0]);
    // The translation of matrix() is in CSS pixels: 40px is 30pt.
    assert_matrix(
        m("matrix(1, 2, 3, 4, 40, 80)"),
        [1.0, 2.0, 3.0, 4.0, 30.0, 60.0],
    );
    assert_matrix(m("rotateZ(180deg)"), [-1.0, 0.0, 0.0, -1.0, 0.0, 0.0]);
}

#[test]
fn a_transformed_box_contains_its_positioned_descendants() {
    let css = "#t { margin-left: 50pt; width: 200pt; height: 100pt }
               #abs { position: absolute; right: 0; bottom: 0; width: 20pt; height: 10pt }
               #fix { position: fixed; left: 5pt; top: 5pt; width: 20pt; height: 10pt }
               #next { height: 1500pt }";
    let body = "<div id=t><div id=abs></div><div id=fix></div></div><div id=next></div>";
    let plain = render(css, body);
    let transformed = render(&format!("{css} #t {{ transform: scale(1) }}"), body);
    // Without a transform: the initial containing block, and every page.
    let abs = element(&plain, "abs");
    assert_close(abs.x, MARGIN + CONTENT_WIDTH - 20.0, "plain abs.x");
    assert!(pages(&plain).len() > 1);
    assert!(pages(&plain).iter().all(|p| p.element("fix").is_some()));
    // With one: the padding box of the transformed element, on its page only.
    let (t, abs, fix) = (
        element(&transformed, "t"),
        element(&transformed, "abs"),
        element(&transformed, "fix"),
    );
    assert_close(abs.x, t.x + 180.0, "abs.x");
    assert_close(abs.y, t.y + 90.0, "abs.y");
    assert_close(fix.x, t.x + 5.0, "fix.x");
    assert_close(fix.y, t.y + 5.0, "fix.y");
    let with_fix = pages(&transformed)
        .iter()
        .filter(|p| p.element("fix").is_some())
        .count();
    assert_eq!(
        with_fix, 1,
        "a fixed box in a transformed one is not repeated"
    );
}

#[test]
fn a_transformed_box_is_not_split_across_pages() {
    let css = format!(
        "#spacer {{ height: {}pt }} .half {{ height: 100pt }}",
        CONTENT_HEIGHT - 150.0
    );
    let body =
        "<div id=spacer></div><div id=t><div class=half>a</div><div class=half>b</div></div>";
    let plain = render(&css, body);
    let on_pages = |out: &Output| {
        pages(out)
            .iter()
            .filter(|p| p.element("t").is_some())
            .count()
    };
    assert_eq!(on_pages(&plain), 2, "an ordinary box is split");
    let transformed = render(&format!("{css} #t {{ transform: rotate(2deg) }}"), body);
    assert_eq!(on_pages(&transformed), 1);
    let t = pages(&transformed)[1]
        .element("t")
        .expect("moved to page 2");
    assert_close(t.y, MARGIN, "at the top of the next page");
    assert_close(t.height, 200.0, "whole");
}

#[test]
fn links_follow_a_transformed_box() {
    /// The rectangle of the first link annotation, in PDF coordinates
    /// (from the bottom-left corner of the page).
    fn link_rect(output: &Output) -> Vec<f32> {
        let pdf = String::from_utf8_lossy(&output.pdf);
        let start = pdf.find("/Rect[").expect("a link annotation") + "/Rect[".len();
        let end = start + pdf[start..].find(']').expect("a closed array");
        pdf[start..end]
            .split_whitespace()
            .map(|number| number.parse().expect("a number"))
            .collect()
    }
    let css = "#t { width: 100pt; height: 40pt } a { display: block; height: 40pt }";
    let body = "<div id=t><a href='https://example.org/'>link</a></div>";
    let plain = link_rect(&render(css, body));
    assert_close(plain[0], MARGIN, "left");
    assert_close(plain[3], PAGE_HEIGHT - MARGIN, "top");
    let moved = link_rect(&render(
        &format!("{css} #t {{ transform: translate(100pt, 50pt) }}"),
        body,
    ));
    assert_close(moved[0], plain[0] + 100.0, "left follows");
    assert_close(moved[3], plain[3] - 50.0, "top follows");
    // A quarter turn about the top-left corner: the link area is the
    // bounding box of the turned box, 40pt wide and 100pt tall.
    let turned = link_rect(&render(
        &format!("{css} #t {{ transform: rotate(90deg); transform-origin: 0 0 }}"),
        body,
    ));
    assert_close(turned[2] - turned[0], 40.0, "width");
    assert_close(turned[3] - turned[1], 100.0, "height");
    assert_close(turned[2], MARGIN, "right edge at the origin");
}

#[test]
fn transforms_do_not_apply_to_inline_boxes() {
    let out = render(
        "span { transform: rotate(45deg) } #ib { display: inline-block; transform: rotate(45deg) }",
        "<p><span id=s>inline</span> <span id=ib>inline-block</span></p>",
    );
    assert!(!has_effect(&out, "s"));
    assert!(effect(&out, "ib").transform.is_some());
}

#[test]
fn a_singular_transform_hides_the_box() {
    let out = render(
        &format!("{BOX} #a {{ transform: scale(0) }}"),
        "<div id=a>gone</div>",
    );
    // Painted in a fully transparent group rather than with a degenerate matrix.
    assert_eq!(alpha_states(&out, "0"), 1);
    assert_eq!(out.page_count, 1);
}

// ---- overflow ----

#[test]
fn overflow_hidden_clips_to_the_padding_box() {
    let out = render(
        "#c { overflow: hidden; width: 100pt; height: 50pt; padding: 5pt; border: 2pt solid;
              border-radius: 10pt }
         #big { width: 300pt; height: 300pt; background: red }",
        "<div id=c><div id=big></div></div>",
    );
    let clip = effect(&out, "c").clip.expect("a clip");
    let c = element(&out, "c");
    let (x0, x1) = clip.x.expect("x is clipped");
    let (y0, y1) = clip.y.expect("y is clipped");
    assert_close(x0, c.x + 2.0, "left padding edge");
    assert_close(x1, c.x + 2.0 + 110.0, "right padding edge");
    assert_close(y0, c.y + 2.0, "top padding edge");
    assert_close(y1, c.y + 2.0 + 60.0, "bottom padding edge");
    // The padding edge is rounded by the border radius less the border width.
    for (rh, rv) in clip.radii {
        assert_close(rh, 8.0, "horizontal radius");
        assert_close(rv, 8.0, "vertical radius");
    }
    // The overflowing child keeps its layout size.
    assert_close(element(&out, "big").width, 300.0, "child width");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn only_clip_restricts_clipping_to_one_axis() {
    let axes = |declarations: &str| {
        let out = render(
            &format!("#c {{ width: 100pt; height: 50pt; {declarations} }}"),
            "<div id=c><p>text</p></div>",
        );
        if !has_effect(&out, "c") {
            return (false, false);
        }
        let clip = effect(&out, "c").clip.expect("a clip");
        (clip.x.is_some(), clip.y.is_some())
    };
    assert_eq!(axes("overflow: visible"), (false, false));
    assert_eq!(axes("overflow: hidden"), (true, true));
    assert_eq!(axes("overflow: auto"), (true, true));
    assert_eq!(axes("overflow: scroll"), (true, true));
    assert_eq!(axes("overflow: clip"), (true, true));
    assert_eq!(axes("overflow-x: clip"), (true, false));
    assert_eq!(axes("overflow-y: clip"), (false, true));
    assert_eq!(axes("overflow: clip visible"), (true, false));
    // Next to a scrollable axis, `visible` computes to `auto`: both clip.
    assert_eq!(axes("overflow-x: hidden"), (true, true));
    assert_eq!(axes("overflow-y: auto"), (true, true));
    assert_eq!(axes("overflow: hidden; overflow-y: visible"), (true, true));
    assert_eq!(axes("overflow: hidden; overflow: visible"), (false, false));
}

#[test]
fn a_one_axis_clip_has_square_corners_and_free_bounds() {
    let out = render(
        "#c { overflow-x: clip; width: 100pt; height: 50pt; border-radius: 10pt }",
        "<div id=c></div>",
    );
    let clip = effect(&out, "c").clip.expect("a clip");
    assert!(clip.y.is_none());
    assert_eq!(clip.radii, [(0.0, 0.0); 4]);
}

#[test]
fn a_clip_follows_its_box_across_pages() {
    let css = format!(
        "#spacer {{ height: {}pt }} #c {{ overflow: hidden; border: 2pt solid; padding: 3pt }}
         .half {{ height: 100pt }}",
        CONTENT_HEIGHT - 150.0
    );
    let out = render(
        &css,
        "<div id=spacer></div><div id=c><div class=half>a</div><div class=half>b</div></div>",
    );
    let trace = pages(&out);
    assert_eq!(trace.len(), 2);
    let first = trace[0].effect("c").and_then(|e| e.clip.clone()).unwrap();
    let second = trace[1].effect("c").and_then(|e| e.clip.clone()).unwrap();
    let top = MARGIN + CONTENT_HEIGHT - 150.0;
    // On the first page: from the top padding edge down to the break
    // between the two children.
    let (y0, y1) = first.y.unwrap();
    assert_close(y0, top + 2.0, "first slice top");
    assert_close(y1, top + 2.0 + 3.0 + 100.0, "first slice ends at the break");
    // On the second: from the top of the page to the bottom padding edge.
    let (y0, y1) = second.y.unwrap();
    assert_close(y0, MARGIN, "second slice top");
    let c = trace[1].element("c").unwrap();
    assert_close(y1, c.y + c.height - 2.0, "second slice bottom");
    assert_eq!(first.x, second.x);
}

#[test]
fn clipped_content_needs_no_page() {
    let css = "#c { height: 50pt } #tall { height: 2000pt }";
    let body = "<div id=c><div id=tall></div></div>";
    assert!(
        render(css, body).page_count > 1,
        "visible overflow is paginated"
    );
    for value in ["hidden", "clip"] {
        let out = render(&format!("{css} #c {{ overflow: {value} }}"), body);
        assert_eq!(out.page_count, 1, "overflow: {value}");
    }
    // Clipping one axis only leaves the other one overflowing.
    let out = render(&format!("{css} #c {{ overflow-x: clip }}"), body);
    assert!(out.page_count > 1);
}

#[test]
fn content_clipped_away_is_not_painted_on_a_later_page() {
    // The clipped box ends on page 1; its overflowing text would land on
    // page 2, which exists because of the content that follows.
    let css = format!(
        "#c {{ height: 50pt; overflow: hidden }} #push {{ height: {}pt }} #after {{ height: {}pt }}",
        CONTENT_HEIGHT + 100.0,
        2.0 * CONTENT_HEIGHT
    );
    let body = "<div id=c><div id=push></div><p>Clipped away</p></div><div id=after></div>";
    let out = render(&css, body);
    assert!(out.page_count >= 2);
    assert!(
        pages(&out).iter().all(|p| p.find("Clipped away").is_none()),
        "clipped text was placed"
    );
    let visible = render(&css.replace("overflow: hidden", "overflow: visible"), body);
    assert!(pages(&visible)[1].find("Clipped away").is_some());
}

#[test]
fn root_and_body_overflow_do_not_clip_pages() {
    let out = render(
        "html { overflow: hidden } body { overflow: hidden } p { height: 500pt }",
        "<p id=a>one</p><p>two</p><p>three</p>",
    );
    assert!(out.page_count > 1, "the document still flows over pages");
    assert!(pages(&out).iter().all(|p| p.effects.is_empty()));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

// ---- opacity ----

#[test]
fn opacity_composites_a_box_and_its_content_as_one_group() {
    let out = render(
        "#o { opacity: 0.5; background: #06c; border: 2pt solid #000 }
         #in { background: #fc0; border: 1pt dashed red; color: green }",
        "<div id=o><p id=in>inside</p></div>",
    );
    assert_close(effect(&out, "o").opacity, 0.5, "group opacity");
    assert!(!has_effect(&out, "in"));
    // One graphics state applies the alpha, to the group: the fills and
    // strokes inside it are drawn opaque, not each at half alpha.
    assert_eq!(alpha_states(&out, "0.5"), 1);
    let pdf = String::from_utf8_lossy(&out.pdf);
    assert_eq!(pdf.matches("/ca ").count(), 1, "no other alpha");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn full_opacity_adds_nothing() {
    let plain = render("#o { background: #06c }", "<div id=o><p>inside</p></div>");
    let opaque = render(
        "#o { background: #06c; opacity: 1 }",
        "<div id=o><p>inside</p></div>",
    );
    assert_eq!(plain.pdf, opaque.pdf);
    assert!(!has_effect(&opaque, "o"));
}

#[test]
fn nested_opacities_nest_their_groups() {
    let out = render(
        "#outer { opacity: 0.5 } #inner { opacity: 0.25; background: red }",
        "<div id=outer><div id=inner>text</div></div>",
    );
    assert_close(effect(&out, "outer").opacity, 0.5, "outer");
    assert_close(effect(&out, "inner").opacity, 0.25, "inner");
    assert_eq!(alpha_states(&out, "0.5"), 1);
    assert_eq!(alpha_states(&out, "0.25"), 1);
}

#[test]
fn opacity_on_a_box_split_across_pages_groups_each_part() {
    let css = format!(
        "#spacer {{ height: {}pt }} #o {{ opacity: 0.5; background: #ccc }} .half {{ height: 100pt }}",
        CONTENT_HEIGHT - 150.0
    );
    let out = render(
        &css,
        "<div id=spacer></div><div id=o><div class=half>a</div><div class=half>b</div></div>",
    );
    let trace = pages(&out);
    assert_eq!(trace.len(), 2);
    for page in trace {
        assert_close(page.effect("o").unwrap().opacity, 0.5, "group on each page");
    }
}

#[test]
fn inline_opacity_fades_the_text_of_the_box() {
    let out = render(
        "span { opacity: 0.25 }",
        "<p>plain <span>faded <b>nested</b></span> plain</p>",
    );
    // No group: the alpha is that of the text itself, nested boxes included.
    assert!(pages(&out)[0].effects.is_empty());
    assert_eq!(alpha_states(&out, "0.25"), 1);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

// ---- box-shadow ----

#[test]
fn shadows_are_cast_from_the_spread_and_offset_box() {
    let out = render(
        "#s { width: 100pt; height: 50pt; border: 2pt solid; border-radius: 10pt;
              box-shadow: 3pt 4pt 0 2pt red, inset 1pt 2pt 0 3pt blue, 0 0 6pt black }",
        "<div id=s></div>",
    );
    let s = element(&out, "s");
    let shadows = effect(&out, "s").shadows;
    assert_eq!(shadows.len(), 3);
    // Outer: the border box (104pt by 54pt), moved and grown by the spread.
    let outer = &shadows[0];
    assert!(!outer.inset);
    assert_close(outer.x, s.x + 3.0 - 2.0, "outer x");
    assert_close(outer.y, s.y + 4.0 - 2.0, "outer y");
    assert_close(outer.width, 104.0 + 4.0, "outer width");
    assert_close(outer.height, 54.0 + 4.0, "outer height");
    assert_close(outer.radii[0].0, 12.0, "outer radius grows with the spread");
    assert_close(outer.blur, 0.0, "outer blur");
    // Inset: the padding box (100pt by 50pt), moved and shrunk by the spread.
    let inset = &shadows[1];
    assert!(inset.inset);
    assert_close(inset.x, s.x + 2.0 + 1.0 + 3.0, "inset x");
    assert_close(inset.y, s.y + 2.0 + 2.0 + 3.0, "inset y");
    assert_close(inset.width, 100.0 - 6.0, "inset width");
    assert_close(inset.height, 50.0 - 6.0, "inset height");
    assert_close(
        inset.radii[0].0,
        8.0 - 3.0,
        "padding radius less the spread",
    );
    assert_close(shadows[2].blur, 6.0, "blur radius");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn unblurred_shadows_are_plain_paths() {
    let css = "#s { width: 100pt; height: 50pt; box-shadow: 3pt 4pt 0 rgba(0, 0, 0, 0.5) }";
    let out = render(css, "<div id=s></div>");
    // One fill at the color's alpha: no stack of blur steps.
    let pdf = String::from_utf8_lossy(&out.pdf);
    assert_eq!(pdf.matches("/ca ").count(), 1);
    assert_eq!(alpha_states(&out, "0.5"), 1);
}

#[test]
fn blurred_shadows_stay_small_and_share_their_alpha() {
    let card = "<div class=card>card</div>";
    let css = |shadow: &str| {
        format!(".card {{ width: 200pt; height: 40pt; margin: 20pt; background: white; {shadow} }}")
    };
    let plain = render(&css(""), &card.repeat(12));
    let shadowed = render(
        &css("box-shadow: 0 2pt 8pt rgba(0, 0, 0, 0.25)"),
        &card.repeat(12),
    );
    let per_shadow = (shadowed.pdf.len() - plain.pdf.len()) / 12;
    assert!(per_shadow < 4096, "{per_shadow} bytes per blurred shadow");
    // Every step of every shadow uses the same alpha, but the last one.
    let pdf = String::from_utf8_lossy(&shadowed.pdf);
    assert!(pdf.matches("/ca ").count() <= 2);
    // Deterministic, like the rest of the output.
    let again = render(
        &css("box-shadow: 0 2pt 8pt rgba(0, 0, 0, 0.25)"),
        &card.repeat(12),
    );
    assert_eq!(shadowed.pdf, again.pdf);
}

#[test]
fn a_shadow_alone_makes_a_box_paint() {
    let out = render(
        "#s { width: 100pt; height: 50pt; box-shadow: 0 0 0 1pt #000 }",
        "<div id=s></div>",
    );
    let bare = render("#s { width: 100pt; height: 50pt }", "<div id=s></div>");
    assert!(out.pdf.len() > bare.pdf.len());
    assert_eq!(effect(&out, "s").shadows.len(), 1);
}

// ---- parsing ----

#[test]
fn invalid_values_are_dropped_with_a_warning() {
    for declaration in [
        "transform: rotate(10)",
        "transform: translate(1pt, 2pt, 3pt)",
        "transform: scale(2pt)",
        "transform: spin(1turn)",
        "transform: translate3d(1px, 2px, 3px)",
        "transform: rotateX(45deg)",
        "transform: matrix(1, 0, 0, 1)",
        "transform-origin: top top",
        "transform-origin: left 10pt 5pt 2pt",
        "box-shadow: 1pt",
        "box-shadow: 1pt 1pt -2pt",
        "box-shadow: 1pt 1pt red blue",
        "box-shadow: inset inset 1pt 1pt",
        "overflow: sideways",
        "overflow: hidden clip scroll",
        "overflow-x: hidden clip",
    ] {
        let out = render(
            &format!("#a {{ width: 100pt; height: 40pt; {declaration} }}"),
            "<div id=a></div>",
        );
        let property = declaration.split(':').next().unwrap();
        assert!(
            out.warnings.iter().any(|w| w.contains(property)),
            "`{declaration}` should warn: {:?}",
            out.warnings
        );
        assert!(!has_effect(&out, "a"), "`{declaration}` should be dropped");
    }
    // 3D functions say why.
    let out = render("#a { transform: rotateY(45deg) }", "<div id=a></div>");
    assert!(out.warnings.iter().any(|w| w.contains("3D")));
}

#[test]
fn none_and_css_wide_keywords_reset_effects() {
    let out = render(
        "div { transform: rotate(5deg); box-shadow: 1pt 1pt red; overflow: hidden; opacity: 0.5 }
         #a { transform: none; box-shadow: none; overflow: visible; opacity: 1 }
         #b { transform: initial; box-shadow: initial; overflow: initial; opacity: initial }
         #c { transform: inherit; box-shadow: inherit; overflow: inherit; opacity: inherit }",
        "<div id=parent><div id=a>a</div><div id=b>b</div><div id=c>c</div></div>",
    );
    assert!(!has_effect(&out, "a"));
    assert!(!has_effect(&out, "b"));
    let (parent, c) = (effect(&out, "parent"), effect(&out, "c"));
    assert!(c.transform.is_some() && c.clip.is_some());
    assert_eq!(c.shadows.len(), parent.shadows.len());
    assert_close(c.opacity, 0.5, "inherited opacity");
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn unsupported_effects_are_reported() {
    let out = render(
        "p { filter: blur(2pt); mix-blend-mode: multiply; clip-path: circle(50%);
             text-overflow: ellipsis; overflow: hidden }",
        "<p>text</p>",
    );
    let warnings = out.warnings.join("\n");
    for property in ["filter", "mix-blend-mode", "clip-path", "text-overflow"] {
        assert!(warnings.contains(property), "{property}: {warnings}");
    }
    // Boxes the effects are not implemented for.
    let out = render(
        "tr { transform: rotate(5deg) } table { overflow: hidden }
         span { box-shadow: 0 0 2pt red }",
        "<table><tr id=row><td>cell</td></tr></table><p><span>inline</span></p>",
    );
    let warnings = out.warnings.join("\n");
    for reason in ["table rows", "overflow on a table", "inline box"] {
        assert!(warnings.contains(reason), "{reason}: {warnings}");
    }
}

// ---- page-level boxes ----

#[test]
fn effects_apply_to_fixed_boxes_and_margin_boxes() {
    let out = render(
        "#f { position: fixed; left: 0; top: 0; width: 50pt; height: 20pt; opacity: 0.3;
              transform: rotate(-90deg); overflow: hidden; box-shadow: 0 0 2pt #000 }
         #run { position: running(header); opacity: 0.6 }
         @page { @top-center { content: element(header) } }
         p { height: 600pt }",
        "<div id=run>Header</div><div id=f>stamp</div><p>one</p><p>two</p>",
    );
    let trace = pages(&out);
    assert_eq!(trace.len(), 2);
    for page in trace {
        let stamp = page.effect("f").expect("the fixed box on every page");
        assert_close(stamp.opacity, 0.3, "fixed opacity");
        assert!(stamp.transform.is_some() && stamp.clip.is_some());
        assert_eq!(stamp.shadows.len(), 1);
        assert_close(page.effect("run").unwrap().opacity, 0.6, "running element");
    }
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

// ---- border styles ----

/// The page content of `body`, rendered without stream compression on a
/// page with the default 75px (56.25pt) margins.
fn uncompressed_page(body: &str) -> String {
    let html = format!("<html><body style='margin: 0'>{body}</body></html>");
    let options = reasyprint::Options {
        compression: reasyprint::Compression::None,
        ..reasyprint::Options::default()
    };
    let out = reasyprint::Renderer::new().render(&html, &options).unwrap();
    String::from_utf8_lossy(&out.pdf).into_owned()
}

#[test]
fn a_double_border_is_two_lines_a_third_of_its_width() {
    // CSS Backgrounds 3 §4.2: the two lines and the gap between them each
    // take a third of the width. Same color on every side: one ring with
    // the gap's edges at a third and two thirds of the way in.
    let box_with = |border: &str| {
        uncompressed_page(&format!(
            "<div style='width: 90pt; height: 60pt; {border}'></div>"
        ))
    };
    let ring = box_with("border: 9pt double #000");
    for corner in [
        "56.25 56.25 m",
        "59.25 59.25 m",
        "62.25 62.25 m",
        "65.25 65.25 m",
    ] {
        assert!(ring.contains(corner), "missing the rectangle at {corner}");
    }
    // A solid ring has no gap.
    let solid = box_with("border: 9pt solid #000");
    assert!(!solid.contains("59.25 59.25 m") && solid.contains("65.25 65.25 m"));

    // A side of its own color: two mitred bands.
    let side = box_with("border: 9pt solid #000; border-top: 9pt double #f00");
    assert!(
        side.contains("56.25 56.25 m 164.25 56.25 l 161.25 59.25 l 59.25 59.25 l"),
        "outer line"
    );
    assert!(
        side.contains("62.25 62.25 m 158.25 62.25 l 155.25 65.25 l 65.25 65.25 l"),
        "inner line"
    );
}
