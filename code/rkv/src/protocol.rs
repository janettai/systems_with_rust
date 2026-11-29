//! Wire protocol (book ch. 12).
//!
//! Every message is a frame: a 4-byte big-endian body length, then the body.
//!
//! ```text
//! frame    = len:u32be body[len]
//! request  = op:u8 fields...
//!   GET  (1) key:bytes
//!   SET  (2) key:bytes value:bytes
//!   DEL  (3) key:bytes
//!   SCAN (4) start:bytes end:bytes limit:u32be     (empty end = unbounded)
//! response = status:u8 fields...
//!   OK        (0)
//!   VALUE     (1) value:bytes
//!   NOT_FOUND (2)
//!   ENTRIES   (3) count:u32be (key:bytes value:bytes)*
//!   ERROR     (4) message:bytes
//! bytes    = len:u32be data[len]
//! ```

use std::fmt;
use std::io::{self, Read, Write};

// ANCHOR: max
/// Upper bound on a frame body. Protects against a hostile 4 GB length prefix.
pub const MAX_FRAME: usize = 16 * 1024 * 1024;
// ANCHOR_END: max

// ANCHOR: types
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    Get { key: Vec<u8> },
    Set { key: Vec<u8>, value: Vec<u8> },
    Del { key: Vec<u8> },
    Scan { start: Vec<u8>, end: Vec<u8>, limit: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Response {
    Ok,
    Value(Vec<u8>),
    NotFound,
    Entries(Vec<(Vec<u8>, Vec<u8>)>),
    Error(String),
}
// ANCHOR_END: types

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    FrameTooLarge(usize),
    Truncated,
    UnknownTag(u8),
    TrailingBytes(usize),
    BadUtf8,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtoError::FrameTooLarge(n) => write!(f, "frame of {n} bytes exceeds limit {MAX_FRAME}"),
            ProtoError::Truncated => write!(f, "message truncated"),
            ProtoError::UnknownTag(t) => write!(f, "unknown tag {t}"),
            ProtoError::TrailingBytes(n) => write!(f, "{n} trailing bytes after message"),
            ProtoError::BadUtf8 => write!(f, "error message is not UTF-8"),
        }
    }
}

impl std::error::Error for ProtoError {}

impl From<ProtoError> for io::Error {
    fn from(e: ProtoError) -> Self {
        io::Error::new(io::ErrorKind::InvalidData, e)
    }
}

// ---------- framing ----------

// ANCHOR: parse_frame
/// Incremental frame parser over a buffer that may hold a partial frame.
///
/// Returns `Ok(None)` if more bytes are needed, or `Ok(Some((body_start, body_end)))`
/// with the body's range; the whole frame occupies `buf[..body_end]`.
pub fn parse_frame(buf: &[u8]) -> Result<Option<(usize, usize)>, ProtoError> {
    let Some(header) = buf.get(..4) else { return Ok(None) };
    let len = u32::from_be_bytes(header.try_into().unwrap()) as usize;
    if len > MAX_FRAME {
        return Err(ProtoError::FrameTooLarge(len));
    }
    if buf.len() < 4 + len {
        return Ok(None);
    }
    Ok(Some((4, 4 + len)))
}
// ANCHOR_END: parse_frame

/// Append a frame header for `body_len` followed by the body to `out`.
pub fn frame_into(body: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

// ANCHOR: read_frame
/// Blocking frame read. Returns `Ok(None)` on clean EOF at a frame boundary.
pub fn read_frame<R: Read>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < 4 {
        match r.read(&mut header[filled..]) {
            Ok(0) if filled == 0 => return Ok(None),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    let len = u32::from_be_bytes(header) as usize;
    if len > MAX_FRAME {
        return Err(ProtoError::FrameTooLarge(len).into());
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok(Some(body))
}
// ANCHOR_END: read_frame

/// Blocking frame write.
pub fn write_frame<W: Write>(w: &mut W, body: &[u8]) -> io::Result<()> {
    w.write_all(&(body.len() as u32).to_be_bytes())?;
    w.write_all(body)
}

// ---------- encoding ----------

fn put_bytes(out: &mut Vec<u8>, b: &[u8]) {
    out.extend_from_slice(&(b.len() as u32).to_be_bytes());
    out.extend_from_slice(b);
}

// ANCHOR: reader
/// Cursor over a message body. Borrowed slices: no copies until the caller asks.
struct Reader<'a> {
    buf: &'a [u8],
}

impl<'a> Reader<'a> {
    fn u8(&mut self) -> Result<u8, ProtoError> {
        let (&b, rest) = self.buf.split_first().ok_or(ProtoError::Truncated)?;
        self.buf = rest;
        Ok(b)
    }
    fn u32(&mut self) -> Result<u32, ProtoError> {
        if self.buf.len() < 4 {
            return Err(ProtoError::Truncated);
        }
        let (head, rest) = self.buf.split_at(4);
        self.buf = rest;
        Ok(u32::from_be_bytes(head.try_into().unwrap()))
    }
    fn bytes(&mut self) -> Result<&'a [u8], ProtoError> {
        let len = self.u32()? as usize;
        if self.buf.len() < len {
            return Err(ProtoError::Truncated);
        }
        let (data, rest) = self.buf.split_at(len);
        self.buf = rest;
        Ok(data)
    }
    fn finish(self) -> Result<(), ProtoError> {
        match self.buf.len() {
            0 => Ok(()),
            n => Err(ProtoError::TrailingBytes(n)),
        }
    }
}
// ANCHOR_END: reader

// ANCHOR: request_codec
impl Request {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Request::Get { key } => {
                out.push(1);
                put_bytes(out, key);
            }
            Request::Set { key, value } => {
                out.push(2);
                put_bytes(out, key);
                put_bytes(out, value);
            }
            Request::Del { key } => {
                out.push(3);
                put_bytes(out, key);
            }
            Request::Scan { start, end, limit } => {
                out.push(4);
                put_bytes(out, start);
                put_bytes(out, end);
                out.extend_from_slice(&limit.to_be_bytes());
            }
        }
    }

    pub fn decode(body: &[u8]) -> Result<Self, ProtoError> {
        let mut r = Reader { buf: body };
        let req = match r.u8()? {
            1 => Request::Get { key: r.bytes()?.to_vec() },
            2 => Request::Set { key: r.bytes()?.to_vec(), value: r.bytes()?.to_vec() },
            3 => Request::Del { key: r.bytes()?.to_vec() },
            4 => Request::Scan {
                start: r.bytes()?.to_vec(),
                end: r.bytes()?.to_vec(),
                limit: r.u32()?,
            },
            t => return Err(ProtoError::UnknownTag(t)),
        };
        r.finish()?;
        Ok(req)
    }
}
// ANCHOR_END: request_codec

impl Response {
    pub fn encode(&self, out: &mut Vec<u8>) {
        match self {
            Response::Ok => out.push(0),
            Response::Value(v) => {
                out.push(1);
                put_bytes(out, v);
            }
            Response::NotFound => out.push(2),
            Response::Entries(entries) => {
                out.push(3);
                out.extend_from_slice(&(entries.len() as u32).to_be_bytes());
                for (k, v) in entries {
                    put_bytes(out, k);
                    put_bytes(out, v);
                }
            }
            Response::Error(msg) => {
                out.push(4);
                put_bytes(out, msg.as_bytes());
            }
        }
    }

    pub fn decode(body: &[u8]) -> Result<Self, ProtoError> {
        let mut r = Reader { buf: body };
        let resp = match r.u8()? {
            0 => Response::Ok,
            1 => Response::Value(r.bytes()?.to_vec()),
            2 => Response::NotFound,
// ANCHOR: entries
            3 => {
                let count = r.u32()? as usize;
                // Don't trust `count` for preallocation: each entry needs >= 8 bytes.
                let mut entries = Vec::with_capacity(count.min(r.buf.len() / 8));
                for _ in 0..count {
                    entries.push((r.bytes()?.to_vec(), r.bytes()?.to_vec()));
                }
                Response::Entries(entries)
            }
// ANCHOR_END: entries
            4 => Response::Error(
                String::from_utf8(r.bytes()?.to_vec()).map_err(|_| ProtoError::BadUtf8)?,
            ),
            t => return Err(ProtoError::UnknownTag(t)),
        };
        r.finish()?;
        Ok(resp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn bytes() -> impl Strategy<Value = Vec<u8>> {
        proptest::collection::vec(any::<u8>(), 0..64)
    }

    fn request() -> impl Strategy<Value = Request> {
        prop_oneof![
            bytes().prop_map(|key| Request::Get { key }),
            (bytes(), bytes()).prop_map(|(key, value)| Request::Set { key, value }),
            bytes().prop_map(|key| Request::Del { key }),
            (bytes(), bytes(), any::<u32>())
                .prop_map(|(start, end, limit)| Request::Scan { start, end, limit }),
        ]
    }

// ANCHOR: proptests
    proptest! {
        #[test]
        fn request_roundtrip(req in request()) {
            let mut buf = Vec::new();
            req.encode(&mut buf);
            prop_assert_eq!(Request::decode(&buf).unwrap(), req);
        }

        #[test]
        fn decode_never_panics(body in proptest::collection::vec(any::<u8>(), 0..128)) {
            let _ = Request::decode(&body);
            let _ = Response::decode(&body);
        }

        #[test]
        fn every_strict_prefix_is_rejected(req in request()) {
            let mut buf = Vec::new();
            req.encode(&mut buf);
            for cut in 0..buf.len() {
                prop_assert!(Request::decode(&buf[..cut]).is_err());
            }
        }
    }
// ANCHOR_END: proptests

    #[test]
    fn response_roundtrip() {
        let cases = [
            Response::Ok,
            Response::Value(b"v".to_vec()),
            Response::NotFound,
            Response::Entries(vec![(b"a".to_vec(), b"1".to_vec()), (b"b".to_vec(), vec![])]),
            Response::Error("boom".into()),
        ];
        for resp in cases {
            let mut buf = Vec::new();
            resp.encode(&mut buf);
            assert_eq!(Response::decode(&buf).unwrap(), resp);
        }
    }

    #[test]
    fn partial_frames() {
        let mut framed = Vec::new();
        frame_into(b"hello", &mut framed);
        for cut in 0..framed.len() {
            assert_eq!(parse_frame(&framed[..cut]).unwrap(), None);
        }
        assert_eq!(parse_frame(&framed).unwrap(), Some((4, 9)));
    }

    #[test]
    fn oversized_frame_rejected() {
        let header = (MAX_FRAME as u32 + 1).to_be_bytes();
        assert!(matches!(parse_frame(&header), Err(ProtoError::FrameTooLarge(_))));
    }
}
