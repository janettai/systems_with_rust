//! Calling C from Rust (and Rust from C), with safe wrappers.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ops::ControlFlow;

// ANCHOR: sys
/// Raw declarations, mirroring csrc/stats.h. Every call through these is unsafe.
mod sys {
    use super::*;
    pub type VisitFn = unsafe extern "C" fn(ctx: *mut c_void, key: *const c_char, value: c_int) -> c_int;

    unsafe extern "C" {
        pub fn stats_mean(xs: *const f64, n: usize) -> f64;
        pub fn table_for_each(visit: VisitFn, ctx: *mut c_void) -> c_int;
        pub fn greet(name: *const c_char) -> *mut c_char;
        pub fn greet_free(s: *mut c_char);
    }
}
// ANCHOR_END: sys

// ANCHOR: mean
/// Safe wrapper: a slice can't be null or lie about its length.
pub fn mean(xs: &[f64]) -> Option<f64> {
    if xs.is_empty() {
        return None; // C's "0.0 for empty" is ambiguous; Rust says what it means
    }
    // SAFETY: the pointer and length come from a valid slice, which outlives the call;
    // stats_mean only reads n doubles from it.
    Some(unsafe { sys::stats_mean(xs.as_ptr(), xs.len()) })
}
// ANCHOR_END: mean

// ANCHOR: greet
/// Safe wrapper: converts in and out of C strings and frees with the matching allocator.
pub fn greet(name: &str) -> Result<String, std::ffi::NulError> {
    let c_name = CString::new(name)?; // adds the NUL; fails if `name` contains one
    // SAFETY: c_name is a valid NUL-terminated string for the duration of the call.
    let raw = unsafe { sys::greet(c_name.as_ptr()) };
    assert!(!raw.is_null(), "greet: out of memory");
    // SAFETY: greet returns a valid NUL-terminated string that we now own.
    let text = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned(); // copy into Rust
    // SAFETY: raw came from greet and is freed exactly once, by the C library's own free.
    unsafe { sys::greet_free(raw) };
    Ok(text)
}
// ANCHOR_END: greet

// ANCHOR: callback
/// Safe wrapper over a C callback API: pass any Rust closure.
pub fn for_each<F: FnMut(&str, i32) -> ControlFlow<()>>(mut visit: F) -> usize {
    // The trampoline is a plain C-ABI function. C calls it; it calls the closure.
    unsafe extern "C" fn trampoline<G: FnMut(&str, i32) -> ControlFlow<()>>(
        ctx: *mut c_void,
        key: *const c_char,
        value: c_int,
    ) -> c_int {
        // SAFETY: ctx is the `&mut G` (G = F) passed below, alive for the whole call to table_for_each.
        let visit = unsafe { &mut *(ctx as *mut G) };
        // SAFETY: the C library passes valid NUL-terminated strings that live for this call.
        let key = unsafe { CStr::from_ptr(key) }.to_str().unwrap_or("<invalid utf-8>");
        match visit(key, value) {
            ControlFlow::Continue(()) => 0,
            ControlFlow::Break(()) => 1,
        }
    }
    let ctx = &mut visit as *mut F as *mut c_void;
    // SAFETY: trampoline::<F> matches VisitFn, and ctx points to an F that outlives the call.
    unsafe { sys::table_for_each(trampoline::<F>, ctx) as usize }
}
// ANCHOR_END: callback

// ANCHOR: catch
/// Like `for_each`, but a panicking closure stops the walk and is re-raised in Rust,
/// instead of unwinding into C (which aborts the process).
pub fn for_each_catching<F: FnMut(&str, i32) -> ControlFlow<()>>(visit: F) -> usize {
    use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
    let mut visit = visit;
    let mut caught = None;
    let n = for_each(|k, v| {
        match catch_unwind(AssertUnwindSafe(|| visit(k, v))) {
            Ok(flow) => flow,
            Err(payload) => {
                caught = Some(payload); // remember the panic...
                ControlFlow::Break(())  // ...and tell C to stop, normally
            }
        }
    });
    if let Some(payload) = caught {
        resume_unwind(payload); // back on the Rust side of the boundary: safe to unwind
    }
    n
}
// ANCHOR_END: catch

// ANCHOR: export
/// Exported to C: `uint32_t rs_checksum(const uint8_t *data, size_t len);`
/// A simple FNV-1a hash, callable from any language that can call C.
///
/// # Safety
/// `data` must point to `len` readable bytes (or be anything at all if `len` is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rs_checksum(data: *const u8, len: usize) -> u32 {
    if len == 0 {
        return 0x811c9dc5;
    }
    // SAFETY: the caller promises `data` points to `len` readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(data, len) };
    bytes.iter().fold(0x811c9dc5u32, |h, &b| (h ^ b as u32).wrapping_mul(0x01000193))
}
// ANCHOR_END: export

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrappers_work() {
        assert_eq!(mean(&[1.0, 2.0, 6.0]), Some(3.0));
        assert_eq!(mean(&[]), None);
        assert_eq!(greet("rust").unwrap(), "hello, rust!");
        assert!(greet("nul\0byte").is_err());
        let mut seen = vec![];
        let n = for_each(|k, v| {
            seen.push((k.to_string(), v));
            if k == "banana" { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        });
        assert_eq!(n, 2);
        assert_eq!(seen, [("apple".to_string(), 3), ("banana".to_string(), 7)]);
        // SAFETY: the slice is valid for its length.
        assert_eq!(unsafe { rs_checksum(b"hello".as_ptr(), 5) }, 0x4f9f2cab);
    }
}
