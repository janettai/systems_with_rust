//! Chapter 3's promise: after a thousand connections open and close, the server's
//! descriptor count is back where it started. The server runs in this process so
//! its descriptors can be listed with `/dev/fd` (macOS) or `/proc/self/fd` (Linux).

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rkv::client::Client;
use rkv::engine::Options;
use rkv::server::{serve_async, AsyncConfig};
use rkv::store::Store;

fn open_fds() -> usize {
    let dir = if cfg!(target_os = "linux") { "/proc/self/fd" } else { "/dev/fd" };
    std::fs::read_dir(dir).unwrap().count()
}

#[test]
fn a_thousand_connections_leak_no_descriptors() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path(), None, Options { sync: false, ..Options::default() }).unwrap();
    let engine = Arc::new(Mutex::new(store));
    let config = AsyncConfig::default();
    let metrics = config.metrics.clone();

    let rt = tokio::runtime::Runtime::new().unwrap();
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let server = rt.spawn(serve_async(listener, engine, config, async { stop_rx.await.ok(); }));

    // Warm up once, so lazily created descriptors (runtime internals, the log segment)
    // exist before the baseline is taken.
    Client::connect(addr).unwrap().set(b"k", b"v").unwrap();
    let drained = |metrics: &rkv::metrics::Metrics| {
        let deadline = Instant::now() + Duration::from_secs(5);
        while metrics.active_connections.load(Ordering::Relaxed) != 0 {
            assert!(Instant::now() < deadline, "connections never closed");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    drained(&metrics);
    let before = open_fds();

    for i in 0..1000 {
        let mut c = Client::connect(addr).unwrap();
        assert_eq!(c.get(b"k").unwrap().as_deref(), Some(&b"v"[..]), "connection {i}");
    } // each client is dropped (closed) at the end of its iteration
    drained(&metrics);
    let after = open_fds();

    assert_eq!(metrics.connections.load(Ordering::Relaxed), 1001);
    assert_eq!(after, before, "descriptors before: {before}, after: {after}");

    stop_tx.send(()).unwrap();
    rt.block_on(server).unwrap().unwrap();
}
