//! Any bytes the decoder accepts must re-encode to exactly the same bytes,
//! and no input may make it panic.
#![no_main]
use libfuzzer_sys::fuzz_target;
use rkv::protocol::{Request, Response};

// ANCHOR: target
fuzz_target!(|data: &[u8]| {
    if let Ok(req) = Request::decode(data) {
        let mut out = Vec::new();
        req.encode(&mut out);
        assert_eq!(out, data, "{req:?} does not round-trip");
    }
    if let Ok(resp) = Response::decode(data) {
        let mut out = Vec::new();
        resp.encode(&mut out);
        assert_eq!(out, data, "{resp:?} does not round-trip");
    }
});
// ANCHOR_END: target
