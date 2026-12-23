//! Tests that a small file cannot cause a large allocation.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

/// An allocator that records the size of the largest allocation.
struct RecordingAllocator;

static LARGEST: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every method forwards to the system allocator.
unsafe impl GlobalAlloc for RecordingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller upholds the contract of `alloc`.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: the caller upholds the contract of `dealloc`.
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: RecordingAllocator = RecordingAllocator;

/// An empty file with 32767 channels. The audio buffer needs a few bytes for each channel, but a
/// block of 1024 frames would need 32 MiB.
#[test]
fn empty_file_with_many_channels() {
    let mut file = b"FORM\0\0\0\x2EAIFFCOMM\0\0\0\x12\x7F\xFF\0\0\0\0\0\x08".to_vec();
    file.extend_from_slice(&[0x40, 0x0E, 0xBB, 0x80, 0, 0, 0, 0, 0, 0]);
    file.extend_from_slice(b"SSND\0\0\0\x08\0\0\0\0\0\0\0\0");
    LARGEST.store(0, Ordering::Relaxed);
    let audio = tutti_aiff::decode(&file).unwrap();
    assert_eq!(audio.frames().get(), 0);
    assert!(LARGEST.load(Ordering::Relaxed) < 4 << 20);
}
