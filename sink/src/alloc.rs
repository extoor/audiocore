//! The program's memory allocator: small blocks from dlmalloc (as in the site's programs,
//! the same on every libc: musl's own malloc held much more), big ones straight from the
//! system's allocator, which maps them on their own and unmaps them when freed.
//! dlmalloc keeps what it got from the system in its segments and stops giving it back
//! after a trim that freed nothing: a DSD512 track with 128 MB ahead left the service at
//! 183 MB for good (a Pi, 20.12.2026). The pieces ahead (up to 16 MB) are big blocks.
#![allow(unsafe_code)] // a GlobalAlloc

use std::alloc::{GlobalAlloc, Layout, System};

/// From this size on a block is the system's (musl, glibc, macOS and Windows all map
/// blocks this big on their own).
const BIG: usize = 1 << 20;

pub struct Alloc;

fn big(layout: Layout) -> bool {
    layout.size() >= BIG
}

// SAFETY: every block goes back to the allocator that gave it: the class is the block's
// size, which the caller gives back with it (and `realloc` moves a block across classes
// by a copy)
unsafe impl GlobalAlloc for Alloc {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if big(layout) {
            unsafe { System.alloc(layout) }
        } else {
            unsafe { dlmalloc::GlobalDlmalloc.alloc(layout) }
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if big(layout) {
            unsafe { System.alloc_zeroed(layout) }
        } else {
            unsafe { dlmalloc::GlobalDlmalloc.alloc_zeroed(layout) }
        }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        if big(layout) {
            unsafe { System.dealloc(ptr, layout) }
        } else {
            unsafe { dlmalloc::GlobalDlmalloc.dealloc(ptr, layout) }
        }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        match (big(layout), big(new)) {
            (true, true) => unsafe { System.realloc(ptr, layout, new_size) },
            (false, false) => unsafe { dlmalloc::GlobalDlmalloc.realloc(ptr, layout, new_size) },
            _ => {
                // across the classes: a new block, the bytes copied, the old one freed
                let to = unsafe { self.alloc(new) };
                if !to.is_null() {
                    unsafe {
                        std::ptr::copy_nonoverlapping(ptr, to, layout.size().min(new_size));
                        self.dealloc(ptr, layout);
                    }
                }
                to
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "linux")]
    fn rss_mb() -> u64 {
        let s = std::fs::read_to_string("/proc/self/statm").unwrap();
        (s.split_whitespace().nth(1).unwrap().parse::<u64>().unwrap() * 4096) >> 20
    }

    /// Big pieces freed go back to the system (dlmalloc alone kept 188 of 198 MB).
    #[cfg(target_os = "linux")]
    #[test]
    fn big_blocks_go_back() {
        let before = rss_mb();
        let mut v: Vec<Vec<u8>> = (0..8).map(|i| vec![i as u8 + 1; 16 << 20]).collect();
        assert!(rss_mb() >= before + 120);
        v.clear();
        v.shrink_to_fit();
        assert!(rss_mb() < before + 16, "{} МБ после, {before} до", rss_mb());
    }

    /// A block grown and shrunk across the size of a big one keeps its bytes.
    #[test]
    fn across_the_classes() {
        let mut v: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        v.reserve(super::BIG * 2);
        assert!(v.iter().enumerate().all(|(i, &b)| b == i as u8));
        v.shrink_to_fit();
        assert_eq!(v.len(), 1000);
        assert!(v.iter().enumerate().all(|(i, &b)| b == i as u8));
    }
}
