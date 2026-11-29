//! End-to-end tests against the real `rkv` binary.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rkv::client::Client;
use rkv::protocol::{self, Request, Response};

struct Server {
    child: Child,
    addr: String,
}

impl Server {
    fn start(dir: &std::path::Path, extra: &[&str]) -> Server {
        let mut child = Command::new(env!("CARGO_BIN_EXE_rkv"))
            .args(["serve", "--addr", "127.0.0.1:0", "--dir"])
            .arg(dir)
            .args(extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn rkv");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
        let addr = line.trim().strip_prefix("listening on ").expect(&line).to_string();
        Server { child, addr }
    }

    fn client(&self) -> Client {
        Client::connect(&self.addr).unwrap()
    }

    fn kill9(mut self) {
        self.child.kill().unwrap(); // SIGKILL
        self.child.wait().unwrap();
    }

    fn sigterm(mut self) -> (std::process::ExitStatus, String) {
        let pid = self.child.id().to_string();
        Command::new("kill").args(["-TERM", &pid]).status().unwrap();
        let status = wait_timeout(&mut self.child, Duration::from_secs(10));
        let mut err = String::new();
        self.child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        (status, err)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn wait_timeout(child: &mut Child, limit: Duration) -> std::process::ExitStatus {
    let deadline = Instant::now() + limit;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        assert!(Instant::now() < deadline, "server did not exit");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn basic_ops(server: &Server) {
    let mut c = server.client();
    c.set(b"apple", b"red").unwrap();
    c.set(b"banana", b"yellow").unwrap();
    c.set(b"cherry", b"dark red").unwrap();
    assert_eq!(c.get(b"apple").unwrap(), Some(b"red".to_vec()));
    assert_eq!(c.get(b"durian").unwrap(), None);
    assert!(c.del(b"banana").unwrap());
    assert!(!c.del(b"banana").unwrap());
    let all = c.scan(b"", b"", 100).unwrap();
    assert_eq!(all, vec![(b"apple".to_vec(), b"red".to_vec()), (b"cherry".to_vec(), b"dark red".to_vec())]);
    assert_eq!(c.scan(b"b", b"c", 100).unwrap(), vec![]);
}

#[test]
fn async_server_basic_ops() {
    let dir = tempfile::tempdir().unwrap();
    basic_ops(&Server::start(dir.path(), &[]));
}

#[test]
fn blocking_server_basic_ops() {
    let dir = tempfile::tempdir().unwrap();
    basic_ops(&Server::start(dir.path(), &["--blocking"]));
}

#[test]
fn many_concurrent_clients() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &["--no-sync"]);
    std::thread::scope(|s| {
        for t in 0..16u32 {
            let addr = &server.addr;
            s.spawn(move || {
                let mut c = Client::connect(addr).unwrap();
                for i in 0..200u32 {
                    let key = format!("t{t}-k{i}");
                    c.set(key.as_bytes(), &i.to_be_bytes()).unwrap();
                    assert_eq!(c.get(key.as_bytes()).unwrap(), Some(i.to_be_bytes().to_vec()));
                }
            });
        }
    });
    assert_eq!(server.client().scan(b"", b"", u32::MAX).unwrap().len(), 16 * 200);
}

#[test]
fn pipelined_requests_in_one_write() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    let mut wire = Vec::new();
    for i in 0..10u8 {
        let mut body = Vec::new();
        Request::Set { key: vec![i], value: vec![i; 3] }.encode(&mut body);
        protocol::frame_into(&body, &mut wire);
    }
    stream.write_all(&wire).unwrap();
    for _ in 0..10 {
        let body = protocol::read_frame(&mut stream).unwrap().unwrap();
        assert_eq!(Response::decode(&body).unwrap(), Response::Ok);
    }
}

#[test]
fn malformed_request_gets_error_and_connection_survives() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    protocol::write_frame(&mut stream, &[99, 1, 2, 3]).unwrap();
    let body = protocol::read_frame(&mut stream).unwrap().unwrap();
    assert!(matches!(Response::decode(&body).unwrap(), Response::Error(_)));
    // Same connection still works.
    let mut ok = Vec::new();
    Request::Get { key: b"x".to_vec() }.encode(&mut ok);
    protocol::write_frame(&mut stream, &ok).unwrap();
    let body = protocol::read_frame(&mut stream).unwrap().unwrap();
    assert_eq!(Response::decode(&body).unwrap(), Response::NotFound);
}

#[test]
fn oversized_frame_closes_connection() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    let mut stream = TcpStream::connect(&server.addr).unwrap();
    stream.write_all(&u32::MAX.to_be_bytes()).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = [0u8; 1];
    assert_eq!(stream.read(&mut buf).unwrap_or(0), 0, "server should hang up");
    // And the server is still serving others.
    assert_eq!(server.client().get(b"k").unwrap(), None);
}

/// Every write the server acknowledged must survive `kill -9`.
#[test]
fn acknowledged_writes_survive_kill9() {
    kill9_rounds(&[], 5);
}

#[test]
fn sorted_engine_basic_ops_and_kill9() {
    let dir = tempfile::tempdir().unwrap();
    basic_ops(&Server::start(dir.path(), &["--engine", "sorted"]));
    kill9_rounds(&["--engine", "sorted"], 2);
}

fn kill9_rounds(extra: &[&str], rounds: u32) {
    let dir = tempfile::tempdir().unwrap();
    for round in 0..rounds {
        let server = Server::start(dir.path(), extra);
        let addr = server.addr.clone();
        // A writer hammers the server while we kill it at an arbitrary moment.
        let writer = std::thread::spawn(move || {
            let mut acked = Vec::new();
            let Ok(mut c) = Client::connect(&addr) else { return acked };
            for i in 0u32.. {
                let key = format!("r{round}-{i:06}");
                if c.set(key.as_bytes(), &[round as u8; 100]).is_err() {
                    break;
                }
                acked.push(key);
            }
            acked
        });
        std::thread::sleep(Duration::from_millis(150 + 37 * round as u64));
        server.kill9();
        let acked = writer.join().unwrap();
        assert!(!acked.is_empty(), "round {round}: no writes landed");

        let server = Server::start(dir.path(), extra);
        let mut c = server.client();
        for key in &acked {
            assert_eq!(c.get(key.as_bytes()).unwrap(), Some(vec![round as u8; 100]), "lost {key}");
        }
    }
}

#[test]
fn sigterm_shuts_down_cleanly() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]);
    let mut idle = server.client(); // an open, idle connection must not block shutdown
    idle.set(b"k", b"v").unwrap();
    let (status, stderr) = server.sigterm();
    assert!(status.success(), "{status:?}\n{stderr}");
    assert!(stderr.contains("shut down cleanly"), "{stderr}");
}

#[test]
fn opening_with_the_wrong_engine_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &[]); // creates a Bitcask database
    server.client().set(b"k", b"v").unwrap();
    drop(server);
    let out = Command::new(env!("CARGO_BIN_EXE_rkv"))
        .args(["serve", "--addr", "127.0.0.1:0", "--engine", "sorted", "--dir"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("holds a Bitcask database"), "{stderr}");
}

#[test]
fn metrics_endpoint_reports_requests_and_group_commit() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let metrics_addr = format!("127.0.0.1:{port}");
    let dir = tempfile::tempdir().unwrap();
    let server = Server::start(dir.path(), &["--metrics-addr", &metrics_addr]);
    let mut c = server.client();
    for i in 0..10u32 {
        c.set(&i.to_be_bytes(), b"v").unwrap();
    }
    c.get(b"missing").unwrap();
    let mut http = TcpStream::connect(&metrics_addr).unwrap();
    http.write_all(b"GET /metrics HTTP/1.0\r\n\r\n").unwrap();
    let mut page = String::new();
    http.read_to_string(&mut page).unwrap();
    assert!(page.starts_with("HTTP/1.0 200 OK"), "{page}");
    assert!(page.contains("rkv_requests_total{op=\"set\"} 10\n"), "{page}");
    assert!(page.contains("rkv_requests_total{op=\"get\"} 1\n"), "{page}");
    assert!(page.contains("rkv_group_commit_writes_total 10\n"), "{page}");
    assert!(page.contains("rkv_request_duration_seconds_count 11\n"), "{page}");
}
