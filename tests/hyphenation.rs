//! Hyphenation: `hyphens`, soft hyphens, and the hyphen that shows a break.
//!
//! The bundled DejaVu Sans has U+2010 HYPHEN, which is what
//! `hyphenate-character: auto` draws. Lines are read from the layout trace.

mod common;

use common::*;
use reasyprint::{BoxTrace, Output, TextTrace};

const HYPHEN: char = '\u{2010}';
const SHY: char = '\u{ad}';

const FRENCH: &str = "Les investissements internationaux représentent \
                      une diversification considérable du portefeuille.";
const ENGLISH: &str = "Diversification considerations notwithstanding, \
                       international investments represent extraordinary opportunities.";

/// The runs of the first page grouped into lines, top to bottom.
fn line_runs(output: &Output) -> Vec<Vec<TextTrace>> {
    let mut runs: Vec<TextTrace> = pages(output)[0].texts.clone();
    runs.sort_by(|a, b| a.baseline.total_cmp(&b.baseline).then(a.x.total_cmp(&b.x)));
    let mut lines: Vec<Vec<TextTrace>> = Vec::new();
    for run in runs {
        match lines.last_mut() {
            Some(line) if (line[0].baseline - run.baseline).abs() < 0.5 => line.push(run),
            _ => lines.push(vec![run]),
        }
    }
    lines
}

/// The text of each line of the first page.
fn lines(output: &Output) -> Vec<String> {
    line_runs(output)
        .iter()
        .map(|line| line.iter().map(|run| run.text.as_str()).collect())
        .collect()
}

fn element(output: &Output, id: &str) -> BoxTrace {
    pages(output)
        .iter()
        .find_map(|page| page.element(id))
        .unwrap_or_else(|| panic!("no element #{id} in the trace"))
        .clone()
}

#[test]
fn french_breaks_at_syllable_boundaries() {
    let out = render(
        "div { width: 120pt; hyphens: auto }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    assert_eq!(
        lines(&out),
        [
            "Les investissements in\u{2010}",
            "ternationaux repré\u{2010}",
            "sentent une diversifica\u{2010}",
            "tion considérable du",
            "portefeuille.",
        ]
    );
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn english_breaks_at_syllable_boundaries() {
    // The region subtag does not matter: the primary language selects the patterns.
    let out = render(
        "div { width: 120pt; hyphens: auto }",
        &format!("<div lang=en-GB>{ENGLISH}</div>"),
    );
    assert_eq!(
        lines(&out),
        [
            "Diversification consid\u{2010}",
            "erations notwithstand\u{2010}",
            "ing, international in\u{2010}",
            "vestments represent",
            "extraordinary opportu\u{2010}",
            "nities.",
        ]
    );
}

#[test]
fn the_language_is_inherited_from_the_root_element() {
    let html = format!(
        "<!doctype html><html lang=fr><head><style>{BASE_CSS}
         div {{ width: 120pt; hyphens: auto }}</style></head><body><div>{FRENCH}</div></body></html>"
    );
    let out = reasyprint::Renderer::new()
        .render(&html, &options())
        .unwrap();
    assert!(lines(&out)[0].ends_with(HYPHEN), "{:?}", lines(&out));
}

#[test]
fn manual_hyphenation_leaves_words_whole() {
    // `manual` is the initial value: the same text only breaks between words.
    let out = render(
        "div { width: 120pt }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    let lines = lines(&out);
    assert!(lines.iter().all(|line| !line.contains(HYPHEN)), "{lines:?}");
    assert_eq!(lines[0], "Les investissements");
}

#[test]
fn a_hyphenated_line_fits_with_its_hyphen() {
    let out = render(
        "div { width: 120pt; hyphens: auto }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    for line in line_runs(&out) {
        let last = line.last().unwrap();
        assert!(
            last.x + last.width <= MARGIN + 120.0 + 0.01,
            "`{}` ends at {}",
            last.text,
            last.x + last.width - MARGIN
        );
    }
}

#[test]
fn justified_lines_reach_the_edge_with_their_hyphen() {
    let out = render(
        "div { width: 120pt; hyphens: auto; text-align: justify }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    let runs = line_runs(&out);
    let first = runs[0].last().unwrap();
    assert!(first.text.ends_with(HYPHEN));
    assert_close(
        first.x + first.width,
        MARGIN + 120.0,
        "justified to the edge",
    );
}

#[test]
fn soft_hyphens_break_with_a_hyphen_and_are_invisible_otherwise() {
    // Wide enough: the soft hyphen takes no room and shows nothing.
    let plain = render("div { width: 300pt }", "<div>extraordinaire</div>");
    let soft = render("div { width: 300pt }", "<div>extra&shy;ordinaire</div>");
    let (plain, soft) = (&pages(&plain)[0].texts[0], &pages(&soft)[0].texts[0]);
    assert_close(soft.width, plain.width, "a soft hyphen has no advance");
    assert!(!soft.text.contains(HYPHEN));

    // Too narrow for the word: it breaks at the soft hyphen, and only there.
    let out = render("div { width: 60pt }", "<div>un extra&shy;ordinaire</div>");
    assert_eq!(
        lines(&out),
        [format!("un extra{SHY}{HYPHEN}"), "ordinaire".to_string()]
    );
}

#[test]
fn soft_hyphens_win_over_the_patterns() {
    // CSS Text 3 §5.4: within a word, soft hyphens take priority over
    // automatic hyphenation. The patterns would break after "extraor".
    let out = render(
        "div { width: 62pt; hyphens: auto }",
        "<div lang=fr>ex&shy;traordinaire</div>",
    );
    assert_eq!(lines(&out)[0], format!("ex{SHY}{HYPHEN}"));
}

#[test]
fn hyphens_none_ignores_soft_hyphens() {
    let out = render(
        "div { width: 60pt; hyphens: none }",
        "<div>un extra&shy;ordinaire</div>",
    );
    assert_eq!(lines(&out), ["un", &format!("extra{SHY}ordinaire")]);
}

#[test]
fn a_missing_or_unknown_language_is_reported() {
    let css = "div { width: 120pt; hyphens: auto }";
    let out = render(css, &format!("<div>{FRENCH}</div>"));
    assert!(lines(&out).iter().all(|line| !line.contains(HYPHEN)));
    let warnings = out.warnings.join("\n");
    assert!(warnings.contains("`lang` attribute"), "{warnings}");

    let out = render(
        css,
        &format!("<div lang=tlh>{FRENCH}</div><div lang=tlh>{FRENCH}</div>"),
    );
    assert!(lines(&out).iter().all(|line| !line.contains(HYPHEN)));
    let about_language: Vec<&String> = out
        .warnings
        .iter()
        .filter(|w| w.contains("`tlh`"))
        .collect();
    assert_eq!(about_language.len(), 1, "reported once: {:?}", out.warnings);
}

#[test]
fn acronyms_numbers_and_unbreakable_text_stay_whole() {
    let css = "div { width: 60pt; hyphens: auto }";
    let out = render(css, "<div lang=fr>INTERNATIONALISATION</div>");
    assert_eq!(lines(&out), ["INTERNATIONALISATION"]);
    let out = render(css, "<div lang=fr>internationalisation2024</div>");
    assert_eq!(lines(&out), ["internationalisation2024"]);
    let out = render(
        css,
        "<div lang=fr style='white-space: nowrap'>internationalisation</div>",
    );
    assert_eq!(lines(&out), ["internationalisation"]);
    // The same word does break when nothing forbids it.
    let out = render(css, "<div lang=fr>internationalisation</div>");
    assert!(lines(&out).len() > 1);
}

#[test]
fn hyphenate_character_and_limits_are_honoured() {
    let out = render(
        "div { width: 120pt; hyphens: auto; hyphenate-character: '-' }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    assert_eq!(lines(&out)[0], "Les investissements in-");

    // No word of the text has 20 characters: nothing may be hyphenated.
    let out = render(
        "div { width: 120pt; hyphens: auto; hyphenate-limit-chars: 20 }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    assert!(lines(&out).iter().all(|line| !line.contains(HYPHEN)));

    // At least four characters before the break: "in-" is no longer allowed.
    let out = render(
        "div { width: 120pt; hyphens: auto; hyphenate-limit-chars: auto 4 }",
        &format!("<div lang=fr>{FRENCH}</div>"),
    );
    assert_eq!(lines(&out)[0], "Les investissements");
}

#[test]
fn a_word_crossing_inline_boxes_is_hyphenated_as_one() {
    // "internationaux" is looked up whole although it is split over two
    // boxes; the hyphen takes the style of the text it follows.
    let out = render(
        "div { width: 120pt; hyphens: auto } b { font-size: 12pt }",
        "<div lang=fr>Les investissements <b>inter</b>nationaux</div>",
    );
    let runs = line_runs(&out);
    let last = runs[0].last().unwrap();
    assert_eq!(last.text, format!("in{HYPHEN}"));
    assert_close(last.font_size, 12.0, "the hyphen belongs to the bold run");
    assert_eq!(lines(&out)[1], "ternationaux");
}

#[test]
fn hyphenation_narrows_the_min_content_width_of_a_table_cell() {
    // A table narrower than its content is as wide as its min-content
    // width: one part of the word with its hyphen instead of the whole word.
    let body = "<table><tr><td id=cell lang=fr>internationalisation</td></tr></table>";
    let css = "table { width: 10pt; border-collapse: collapse } td { padding: 0 }";
    let whole = render(css, body);
    let hyphenated = render(&format!("{css} td {{ hyphens: auto }}"), body);
    let (whole, hyphenated) = (element(&whole, "cell"), element(&hyphenated, "cell"));
    assert!(
        hyphenated.width < whole.width / 2.0,
        "{} vs {}",
        hyphenated.width,
        whole.width
    );
    // Every line of the cell fits in it.
    let out = render(&format!("{css} td {{ hyphens: auto }}"), body);
    let runs = line_runs(&out);
    assert!(runs.len() > 3);
    for line in &runs {
        let run = &line[0];
        assert!(
            run.x + run.width <= hyphenated.x + hyphenated.width + 0.01,
            "{}",
            run.text
        );
    }
    let text: String = lines(&out).concat().replace(HYPHEN, "");
    assert_eq!(text, "internationalisation");
}

#[test]
fn a_word_wider_than_its_line_is_cut_at_every_opportunity() {
    // Even alone on its line the word does not fit: it is hyphenated again
    // on each following line rather than left overflowing.
    let out = render(
        "div { width: 40pt; hyphens: auto }",
        "<div lang=fr>internationalisation</div>",
    );
    let lines = lines(&out);
    assert_eq!(lines.concat().replace(HYPHEN, ""), "internationalisation");
    assert!(lines.len() >= 3, "{lines:?}");
    assert!(
        lines[..lines.len() - 1]
            .iter()
            .all(|line| line.ends_with(HYPHEN))
    );
    assert!(!lines.last().unwrap().contains(HYPHEN));
}
