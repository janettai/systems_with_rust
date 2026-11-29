//! Blocking client used by the CLI and tests.

use std::io::{self, BufReader, BufWriter, Write};
use std::net::{TcpStream, ToSocketAddrs};

use crate::protocol::{self, Request, Response};

pub struct Client {
    reader: BufReader<TcpStream>,
    writer: BufWriter<TcpStream>,
}

impl Client {
    pub fn connect(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let stream = TcpStream::connect(addr)?;
        stream.set_nodelay(true)?;
        Ok(Client { reader: BufReader::new(stream.try_clone()?), writer: BufWriter::new(stream) })
    }

    pub fn call(&mut self, req: &Request) -> io::Result<Response> {
        let mut body = Vec::new();
        req.encode(&mut body);
        protocol::write_frame(&mut self.writer, &body)?;
        self.writer.flush()?;
        let body = protocol::read_frame(&mut self.reader)?
            .ok_or_else(|| io::Error::from(io::ErrorKind::UnexpectedEof))?;
        Ok(Response::decode(&body)?)
    }

    pub fn get(&mut self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match self.call(&Request::Get { key: key.to_vec() })? {
            Response::Value(v) => Ok(Some(v)),
            Response::NotFound => Ok(None),
            other => Err(unexpected(other)),
        }
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        match self.call(&Request::Set { key: key.to_vec(), value: value.to_vec() })? {
            Response::Ok => Ok(()),
            other => Err(unexpected(other)),
        }
    }

    pub fn del(&mut self, key: &[u8]) -> io::Result<bool> {
        match self.call(&Request::Del { key: key.to_vec() })? {
            Response::Ok => Ok(true),
            Response::NotFound => Ok(false),
            other => Err(unexpected(other)),
        }
    }

    pub fn scan(&mut self, start: &[u8], end: &[u8], limit: u32) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let req = Request::Scan { start: start.to_vec(), end: end.to_vec(), limit };
        match self.call(&req)? {
            Response::Entries(e) => Ok(e),
            other => Err(unexpected(other)),
        }
    }
}

fn unexpected(resp: Response) -> io::Error {
    match resp {
        Response::Error(msg) => io::Error::other(msg),
        other => io::Error::other(format!("unexpected response: {other:?}")),
    }
}
