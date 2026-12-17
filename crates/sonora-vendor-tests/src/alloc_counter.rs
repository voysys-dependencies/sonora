//! A global allocator that counts the calls a thread makes while it has counting on:
//! `alloc`, `alloc_zeroed`, `realloc` and `dealloc`. Per thread, so that tests that run in
//! parallel do not see each other's calls.
//!
//! A test binary installs it with
//! `#[global_allocator] static ALLOCATOR: CountingAllocator = CountingAllocator;`.
//!
//! With `SONORA_ALLOC_TRACE=1` in the environment the first counted calls are kept with a
//! backtrace, to find where they come from (see [`traces`]).

use std::{
    alloc::{GlobalAlloc, Layout, System},
    backtrace::Backtrace,
    cell::Cell,
    sync::{Mutex, OnceLock},
};

/// Calls to the allocator
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    pub alloc: u64,
    pub alloc_zeroed: u64,
    pub realloc: u64,
    pub dealloc: u64,
}

impl Counts {
    pub fn total(&self) -> u64 {
        self.alloc + self.alloc_zeroed + self.realloc + self.dealloc
    }
}

impl std::ops::Add for Counts {
    type Output = Self;

    fn add(self, other: Self) -> Self {
        Self {
            alloc: self.alloc + other.alloc,
            alloc_zeroed: self.alloc_zeroed + other.alloc_zeroed,
            realloc: self.realloc + other.realloc,
            dealloc: self.dealloc + other.dealloc,
        }
    }
}

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static COUNTS: Cell<Counts> = const {
        Cell::new(Counts { alloc: 0, alloc_zeroed: 0, realloc: 0, dealloc: 0 })
    };
    /// Bytes requested by `alloc`, `alloc_zeroed` and `realloc` (the new size)
    static BYTES: Cell<u64> = const { Cell::new(0) };
}

const MAX_TRACES: usize = 20;

fn trace_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    // Read before counting starts (see `counting`), as this allocates the first time
    *ENABLED.get_or_init(|| std::env::var_os("SONORA_ALLOC_TRACE").is_some_and(|v| v == "1"))
}

fn trace_store() -> &'static Mutex<Vec<String>> {
    static TRACES: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    TRACES.get_or_init(|| Mutex::new(Vec::new()))
}

pub struct CountingAllocator;

impl CountingAllocator {
    fn count(kind: &str, size: usize, update: impl FnOnce(&mut Counts)) {
        // `try_with`: the allocator also runs while thread locals are torn down
        let counting = COUNTING.try_with(Cell::get).unwrap_or(false);
        if !counting {
            return;
        }
        let _ = COUNTS.try_with(|counts| {
            let mut value = counts.get();
            update(&mut value);
            counts.set(value);
        });
        let _ = BYTES.try_with(|bytes| bytes.set(bytes.get() + size as u64));

        if trace_enabled() {
            // Counting is off while the backtrace is taken, which allocates
            COUNTING.with(|c| c.set(false));
            let mut traces = trace_store().lock().unwrap();
            if traces.len() < MAX_TRACES {
                let thread = std::thread::current();
                traces.push(format!(
                    "{kind} of {size} bytes on {:?}:\n{}",
                    thread.name(),
                    Backtrace::force_capture()
                ));
            }
            drop(traces);
            COUNTING.with(|c| c.set(true));
        }
    }
}

// SAFETY: every call goes on to the system allocator unchanged; the counting only touches
// thread locals that do not allocate (`const` initialised `Cell`s).
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        Self::count("alloc", layout.size(), |c| c.alloc += 1);
        // SAFETY: as the caller guarantees for `GlobalAlloc::alloc`
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        Self::count("alloc_zeroed", layout.size(), |c| c.alloc_zeroed += 1);
        // SAFETY: as the caller guarantees for `GlobalAlloc::alloc_zeroed`
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        Self::count("dealloc", 0, |c| c.dealloc += 1);
        // SAFETY: as the caller guarantees for `GlobalAlloc::dealloc`
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        Self::count("realloc", new_size, |c| c.realloc += 1);
        // SAFETY: as the caller guarantees for `GlobalAlloc::realloc`
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

/// Runs `f` with counting on for this thread, and returns what it returned with the calls it
/// made to the allocator.
pub fn counting<R>(f: impl FnOnce() -> R) -> (R, Counts) {
    trace_enabled();
    let before = COUNTS.with(Cell::get);
    let was = COUNTING.with(|c| c.replace(true));
    let result = f();
    COUNTING.with(|c| c.set(was));
    let after = COUNTS.with(Cell::get);
    let counts = Counts {
        alloc: after.alloc - before.alloc,
        alloc_zeroed: after.alloc_zeroed - before.alloc_zeroed,
        realloc: after.realloc - before.realloc,
        dealloc: after.dealloc - before.dealloc,
    };
    (result, counts)
}

/// Like [`counting`], and also returns the bytes requested
pub fn counting_bytes<R>(f: impl FnOnce() -> R) -> (R, Counts, u64) {
    let before = BYTES.with(Cell::get);
    let (result, counts) = counting(f);
    (result, counts, BYTES.with(Cell::get) - before)
}

/// The counted calls kept with `SONORA_ALLOC_TRACE=1`, emptied
pub fn traces() -> Vec<String> {
    std::mem::take(&mut *trace_store().lock().unwrap())
}
