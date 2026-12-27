//! Structure-aware fuzzing of the whole pipeline: random but plausible HTML
//! and CSS, rendered end to end.
//!
//! Each case is generated from a 64-bit seed by a small deterministic PRNG,
//! so a failure is reproduced by its seed alone:
//!
//! ```sh
//! cargo test --test fuzz                                # a quick run (CI)
//! REASYPRINT_FUZZ_CASES=20000 cargo test --release --test fuzz -- --nocapture
//! REASYPRINT_FUZZ_SEED=0x1234abcd cargo test --test fuzz -- --nocapture
//! REASYPRINT_FUZZ_SEED=0x1234abcd REASYPRINT_FUZZ_DUMP=case.html cargo test --test fuzz
//! ```
//!
//! `REASYPRINT_FUZZ_VERBOSE=1` prints the page count and render time of
//! every case. A dumped case renders from `tests/` (its `@font-face` is
//! relative to it): `reasyprint case.html out.pdf -u tests --lenient`.
//!
//! The generator mixes valid documents with the edge cases real templates
//! and hostile input produce: huge, negative and zero lengths, nested
//! `calc()`/`min()`/`max()`/`clamp()`, table spans that overlap or exceed
//! the grid, every formatting context nested in every other, forced and
//! avoided breaks, positioned and running elements, bidirectional text,
//! unbalanced CSS. The invariants checked on every case:
//!
//! - the render does not panic and returns `Ok` (resources are lenient);
//! - it finishes within a time budget, so layout loops are caught;
//! - the output is a PDF with at least one page;
//! - it is deterministic: the same renderer twice, and a fresh renderer,
//!   give the same bytes.
//!
//! No dependency: stable Rust, no nightly or libFuzzer needed. Coverage
//! guidance is traded for structure, which reaches deep layout code that
//! byte-level mutation of HTML rarely does.

mod common;

use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use reasyprint::{Options, Renderer};

// ---- deterministic randomness ----

/// SplitMix64: tiny, fast, and good enough to drive a generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }
}

// ---- CSS ----

const UNITS: &[&str] = &[
    "px", "pt", "mm", "cm", "in", "em", "rem", "ex", "ch", "%", "vw", "vh", "fr", "",
];

fn number(rng: &mut Rng) -> String {
    // Absurd magnitudes are kept, but rare: a 1e9px box legitimately runs
    // to the page cap, which is slow and teaches little after the first time.
    match rng.below(50) {
        0..=4 => "0".into(),
        5..=9 => format!("-{}", rng.below(500)),
        10 => format!("{}", rng.below(100_000_000)),
        11..=15 => format!("{}.{}", rng.below(10), rng.below(1000)),
        16 => "1e9".into(),
        17..=19 => "-0.5".into(),
        _ => format!("{}", rng.below(200)),
    }
}

fn length(rng: &mut Rng, depth: usize) -> String {
    if depth < 3 && rng.chance(20) {
        let a = length(rng, depth + 1);
        let b = length(rng, depth + 1);
        return match rng.below(6) {
            0 => format!("calc({a} + {b})"),
            1 => format!("calc({a} - {b})"),
            2 => format!("calc({a} * {})", number(rng)),
            3 => format!("min({a}, {b})"),
            4 => format!("max({a}, {b}, {})", length(rng, depth + 1)),
            _ => format!("clamp({a}, {b}, {})", length(rng, depth + 1)),
        };
    }
    if rng.chance(5) {
        return rng
            .pick(&[
                "auto",
                "none",
                "inherit",
                "initial",
                "unset",
                "var(--x)",
                "var(--y, 3em)",
            ])
            .into();
    }
    format!("{}{}", number(rng), rng.pick(UNITS))
}

fn color(rng: &mut Rng) -> String {
    match rng.below(5) {
        0 => format!("#{:06x}", rng.next() & 0xff_ffff),
        1 => format!(
            "rgba({}, {}, {}, {})",
            rng.below(300),
            rng.below(256),
            rng.below(256),
            number(rng)
        ),
        2 => "transparent".into(),
        3 => "currentColor".into(),
        _ => rng.pick(&["red", "navy", "teal", "black", "white"]).into(),
    }
}

fn track_list(rng: &mut Rng) -> String {
    let n = 1 + rng.below(4);
    let tracks: Vec<String> = (0..n)
        .map(|_| match rng.below(6) {
            0 => format!("minmax({}, {})", length(rng, 1), length(rng, 1)),
            1 => format!(
                "repeat({}, {})",
                rng.pick(&["auto-fill", "auto-fit", "2", "0", "1000"]),
                length(rng, 1)
            ),
            2 => format!("fit-content({})", length(rng, 1)),
            3 => format!("{}fr", rng.below(5)),
            4 => "auto".into(),
            _ => length(rng, 1),
        })
        .collect();
    tracks.join(" ")
}

fn declaration(rng: &mut Rng) -> String {
    let (property, value): (&str, String) = match rng.below(44) {
        0 => (
            "display",
            rng.pick(&[
                "block",
                "inline",
                "inline-block",
                "flex",
                "inline-flex",
                "grid",
                "inline-grid",
                "table",
                "table-row",
                "table-cell",
                "table-row-group",
                "table-header-group",
                "table-footer-group",
                "list-item",
                "none",
                "contents",
                "flow-root",
            ])
            .into(),
        ),
        1 => (
            "position",
            rng.pick(&[
                "static",
                "relative",
                "absolute",
                "fixed",
                "running(head)",
                "sticky",
            ])
            .into(),
        ),
        2 => (
            rng.pick(&["top", "left", "right", "bottom"]),
            length(rng, 0),
        ),
        3 => (
            rng.pick(&[
                "width",
                "height",
                "min-width",
                "max-width",
                "min-height",
                "max-height",
                "flex-basis",
            ]),
            length(rng, 0),
        ),
        4 => (
            rng.pick(&[
                "margin",
                "padding",
                "margin-top",
                "padding-left",
                "margin-bottom",
            ]),
            length(rng, 0),
        ),
        5 => (
            rng.pick(&[
                "border",
                "border-top",
                "border-left",
                "border-bottom",
                "border-right",
            ]),
            format!(
                "{} {} {}",
                length(rng, 1),
                rng.pick(&[
                    "solid", "dashed", "dotted", "double", "hidden", "none", "groove"
                ]),
                color(rng)
            ),
        ),
        6 => (
            "border-collapse",
            rng.pick(&["collapse", "separate"]).into(),
        ),
        7 => ("border-spacing", length(rng, 0)),
        8 => ("float", rng.pick(&["left", "right", "none"]).into()),
        9 => ("columns", format!("{} {}", rng.below(6), length(rng, 1))),
        10 => ("column-span", rng.pick(&["all", "none"]).into()),
        11 => ("column-gap", length(rng, 0)),
        12 => (
            "flex",
            format!("{} {} {}", rng.below(4), rng.below(4), length(rng, 1)),
        ),
        13 => (
            "flex-direction",
            rng.pick(&["row", "column", "row-reverse", "column-reverse"])
                .into(),
        ),
        14 => (
            "flex-wrap",
            rng.pick(&["wrap", "nowrap", "wrap-reverse"]).into(),
        ),
        15 => (
            rng.pick(&[
                "align-items",
                "justify-content",
                "align-content",
                "align-self",
            ]),
            rng.pick(&[
                "center",
                "stretch",
                "flex-end",
                "space-between",
                "baseline",
                "end",
            ])
            .into(),
        ),
        16 => (
            rng.pick(&["grid-template-columns", "grid-template-rows"]),
            track_list(rng),
        ),
        17 => (
            "grid-template-areas",
            rng.pick(&["\"a a\" \"b c\"", "\"a\"", "\"a b\" \"a\"", "\". .\""])
                .into(),
        ),
        18 => (
            rng.pick(&["grid-column", "grid-row"]),
            format!(
                "{} / {}",
                rng.pick(&["1", "-1", "span 2", "a", "auto", "3", "span 1000"]),
                rng.pick(&["2", "-1", "span 3", "auto"])
            ),
        ),
        19 => ("gap", length(rng, 0)),
        20 => (
            rng.pick(&["break-before", "break-after", "page-break-before"]),
            rng.pick(&["page", "avoid", "column", "left", "right", "auto"])
                .into(),
        ),
        21 => (
            "break-inside",
            rng.pick(&["avoid", "auto", "avoid-page"]).into(),
        ),
        22 => (
            rng.pick(&["orphans", "widows"]),
            format!("{}", rng.below(12)),
        ),
        23 => (
            "overflow",
            rng.pick(&["hidden", "clip", "visible", "auto", "scroll"])
                .into(),
        ),
        24 => (
            "transform",
            format!(
                "{}({})",
                rng.pick(&["rotate", "scale", "translate", "skew", "matrix"]),
                match rng.below(3) {
                    0 => format!("{}deg", number(rng)),
                    1 => number(rng),
                    _ => "1, 0, 0, 1, 5, 5".into(),
                }
            ),
        ),
        25 => ("opacity", number(rng)),
        26 => (
            "box-shadow",
            format!(
                "{} {} {} {} {}",
                length(rng, 1),
                length(rng, 1),
                length(rng, 1),
                length(rng, 1),
                color(rng)
            ),
        ),
        27 => ("font-size", length(rng, 0)),
        28 => (
            "line-height",
            rng.pick(&["normal", "0", "1.5", "200%", "-1", "40pt"])
                .into(),
        ),
        29 => ("letter-spacing", length(rng, 0)),
        30 => (
            "white-space",
            rng.pick(&["pre", "nowrap", "pre-wrap", "pre-line", "normal"])
                .into(),
        ),
        31 => (
            "text-align",
            rng.pick(&["justify", "center", "right", "start", "end"])
                .into(),
        ),
        32 => ("direction", rng.pick(&["rtl", "ltr"]).into()),
        33 => ("hyphens", rng.pick(&["auto", "manual", "none"]).into()),
        34 => (
            "content",
            rng.pick(&[
                "\"x\"",
                "counter(page)",
                "counter(pages)",
                "string(title)",
                "element(head)",
                "target-counter(attr(href), page)",
                "counter(item) \". \"",
                "none",
                "attr(id)",
            ])
            .into(),
        ),
        35 => (
            rng.pick(&["counter-reset", "counter-increment"]),
            rng.pick(&["item", "page 3", "item -1", "x 1000000"]).into(),
        ),
        36 => ("string-set", "title content()".into()),
        37 => ("page", rng.pick(&["wide", "auto", "cover"]).into()),
        38 => (
            "vertical-align",
            rng.pick(&["middle", "top", "bottom", "baseline", "super", "-3px"])
                .into(),
        ),
        39 => ("text-indent", length(rng, 0)),
        40 => (
            "box-sizing",
            rng.pick(&["border-box", "content-box"]).into(),
        ),
        41 => (
            "background",
            format!(
                "{} url(missing.png) {} / {}",
                color(rng),
                length(rng, 1),
                length(rng, 1)
            ),
        ),
        42 => ("--x", length(rng, 0)),
        _ => ("border-radius", length(rng, 0)),
    };
    let important = if rng.chance(5) { " !important" } else { "" };
    format!("{property}: {value}{important}")
}

fn selector(rng: &mut Rng) -> String {
    let simple = |rng: &mut Rng| -> String {
        match rng.below(12) {
            0 => format!(".c{}", rng.below(6)),
            1 => format!("#e{}", rng.below(20)),
            2 => rng
                .pick(&[
                    "div", "p", "span", "td", "th", "tr", "table", "li", "h1", "section", "img",
                ])
                .into(),
            3 => "*".into(),
            4 => format!(
                ":nth-child({})",
                rng.pick(&["2n+1", "odd", "3", "-n+2", "0n"])
            ),
            5 => format!(":not(.c{})", rng.below(6)),
            6 => format!(":has(> .c{})", rng.below(6)),
            7 => rng
                .pick(&[
                    "::before",
                    "::after",
                    "::marker",
                    ":first-child",
                    ":last-child",
                    ":empty",
                ])
                .into(),
            8 => format!("[dir={}]", rng.pick(&["rtl", "ltr"])),
            9 => format!(":is(.c{}, p)", rng.below(6)),
            _ => format!(".c{}", rng.below(6)),
        }
    };
    let mut out = simple(rng);
    for _ in 0..rng.below(3) {
        out.push_str(rng.pick(&[" ", " > ", " + ", " ~ ", ""]));
        out.push_str(&simple(rng));
    }
    out
}

fn stylesheet(rng: &mut Rng) -> String {
    let mut css = String::from(
        "@font-face { font-family: Test; src: url(fonts/DejaVuSans.ttf) }\n\
         html { font: 10pt/1.4 Test }\n",
    );
    // Margin boxes inherit from the page, not from `html`, and `pre` asks
    // for `monospace`. Without a declared font both fall back to the system
    // fonts, whose first lookup by a new renderer scans every installed
    // font (a few hundred milliseconds): keep that path, but in few cases,
    // so the time goes to layout.
    if !rng.chance(10) {
        css.push_str("@page { font: 8pt/1.2 Test }\npre { font-family: Test }\n");
    }
    if rng.chance(60) {
        css.push_str(&format!(
            "@page {{ size: {}; margin: {}; @top-center {{ content: {} }} @bottom-right {{ content: counter(page) \"/\" counter(pages) }} }}\n",
            rng.pick(&["A4", "A5 landscape", "letter", "100mm 80mm", "10mm 10mm", "auto"]),
            length(rng, 0),
            rng.pick(&["string(title)", "element(head)", "\"Header\""]),
        ));
    }
    if rng.chance(20) {
        css.push_str(&format!(
            "@page wide {{ size: A4 landscape; margin: {} }}\n",
            length(rng, 0)
        ));
    }
    for _ in 0..rng.below(16) {
        let mut rule = format!("{} {{ ", selector(rng));
        for _ in 0..1 + rng.below(5) {
            rule.push_str(&declaration(rng));
            rule.push_str("; ");
        }
        rule.push_str("}\n");
        if rng.chance(10) {
            rule = format!("@media print {{ {rule} }}\n");
        }
        css.push_str(&rule);
    }
    if rng.chance(8) {
        // Unbalanced or garbled input: the parser must recover.
        css.push_str(rng.pick(&[
            "p { color: red",
            "}}}",
            "/* unterminated",
            "a { b: \"c",
            "@media { x {",
            "@page { @top { }",
        ]));
    }
    css
}

// ---- HTML ----

const WORDS: &[&str] = &[
    "lorem",
    "ipsum",
    "portefeuille",
    "allocation",
    "12 345,67 €",
    "–",
    "anticonstitutionnellement",
    "Aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
    "\u{00a0}",
    "\u{00ad}",
    "\u{202f}%",
    "مرحبا بالعالم",
    "שלום",
    "fi fl ffi",
    "1.",
    "   ",
    "x",
    "\u{200b}",
    "&amp;",
    "&lt;b&gt;",
];

fn text(rng: &mut Rng) -> String {
    let n = 1 + rng.below(12);
    let mut words: Vec<&str> = (0..n).map(|_| rng.pick(WORDS)).collect();
    // A character no declared font has sends the renderer to the system
    // fonts, whose first lookup scans them all: exercised, but rarely.
    if rng.chance(2) {
        words.push("\u{1F600} \u{4E2D}");
    }
    words.join(" ")
}

fn attrs(rng: &mut Rng, ids: &mut usize) -> String {
    let mut out = String::new();
    if rng.chance(50) {
        out.push_str(&format!(" class=\"c{} c{}\"", rng.below(6), rng.below(6)));
    }
    if rng.chance(40) {
        out.push_str(&format!(" id=e{}", *ids % 20));
        *ids += 1;
    }
    if rng.chance(8) {
        out.push_str(rng.pick(&[" dir=rtl", " dir=auto", " lang=fr", " lang=de", " lang=ar"]));
    }
    if rng.chance(12) {
        out.push_str(&format!(
            " style=\"{}\"",
            declaration(rng).replace('"', "'")
        ));
    }
    out
}

fn span_value(rng: &mut Rng) -> String {
    rng.pick(&["0", "1", "2", "3", "-1", "1000", "70000", "x"])
        .into()
}

fn table(rng: &mut Rng, depth: usize, ids: &mut usize, out: &mut String) {
    out.push_str(&format!("<table{}>", attrs(rng, ids)));
    let groups = [("thead", 20), ("tbody", 60), ("tfoot", 15)];
    let rows = rng.below(8);
    for row in 0..rows {
        let group = groups.iter().find(|(_, p)| rng.chance(*p)).map(|(g, _)| *g);
        if let Some(g) = group {
            out.push_str(&format!("<{g}>"));
        }
        out.push_str(&format!("<tr{}>", attrs(rng, ids)));
        for _ in 0..rng.below(5) {
            let tag = if row == 0 && rng.chance(40) {
                "th"
            } else {
                "td"
            };
            let mut a = attrs(rng, ids);
            if rng.chance(15) {
                a.push_str(&format!(" colspan={}", span_value(rng)));
            }
            if rng.chance(15) {
                a.push_str(&format!(" rowspan={}", span_value(rng)));
            }
            out.push_str(&format!("<{tag}{a}>"));
            if rng.chance(30) {
                element(rng, depth + 1, ids, out);
            } else {
                out.push_str(&text(rng));
            }
            out.push_str(&format!("</{tag}>"));
        }
        out.push_str("</tr>");
        if let Some(g) = group {
            out.push_str(&format!("</{g}>"));
        }
    }
    out.push_str("</table>");
}

fn element(rng: &mut Rng, depth: usize, ids: &mut usize, out: &mut String) {
    if depth > 6 || rng.chance(15) {
        out.push_str(&text(rng));
        return;
    }
    match rng.below(14) {
        0 | 1 => table(rng, depth, ids, out),
        2 => {
            out.push_str(&format!("<ul{}>", attrs(rng, ids)));
            for _ in 0..rng.below(5) {
                out.push_str("<li>");
                element(rng, depth + 1, ids, out);
                out.push_str("</li>");
            }
            out.push_str("</ul>");
        }
        3 => out.push_str(&format!(
            "<img{} src=\"{}\" alt=\"\" width={}>",
            attrs(rng, ids),
            rng.pick(&["missing.png", "data:image/png;base64,iVBORw0KGgo=", "data:image/svg+xml,<svg xmlns='http://www.w3.org/2000/svg' width='10' height='10'><rect width='10' height='10'/></svg>"]),
            rng.below(400)
        )),
        4 => out.push_str(&format!(
            "<svg width=\"{}\" height=\"20\"><circle cx=\"10\" cy=\"10\" r=\"{}\"/></svg>",
            rng.below(300),
            rng.below(50)
        )),
        5 => out.push_str("<br>"),
        6 => out.push_str(&format!("<pre{}>{}\n\t{}</pre>", attrs(rng, ids), text(rng), text(rng))),
        7 => out.push_str(&format!("<a href=\"#e{}\">{}</a>", rng.below(20), text(rng))),
        8 => out.push_str(&format!("<h{0}{1}>{2}</h{0}>", 1 + rng.below(3), attrs(rng, ids), text(rng))),
        9 => out.push_str(&format!("<span{}>{}</span>", attrs(rng, ids), text(rng))),
        _ => {
            let tag = rng.pick(&["div", "p", "section", "span", "header"]);
            out.push_str(&format!("<{tag}{}>", attrs(rng, ids)));
            for _ in 0..rng.below(5) {
                element(rng, depth + 1, ids, out);
            }
            out.push_str(&format!("</{tag}>"));
        }
    }
}

fn document(seed: u64) -> String {
    let mut rng = Rng(seed);
    let css = stylesheet(&mut rng);
    let mut body = String::new();
    let mut ids = 0;
    for _ in 0..1 + rng.below(6) {
        element(&mut rng, 0, &mut ids, &mut body);
    }
    format!(
        "<!doctype html><html lang=en><head><title>fuzz</title><style>{css}</style></head><body>{body}</body></html>"
    )
}

// ---- driver ----

fn env_ms(name: &str, debug: u64, release: u64) -> Duration {
    let default = if cfg!(debug_assertions) {
        debug
    } else {
        release
    };
    let ms = std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default);
    Duration::from_millis(ms)
}

/// Time a render may take without being reported as slow, unless it is
/// long because the document is (more than `SLOW_PER_PAGE` per page).
fn budget() -> Duration {
    env_ms("REASYPRINT_FUZZ_BUDGET_MS", 30_000, 10_000)
}

/// Time after which a render counts as a hang. A document can legitimately
/// run to the 100 000-page cap, which takes seconds; a hang never returns.
fn hang_timeout() -> Duration {
    env_ms("REASYPRINT_FUZZ_HANG_MS", 300_000, 120_000)
}

const SLOW_PER_PAGE: Duration = Duration::from_millis(5);

/// Documents longer than this are rendered once: rendering 100 000 pages
/// three times to compare bytes costs minutes and finds nothing new.
const RERENDER_PAGES: usize = 2_000;

fn options() -> Options {
    Options {
        base_dir: Some(common::tests_dir()),
        strict_resources: false,
        ..Options::default()
    }
}

/// Renders one generated document and checks the invariants. Returns a
/// description of the failure, if any.
fn check(seed: u64) -> Result<(), String> {
    let html = document(seed);
    let (send, receive) = mpsc::channel();
    let worker_html = html.clone();
    let worker = thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let renderer = Renderer::new();
            let started = Instant::now();
            let first = renderer.render(&worker_html, &options());
            let elapsed = started.elapsed();
            let long = first.as_ref().is_ok_and(|o| o.page_count > RERENDER_PAGES);
            let again = (!long).then(|| {
                (
                    renderer.render(&worker_html, &options()),
                    Renderer::new().render(&worker_html, &options()),
                )
            });
            let _ = send.send((first, elapsed, again));
        })
        .expect("spawn a render thread");
    match receive.recv_timeout(hang_timeout()) {
        Ok((first, elapsed, again)) => {
            let _ = worker.join();
            let first = first.map_err(|e| format!("render failed: {e}"))?;
            if !first.pdf.starts_with(b"%PDF-") || first.page_count == 0 {
                return Err(format!(
                    "not a PDF, or no page ({} pages)",
                    first.page_count
                ));
            }
            if let Some((second, fresh)) = again {
                let second = second.map_err(|e| format!("second render failed: {e}"))?;
                let fresh = fresh.map_err(|e| format!("fresh render failed: {e}"))?;
                if first.pdf != second.pdf {
                    return Err("the same renderer gave different bytes".into());
                }
                if first.pdf != fresh.pdf {
                    return Err("a fresh renderer gave different bytes".into());
                }
            }
            if std::env::var_os("REASYPRINT_FUZZ_VERBOSE").is_some() {
                eprintln!(
                    "seed {seed:#x}: {} pages, {} bytes of HTML, {:?}",
                    first.page_count,
                    html.len(),
                    elapsed
                );
            }
            let per_page = elapsed / first.page_count as u32;
            if elapsed > budget() && per_page > SLOW_PER_PAGE {
                return Err(format!(
                    "too slow: {elapsed:?} for {} pages",
                    first.page_count
                ));
            }
            Ok(())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let message = match worker.join() {
                Err(panic) => panic
                    .downcast_ref::<String>()
                    .cloned()
                    .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
                    .unwrap_or_else(|| "non-string panic".into()),
                Ok(()) => "worker exited without a result".into(),
            };
            Err(format!("panicked: {message}"))
        }
        // The thread cannot be stopped; it is leaked and the test fails.
        Err(mpsc::RecvTimeoutError::Timeout) => {
            Err(format!("hang: no result after {:?}", hang_timeout()))
        }
    }
}

fn parse_seed(text: &str) -> u64 {
    let text = text.trim();
    match text.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16).expect("hex seed"),
        None => text.parse().expect("decimal seed"),
    }
}

#[test]
fn generated_documents_render_deterministically() {
    if let Ok(seed) = std::env::var("REASYPRINT_FUZZ_SEED") {
        let seed = parse_seed(&seed);
        if let Some(path) = std::env::var_os("REASYPRINT_FUZZ_DUMP") {
            std::fs::write(&path, document(seed)).expect("write the generated document");
            if std::env::var_os("REASYPRINT_FUZZ_DUMP_ONLY").is_some() {
                return;
            }
        }
        if let Err(failure) = check(seed) {
            panic!("seed {seed:#x}: {failure}");
        }
        return;
    }
    let cases: u64 = std::env::var("REASYPRINT_FUZZ_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(48);
    // A fixed start keeps the default run reproducible; a long run can
    // explore elsewhere with REASYPRINT_FUZZ_START.
    let start = std::env::var("REASYPRINT_FUZZ_START")
        .map(|v| parse_seed(&v))
        .unwrap_or(0x5eed);
    let began = Instant::now();
    let mut failures = Vec::new();
    for i in 0..cases {
        let seed = start.wrapping_add(i).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        if let Err(failure) = check(seed) {
            eprintln!("seed {seed:#x}: {failure}");
            // A hung render thread cannot be stopped and skews the timing
            // of every later case: stop at the first one.
            let hang = failure.starts_with("hang");
            failures.push((seed, failure));
            if hang || failures.len() >= 10 {
                break;
            }
        }
    }
    eprintln!("{cases} cases in {:?}", began.elapsed());
    assert!(
        failures.is_empty(),
        "{} failing seeds (rerun one with REASYPRINT_FUZZ_SEED=<seed>):\n{}",
        failures.len(),
        failures
            .iter()
            .map(|(seed, failure)| format!("  {seed:#x}: {failure}"))
            .collect::<Vec<_>>()
            .join("\n")
    );
}
