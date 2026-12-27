//! Layout of long tables must grow linearly with the number of rows.
//!
//! The collapsing border model resolves every segment of every grid line;
//! looking sides up in a list instead of a map once made a 2,600-row ledger
//! take four seconds to lay out. The test compares a table with sixteen
//! times more rows than another: linear work gives a ratio near 16,
//! quadratic work near 256 for the resolution alone. A spread of 8 was too
//! narrow: GitHub runners measured 13.8 for linear code in a debug build,
//! close to the 18 of the old quadratic one; at 16 the linear code measures
//! 16 to 18 locally, the quadratic one 52. The test measures the CPU time
//! of the rendering thread, not the wall-clock, so that other processes on a
//! loaded CI machine do not count.

// Thread CPU time comes from `clock_gettime`.
#![cfg(unix)]

mod common;

use std::time::Duration;

use common::*;
use reasyprint::Renderer;

fn table(rows: usize, collapse: bool) -> String {
    let body: String = (0..rows)
        .map(|i| format!("<tr><td>{i}</td><td>entry {i}</td><td>{}</td></tr>", i * 7))
        .collect();
    let model = if collapse { "collapse" } else { "separate" };
    document(
        &format!(
            "table {{ border-collapse: {model} }} td, th {{ border: .5pt solid; padding: 1pt 3pt }}"
        ),
        &format!(
            "<table><thead><tr><th>n</th><th>label</th><th>value</th></tr></thead>\
             <tfoot><tr><td colspan=3>continued</td></tr></tfoot><tbody>{body}</tbody></table>"
        ),
    )
}

/// CPU time consumed by the calling thread.
fn thread_cpu_time() -> Duration {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: `time` is a valid, writable timespec for the duration of the call.
    let status = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    assert_eq!(status, 0, "clock_gettime(CLOCK_THREAD_CPUTIME_ID) failed");
    Duration::new(time.tv_sec as u64, time.tv_nsec as u32)
}

/// The least CPU time of a few renders.
fn render_time(renderer: &Renderer, html: &str) -> Duration {
    (0..3)
        .map(|_| {
            let start = thread_cpu_time();
            renderer
                .render(html, &options())
                .unwrap_or_else(|error| panic!("render failed: {error}"));
            thread_cpu_time() - start
        })
        .min()
        .expect("three renders")
}

fn assert_linear(collapse: bool) {
    let renderer = Renderer::new();
    let (small, large) = (table(200, collapse), table(3200, collapse));
    // Warm up fonts and shaping caches.
    let _ = render_time(&renderer, &small);
    let ratio =
        render_time(&renderer, &large).as_secs_f64() / render_time(&renderer, &small).as_secs_f64();
    eprintln!("16x rows: {ratio:.1}x CPU time (collapse: {collapse})");
    assert!(
        ratio < 36.0,
        "16 times more rows take {ratio:.1} times longer to render (collapse: {collapse})"
    );
}

#[test]
fn collapsed_table_layout_grows_linearly_with_rows() {
    assert_linear(true);
}

#[test]
fn separated_table_layout_grows_linearly_with_rows() {
    assert_linear(false);
}
