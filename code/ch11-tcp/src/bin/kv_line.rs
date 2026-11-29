//! A first key-value server: a line-based text protocol, one thread per client.
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, BufWriter, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

type Store = Arc<Mutex<HashMap<String, String>>>;

// ANCHOR: all
fn handle(stream: TcpStream, store: Store) -> io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?); // dup(): one fd to read, one to write
    let mut writer = BufWriter::new(stream);
    let mut line = String::new();
    while reader.read_line(&mut line)? > 0 {
        let reply = {
            let mut words = line.split_whitespace();
            let mut db = store.lock().unwrap();
            match (words.next(), words.next(), words.next()) {
                (Some("GET"), Some(k), None) => db.get(k).cloned().unwrap_or_else(|| "(nil)".into()),
                (Some("SET"), Some(k), Some(v)) => {
                    db.insert(k.into(), v.into());
                    "OK".into()
                }
                (Some("DEL"), Some(k), None) => if db.remove(k).is_some() { "1" } else { "0" }.into(),
                _ => "ERR expected GET k | SET k v | DEL k".into(),
            }
        }; // lock released here, before we touch the network
        writeln!(writer, "{reply}")?;
        writer.flush()?; // one write per reply
        line.clear();
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:7001")?;
    let store: Store = Arc::default();
    eprintln!("kv_line listening on {}", listener.local_addr()?);
    for stream in listener.incoming() {
        let (stream, store) = (stream?, Arc::clone(&store));
        stream.set_nodelay(true)?;
        std::thread::spawn(move || handle(stream, store));
    }
    Ok(())
}
// ANCHOR_END: all
