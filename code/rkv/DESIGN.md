# rkv: design review

<!-- ANCHOR: review -->
### What it is

A single-node key-value server. Clients speak a length-prefixed binary protocol over TCP (`GET`, `SET`, `DEL`, `SCAN`). Data lives in one of two log-structured engines, chosen when a data directory is created: **Bitcask** (default: an append-only log plus an in-memory index of every key) or **sorted** (a memtable and WAL, flushed to immutable sorted segments with sparse indexes).

### Guarantees

| Promise | How | Evidence |
|---|---|---|
| With sync on (the default), `OK` means the write is on stable storage | `sync_data` (`F_FULLFSYNC` on macOS) before acknowledging; group commit shares one sync among concurrent writers | ch. 18 `kill_test`; ch. 21 `load --kill` (64 clients, 0 lost); e2e `acknowledged_writes_survive_kill9` for both engines |
| A crash mid-write loses at most the unacknowledged write | each record is CRC-checked; a torn tail is cut off at recovery | ch. 20 `crash_points`: all 635 cut points recover exactly; ch. 20 simulator, 10,000 seeds |
| Damaged data is never served | CRC on every record, checked at recovery and on every read | ch. 20: 0 of 5,072 bit flips served wrong data |
| Damage that isn't a torn tail is refused, not silently truncated | recovery checks for intact records after the damage (both engines) | ch. 20 fix; tests `bit_flip_mid_active_segment…`, `bit_flip_early_in_wal…` |
| A damaged segment file can't crash the server | every footer and index field is validated before use | ch. 20 fuzzing (millions of inputs); `fuzz_regressions` |
| A hostile client can't exhaust memory with one request | 16 MiB frame limit; lengths never size allocations by themselves | ch. 12 proptests; e2e `oversized_frame_closes_connection` |
| `SIGTERM` finishes in-flight requests, then exits | stop accepting, drain for `--shutdown-grace` | e2e `sigterm_shuts_down_cleanly`; `docker stop` in 0.16 s |

### Non-goals

Replication and failover (appendix B sketches them), transactions or multi-key atomicity, authentication and TLS (bind to localhost or a private network), and platforms other than Linux and macOS.

### Measured capacity (Apple M5, internal SSD, macOS)

| Workload | Result |
|---|---|
| Durable `SET`s, 1 client | ~270/s (one `F_FULLFSYNC` each, ~3.7 ms) |
| Durable `SET`s, 64 clients, group commit | ~8,200/s, p99 ~10 ms (32 writes per fsync) |
| Durable `SET`s, 64 clients, sorted engine | ~290/s (no group commit yet) |
| `--no-sync` `SET`s, 64 clients | ~96,000/s (Bitcask), ~93,000/s (sorted) |
| `GET`s, 64 clients | ~173,000/s (Bitcask), ~189,000/s (sorted, keys in memtable) |
| Bitcask index memory | ~62 MB per million 13-byte keys |
| Container image | 3 MB (static musl binary on `scratch`) |

A profile under durable load shows nearly every thread waiting for the group-commit leader's sync: the server is bound by the drive's flush latency.

### Known issues and risks

1. **Compaction is offline only.** `rkv compact` needs the server stopped; a long-running server's disk use grows with every overwrite. *Risk: disk full.* Next step: background compaction that swaps segments under the lock (ch. 19's `MANIFEST` protocol already makes the swap crash-safe).
2. **One engine lock.** Reads and writes serialize on a `Mutex`. Reads would scale with an `RwLock` or a concurrent index (ch. 21 exercise 1).
3. **The sorted engine has no group commit.** Durable writes are capped at one fsync each.
4. **Bitcask needs every key in memory.** Fine to tens of millions of small keys; beyond that, use the sorted engine.
5. **An fsync failure is sticky.** After a failed sync, group commit refuses to acknowledge anything until restart, because the kernel may have dropped the dirty pages. This is deliberate (retrying fsync can falsely report success) but it turns a transient disk error into an outage.
6. **With `--no-sync`, a power cut can leave a log that the engine refuses to open** (damage followed by intact records). There's no repair tool yet; an operator has to truncate by hand.
7. **Real power loss is simulated, not tested.** The ch. 20 simulator models it for a small store with the same design; `rkv`'s own engines are only tested against process crashes and injected file damage.
8. **The metrics endpoint is unauthenticated** and speaks just enough HTTP/1.0 for scrapers.
<!-- ANCHOR_END: review -->
