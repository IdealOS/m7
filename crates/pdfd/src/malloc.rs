//! glibc's allocator, tuned for buffers the size of a page.

/// The smallest buffer to map on its own: any page drawn at a readable size is
/// bigger, and little else pdfd holds is.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const MAP_FROM: libc::c_int = 256 * 1024;

/// Call first thing in `main`, before any thread starts.
///
/// glibc maps a big buffer on its own and unmaps it when it's freed, until the
/// first is freed: then it raises the size it does that from, up to 32 MB, and
/// takes the next pages from its heaps, which can't give back what's freed below
/// something still in use. After some zooming, pdfd held 60 MB with every document
/// closed. Setting the size stops glibc from raising it.
pub fn tune() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // Safety: mallopt only sets a parameter of the allocator.
    unsafe {
        libc::mallopt(libc::M_MMAP_THRESHOLD, MAP_FROM);
    }
}
