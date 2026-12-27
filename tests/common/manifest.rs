//! Corpus manifests: documents with their expected page count and checks
//! on page text, shared by the private and the public corpus tests.
//!
//! ```text
//! # file          pages
//! invoice.html    2
//! report.html     21
//!     passes 2
//!     page 1 lacks Page
//!     page 2 contains Contents
//!     every page from 3 contains Annual operations review 2026
//! ```
//!
//! Every document must also render without warnings.

use reasyprint::{Output, PageTrace};

pub struct Document {
    pub file: String,
    pub pages: usize,
    pub checks: Vec<Check>,
}

pub enum Check {
    /// The number of layout passes.
    Passes(u32),
    /// Text a page must (or must not) contain; pages are numbered from 1.
    Page {
        page: usize,
        text: String,
        present: bool,
    },
    /// Text every page from the given one must contain.
    EveryPageFrom { first: usize, text: String },
}

pub fn parse_manifest(source: &str) -> Vec<Document> {
    let mut documents: Vec<Document> = Vec::new();
    for (number, raw) in source.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim_end();
        if line.trim().is_empty() {
            continue;
        }
        let fail =
            |reason: &str| -> ! { panic!("manifest line {}: {reason}: `{raw}`", number + 1) };
        let words: Vec<&str> = line.split_whitespace().collect();
        if !raw.starts_with(char::is_whitespace) {
            let [file, pages] = words[..] else {
                fail("expected `<file> <pages>`")
            };
            let pages = pages.parse().unwrap_or_else(|_| fail("invalid page count"));
            documents.push(Document {
                file: file.to_string(),
                pages,
                checks: Vec::new(),
            });
            continue;
        }
        let Some(document) = documents.last_mut() else {
            fail("check before any document")
        };
        let check = match words[..] {
            ["passes", count] => {
                Check::Passes(count.parse().unwrap_or_else(|_| fail("invalid count")))
            }
            ["page", page, verb @ ("contains" | "lacks"), ref text @ ..] if !text.is_empty() => {
                Check::Page {
                    page: page.parse().unwrap_or_else(|_| fail("invalid page number")),
                    text: text.join(" "),
                    present: verb == "contains",
                }
            }
            ["every", "page", "from", first, "contains", ref text @ ..] if !text.is_empty() => {
                Check::EveryPageFrom {
                    first: first
                        .parse()
                        .unwrap_or_else(|_| fail("invalid page number")),
                    text: text.join(" "),
                }
            }
            _ => fail("unknown check"),
        };
        document.checks.push(check);
    }
    documents
}

fn page<'a>(trace: &'a [PageTrace], number: usize, file: &str) -> &'a PageTrace {
    trace
        .get(number.wrapping_sub(1))
        .unwrap_or_else(|| panic!("{file}: no page {number}"))
}

pub fn verify(document: &Document, output: &Output) {
    let file = &document.file;
    assert_eq!(output.page_count, document.pages, "{file}: page count");
    assert!(output.warnings.is_empty(), "{file}: {:?}", output.warnings);
    let trace = output.trace.as_deref().expect("trace was requested");
    for check in &document.checks {
        match check {
            Check::Passes(count) => {
                assert_eq!(output.layout_passes, *count, "{file}: layout passes")
            }
            Check::Page {
                page: number,
                text,
                present,
            } => {
                let content = page(trace, *number, file).text();
                assert_eq!(
                    content.contains(text.as_str()),
                    *present,
                    "{file}: page {number} should {} `{text}`; it reads: {content}",
                    if *present { "contain" } else { "lack" },
                );
            }
            Check::EveryPageFrom { first, text } => {
                for number in *first..=trace.len() {
                    let content = page(trace, number, file).text();
                    assert!(
                        content.contains(text.as_str()),
                        "{file}: page {number} lacks `{text}`"
                    );
                }
            }
        }
    }
}
