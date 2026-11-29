//! Book ch. 20: deterministic simulation testing.
//!
//! A tiny write-ahead-logged key-value store (`Store`) whose only I/O goes through
//! the `Disk` trait. Production plugs in `FileDisk`; tests plug in `SimDisk`, which
//! keeps "what the process wrote" apart from "what would survive a power cut" and
//! can crash the machine at any operation. Everything random comes from one seed.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::FileExt;

// ANCHOR: rng
/// SplitMix64: a small, fast, seeded generator. Same seed, same sequence, every run.
#[derive(Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in `0..n` (n > 0; the tiny modulo bias doesn't matter here).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
    /// True with probability `p`.
    pub fn chance(&mut self, p: f64) -> bool {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64 <= p
    }
}
// ANCHOR_END: rng

// ANCHOR: disk
/// Every byte of I/O the store does goes through this trait: one append-only file.
pub trait Disk {
    fn read_all(&mut self) -> io::Result<Vec<u8>>;
    fn append(&mut self, bytes: &[u8]) -> io::Result<()>;
    fn truncate(&mut self, len: u64) -> io::Result<()>;
    fn sync(&mut self) -> io::Result<()>;
}

/// The production implementation: a real file.
pub struct FileDisk(pub File);

impl Disk for FileDisk {
    fn read_all(&mut self) -> io::Result<Vec<u8>> {
        let mut buf = vec![0; self.0.metadata()?.len() as usize];
        self.0.read_exact_at(&mut buf, 0)?;
        Ok(buf)
    }
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.0.write_all(bytes) // the file is opened with O_APPEND
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.0.set_len(len)
    }
    fn sync(&mut self) -> io::Result<()> {
        self.0.sync_data()
    }
}
// ANCHOR_END: disk

// ANCHOR: simdisk
/// A disk with a page cache and a power switch.
pub struct SimDisk {
    cache: Vec<u8>,   // what the process sees: every write so far
    durable: Vec<u8>, // what is on the platter: only what was synced
    rng: Rng,
    fault_rate: f64, // chance that any one operation is interrupted by a power cut
    down: bool,      // the power is off until `power_cycle`
    pub crashes: u64,
}

impl SimDisk {
    pub fn new(rng: Rng, fault_rate: f64) -> Self {
        SimDisk { cache: Vec::new(), durable: Vec::new(), rng, fault_rate, down: false, crashes: 0 }
    }

    /// Fail this operation with a power cut, sometimes.
    fn fault(&mut self) -> io::Result<()> {
        if self.down {
            return Err(io::Error::other("power is off"));
        }
        if self.rng.chance(self.fault_rate) {
            self.down = true;
            self.crashes += 1;
            return Err(io::Error::other("simulated power cut"));
        }
        Ok(())
    }

    /// Turn the power back on. Unsynced writes are partly lost: the platter keeps a
    /// random prefix of them, and the last sector it was writing may be garbage.
    pub fn power_cycle(&mut self) {
        if self.cache.starts_with(&self.durable) {
            let unsynced = self.cache.len() - self.durable.len();
            let keep = self.rng.below(unsynced as u64 + 1) as usize;
            let from = self.durable.len();
            self.durable.extend_from_slice(&self.cache[from..from + keep]);
            if keep > 0 && self.rng.chance(0.5) {
                let torn = 1 + self.rng.below(keep.min(16) as u64) as usize;
                let len = self.durable.len();
                for b in &mut self.durable[len - torn..] {
                    *b = self.rng.next_u64() as u8;
                }
            }
        } // else: an unsynced truncate; the platter still has the old, longer file.
        self.cache = self.durable.clone();
        self.down = false;
    }
}

impl Disk for SimDisk {
    fn read_all(&mut self) -> io::Result<Vec<u8>> {
        self.fault()?;
        Ok(self.cache.clone())
    }
    fn append(&mut self, bytes: &[u8]) -> io::Result<()> {
        let was_up = !self.down;
        if let Err(e) = self.fault() {
            if was_up {
                // The power failed partway through the write: some prefix reached the cache.
                let n = self.rng.below(bytes.len() as u64 + 1) as usize;
                self.cache.extend_from_slice(&bytes[..n]);
            }
            return Err(e);
        }
        self.cache.extend_from_slice(bytes);
        Ok(())
    }
    fn truncate(&mut self, len: u64) -> io::Result<()> {
        self.fault()?;
        self.cache.truncate(len as usize);
        Ok(())
    }
    fn sync(&mut self) -> io::Result<()> {
        self.fault()?;
        self.durable = self.cache.clone();
        Ok(())
    }
}
// ANCHOR_END: simdisk

// ANCHOR: store
/// A write-ahead-logged map. Record: crc:u32 len:u32 payload, where
/// payload = op:u8 (1 = set, 2 = delete) key_len:u32 key value.
pub struct Store<D: Disk> {
    disk: D,
    map: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl<D: Disk> Store<D> {
    pub fn new(disk: D) -> Self {
        Store { disk, map: BTreeMap::new() }
    }

    /// Rebuild the map from the log; cut off a torn tail.
    pub fn recover(&mut self) -> io::Result<()> {
        let log = self.disk.read_all()?;
        let (mut map, mut good) = (BTreeMap::new(), 0);
        while let Some((op, key, value, len)) = parse(&log[good..]) {
            match op {
                1 => map.insert(key.to_vec(), value.to_vec()),
                _ => map.remove(key),
            };
            good += len;
        }
        if good < log.len() {
            self.disk.truncate(good as u64)?; // without this, new records land after garbage
            self.disk.sync()?;
        }
        self.map = map;
        Ok(())
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        self.log(1, key, value)?;
        self.map.insert(key.to_vec(), value.to_vec());
        Ok(())
    }

    pub fn delete(&mut self, key: &[u8]) -> io::Result<()> {
        self.log(2, key, &[])?;
        self.map.remove(key);
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.map.get(key).map(Vec::as_slice)
    }

    pub fn disk_mut(&mut self) -> &mut D {
        &mut self.disk
    }

    /// Append one record and make it durable. Only then may the caller be told "ok".
    fn log(&mut self, op: u8, key: &[u8], value: &[u8]) -> io::Result<()> {
        let mut payload = vec![op];
        payload.extend_from_slice(&(key.len() as u32).to_be_bytes());
        payload.extend_from_slice(key);
        payload.extend_from_slice(value);
        let mut rec = crc32(&payload).to_be_bytes().to_vec();
        rec.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        rec.extend_from_slice(&payload);
        self.disk.append(&rec)?;
        self.disk.sync()
    }
}

/// One record from the front of `buf`: (op, key, value, record length), or None if
/// `buf` doesn't start with a complete record whose checksum matches.
fn parse(buf: &[u8]) -> Option<(u8, &[u8], &[u8], usize)> {
    let crc = u32::from_be_bytes(buf.get(0..4)?.try_into().unwrap());
    let len = u32::from_be_bytes(buf.get(4..8)?.try_into().unwrap()) as usize;
    let payload = buf.get(8..8usize.checked_add(len)?)?;
    if crc32(payload) != crc || payload.len() < 5 {
        return None;
    }
    let key_len = u32::from_be_bytes(payload[1..5].try_into().unwrap()) as usize;
    let key = payload.get(5..5usize.checked_add(key_len)?)?;
    Some((payload[0], key, &payload[5 + key_len..], 8 + len))
}
// ANCHOR_END: store

/// Bitwise CRC-32 (IEEE). Slow, dependency-free, and plenty for a simulator.
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

// ANCHOR: simulate
#[derive(Debug, Default, Clone, Copy)]
pub struct Outcome {
    pub ops: u64,
    pub crashes: u64,
}

/// Run one simulated history. Every choice (keys, values, which operation the power
/// fails during, how much of the cache survives) comes from `seed`.
pub fn simulate(seed: u64, steps: usize, trace: bool) -> Result<Outcome, String> {
    let mut rng = Rng::new(seed);
    let mut store = Store::new(SimDisk::new(Rng::new(seed ^ 0xD15C), 0.02));
    let mut model = BTreeMap::<Vec<u8>, Vec<u8>>::new(); // what we promised
    restart(&mut store, trace);
    for step in 0..steps {
        let key = vec![b'a' + rng.below(8) as u8];
        let value = rng.chance(0.8).then(|| format!("v{step}").into_bytes());
        let result = match &value {
            Some(v) => store.set(&key, v),
            None => store.delete(&key),
        };
        if trace {
            let k = String::from_utf8_lossy(&key);
            let v = value.as_deref().map_or("<delete>".into(), String::from_utf8_lossy);
            println!("{step:>4} {k} = {v:<10} {}", if result.is_ok() { "ok" } else { "CRASH" });
        }
        if result.is_ok() {
            match value {
                Some(v) => model.insert(key, v),
                None => model.remove(&key),
            };
            continue;
        }
        // The machine lost power mid-operation. That write may or may not have landed;
        // everything acknowledged before it must still be there.
        restart(&mut store, trace);
        if store.get(&key) == value.as_deref() {
            match value {
                Some(v) => model.insert(key, v),
                None => model.remove(&key),
            };
        }
        for k in b'a'..b'a' + 8 {
            let (got, want) = (store.get(&[k]), model.get(&[k][..]).map(Vec::as_slice));
            if got != want {
                return Err(format!(
                    "seed {seed} step {step}: key {} is {:?}, but {:?} was acknowledged",
                    k as char,
                    got.map(String::from_utf8_lossy),
                    want.map(String::from_utf8_lossy),
                ));
            }
        }
    }
    Ok(Outcome { ops: steps as u64, crashes: store.disk_mut().crashes })
}

/// Power-cycle and recover, as many times as it takes: recovery can crash too.
fn restart(store: &mut Store<SimDisk>, trace: bool) {
    loop {
        store.disk_mut().power_cycle();
        match store.recover() {
            Ok(()) if trace => return println!("     (power cycled, recovered)"),
            Ok(()) => return,
            Err(_) if trace => println!("     (crashed during recovery)"),
            Err(_) => {}
        }
    }
}
// ANCHOR_END: simulate

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn same_seed_same_history() {
        let a = simulate(7, 500, false).unwrap();
        let b = simulate(7, 500, false).unwrap();
        assert_eq!((a.ops, a.crashes), (b.ops, b.crashes));
    }

    #[test]
    fn file_disk_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let open = || {
            let f = std::fs::OpenOptions::new().read(true).append(true).create(true).open(dir.path().join("log")).unwrap();
            FileDisk(f)
        };
        let mut s = Store::new(open());
        s.recover().unwrap();
        s.set(b"k", b"v").unwrap();
        s.delete(b"gone").unwrap();
        drop(s);
        let mut s = Store::new(open());
        s.recover().unwrap();
        assert_eq!(s.get(b"k"), Some(&b"v"[..]));
    }
}
