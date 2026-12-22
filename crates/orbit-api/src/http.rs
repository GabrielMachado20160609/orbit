//! O pouco de HTTP/1.1 que a API usa, dos dois lados: um pedido por conexão, corpo com
//! `Content-Length`, limites de tamanho e de tempo.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::Duration;

const MAX_HEAD: u64 = 16 * 1024;
pub const MAX_BODY: usize = 2 * 1024 * 1024;
/// Resposta aceita pelo cliente.
const MAX_REPLY: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        header(&self.headers, name)
    }
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(name))
        .map(|(_, v)| v.as_str())
}

fn bad(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

/// Primeira linha e cabeçalhos, até a linha vazia.
fn read_head(reader: &mut impl BufRead) -> io::Result<(String, Vec<(String, String)>)> {
    let mut head = reader.take(MAX_HEAD);
    let mut next = || -> io::Result<String> {
        let mut line = String::new();
        head.read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(bad("incomplete or oversized head"));
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let first = next()?;
    let mut headers = Vec::new();
    loop {
        let line = next()?;
        if line.is_empty() {
            return Ok((first, headers));
        }
        let (name, value) = line.split_once(':').ok_or_else(|| bad("bad header"))?;
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
}

fn read_body(
    reader: &mut impl BufRead,
    headers: &[(String, String)],
    max: usize,
) -> io::Result<Vec<u8>> {
    if header(headers, "transfer-encoding").is_some() {
        return Err(bad("chunked bodies are not supported"));
    }
    let len = match header(headers, "content-length") {
        Some(raw) => raw.parse::<usize>().map_err(|_| bad("bad length"))?,
        None => 0,
    };
    if len > max {
        return Err(bad("body too large"));
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body)?;
    Ok(body)
}

pub fn read_request(stream: &TcpStream) -> io::Result<Request> {
    stream.set_read_timeout(Some(Duration::from_secs(10)))?;
    let mut reader = BufReader::new(stream);
    let (first, headers) = read_head(&mut reader)?;
    let mut parts = first.split(' ');
    let (Some(method), Some(path), Some(version)) = (parts.next(), parts.next(), parts.next())
    else {
        return Err(bad("bad request line"));
    };
    if !version.starts_with("HTTP/1.") {
        return Err(bad("bad version"));
    }
    let body = read_body(&mut reader, &headers, MAX_BODY)?;
    Ok(Request {
        method: method.to_string(),
        path: path.to_string(),
        headers,
        body,
    })
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        415 => "Unsupported Media Type",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

pub fn write_json(mut stream: &TcpStream, status: u16, body: &[u8]) -> io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        reason(status),
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

pub fn start_event_stream(mut stream: &TcpStream) -> io::Result<()> {
    stream.write_all(
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-store\r\n\
          Connection: close\r\n\r\n",
    )
}

/// Faz um pedido a `127.0.0.1:port` e devolve status e corpo.
pub fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: &[u8],
    timeout: Duration,
) -> io::Result<(u16, Vec<u8>)> {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_secs(2))?;
    stream.set_read_timeout(Some(timeout))?;
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (name, value) in headers {
        let clean: String = value.chars().filter(|c| !c.is_control()).collect();
        head.push_str(&format!("{name}: {clean}\r\n"));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    let mut reader = BufReader::new(&stream);
    let (first, headers) = read_head(&mut reader)?;
    let status = first
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| bad("bad status line"))?;
    let body = read_body(&mut reader, &headers, MAX_REPLY)?;
    Ok((status, body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_needs_a_blank_line_and_stays_small() {
        let ok = b"GET / HTTP/1.1\r\nHost: a:1\r\n\r\n".to_vec();
        let (first, headers) = read_head(&mut &ok[..]).unwrap();
        assert_eq!(first, "GET / HTTP/1.1");
        assert_eq!(header(&headers, "HOST"), Some("a:1"));
        assert!(read_head(&mut &b"GET / HTTP/1.1\r\nHost: a"[..]).is_err());
        let mut long = b"GET / HTTP/1.1\r\nX: ".to_vec();
        long.extend(vec![b'a'; MAX_HEAD as usize]);
        long.extend(b"\r\n\r\n");
        assert!(read_head(&mut &long[..]).is_err());
    }

    #[test]
    fn body_respects_length_and_limit() {
        let headers = vec![("Content-Length".to_string(), "3".to_string())];
        assert_eq!(read_body(&mut &b"abcd"[..], &headers, 10).unwrap(), b"abc");
        assert!(read_body(&mut &b"abcd"[..], &headers, 2).is_err());
        assert!(read_body(&mut &b"ab"[..], &headers, 10).is_err());
    }
}
