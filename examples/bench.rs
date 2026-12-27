//! Warm-render benchmark: one `Renderer`, many renders of each document.
//!
//!     cargo run --release --example bench -- [--runs N] [--pdf-variant NAME] [--tagged]
//!         [--compression default|none] file.html...
//!
//! Prints the median and the range of the wall-clock time per document, with
//! the per-stage medians. The first render of each file is excluded: it pays
//! for reading and parsing the fonts, which a warm worker does once.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use reasyprint::{Compression, DateTime, Options, PdfVariant, Renderer};

fn median(samples: &mut [Duration]) -> Duration {
    samples.sort();
    samples[samples.len() / 2]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut runs = 30usize;
    let mut files = Vec::new();
    let mut pdf_variant = PdfVariant::PDF;
    let mut tagged = false;
    let mut compression = Compression::Default;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--runs" {
            runs = args.next().ok_or("--runs needs a number")?.parse()?;
        } else if arg == "--pdf-variant" {
            pdf_variant = args.next().ok_or("--pdf-variant needs a name")?.parse()?;
        } else if arg == "--compression" {
            compression = args.next().ok_or("--compression needs a mode")?.parse()?;
        } else if arg == "--tagged" {
            tagged = true;
        } else {
            files.push(PathBuf::from(arg));
        }
    }
    if files.is_empty() || runs == 0 {
        return Err("usage: bench [--runs N] [--pdf-variant NAME] [--tagged] [--compression MODE] file.html...".into());
    }

    let renderer = Renderer::new();
    println!(
        "{:<16} {:>5} {:>9} {:>9} {:>9}   {:>7} {:>7} {:>7} {:>7}",
        "document", "pages", "median", "min", "max", "parse", "style", "layout", "paint"
    );
    for file in &files {
        let html = std::fs::read_to_string(file)?;
        let options = Options {
            base_dir: std::path::absolute(file)?.parent().map(PathBuf::from),
            pdf_variant,
            tagged,
            compression,
            // PDF/A needs a date; a fixed one keeps runs comparable.
            creation_date: pdf_variant.archival.map(|_| DateTime::from_unix(0)),
            ..Options::default()
        };
        let first = Instant::now();
        let warmup = renderer.render(&html, &options)?;
        let cold = first.elapsed();

        let mut totals = Vec::with_capacity(runs);
        let mut stages: [Vec<Duration>; 4] = Default::default();
        for _ in 0..runs {
            let started = Instant::now();
            let output = renderer.render(&html, &options)?;
            totals.push(started.elapsed());
            let t = output.timings;
            for (stage, value) in stages.iter_mut().zip([t.parse, t.style, t.layout, t.paint]) {
                stage.push(value);
            }
        }
        let (min, max) = (*totals.iter().min().unwrap(), *totals.iter().max().unwrap());
        let name = file.file_stem().and_then(|s| s.to_str()).unwrap_or("?");
        println!(
            "{:<16} {:>5} {:>7.2}ms {:>7.2}ms {:>7.2}ms   {:>7.2} {:>7.2} {:>7.2} {:>7.2}   (first render {:.2}ms)",
            name,
            warmup.page_count,
            ms(median(&mut totals)),
            ms(min),
            ms(max),
            ms(median(&mut stages[0])),
            ms(median(&mut stages[1])),
            ms(median(&mut stages[2])),
            ms(median(&mut stages[3])),
            ms(cold),
        );
    }
    Ok(())
}
