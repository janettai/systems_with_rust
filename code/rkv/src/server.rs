//! Servers (book ch. 11, 17, 22).
//!
//! Both servers share one `Engine` behind a `Mutex`. The blocking server uses one
//! OS thread per connection (ch. 11). The async server uses Tokio (ch. 17) with a
//! connection limit, idle timeouts, and graceful shutdown; ch. 22 adds metrics,
//! tracing, and a choice of engine.

use std::io::{self, BufReader, BufWriter, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;
use tracing::{Instrument, debug, error, info, info_span, warn};

pub use crate::metrics::Metrics;
use crate::protocol::{self, Request, Response};
use crate::store::Store;

pub type SharedEngine = Arc<Mutex<Store>>;

// ANCHOR: handle
pub fn handle(engine: &SharedEngine, req: Request) -> Response {
    // A panic while holding the lock poisons it. The engine's in-memory index is only
    // updated after a successful append, so continuing with the inner value is safe.
    let mut e = engine.lock().unwrap_or_else(|p| p.into_inner());
    let result = match req {
        Request::Get { key } => e.get(&key).map(|v| v.map_or(Response::NotFound, Response::Value)),
        Request::Set { key, value } => e.set(&key, &value).map(|()| Response::Ok),
        Request::Del { key } => e.delete(&key).map(|found| if found { Response::Ok } else { Response::NotFound }),
        Request::Scan { start, end, limit } => e.scan(&start, &end, limit as usize).map(Response::Entries),
    };
    result.unwrap_or_else(|err| Response::Error(err.to_string()))
}
// ANCHOR_END: handle

// ANCHOR: handle_group
/// `handle`, with group commit for writes: append under the lock, wait for the
/// disk outside it, so other writers can join the same fsync.
pub fn handle_group(engine: &SharedEngine, req: Request) -> Response {
    let mut e = engine.lock().unwrap_or_else(|p| p.into_inner());
    if !e.group_commit() {
        drop(e);
        return handle(engine, req);
    }
    let (resp, ticket) = match req {
        Request::Set { key, value } => match e.set_deferred(&key, &value) {
            Ok(t) => (Response::Ok, Some(t)),
            Err(err) => (Response::Error(err.to_string()), None),
        },
        Request::Del { key } => match e.delete_deferred(&key) {
            Ok(Some(t)) => (Response::Ok, Some(t)),
            Ok(None) => (Response::NotFound, None),
            Err(err) => (Response::Error(err.to_string()), None),
        },
        read => {
            drop(e);
            return handle(engine, read);
        }
    };
    let commit = e.commit().expect("group commit implies Bitcask");
    drop(e); // <- the whole point: other writers may append while we wait
    let write_batch = || engine.lock().unwrap_or_else(|p| p.into_inner()).write_batch();
    match ticket.map(|t| commit.wait(t, write_batch)) {
        Some(Err(err)) => Response::Error(err.to_string()),
        _ => resp,
    }
}
// ANCHOR_END: handle_group

// ANCHOR: respond
fn respond(engine: &SharedEngine, metrics: &Metrics, body: &[u8]) -> Vec<u8> {
    let start = Instant::now();
    metrics.requests.fetch_add(1, Ordering::Relaxed);
    let (op, resp) = match Request::decode(body) {
        Ok(req) => {
            let op = match req { Request::Get { .. } => 0, Request::Set { .. } => 1, Request::Del { .. } => 2, Request::Scan { .. } => 3 };
            (op, handle_group(engine, req))
        }
        Err(e) => (4, Response::Error(format!("bad request: {e}"))),
    };
    metrics.requests_by_op[op].fetch_add(1, Ordering::Relaxed);
    if let Response::Error(msg) = &resp {
        metrics.errors.fetch_add(1, Ordering::Relaxed);
        warn!(op = crate::metrics::OPS[op], error = %msg, "request failed");
    }
    let mut out = Vec::new();
    resp.encode(&mut out);
    let elapsed = start.elapsed();
    metrics.latency.observe(elapsed);
    debug!(op = crate::metrics::OPS[op], us = elapsed.as_micros() as u64, "request");
    out
}
// ANCHOR_END: respond

// ---------- blocking server (ch. 11) ----------

pub fn serve_blocking(listener: TcpListener, engine: SharedEngine) -> io::Result<()> {
    let metrics = Arc::new(Metrics::default());
    for stream in listener.incoming() {
        let stream = stream?;
        let (engine, metrics) = (engine.clone(), metrics.clone());
        std::thread::spawn(move || {
            metrics.connections.fetch_add(1, Ordering::Relaxed);
            metrics.active_connections.fetch_add(1, Ordering::Relaxed);
            if let Err(e) = blocking_conn(stream, &engine, &metrics) {
                warn!(error = %e, "connection error");
            }
            metrics.active_connections.fetch_sub(1, Ordering::Relaxed);
        });
    }
    Ok(())
}

fn blocking_conn(stream: TcpStream, engine: &SharedEngine, metrics: &Metrics) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = BufWriter::new(stream);
    while let Some(body) = protocol::read_frame(&mut reader)? {
        let out = respond(engine, metrics, &body);
        protocol::write_frame(&mut writer, &out)?;
        writer.flush()?;
    }
    Ok(())
}

// ---------- async server (ch. 17, 22) ----------

#[derive(Debug, Clone)]
pub struct AsyncConfig {
    pub max_connections: usize,
    /// Counters to update; share them with a metrics endpoint.
    pub metrics: Arc<Metrics>,
    pub idle_timeout: Duration,
    pub shutdown_grace: Duration,
}

impl Default for AsyncConfig {
    fn default() -> Self {
        AsyncConfig {
            max_connections: 1024,
            metrics: Arc::default(),
            idle_timeout: Duration::from_secs(60),
            shutdown_grace: Duration::from_secs(5),
        }
    }
}

// ANCHOR: serve_async
/// Serve until `shutdown` resolves, then stop accepting, let in-flight requests
/// finish for up to `shutdown_grace`, and return.
pub async fn serve_async(
    listener: tokio::net::TcpListener,
    engine: SharedEngine,
    config: AsyncConfig,
    shutdown: impl std::future::Future<Output = ()>,
) -> io::Result<Arc<Metrics>> {
    let metrics = config.metrics.clone();
    let limit = Arc::new(Semaphore::new(config.max_connections));
    let (stop_tx, stop_rx) = watch::channel(false);
    let mut conns = JoinSet::new();
    tokio::pin!(shutdown);

    loop {
        tokio::select! {
            () = &mut shutdown => break,
            Some(res) = conns.join_next(), if !conns.is_empty() => {
                if let Err(e) = res { error!(error = %e, "connection task failed"); }
            }
            permit = limit.clone().acquire_owned() => {
                let permit = permit.expect("semaphore never closed");
                let (stream, peer) = tokio::select! {
                    () = &mut shutdown => break,
                    accepted = listener.accept() => accepted?,
                };
                metrics.connections.fetch_add(1, Ordering::Relaxed);
                metrics.active_connections.fetch_add(1, Ordering::Relaxed);
                let (engine, metrics, stop_rx, idle) =
                    (engine.clone(), metrics.clone(), stop_rx.clone(), config.idle_timeout);
                // Every event inside this connection's task carries `peer`.
                let span = info_span!("conn", %peer);
                conns.spawn(async move {
                    debug!("accepted");
                    if let Err(e) = async_conn(stream, engine, metrics.clone(), stop_rx, idle).await {
                        warn!(error = %e, "connection error");
                    }
                    metrics.active_connections.fetch_sub(1, Ordering::Relaxed);
                    drop(permit);
                }.instrument(span));
            }
        }
    }

    drop(listener);
    info!(open = metrics.active_connections.load(Ordering::Relaxed), "stopped accepting; draining connections");
    let _ = stop_tx.send(true);
    let drain = async { while conns.join_next().await.is_some() {} };
    if tokio::time::timeout(config.shutdown_grace, drain).await.is_err() {
        warn!(aborted = conns.len(), "shutdown grace period expired");
        conns.shutdown().await;
    }
    Ok(metrics)
}
// ANCHOR_END: serve_async

// ANCHOR: async_conn
async fn async_conn(
    mut stream: tokio::net::TcpStream,
    engine: SharedEngine,
    metrics: Arc<Metrics>,
    mut stop: watch::Receiver<bool>,
    idle: Duration,
) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let syncs = engine.lock().unwrap_or_else(|p| p.into_inner()).syncs_writes();
    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut out = Vec::new();
    loop {
        // Answer every complete frame already buffered (pipelining).
        let mut consumed = 0;
        while let Some((start, end)) = protocol::parse_frame(&buf[consumed..])? {
            let body = buf[consumed + start..consumed + end].to_vec();
            consumed += end;
            // Writes may fsync (milliseconds): keep them off the async worker threads.
            // Owned `Arc`s, because a blocking task can outlive an aborted connection task.
            // Everything else takes microseconds, and a thread handoff would cost more
            // than the work (ch. 21), so it runs right here.
            let may_sync = syncs && matches!(body.first(), Some(2 | 3)); // SET, DEL
            let resp = if may_sync {
                let (engine, metrics) = (engine.clone(), metrics.clone());
                let span = tracing::Span::current(); // keep `conn{peer}` on the blocking thread
                tokio::task::spawn_blocking(move || span.in_scope(|| respond(&engine, &metrics, &body)))
                    .await
                    .map_err(io::Error::other)?
            } else {
                respond(&engine, &metrics, &body)
            };
            protocol::frame_into(&resp, &mut out);
        }
        buf.drain(..consumed);
        if !out.is_empty() {
            stream.write_all(&out).await?;
            out.clear();
        }

        // Read more. Cancellation-safe: `read_buf` either appends bytes or doesn't.
        // Shutdown only interrupts us *between* requests, never mid-response.
        tokio::select! {
            res = stream.read_buf(&mut buf) => {
                if res? == 0 {
                    return if buf.is_empty() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
                }
            }
            _ = stop.changed() => return Ok(()),
            () = tokio::time::sleep(idle) => return Ok(()),
        }
    }
}
// ANCHOR_END: async_conn

// ---------- metrics endpoint (ch. 22) ----------

// ANCHOR: metrics_endpoint
/// A minimal HTTP/1.0 responder: every request gets the metrics page, then the
/// connection closes. Enough for Prometheus, `curl`, and container health checks.
pub async fn serve_metrics(listener: tokio::net::TcpListener, engine: SharedEngine, metrics: Arc<Metrics>) {
    loop {
        let Ok((mut stream, _)) = listener.accept().await else { continue };
        let (engine, metrics) = (engine.clone(), metrics.clone());
        tokio::spawn(async move {
            // Read (and ignore) the request head, with a size and time limit.
            let mut head = Vec::with_capacity(1024);
            let read_head = async {
                while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 8192 {
                    if stream.read_buf(&mut head).await? == 0 {
                        break;
                    }
                }
                io::Result::Ok(())
            };
            if !matches!(tokio::time::timeout(Duration::from_secs(5), read_head).await, Ok(Ok(()))) {
                return;
            }
            let body = render_metrics(&engine, &metrics);
            let resp = format!(
                "HTTP/1.0 200 OK\r\nContent-Type: text/plain; version=0.0.4\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(resp.as_bytes()).await;
        });
    }
}

fn render_metrics(engine: &SharedEngine, metrics: &Metrics) -> String {
    let counts = engine.lock().unwrap_or_else(|p| p.into_inner()).group_commit_counts();
    let mut extra = Vec::new();
    if let Some((writes, syncs)) = counts {
        extra.push(("rkv_group_commit_writes_total", "counter", "Writes acknowledged through group commit.", writes as f64));
        extra.push(("rkv_group_commit_syncs_total", "counter", "fsyncs issued by group commit leaders.", syncs as f64));
    }
    metrics.render(&extra)
}
// ANCHOR_END: metrics_endpoint
