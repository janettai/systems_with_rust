//! `rkv`: the capstone key-value server, grown chapter by chapter.
//!
//! - [`protocol`] (ch. 12): framing and encoding
//! - [`engine`]   (ch. 18–19): checksummed append-only log, recovery, compaction (Bitcask)
//! - [`sorted`]   (ch. 19): memtable + WAL + sorted segments with sparse indexes
//! - [`store`]    (ch. 22): either engine, chosen at run time
//! - [`metrics`]  (ch. 22): counters, a latency histogram, Prometheus text format
//! - [`server`]   (ch. 11, 17, 22): blocking server, then async server
//! - [`client`]:  blocking client for the CLI and tests

pub mod client;
pub mod engine;
pub mod metrics;
pub mod protocol;
pub mod server;
pub mod sorted;
pub mod store;
