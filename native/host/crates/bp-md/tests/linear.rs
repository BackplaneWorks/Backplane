// One test in its own binary so other parser tests cannot affect the count.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

struct Counting;
static BYTES: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOC: Counting = Counting;

// SAFETY: delegate each allocation and deallocation unchanged to System.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BYTES.fetch_add(layout.size(), Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[test]
fn failed_labels_do_not_copy_the_paragraph() {
    let text = "value[3] = 42, ".repeat(1000);
    let before = BYTES.load(Relaxed);
    let pieces = bp_md::links::pieces(&text);
    let bytes = BYTES.load(Relaxed) - before;
    assert!(bytes < 100 * text.len(), "{bytes} allocated for {} bytes", text.len());
    assert_eq!(pieces, [bp_md::links::Piece::Text(text)]);
}
