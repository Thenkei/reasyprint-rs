//! Per-render diagnostics.
//!
//! Unsupported CSS must never fail a render, but it must not vanish silently
//! either: every distinct problem is recorded once, logged, and returned to
//! the caller in the render report so it can be surfaced or asserted on.

use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;

thread_local! {
    static WARNINGS: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    static DISCARDING: Cell<bool> = const { Cell::new(false) };
}

/// Records a warning; repeated messages within one render are reported once.
pub fn warn(message: impl Into<String>) {
    if DISCARDING.with(Cell::get) {
        return;
    }
    let message = message.into();
    let fresh = WARNINGS.with(|w| w.borrow_mut().insert(message.clone()));
    if fresh {
        log::warn!("{message}");
    }
}

/// Runs `work` without recording its warnings: for intermediate work whose
/// result is thrown away and redone (pagination between layout passes).
pub fn discarding<T>(work: impl FnOnce() -> T) -> T {
    let outer = DISCARDING.with(|d| d.replace(true));
    let result = work();
    DISCARDING.with(|d| d.set(outer));
    result
}

/// Clears the warnings collected on this thread. Called when a render starts.
pub fn reset() {
    WARNINGS.with(|w| w.borrow_mut().clear());
}

/// Returns and clears the warnings collected on this thread.
pub fn take() -> Vec<String> {
    WARNINGS.with(|w| std::mem::take(&mut *w.borrow_mut()).into_iter().collect())
}
