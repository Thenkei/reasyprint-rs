//! Request handling, independent of the Lambda runtime so that it can be
//! tested on any host.
//!
//! Two event shapes:
//!
//! - `{"html": "...", "base_dir"?: "...", "return_pdf"?: true, "max_pages"?: n}`
//!   renders the HTML once and returns the PDF in base64 (the production
//!   shape: HTML in, PDF out);
//! - `{"document": "bench/corpus/report.html", "runs"?: n, "max_pages"?: n}`
//!   renders a file of the deployment package `runs` times and returns the
//!   timings (the benchmark shape).
//!
//! The handler only ever reads files under the task root
//! (`LAMBDA_TASK_ROOT`, where Lambda unpacks the deployment package):
//!
//! - `base_dir` and `document` must be relative paths without `..`; once
//!   joined to the root and canonicalized (symbolic links resolved), they
//!   must still lie under it;
//! - every render runs with a resource policy limited to the root, so a
//!   caller's HTML cannot load `/proc/self/environ` (the function's
//!   credentials), `file:///etc/passwd` or `../../anything` as an image, a
//!   font or a stylesheet. The renderer never fetches network URLs;
//! - file errors are reported without the paths they concern.

use std::num::NonZeroU32;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use reasyprint::{Options, Renderer, ResourcePolicy};
use serde::Deserialize;
use serde_json::{Value, json};

/// The most renders one benchmark request may ask for.
const MAX_RUNS: u32 = 1000;

/// An invocation's payload. Exactly one of `html` and `document` is set.
#[derive(Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub html: Option<String>,
    pub base_dir: Option<String>,
    pub return_pdf: Option<bool>,
    pub document: Option<String>,
    pub runs: Option<u32>,
    pub max_pages: Option<u32>,
}

/// State kept for the life of an execution environment: one renderer, so
/// that fonts parsed by the first invocation are reused by the next ones.
pub struct Handler {
    renderer: Renderer,
    root: PathBuf,
    init_ms: f64,
    first: AtomicBool,
}

impl Handler {
    /// Creates the renderer; `root` is the task root, canonicalized so that
    /// paths can be compared with it once their links are resolved.
    pub fn new(root: PathBuf) -> Self {
        let start = Instant::now();
        let renderer = Renderer::new();
        Handler {
            renderer,
            root: root.canonicalize().unwrap_or(root),
            init_ms: start.elapsed().as_secs_f64() * 1000.0,
            first: AtomicBool::new(true),
        }
    }

    pub fn handle(&self, request: Request) -> Result<Value, String> {
        let max_pages = match request.max_pages {
            None => None,
            Some(n) => Some(NonZeroU32::new(n).ok_or("max_pages must be at least 1")?),
        };
        match (&request.html, &request.document) {
            (Some(html), None) => {
                if request.runs.is_some() {
                    return Err("runs only applies to a document request".into());
                }
                let base_dir = match request.base_dir.as_deref() {
                    Some(dir) => Some(self.under_root(dir, "base_dir")?),
                    None => None,
                };
                self.render(
                    html,
                    base_dir,
                    request.return_pdf.unwrap_or(true),
                    max_pages,
                )
            }
            (None, Some(document)) => {
                if request.base_dir.is_some() || request.return_pdf.is_some() {
                    return Err("base_dir and return_pdf only apply to an html request".into());
                }
                let runs = request.runs.unwrap_or(1);
                if runs == 0 || runs > MAX_RUNS {
                    return Err(format!("runs must be between 1 and {MAX_RUNS}"));
                }
                let path = self.under_root(document, "document")?;
                self.bench(&path, runs, max_pages)
            }
            (Some(_), Some(_)) => Err("set either html or document, not both".into()),
            (None, None) => Err("the request needs html or document".into()),
        }
    }

    /// Resolves a caller's relative path under the task root: no absolute
    /// path, no `..`, and the canonical result (links resolved) must still
    /// lie under the root. Errors never include the path.
    fn under_root(&self, relative: &str, what: &str) -> Result<PathBuf, String> {
        let outside = || format!("{what} must be a relative path inside the task root");
        let path = Path::new(relative);
        if path
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
        {
            return Err(outside());
        }
        let canonical = self
            .root
            .join(path)
            .canonicalize()
            .map_err(|_| format!("{what} not found or not readable"))?;
        if !canonical.starts_with(&self.root) {
            return Err(outside());
        }
        Ok(canonical)
    }

    /// Render options: local reads limited to the task root.
    fn options(&self, base_dir: Option<PathBuf>, max_pages: Option<NonZeroU32>) -> Options {
        Options {
            base_dir,
            max_pages,
            policy: ResourcePolicy {
                allowed_roots: vec![self.root.clone()],
            },
            ..Options::default()
        }
    }

    fn render(
        &self,
        html: &str,
        base_dir: Option<PathBuf>,
        return_pdf: bool,
        max_pages: Option<NonZeroU32>,
    ) -> Result<Value, String> {
        let start = Instant::now();
        let output = self
            .renderer
            .render(html, &self.options(base_dir, max_pages))
            .map_err(|error| error.to_string())?;
        let render_ms = start.elapsed().as_secs_f64() * 1000.0;
        self.first.store(false, Ordering::Relaxed);
        let mut response = json!({
            "page_count": output.page_count,
            "bytes": output.pdf.len(),
            "warnings": output.warnings,
            "render_ms": render_ms,
        });
        if return_pdf {
            response["pdf_base64"] = Value::String(STANDARD.encode(&output.pdf));
        }
        Ok(response)
    }

    fn bench(
        &self,
        path: &Path,
        runs: u32,
        max_pages: Option<NonZeroU32>,
    ) -> Result<Value, String> {
        let html = std::fs::read_to_string(path)
            .map_err(|_| "document not found or not readable".to_string())?;
        let options = self.options(path.parent().map(Path::to_path_buf), max_pages);
        let mut times = Vec::with_capacity(runs as usize);
        let (mut page_count, mut bytes) = (0, 0);
        for _ in 0..runs {
            let start = Instant::now();
            let output = self
                .renderer
                .render(&html, &options)
                .map_err(|error| error.to_string())?;
            times.push(start.elapsed().as_secs_f64() * 1000.0);
            page_count = output.page_count;
            bytes = output.pdf.len();
        }
        Ok(json!({
            "first_invocation": self.first.swap(false, Ordering::Relaxed),
            "init_ms": self.init_ms,
            "times_ms": times,
            "page_count": page_count,
            "bytes": bytes,
            "peak_mb": peak_mb(),
        }))
    }
}

/// The process's peak resident memory in MB (`VmHWM`), on Linux.
fn peak_mb() -> Option<f64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find(|line| line.starts_with("VmHWM:"))?;
    let kb: f64 = line.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb / 1024.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> Request {
        serde_json::from_value(value).expect("valid request")
    }

    fn handler() -> Handler {
        Handler::new(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".."))
    }

    const HTML: &str = "<html><head><style>@font-face { font-family: T; \
        src: url(tests/fonts/DejaVuSans.ttf) } body { font-family: T }</style></head>\
        <body><p>Hello</p></body></html>";

    #[test]
    fn parses_both_shapes() {
        assert_eq!(
            request(json!({"html": "<p>x</p>", "return_pdf": false})),
            Request {
                html: Some("<p>x</p>".into()),
                return_pdf: Some(false),
                ..Request::default()
            }
        );
        assert_eq!(
            request(json!({"document": "bench/corpus/letter.html", "runs": 3})),
            Request {
                document: Some("bench/corpus/letter.html".into()),
                runs: Some(3),
                ..Request::default()
            }
        );
    }

    #[test]
    fn rejects_unknown_fields() {
        assert!(serde_json::from_value::<Request>(json!({"html": "x", "pages": 2})).is_err());
    }

    #[test]
    fn html_request_returns_the_pdf() {
        let response = handler()
            .handle(request(json!({"html": HTML, "base_dir": "."})))
            .expect("renders");
        assert_eq!(response["page_count"], 1);
        assert_eq!(response["warnings"], json!([]));
        let pdf = STANDARD
            .decode(response["pdf_base64"].as_str().expect("pdf in base64"))
            .expect("valid base64");
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(response["bytes"], pdf.len());
        assert!(response["render_ms"].as_f64().is_some());
    }

    #[test]
    fn html_request_can_leave_the_pdf_out() {
        let response = handler()
            .handle(request(
                json!({"html": HTML, "base_dir": ".", "return_pdf": false}),
            ))
            .expect("renders");
        assert!(response.get("pdf_base64").is_none());
        assert!(response["bytes"].as_u64().is_some_and(|bytes| bytes > 0));
    }

    #[test]
    fn document_request_reports_every_run() {
        let handler = handler();
        let first = handler
            .handle(request(
                json!({"document": "tests/conformance/report.html", "runs": 3}),
            ))
            .expect("renders");
        assert_eq!(first["first_invocation"], true);
        assert_eq!(first["times_ms"].as_array().map(Vec::len), Some(3));
        assert!(first["page_count"].as_u64().is_some_and(|pages| pages >= 1));
        let second = handler
            .handle(request(
                json!({"document": "tests/conformance/report.html"}),
            ))
            .expect("renders");
        assert_eq!(second["first_invocation"], false);
        assert_eq!(second["times_ms"].as_array().map(Vec::len), Some(1));
    }

    #[test]
    fn errors_carry_the_renderer_message() {
        let handler = handler();
        let tall = format!(
            "{}<div style=\"height: 5000px\"></div></body></html>",
            &HTML[..HTML.len() - 14]
        );
        let error = handler
            .handle(request(
                json!({"html": tall, "base_dir": ".", "max_pages": 1}),
            ))
            .expect_err("over the page limit");
        assert!(error.contains("page"), "{error}");
        let missing = handler
            .handle(request(json!({"document": "no/such/file.html"})))
            .expect_err("missing file");
        assert_eq!(missing, "document not found or not readable");
    }

    /// A caller's HTML may not load anything outside the task root, in any
    /// form: absolute path, `file:` URL, `..` from the base directory, as an
    /// image, a font or a stylesheet.
    #[test]
    fn html_cannot_read_outside_the_task_root() {
        let handler = handler();
        let cases = [
            r#"<img src="/proc/self/environ">"#.to_string(),
            r#"<img src="file:///etc/passwd">"#.to_string(),
            r#"<img src="../../../../../../etc/passwd">"#.to_string(),
            r#"<link rel="stylesheet" href="/etc/passwd">"#.to_string(),
            "<style>@font-face { font-family: X; src: url(/etc/passwd) } \
             p { font-family: X }</style><p>x</p>"
                .to_string(),
            r#"<img src="https://example.org/a.png">"#.to_string(),
        ];
        for body in cases {
            let html = format!("<html><body>{body}<p>text</p></body></html>");
            let result = handler.handle(request(json!({"html": html, "base_dir": "bench/corpus"})));
            // Refused before any read: an error (strict resources), never a
            // PDF with the file in it.
            let error = result.expect_err(&body);
            assert!(
                error.contains("not allowed") || error.contains("not fetched"),
                "{body}: {error}"
            );
        }
    }

    #[test]
    fn paths_must_stay_inside_the_task_root() {
        let handler = handler();
        for (value, message) in [
            (json!({"document": "/etc/passwd"}), "inside the task root"),
            (json!({"document": "../x"}), "inside the task root"),
            (
                json!({"document": "bench/../../etc/passwd"}),
                "inside the task root",
            ),
            (
                json!({"html": "x", "base_dir": "/tmp"}),
                "inside the task root",
            ),
            (
                json!({"html": "x", "base_dir": ".."}),
                "inside the task root",
            ),
            (json!({"html": "x", "base_dir": "no/such"}), "not found"),
        ] {
            let error = handler.handle(request(value.clone())).expect_err(message);
            assert!(error.contains(message), "{value}: {error}");
            assert!(
                !error.contains('/'),
                "{value}: the error leaks a path: {error}"
            );
        }
    }

    /// A symbolic link inside the root that points outside it is refused
    /// once resolved.
    #[cfg(unix)]
    #[test]
    fn symbolic_links_out_of_the_root_are_refused() {
        let root = std::env::temp_dir().join(format!("reasyprint-lambda-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("temp root");
        let outside =
            std::env::temp_dir().join(format!("reasyprint-lambda-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).expect("outside dir");
        std::fs::write(outside.join("doc.html"), "<p>secret</p>").expect("outside doc");
        let link = root.join("link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");
        let handler = Handler::new(root.clone());
        let error = handler
            .handle(request(json!({"document": "link/doc.html"})))
            .expect_err("link out of the root");
        assert!(error.contains("inside the task root"), "{error}");
        let error = handler
            .handle(request(json!({"html": "<p>x</p>", "base_dir": "link"})))
            .expect_err("link out of the root");
        assert!(error.contains("inside the task root"), "{error}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn rejects_inconsistent_requests() {
        let handler = handler();
        for (value, message) in [
            (json!({}), "html or document"),
            (json!({"html": "x", "document": "y"}), "not both"),
            (json!({"html": "x", "runs": 2}), "runs only"),
            (json!({"document": "y", "return_pdf": true}), "only apply"),
            (json!({"document": "y", "runs": 0}), "between"),
            (json!({"html": "x", "max_pages": 0}), "at least 1"),
        ] {
            let error = handler.handle(request(value)).expect_err(message);
            assert!(error.contains(message), "{error} should mention {message}");
        }
    }
}
