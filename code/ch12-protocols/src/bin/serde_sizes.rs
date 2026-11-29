//! The same messages, hand-encoded vs serde + postcard vs serde + JSON.
use serde::{Deserialize, Serialize};

// ANCHOR: types
#[derive(Debug, PartialEq, Serialize, Deserialize)]
enum Req {
    Get { key: Vec<u8> },
    Set { key: Vec<u8>, value: Vec<u8> },
    Del { key: Vec<u8> },
}
// ANCHOR_END: types

fn main() {
    let cases = [
        (Req::Get { key: b"lang".to_vec() }, rkv::protocol::Request::Get { key: b"lang".to_vec() }),
        (
            Req::Set { key: b"lang".to_vec(), value: b"rust".to_vec() },
            rkv::protocol::Request::Set { key: b"lang".to_vec(), value: b"rust".to_vec() },
        ),
        (
            Req::Set { key: b"user:1042".to_vec(), value: vec![b'x'; 300] },
            rkv::protocol::Request::Set { key: b"user:1042".to_vec(), value: vec![b'x'; 300] },
        ),
    ];
    println!("{:<34} {:>8} {:>9} {:>6}", "message", "rkv (u32)", "postcard", "JSON");
    for (s, r) in &cases {
        let mut hand = Vec::new();
        r.encode(&mut hand);
        let pc = postcard::to_allocvec(s).unwrap();
        let js = serde_json::to_vec(s).unwrap();
        assert_eq!(&postcard::from_bytes::<Req>(&pc).unwrap(), s);
        let label = match s {
            Req::Get { .. } => "GET lang".to_string(),
            Req::Set { key, value } => format!("SET {} ({} B value)", String::from_utf8_lossy(key), value.len()),
            Req::Del { .. } => "DEL".into(),
        };
        println!("{label:<34} {:>8} {:>9} {:>6}", hand.len(), pc.len(), js.len());
    }
    let pc = postcard::to_allocvec(&cases[1].0).unwrap();
    println!("\npostcard bytes for SET lang=rust: {pc:02x?}");
}
