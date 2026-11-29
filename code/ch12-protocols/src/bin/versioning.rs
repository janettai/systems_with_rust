//! Adding a field: what happens when old and new programs talk?
use serde::{Deserialize, Serialize};

// ANCHOR: all
#[derive(Debug, Serialize, Deserialize)]
struct SetV1 {
    key: String,
    value: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct SetV2 {
    key: String,
    value: String,
    ttl_secs: Option<u32>, // new in version 2
}

fn main() {
    let v1 = postcard::to_allocvec(&SetV1 { key: "a".into(), value: "1".into() }).unwrap();
    let v2 = postcard::to_allocvec(&SetV2 { key: "a".into(), value: "1".into(), ttl_secs: Some(60) }).unwrap();
    println!("v1 bytes {v1:02x?}\nv2 bytes {v2:02x?}");

    // New server, old client: the v1 message simply ends where v2 expects ttl_secs.
    println!("v2 decoder, v1 bytes: {:?}", postcard::from_bytes::<SetV2>(&v1));
    // Old server, new client: postcard stops after `value` and ignores the rest.
    println!("v1 decoder, v2 bytes: {:?}", postcard::from_bytes::<SetV1>(&v2));
    // JSON names its fields, and serde fills a missing Option with None:
    let j1 = br#"{"key":"a","value":"1"}"#;
    println!("v2 decoder, v1 JSON:  {:?}", serde_json::from_slice::<SetV2>(j1).map_err(|e| e.to_string()));
}
// ANCHOR_END: all
