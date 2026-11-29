# 12. Protocols, Framing, and Encoding

## 1. Why This Exists

Chapter 11's key-value server spoke a line-based text protocol, and it was fragile: no spaces or newlines in keys, no binary values, and a client that never sends a newline makes the server buffer forever. Every network service eventually needs a real protocol, an agreement about how to turn typed requests into bytes, and bytes back into typed requests, that holds up against slow networks, buggy clients, old clients, and attackers.

A protocol answers three separate questions, and most protocol bugs come from confusing them:

1. **Framing**: where does one message end and the next begin, in a byte stream that has no boundaries?
2. **Encoding**: how is a message's content (numbers, strings, variants) laid out as bytes?
3. **Evolution**: what happens when one side is newer than the other?

This chapter answers each for `rkv`, using the protocol module from the prototype (`code/rkv/src/protocol.rs`), and attacks it with split reads, version skew, and hostile input.

## 2. Mental Model

**TCP has no messages.** The sender's `write` boundaries aren't preserved. The receiver's `read` returns whatever bytes have arrived: part of a message, exactly one, or the end of one and the start of the next:

![Three messages in, one byte stream out, reads cut anywhere](../diagrams/ch12-stream.svg)

So the receiver must find message boundaries in the bytes themselves. There are three classic framing methods:

| Framing | How the end is found | Weakness |
|---|---|---|
| **Delimiter** (`\n`, `\r\n`) | scan for the delimiter | the delimiter can't appear in the data (or needs escaping); must scan every byte; unbounded until found |
| **Length prefix** | read a fixed-size length, then that many bytes | the length must be checked against a maximum |
| **Close the connection** | read until EOF (chapter 11's half-close) | one message per connection |

`rkv` uses a **length prefix**: a 4-byte big-endian body length, then the body. Inside the body, every variable-length field (key, value, error message) is again a 4-byte length followed by the bytes:

![One rkv frame: SET "lang" = "rust" (21 bytes)](../diagrams/ch12-frame.svg)

Decoding is then pure arithmetic: read a length, check it, take that many bytes. No scanning, no escaping, and keys and values can be any bytes at all.

**Encoding** choices come down to a few decisions per field: fixed or variable width for integers, which byte order, and whether field names appear on the wire (self-describing formats like JSON) or are implied by position (binary formats like `rkv`'s or `postcard`).

## 3. The Raw Interface

The byte-level tools, all in `std`:

```rust,ignore
u32::to_be_bytes(x) -> [u8; 4]            // big-endian ("network order")
u32::from_be_bytes([u8; 4]) -> u32        // and back; to_le_bytes / from_le_bytes for little-endian
<[u8; 4]>::try_from(&slice[..4])          // slice -> array, checked
slice.split_at(n) / slice.split_first()   // carve a body into fields without copying
Vec::extend_from_slice(&bytes)            // append to an encode buffer
```

`rkv`'s message types, the contract between client and server:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:types}}
```

And the one number that turns this from a format into a *safe* format:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:max}}
```

## 4. Small Example

The framing layer has two halves. The **incremental** parser works on whatever bytes have arrived so far and never blocks:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:parse_frame}}
```

It returns `Ok(None)` for "not enough bytes yet", `Ok(Some(range))` for a complete frame, and `Err` for a frame that can never be valid. The **blocking** reader uses the same rules on a `Read`:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:read_frame}}
```

`read_frame` distinguishes two kinds of EOF: at a frame boundary (`Ok(None)`: the client finished cleanly) and in the middle of a header or body (`UnexpectedEof`: the client vanished mid-message). Chapter 11's `kv_line` couldn't tell these apart.

## 5. Build and Run

To see why framing matters, feed three encoded requests through a reader that returns them in awkward chunks, as a real socket can:

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/framing.rs:chopper}}
```

First with a decoder that assumes one `read` = one message:

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/framing.rs:naive}}
```

Then with one that buffers and cuts at the length prefixes:

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/framing.rs:framed}}
```

```console
$ cargo run -q -p ch12-protocols --bin framing
47 bytes on the wire for 3 requests: [00, 00, 00, 11, 02, 00, 00, 00, 04, 6c, 61, 6e, 67, 00, 00, 00, 04, 72, 75, 73, 74]
naive decoder:
  naive: read  7 bytes -> Err("message truncated")
  naive: read 30 bytes -> Err("unknown tag 110")
  naive: read  3 bytes -> Err("message truncated")
  naive: read  7 bytes -> Err("unknown tag 97")
framed decoder:
  framed: read  7 bytes, buffered  7
  framed: read 30 bytes, buffered 37 -> Set { key: [108, 97, 110, 103], value: [114, 117, 115, 116] } -> Get { key: [108, 97, 110, 103] }
  framed: read  3 bytes, buffered  6
  framed: read  7 bytes, buffered 13 -> Del { key: [108, 97, 110, 103] }
```

The naive decoder got four reads and four errors, including "unknown tag 110": byte `0x6e`, the letter `n` from the middle of `lang`, misread as a message type. The framed decoder needed two reads for the first message, got the next two messages' worth in a single read, and decoded all three correctly. This is the same accumulate-and-cut loop as chapter 4's line reader, with a length prefix instead of a newline. `rkv`'s async server (`server.rs`, `async_conn`) uses exactly this loop with `parse_frame`.

## 6. What the Machine Did

### Decoding without copying

Inside a frame, the body is parsed by a small cursor over a borrowed slice:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:reader}}
```

Each method checks that enough bytes remain *before* reading, so truncated input becomes `Err(Truncated)`, never a panic or an out-of-bounds read. `bytes()` returns a `&'a [u8]` borrowed from the frame (chapter 4): no copy until the caller asks for one. `finish()` rejects trailing bytes, so a message is either exactly right or an error.

The codec on top is a direct transcription of the format:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:request_codec}}
```

`encode` appends to a caller-supplied `Vec`, so a server can reuse one buffer for every reply. `decode` copies keys and values out of the frame (`to_vec()`) because the request must outlive the read buffer, which will be reused for the next frame. That copy is visible and deliberate.

### Byte order and integer width

```console
$ cargo run -q -p ch12-protocols --bin encoding
u32 0x01020304:
  to_be_bytes  [01, 02, 03, 04]  (big-endian: most significant byte first; 'network order')
  to_le_bytes  [04, 03, 02, 01]  (little-endian: least significant first)
  in memory    [04, 03, 02, 01]  (this CPU's native order)
  written BE, read LE: 0x04030201 = 67305985

LEB128 varints:
                     0 ->  1 bytes [00]
                     1 ->  1 bytes [01]
                   127 ->  1 bytes [7f]
                   128 ->  2 bytes [80, 01]
                   300 ->  2 bytes [ac, 02]
                 16383 ->  2 bytes [ff, 7f]
                 16384 ->  3 bytes [80, 80, 01]
            4294967296 ->  5 bytes [80, 80, 80, 80, 10]
  18446744073709551615 -> 10 bytes [ff, ff, ff, ff, ff, ff, ff, ff, ff, 01]
```

![Two encoding choices: byte order and integer width](../diagrams/ch12-encodings.svg)

This CPU (ARM, like x86) is little-endian. A protocol must pick one byte order and convert explicitly; `rkv` uses big-endian, the traditional network order, and calls `to_be_bytes`/`from_be_bytes` everywhere, so it works between any two machines. Mixing them up produces numbers that are wildly wrong but plausible-looking (67 million instead of 16 million).

Fixed-width integers are simple and fast to decode. **Varints** spend fewer bytes on small numbers (most lengths are small) at the cost of a loop and a slightly more complex decoder:

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/encoding.rs:varint}}
```

## 7. What the Compiler Proved

The prototype's tests attack the codec with randomly generated input using `proptest` (chapter 20 covers property testing in depth):

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:proptests}}
```

Three properties, each checked on hundreds of random cases: every request survives an encode/decode round trip, no byte sequence at all makes either decoder panic, and every strict prefix of a valid message is rejected rather than misread.

**Proved by the compiler:**

- **Decoded values have the right types.** A `Request::Set` always has a key and a value; there's no "half-parsed" state to forget to check.
- **Borrowed fields can't outlive the frame.** `Reader::bytes` returns slices tied to the frame's lifetime.
- **Every slice access is checked.** Truncated input that slips past a length check becomes a panic, not an out-of-bounds read. (The tests show it doesn't slip past.)
- **Every variant is handled.** Adding a variant to `Request` makes every `match` that doesn't handle it fail to compile, in the encoder, the decoder, and the server.

**Not proved: still your job.**

- **That lengths from the wire are reasonable.** A `u32` length is a perfectly typed number that can still ask for 4 GiB (section 9).
- **That both sides agree on the format.** Byte order, field order, and the meaning of each tag are conventions; nothing stops one side from changing them.
- **That old and new versions can talk** (section 9).
- **That the decoder never panics.** The types don't prove it; the `decode_never_panics` property test is the evidence.

## 8. Observe

**Look at the bytes.** Send a request with `nc` and look at the reply as hex:

```console
$ printf '\x00\x00\x00\x09\x01\x00\x00\x00\x04lang' | nc -w 1 127.0.0.1 7878 | xxd
00000000: 0000 0001 02                             .....
```

(Against `rkv serve`.) A 1-byte body containing tag `02`: `NOT_FOUND`. Being able to read your protocol in `xxd` is a debugging superpower; keep a byte-level description in the source (as `protocol.rs`'s module comment does).

**Capture it on the wire.** `sudo tcpdump -i lo0 -X port 7878` shows each segment's payload in hex. You will see requests split across segments, or several in one, exactly as the `Chopper` simulated.

**Compare encodings.** Sizes of the same messages in three formats:

```console
$ cargo run -q -p ch12-protocols --bin serde_sizes
message                            rkv (u32)  postcard   JSON
GET lang                                  9         6     32
SET lang (4 B value)                     17        11     58
SET user:1042 (300 B value)             318       313   1258

postcard bytes for SET lang=rust: [01, 04, 6c, 61, 6e, 67, 04, 72, 75, 73, 74]
```

`postcard` uses varint lengths and a varint tag, so short fields cost one byte of overhead instead of `rkv`'s four. JSON is 3–4 times larger, mostly because it writes field names and encodes each byte of a `Vec<u8>` as a decimal number. For large values, the overhead stops mattering: payload dominates.

## 9. Break It

### Version skew

Add a field and let old and new programs talk:

```rust
{{#include ../../code/ch12-protocols/src/bin/versioning.rs:all}}
```

```console
$ cargo run -q -p ch12-protocols --bin versioning
v1 bytes [01, 61, 01, 31]
v2 bytes [01, 61, 01, 31, 01, 3c]
v2 decoder, v1 bytes: Err(DeserializeUnexpectedEnd)
v1 decoder, v2 bytes: Ok(SetV1 { key: "a", value: "1" })
v2 decoder, v1 JSON:  Ok(SetV2 { key: "a", value: "1", ttl_secs: None })
```

A positional binary format has no field names, so a new server reading an old client's message runs off the end where it expects `ttl_secs`. In the other direction `postcard` silently ignores the extra bytes, so the old server "succeeds", and silently drops the TTL the new client asked for. JSON names its fields, so the new decoder can see `ttl_secs` is absent and use `None`. `rkv`'s own decoder is stricter than both: `finish()` rejects trailing bytes, so version skew is always a loud error, never a silent misreading.

### A hostile length

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/hostile.rs:main}}
```

```console
$ cargo run -q -p ch12-protocols --bin hostile -- naive
parse_frame(ff ff ff ff ...) = Err(FrameTooLarge(4294967295))
rkv's Response::decode            0 allocations         0 bytes
  -> Err(Truncated)
naive decoder                     1 allocations 4800000000 bytes
  -> Err("truncated")
naive decoder, u32::MAX           1 allocations 206158430160 bytes
  -> Err("truncated")
```

A frame header of `ff ff ff ff` claims a 4 GiB body; `parse_frame` rejects it before reading anything, because of `MAX_FRAME`. A 5-byte `ENTRIES` response claiming 100 million entries is rejected by `rkv`'s decoder with zero allocations. The naive decoder, which trusts the count and calls `Vec::with_capacity(count)`, allocated **4.8 GB** for a 5-byte message, and 206 GB when the count was `u32::MAX`:

```rust,ignore
{{#include ../../code/ch12-protocols/src/bin/hostile.rs:naive}}
```

It "worked" here only because macOS hands out address space lazily and the memory was never touched. On a system with strict overcommit the allocation fails and the process aborts; and any server that starts filling such a vector runs out of memory. Either way, one tiny message is enough to take a server down. This bug was in the first draft of `rkv`'s decoder, and the fix is one line:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:entries}}
```

Each entry needs at least 8 bytes on the wire (two length fields), so the number of entries can't exceed the remaining bytes divided by 8. Capping the preallocation by what the input could possibly contain means a lying count costs nothing.

## 10. Improve It

**Length-prefix everything, and bound every length.** Check frame lengths against a maximum before reading the body, and never preallocate from a count you haven't validated against the bytes actually present. Treat every length field as a claim to verify, not a fact.

**Version your protocol from day one.** The cheapest options, in increasing flexibility:

- A **version byte** at the start of every connection (a handshake) or every frame, so each side knows what it's talking to and can refuse loudly.
- **New message tags** instead of changed ones: add `SET_WITH_TTL` (tag 5) rather than changing `SET`. Old servers answer an unknown tag with an error; old clients never send it.
- **Self-describing fields** (tag-length-value, as in Protocol Buffers or CBOR) so decoders can skip fields they don't understand.

**Reach for `serde` when hand-rolling isn't the point.** `postcard` is compact and fast for Rust-to-Rust; JSON is readable and universal; Protocol Buffers (`prost`) give you schema evolution and every language. Hand-written codecs, like `rkv`'s, are worth it when you need exact control over the bytes, zero-copy parsing, or a format defined by someone else.

**Make decoding total and strict.** Every input either decodes to exactly one message or produces an error: no panics, no trailing garbage accepted, no partial results. Property tests (`decode_never_panics`, `every_strict_prefix_is_rejected`) are how you show it, and fuzzing (chapter 20) is how you look for counterexamples.

**Keep framing and parsing separate.** `parse_frame` knows nothing about requests; `Request::decode` knows nothing about sockets. The same codec then works with blocking reads, async reads, files, and tests that feed it chopped-up byte streams.

## 11. Exercises

1. Change the `Chopper` sizes to `[1]` (one byte per read) and to `[1000]`. Does the framed decoder still work? How many `parse_frame` calls does each take?
2. Write `Response::encode` and `decode` tests for an `ENTRIES` response with zero entries, and with one entry whose key and value are both empty. Are these distinguishable from truncation?
3. Replace `rkv`'s 4-byte field lengths with LEB128 varints. How much smaller are the three messages from `serde_sizes`? What new error case does the decoder need?
4. Add a protocol version handshake to `rkv`: the client sends `b"RKV1"` once after connecting, and the server replies `b"RKV1"` or closes the connection. Where does it go in `async_conn` and `blocking_conn`?
5. Add a new request `INCR key` (tag 5) that treats the value as a decimal number and increments it. Which `match` statements does the compiler make you update?
6. Lower `MAX_FRAME` to 64 bytes and write a client that sends a `SET` with a 100-byte value. What does the server send back, if anything? What should it do?
7. Write a fuzz-style loop (without a fuzzer): generate 100,000 random byte vectors of length 0–64 and run `Request::decode` and `Response::decode` on each. Does anything panic? What does chapter 20's `cargo fuzz` add over this?

## 12. Checkpoint

You should now be able to answer:

- Why doesn't one `read` correspond to one message, and what happened to the naive decoder because of it?
- What are the three framing methods, and why does `rkv` use a length prefix?
- What does `parse_frame` return in each of its three cases, and how does the accumulate-and-cut loop use them?
- What are big-endian and little-endian, and why must a protocol choose one explicitly?
- What do varints save, and what do they cost?
- What happened when a v2 decoder read a v1 message, and vice versa? How can a protocol plan for this?
- How did a 5-byte message make the naive decoder allocate 4.8 GB, and what one-line rule prevents it?

This completes Part IV. [Chapter 13](13-threads-send-and-sync.md) begins the concurrency part of the book: threads, and how `Send` and `Sync` let the compiler rule out data races.
