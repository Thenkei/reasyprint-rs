//! Command-line interface: `reasyprint input.html output.pdf`.

use std::io::{Read, Write};
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use reasyprint::{Compression, DateTime, Options, PdfVariant, Renderer, ResourcePolicy};

const USAGE: &str = "\
Usage: reasyprint [OPTIONS] <INPUT> <OUTPUT>

Renders an HTML document to PDF.

Arguments:
  <INPUT>   HTML file, or `-` for standard input
  <OUTPUT>  PDF file, or `-` for standard output

Options:
  -u, --base-url <DIR>     Directory that relative URLs resolve against
                           (default: the directory of INPUT)
      --allow-root <DIR>   Only load local resources under DIR (repeatable)
      --lenient            Skip resources that fail to load instead of failing
      --pdf-variant <NAME> Standard the PDF must conform to: pdf (default),
                           pdf/a-1b, pdf/a-1a, pdf/a-2b, pdf/a-2u, pdf/a-2a,
                           pdf/a-3b, pdf/a-3u, pdf/a-3a, pdf/a-4, pdf/ua-1, or
                           a PDF/A level and pdf/ua-1 joined by `+`. Fails,
                           listing the violations, if the document cannot
                           conform. Checked by the built-in validator only
      --tagged             Write a tagged PDF (structure tree) without
                           claiming a standard
      --creation-date <DATE>
                           Creation date as YYYY-MM-DD[Thh:mm[:ss][Z|+hh:mm]],
                           or `now`. Never set implicitly, so that output is
                           reproducible; PDF/A requires one (or a
                           <meta name=dcterms.created> in the document)
      --compression <MODE> Compression of page content streams: default
                           (deflated, smallest files) or none (about a third
                           faster, files about twice as large). Fonts and
                           images are compressed either way
      --max-pages <N>      Fail if the document needs more than N pages,
                           before painting any (default: no limit below the
                           built-in cap of 100 000 pages)
      --stats             Print timings and page count to standard error
  -q, --quiet              Do not print warnings
  -h, --help               Print this help
  -V, --version            Print the version";

struct Args {
    input: String,
    output: String,
    base_dir: Option<PathBuf>,
    roots: Vec<PathBuf>,
    lenient: bool,
    stats: bool,
    quiet: bool,
    pdf_variant: PdfVariant,
    tagged: bool,
    creation_date: Option<DateTime>,
    compression: Compression,
    max_pages: Option<NonZeroU32>,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut positional = Vec::new();
    let mut base_dir = None;
    let mut roots = Vec::new();
    let (mut lenient, mut stats, mut quiet) = (false, false, false);
    let mut pdf_variant = PdfVariant::PDF;
    let mut tagged = false;
    let mut creation_date = None;
    let mut compression = Compression::Default;
    let mut max_pages = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                println!("reasyprint {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "-u" | "--base-url" => {
                base_dir = Some(PathBuf::from(
                    args.next().ok_or("--base-url needs a directory")?,
                ));
            }
            "--allow-root" => roots.push(PathBuf::from(
                args.next().ok_or("--allow-root needs a directory")?,
            )),
            "--lenient" => lenient = true,
            "--pdf-variant" => {
                pdf_variant = args
                    .next()
                    .ok_or("--pdf-variant needs a name")?
                    .parse()
                    .map_err(|e| format!("--pdf-variant: {e}"))?;
            }
            "--tagged" => tagged = true,
            "--creation-date" => {
                let value = args.next().ok_or("--creation-date needs a date")?;
                creation_date = Some(if value == "now" {
                    // The only place the clock is read, and only on request.
                    let since_epoch = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_err(|e| format!("--creation-date now: {e}"))?;
                    DateTime::from_unix(since_epoch.as_secs() as i64)
                } else {
                    value.parse().map_err(|e| format!("--creation-date: {e}"))?
                });
            }
            "--compression" => {
                compression = args
                    .next()
                    .ok_or("--compression needs a mode")?
                    .parse()
                    .map_err(|e| format!("--compression: {e}"))?;
            }
            "--max-pages" => {
                let value = args.next().ok_or("--max-pages needs a number")?;
                max_pages = Some(value.parse().map_err(|_| {
                    format!("--max-pages: `{value}` is not a page count of at least 1")
                })?);
            }
            "--stats" => stats = true,
            "-q" | "--quiet" => quiet = true,
            "-" => positional.push(arg),
            flag if flag.starts_with('-') => return Err(format!("unknown option `{flag}`")),
            _ => positional.push(arg),
        }
    }
    let [input, output] = <[String; 2]>::try_from(positional)
        .map_err(|_| "expected <INPUT> and <OUTPUT>".to_string())?;
    Ok(Some(Args {
        input,
        output,
        base_dir,
        roots,
        lenient,
        stats,
        quiet,
        pdf_variant,
        tagged,
        creation_date,
        compression,
        max_pages,
    }))
}

fn run(args: Args) -> Result<(), String> {
    let html = if args.input == "-" {
        let mut buffer = String::new();
        std::io::stdin()
            .read_to_string(&mut buffer)
            .map_err(|e| format!("cannot read standard input: {e}"))?;
        buffer
    } else {
        std::fs::read_to_string(&args.input)
            .map_err(|e| format!("cannot read `{}`: {e}", args.input))?
    };
    let base_dir = args.base_dir.or_else(|| {
        (args.input != "-")
            .then(|| std::path::absolute(&args.input).ok())
            .flatten()
            .and_then(|path| path.parent().map(PathBuf::from))
    });
    let options = Options {
        base_dir,
        policy: ResourcePolicy {
            allowed_roots: args.roots,
        },
        strict_resources: !args.lenient,
        pdf_variant: args.pdf_variant,
        tagged: args.tagged,
        creation_date: args.creation_date,
        compression: args.compression,
        max_pages: args.max_pages,
        ..Options::default()
    };
    let output = Renderer::new()
        .render(&html, &options)
        .map_err(|e| e.to_string())?;

    if args.output == "-" {
        std::io::stdout()
            .write_all(&output.pdf)
            .map_err(|e| format!("cannot write standard output: {e}"))?;
    } else {
        std::fs::write(&args.output, &output.pdf)
            .map_err(|e| format!("cannot write `{}`: {e}", args.output))?;
    }
    if !args.quiet {
        for warning in &output.warnings {
            eprintln!("warning: {warning}");
        }
    }
    if args.stats {
        let t = output.timings;
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        eprintln!(
            "pages={} bytes={} passes={} parse={:.2}ms style={:.2}ms layout={:.2}ms paint={:.2}ms total={:.2}ms",
            output.page_count,
            output.pdf.len(),
            output.layout_passes,
            ms(t.parse),
            ms(t.style),
            ms(t.layout),
            ms(t.paint),
            ms(t.total),
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    match parse_args() {
        Ok(None) => ExitCode::SUCCESS,
        Ok(Some(args)) => match run(args) {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("error: {message}");
                ExitCode::FAILURE
            }
        },
        Err(message) => {
            eprintln!("error: {message}\n\n{USAGE}");
            ExitCode::from(2)
        }
    }
}
