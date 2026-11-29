//! Keep an existing rkv server busy: N clients sending SETs for S seconds.
//!   hammer ADDR CLIENTS SECS [get]   (get: read 10,000 existing keys at random)
use rkv::client::Client;
use std::time::{Duration, Instant};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let (addr, clients, secs): (String, usize, u64) = (a[1].clone(), a[2].parse().unwrap(), a[3].parse().unwrap());
    let get = a.get(4).is_some_and(|m| m == "get");
    if get {
        let mut cl = Client::connect(&addr).unwrap();
        for i in 0..10_000 {
            cl.set(format!("k{i}").as_bytes(), &[7; 100]).unwrap();
        }
    }
    let end = Instant::now() + Duration::from_secs(secs);
    let hs: Vec<_> = (0..clients)
        .map(|c| {
            let addr = addr.clone();
            std::thread::spawn(move || {
                let mut cl = Client::connect(&addr).unwrap();
                let mut n = 0u64;
                while Instant::now() < end {
                    if get {
                        let i = (n * 7919 + c as u64 * 104_729) % 10_000;
                        assert!(cl.get(format!("k{i}").as_bytes()).unwrap().is_some());
                    } else {
                        cl.set(format!("c{c}-{n}").as_bytes(), &[7; 100]).unwrap();
                    }
                    n += 1;
                }
                n
            })
        })
        .collect();
    let total: u64 = hs.into_iter().map(|h| h.join().unwrap()).sum();
    println!("{:.0} requests/s", total as f64 / secs as f64);
}
