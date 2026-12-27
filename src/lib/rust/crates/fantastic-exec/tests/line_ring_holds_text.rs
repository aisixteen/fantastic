//! A JOB'S LINE RING HOLDS ITS TEXT AND LITTLE MORE.
//!
//! The ring keeps the last 256 KiB a pipe job printed, each line and its newline. A job
//! that printed one character a line fills it with 131,072 lines: held as a string each,
//! they stood in about 16 MB, and a finished job keeps its ring until it is cleared. The
//! heap is counted (its own test binary, one test).

use fantastic_exec::tail::{LineRing, LINE_RING};
use std::sync::atomic::{AtomicI64, Ordering};

/// THE LIVE HEAP: every allocation counted in and out.
struct Counting;

static LIVE: AtomicI64 = AtomicI64::new(0);

// SAFETY: every call goes to the system allocator unchanged; only the sizes are
// counted.
unsafe impl std::alloc::GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc(l) }
    }
    unsafe fn alloc_zeroed(&self, l: std::alloc::Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.alloc_zeroed(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: std::alloc::Layout) {
        LIVE.fetch_sub(l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: std::alloc::Layout, new: usize) -> *mut u8 {
        LIVE.fetch_add(new as i64 - l.size() as i64, Ordering::Relaxed);
        unsafe { std::alloc::System.realloc(p, l, new) }
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

#[test]
fn a_ring_of_short_lines_holds_little_more_than_its_text() {
    const PRINTED: u64 = 300_000;
    let before = LIVE.load(Ordering::SeqCst);
    let mut ring = LineRing::default();
    for n in 1..=PRINTED {
        ring.add(n, if n % 2 == 0 { "stderr" } else { "stdout" }, "y");
    }
    let held = LIVE.load(Ordering::SeqCst) - before;
    // a line and its newline are two bytes of the ring
    let kept = (LINE_RING / 2) as u64;
    assert_eq!(ring.dropped(), PRINTED - kept);
    let rows = ring.rows("both");
    assert_eq!(rows.len() as u64, kept);
    assert_eq!(
        rows[0],
        (PRINTED - kept + 1, "stdout".to_string(), "y".to_string())
    );
    assert_eq!(
        rows.last(),
        Some(&(PRINTED, "stderr".to_string(), "y".to_string()))
    );
    assert_eq!(ring.rows("stdout").len() as u64, kept / 2);
    drop(rows);
    println!("a ring of {kept} one-character lines holds {held} bytes");
    assert!(
        held < 3 * 1024 * 1024,
        "a ring of {kept} one-character lines holds {held} bytes"
    );
}
