//! Appendix C: 65,536 random 4 KiB reads from a cached file, three ways:
//! a `pread` loop, io_uring one read at a time, and io_uring in batches.

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("io_uring is Linux-only: run this on Linux, or in a container (appendix C).");
}

#[cfg(target_os = "linux")]
fn main() -> std::io::Result<()> {
    linux::run()
}

#[cfg(target_os = "linux")]
mod linux {
    use io_uring::{IoUring, opcode, types};
    use std::fs::File;
    use std::io::{self, Write};
    use std::os::unix::fs::FileExt;
    use std::os::unix::io::AsRawFd;
    use std::time::Instant;

    const BLOCK: usize = 4096;
    const BLOCKS: u64 = 65_536; // a 256 MiB file
    const READS: usize = 65_536;

    /// Each block starts with its own offset, so every read can be checked.
    fn create(path: &str) -> io::Result<File> {
        let mut f = std::io::BufWriter::new(File::create(path)?);
        let mut block = vec![0u8; BLOCK];
        for b in 0..BLOCKS {
            block[..8].copy_from_slice(&(b * BLOCK as u64).to_le_bytes());
            f.write_all(&block)?;
        }
        f.into_inner()?.sync_all()?;
        File::open(path)
    }

    fn check(buf: &[u8], off: u64) {
        assert_eq!(u64::from_le_bytes(buf[..8].try_into().unwrap()), off, "wrong data");
    }

    // ANCHOR: pread
    fn with_pread(file: &File, offsets: &[u64]) -> io::Result<usize> {
        let mut buf = vec![0u8; BLOCK];
        for &off in offsets {
            file.read_exact_at(&mut buf, off)?; // one system call per read
            check(&buf, off);
        }
        Ok(offsets.len())
    }
    // ANCHOR_END: pread

    // ANCHOR: uring
    /// Returns how many times we entered the kernel.
    fn with_uring(file: &File, offsets: &[u64], depth: usize) -> io::Result<usize> {
        let mut ring = IoUring::new(depth as u32)?;
        let fd = types::Fd(file.as_raw_fd());
        let mut bufs = vec![vec![0u8; BLOCK]; depth];
        let mut enters = 0;
        for chunk in offsets.chunks(depth) {
            for (i, &off) in chunk.iter().enumerate() {
                let read = opcode::Read::new(fd, bufs[i].as_mut_ptr(), BLOCK as u32)
                    .offset(off)
                    .build()
                    .user_data(i as u64);
                // SAFETY: the kernel will write into bufs[i] at some later time. The buffer
                // is neither moved, freed, nor touched until its completion is reaped below.
                unsafe { ring.submission().push(&read).expect("submission queue full") };
            }
            ring.submit_and_wait(chunk.len())?; // one system call for the whole batch
            enters += 1;
            for cqe in ring.completion() {
                assert_eq!(cqe.result(), BLOCK as i32, "short read or error");
                let i = cqe.user_data() as usize;
                check(&bufs[i], chunk[i]);
            }
        }
        Ok(enters)
    }
    // ANCHOR_END: uring

    pub fn run() -> io::Result<()> {
        let path = "appc-data.bin";
        let file = create(path)?;
        // Warm the page cache: we're measuring system-call overhead, not the disk.
        with_pread(&file, &(0..BLOCKS).map(|b| b * BLOCK as u64).collect::<Vec<_>>())?;
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let offsets: Vec<u64> = (0..READS)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                (x % BLOCKS) * BLOCK as u64
            })
            .collect();

        let time = |label: &str, f: &dyn Fn() -> io::Result<usize>| -> io::Result<()> {
            let best = (0..3)
                .map(|_| {
                    let t = Instant::now();
                    let enters = f()?;
                    Ok((t.elapsed().as_secs_f64(), enters))
                })
                .collect::<io::Result<Vec<_>>>()?
                .into_iter()
                .min_by(|a, b| a.0.total_cmp(&b.0))
                .unwrap();
            println!("{label:<26} {:>7.0} ns/read  {:>6} kernel entries", best.0 * 1e9 / READS as f64, best.1);
            Ok(())
        };
        time("pread loop", &|| with_pread(&file, &offsets))?;
        time("io_uring, depth 1", &|| with_uring(&file, &offsets, 1))?;
        time("io_uring, depth 32", &|| with_uring(&file, &offsets, 32))?;
        time("io_uring, depth 256", &|| with_uring(&file, &offsets, 256))?;
        std::fs::remove_file(path)
    }
}
