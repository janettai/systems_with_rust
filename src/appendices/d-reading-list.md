# D. Reading List

Each part of this book compresses material that has whole books behind it. These are the ones worth your time, grouped by the part they extend, with a note on what each adds. The starred entry in each group is the one to read first.

## Operating systems and the system-call interface (Parts I–II)

- ★ **Remzi H. Arpaci-Dusseau and Andrea C. Arpaci-Dusseau, *Operating Systems: Three Easy Pieces*** (free online, ostep.org). Virtualization, concurrency and persistence, explained from first principles. Its persistence chapters (file systems, crash consistency, journaling) are the best companion to chapter 18.
- **Michael Kerrisk, *The Linux Programming Interface*** (No Starch, 2010). The reference for every system call in Parts I–III: file descriptors, `fork`/`exec`, signals, sockets. The man-page detail, with the reasons behind it. It's older than `io_uring`, but the fundamentals it covers haven't changed.
- **W. Richard Stevens and Stephen A. Rago, *Advanced Programming in the UNIX Environment*** (3rd ed., Addison-Wesley, 2013). The portable Unix view (macOS and BSD as well as Linux). Good for why things are the way they are.
- **Ulrich Drepper, "What Every Programmer Should Know About Memory"** (2007, free PDF). Caches, TLBs and NUMA, in depth. Read sections 3 and 6 for the background to chapters 2 and 21.

## Rust for systems work (all parts)

- ★ **Mara Bos, *Rust Atomics and Locks*** (O'Reilly, 2023; free online). Atomics, memory ordering, and building locks and channels from scratch. The book-length version of chapter 14.
- **Jon Gjengset, *Rust for Rustaceans*** (No Starch, 2021). Intermediate Rust: API design, `unsafe`, testing, and async internals. The best second book after *The Rust Programming Language*.
- **The Rustonomicon** (doc.rust-lang.org/nomicon). The official guide to `unsafe`: what undefined behaviour is, aliasing, variance, and writing `Vec` from scratch. Pairs with chapters 9–10.
- **Carl Fredrik Samson, *Asynchronous Programming in Rust*** (Packt, 2024). Futures, wakers, `Pin` and runtimes built from the ground up, as chapter 16 does, but at full length.
- **The Tokio tutorial and docs** (tokio.rs). Especially the sections on cancellation, `select!` and shutdown, the parts of chapter 17 that bite in production.

## Networking and concurrency (Part III–IV)

- ★ **W. Richard Stevens, Bill Fenner and Andrew M. Rudoff, *UNIX Network Programming, Volume 1*** (3rd ed., Addison-Wesley, 2003). Sockets in full: TCP states, `SO_REUSEADDR`, non-blocking I/O, and every server design from chapter 11 to chapter 15.
- **Dan Kegel, "The C10K problem"** (2001, web page). The historical case for event-driven servers. A short read that explains why `epoll` and `kqueue` exist.
- **Jens Axboe, "Efficient IO with io_uring"** (2019, kernel.dk). The design document for appendix C's interface, by its author.

## Storage and databases (Part VI)

- ★ **Martin Kleppmann, *Designing Data-Intensive Applications*** (O'Reilly, 2017). Storage engines (hash indexes, LSM trees, B-trees), replication, partitioning and consensus, with the trade-offs made explicit. Chapter 3 covers chapter 19 of this book; chapters 5 and 9 cover appendix B and the sequel.
- **Alex Petrov, *Database Internals*** (O'Reilly, 2019). Storage engines and distributed systems in implementation detail: page layouts, B-tree variants, LSM compaction strategies, and failure detection.
- **Justin Sheehy and David Smith, "Bitcask: A Log-Structured Hash Table for Fast Key/Value Data"** (Basho, 2010). The six-page paper behind `rkv::engine`.
- **Patrick O'Neil, Edward Cheng, Dieter Gawlick and Elizabeth O'Neil, "The Log-Structured Merge-Tree (LSM-Tree)"** (Acta Informatica, 1996). The origin of `rkv::sorted`'s design.
- **Thanumalayan Sankaranarayana Pillai et al., "All File Systems Are Not Created Equal: On the Complexity of Crafting Crash-Consistent Applications"** (OSDI 2014). Finds crash-consistency bugs in real databases and version control systems, caused by exactly the assumptions chapter 18 warns about.
- **Anthony Rebello et al., "Can Applications Recover from fsync Failures?"** (USENIX ATC 2020). Why `rkv`'s group commit treats a failed `fsync` as fatal (chapter 22's known issue 5).
- **Dan Luu, "Files are hard"** (2015, danluu.com). A short, sharp summary of the file-system research above, for working programmers.
- **Jim Gray and Andreas Reuter, *Transaction Processing: Concepts and Techniques*** (Morgan Kaufmann, 1992). Where write-ahead logging and group commit come from. Dense, but the source.

## Testing, performance and operations (Part VII)

- ★ **Brendan Gregg, *Systems Performance*** (2nd ed., Addison-Wesley, 2020). Methodologies (USE, workload characterization), CPU, memory, file-system and network analysis, and the tools that go with them. The full version of chapter 21's "know what you're waiting for".
- **Jingyu Zhou et al., "FoundationDB: A Distributed Unbundled Transactional Key Value Store"** (SIGMOD 2021). Its section on simulation describes the deterministic simulation testing that chapter 20 builds in miniature.
- **The libFuzzer and cargo-fuzz documentation** (llvm.org/docs/LibFuzzer.html; rust-fuzz.github.io/book). Coverage guidance, dictionaries, corpus management, and running fuzzers in CI.
- **Brendan Gregg, "The Flame Graph"** (Communications of the ACM, 2016). How to read the profiler output chapter 21 only touched on.
- **Betsy Beyer et al. (eds.), *Site Reliability Engineering*** (O'Reilly, 2016; free online). Chapters 6 ("Monitoring Distributed Systems") and 22 ("Addressing Cascading Failures") are the operational context for chapter 22.

## Distributed systems (appendix B and the sequel)

- ★ **Diego Ongaro and John Ousterhout, "In Search of an Understandable Consensus Algorithm"** (USENIX ATC 2014). The Raft paper. Figure 2 is the whole protocol on one page, and figure 3 lists the safety properties that appendix B's scenarios break one at a time.
- **Leslie Lamport, "Time, Clocks, and the Ordering of Events in a Distributed System"** (Communications of the ACM, 1978). Why "before" is a hard word once there's more than one machine.
- **Kyle Kingsbury, Jepsen analyses** (jepsen.io). Real databases tested against partitions, with the results. Reading a few is the fastest way to believe appendix B.
