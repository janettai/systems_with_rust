//! Server metrics (book ch. 22): lock-free counters and a latency histogram,
//! rendered in the Prometheus text exposition format.

use std::fmt::Write;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

// ANCHOR: histogram
/// Upper bounds of the latency buckets, in microseconds.
pub const BUCKETS_US: [u64; 12] = [10, 25, 50, 100, 250, 500, 1_000, 2_500, 5_000, 10_000, 50_000, 250_000];

/// A fixed-bucket histogram. Recording is a few relaxed atomic adds: no lock, and
/// no allocation, so it can sit on every request's path.
#[derive(Default)]
pub struct Histogram {
    buckets: [AtomicU64; BUCKETS_US.len() + 1], // the last one is +Inf
    sum_us: AtomicU64,
}

impl Histogram {
    pub fn observe(&self, d: Duration) {
        let us = d.as_micros().min(u64::MAX as u128) as u64;
        let i = BUCKETS_US.partition_point(|&b| b < us);
        self.buckets[i].fetch_add(1, Relaxed);
        self.sum_us.fetch_add(us, Relaxed);
    }

    /// Prometheus wants cumulative buckets: `le="x"` counts everything <= x.
    fn render(&self, name: &str, out: &mut String) {
        let mut cumulative = 0;
        for (i, b) in self.buckets.iter().enumerate() {
            cumulative += b.load(Relaxed);
            let le = BUCKETS_US.get(i).map_or("+Inf".to_string(), |us| format!("{}", *us as f64 / 1e6));
            let _ = writeln!(out, "{name}_bucket{{le=\"{le}\"}} {cumulative}");
        }
        let _ = writeln!(out, "{name}_sum {}", self.sum_us.load(Relaxed) as f64 / 1e6);
        let _ = writeln!(out, "{name}_count {cumulative}");
    }
}
// ANCHOR_END: histogram

// ANCHOR: metrics
pub const OPS: [&str; 5] = ["get", "set", "del", "scan", "invalid"];

#[derive(Default)]
pub struct Metrics {
    pub connections: AtomicU64,        // accepted, ever
    pub active_connections: AtomicU64, // open now
    pub requests: AtomicU64,
    pub requests_by_op: [AtomicU64; 5], // indexed like OPS
    pub errors: AtomicU64,
    pub latency: Histogram, // decode -> response encoded, including any fsync wait
}

impl Metrics {
    /// Prometheus text format. `extra` adds gauges/counters owned by someone else.
    pub fn render(&self, extra: &[(&str, &str, &str, f64)]) -> String {
        let mut out = String::new();
        let mut one = |name: &str, kind: &str, help: &str, value: f64| {
            let _ = writeln!(out, "# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {value}");
        };
        one("rkv_connections_total", "counter", "Connections accepted.", self.connections.load(Relaxed) as f64);
        one("rkv_connections_active", "gauge", "Connections open now.", self.active_connections.load(Relaxed) as f64);
        one("rkv_errors_total", "counter", "Requests answered with an error.", self.errors.load(Relaxed) as f64);
        for &(name, kind, help, value) in extra {
            one(name, kind, help, value);
        }
        let _ = writeln!(out, "# HELP rkv_requests_total Requests by operation.\n# TYPE rkv_requests_total counter");
        for (op, n) in OPS.iter().zip(&self.requests_by_op) {
            let _ = writeln!(out, "rkv_requests_total{{op=\"{op}\"}} {}", n.load(Relaxed));
        }
        let name = "rkv_request_duration_seconds";
        let _ = writeln!(out, "# HELP {name} Time to answer a request.\n# TYPE {name} histogram");
        self.latency.render(name, &mut out);
        out
    }
}
// ANCHOR_END: metrics

impl std::fmt::Debug for Metrics {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Metrics")
            .field("connections", &self.connections.load(Relaxed))
            .field("requests", &self.requests.load(Relaxed))
            .field("errors", &self.errors.load(Relaxed))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn histogram_buckets_are_cumulative() {
        let h = Histogram::default();
        for us in [5, 30, 30, 2_000, 1_000_000] {
            h.observe(Duration::from_micros(us));
        }
        let mut out = String::new();
        h.render("x", &mut out);
        assert!(out.contains("x_bucket{le=\"0.00001\"} 1\n"), "{out}");
        assert!(out.contains("x_bucket{le=\"0.00005\"} 3\n"), "{out}");
        assert!(out.contains("x_bucket{le=\"0.0025\"} 4\n"), "{out}");
        assert!(out.contains("x_bucket{le=\"+Inf\"} 5\n"), "{out}");
        assert!(out.contains("x_count 5\n"), "{out}");
    }
}
