//! A minimal HTTP/1.1 client — one request per connection (`Connection: close`),
//! just what the REST face and a health probe need. Loopback only: the harness
//! talks to the kernel it spawned, never to a guessed host.

use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

/// One answer: its status and its body (de-chunked).
#[derive(Debug, Clone)]
pub struct Response {
    /// The HTTP status.
    pub status: u16,
    /// The body bytes.
    pub body: Vec<u8>,
}

/// One request to `127.0.0.1:<port><path>`, bounded by `timeout`.
///
/// # Errors
/// A refused connection, a timeout, or an answer that is not HTTP.
pub async fn request(
    port: u16,
    method: &str,
    path: &str,
    headers: &[(String, String)],
    body: &[u8],
    timeout: Duration,
) -> crate::Result<Response> {
    let go = async {
        let mut s = TcpStream::connect(("127.0.0.1", port)).await?;
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\nContent-Length: {}\r\n",
            body.len()
        );
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        head.push_str("\r\n");
        s.write_all(head.as_bytes()).await?;
        s.write_all(body).await?;
        s.flush().await?;
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).await?;
        parse(&raw)
    };
    tokio::time::timeout(timeout, go).await.map_err(|_| {
        format!(
            "{method} :{port}{path}: no answer in {}s",
            timeout.as_secs()
        )
    })?
}

/// Parse a whole response (the connection closed after it).
///
/// # Errors
/// A head that is not HTTP, or a broken chunked body.
pub fn parse(raw: &[u8]) -> crate::Result<Response> {
    let mut hs = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut hs);
    let n = match r.parse(raw)? {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial => return Err("an incomplete HTTP head".into()),
    };
    let status = r.code.ok_or("no status")?;
    let mut chunked = false;
    let mut length = None;
    for h in r.headers.iter() {
        if h.name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = String::from_utf8_lossy(h.value)
                .to_ascii_lowercase()
                .contains("chunked");
        } else if h.name.eq_ignore_ascii_case("content-length") {
            length = String::from_utf8_lossy(h.value)
                .trim()
                .parse::<usize>()
                .ok();
        }
    }
    let rest = &raw[n..];
    let body = if chunked {
        dechunk(rest)?
    } else if let Some(len) = length {
        rest[..len.min(rest.len())].to_vec()
    } else {
        rest.to_vec()
    };
    Ok(Response { status, body })
}

fn dechunk(mut b: &[u8]) -> crate::Result<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let eol = b
            .windows(2)
            .position(|w| w == b"\r\n")
            .ok_or("a chunk size without CRLF")?;
        let size_txt = String::from_utf8_lossy(&b[..eol]);
        let size = usize::from_str_radix(size_txt.split(';').next().unwrap_or("").trim(), 16)?;
        b = &b[eol + 2..];
        if size == 0 {
            return Ok(out);
        }
        if b.len() < size {
            return Err("a chunk shorter than its size".into());
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or(&[]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_chunked_bodies() {
        let r = parse(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\n{}").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (200, &b"{}"[..]));
        let r = parse(b"HTTP/1.1 403 Forbidden\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n").unwrap();
        assert_eq!((r.status, r.body.as_slice()), (403, &b"abcde"[..]));
    }

    #[tokio::test]
    async fn a_request_round_trips() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = Vec::new();
            while !buf.ends_with(b"\r\n\r\nhi") {
                let mut chunk = [0u8; 1024];
                let n = s.read(&mut chunk).await.unwrap();
                assert!(n > 0, "the client closed early");
                buf.extend_from_slice(&chunk[..n]);
            }
            let req = String::from_utf8_lossy(&buf).to_string();
            s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 4\r\n\r\npong")
                .await
                .unwrap();
            req
        });
        let r = request(
            port,
            "POST",
            "/rest/x",
            &[("X-A".into(), "1".into())],
            b"hi",
            Duration::from_secs(5),
        )
        .await
        .unwrap();
        assert_eq!(r.body, b"pong");
        let req = srv.await.unwrap();
        assert!(
            req.starts_with("POST /rest/x HTTP/1.1\r\n")
                && req.contains("X-A: 1\r\n")
                && req.ends_with("hi")
        );
    }
}
