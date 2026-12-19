//! A TINY HTTP/1.1 SERVER on loopback — what a scripted provider, a stub or a fake MCP
//! server needs: the request parsed whole (method, path, lower-cased headers, body), the
//! answer written by the handler, the connection closed after it (`Connection: close`).
//!
//! A handler is an async fn of `(Request, Conn)`; a [`Conn`] answers once, as a whole
//! body ([`Conn::json`], [`Conn::bytes`]), as a close-delimited stream
//! ([`Conn::stream_head`] then [`Conn::write`]) or chunked ([`Conn::chunked_head`],
//! [`Conn::chunk`], [`Conn::finish`]). Every read and write is bounded.

use crate::Result;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

/// How long a request's head and body may take to arrive.
const READ_BOUND: Duration = Duration::from_secs(30);
/// How long one write may block.
const WRITE_BOUND: Duration = Duration::from_secs(60);

/// One parsed request.
#[derive(Debug, Clone)]
pub struct Request {
    /// `GET`, `POST`, …
    pub method: String,
    /// The path, its query cut off.
    pub path: String,
    /// The headers, names lower-cased, in arrival order.
    pub headers: Vec<(String, String)>,
    /// The body.
    pub body: Vec<u8>,
}

impl Request {
    /// The first header named `name` (any case).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let n = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == n)
            .map(|(_, v)| v.as_str())
    }

    /// The headers as a JSON map (names lower-cased).
    #[must_use]
    pub fn headers_json(&self) -> Value {
        Value::Object(
            self.headers
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect(),
        )
    }

    /// The body as JSON, when it is.
    #[must_use]
    pub fn json(&self) -> Option<Value> {
        if self.body.is_empty() {
            None
        } else {
            serde_json::from_slice(&self.body).ok()
        }
    }
}

/// The connection a handler answers on.
pub struct Conn {
    stream: TcpStream,
}

impl Conn {
    async fn put(&mut self, bytes: &[u8]) -> Result<()> {
        tokio::time::timeout(WRITE_BOUND, async {
            self.stream.write_all(bytes).await?;
            self.stream.flush().await
        })
        .await
        .map_err(|_| "a write to the client blocked past its bound")??;
        Ok(())
    }

    fn head(status: u16, headers: &[(String, String)]) -> String {
        let mut h = format!(
            "HTTP/1.1 {status} {}\r\nConnection: close\r\n",
            reason(status)
        );
        for (k, v) in headers {
            h.push_str(&format!("{k}: {v}\r\n"));
        }
        h
    }

    /// A whole answer: `status`, `content-type`, the body, `extra` headers.
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn bytes(
        &mut self,
        status: u16,
        ctype: Option<&str>,
        body: &[u8],
        extra: &[(String, String)],
    ) -> Result<()> {
        let mut hs: Vec<(String, String)> = Vec::new();
        if let Some(c) = ctype {
            hs.push(("Content-Type".into(), c.into()));
        }
        hs.push(("Content-Length".into(), body.len().to_string()));
        hs.extend(extra.iter().cloned());
        let mut out = Self::head(status, &hs);
        out.push_str("\r\n");
        let mut all = out.into_bytes();
        all.extend_from_slice(body);
        self.put(&all).await
    }

    /// A whole JSON answer.
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn json(&mut self, status: u16, v: &Value, extra: &[(String, String)]) -> Result<()> {
        self.bytes(
            status,
            Some("application/json"),
            v.to_string().as_bytes(),
            extra,
        )
        .await
    }

    /// The head of a close-delimited 200 stream: the body ends when the connection does.
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn stream_head(&mut self, ctype: &str, extra: &[(String, String)]) -> Result<()> {
        let mut hs = vec![
            ("Content-Type".to_string(), ctype.to_string()),
            ("Cache-Control".into(), "no-cache".into()),
        ];
        hs.extend(extra.iter().cloned());
        let mut out = Self::head(200, &hs);
        out.push_str("\r\n");
        self.put(out.as_bytes()).await
    }

    /// Body bytes of a close-delimited stream.
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.put(bytes).await
    }

    /// The head of a chunked answer, headers as given (no length).
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn chunked_head(&mut self, status: u16, headers: &[(String, String)]) -> Result<()> {
        let mut hs: Vec<(String, String)> = headers.to_vec();
        hs.push(("Transfer-Encoding".into(), "chunked".into()));
        let mut out = Self::head(status, &hs);
        out.push_str("\r\n");
        self.put(out.as_bytes()).await
    }

    /// One chunk (an empty one is skipped: it would end the body).
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn chunk(&mut self, bytes: &[u8]) -> Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let mut b = format!("{:x}\r\n", bytes.len()).into_bytes();
        b.extend_from_slice(bytes);
        b.extend_from_slice(b"\r\n");
        self.put(&b).await
    }

    /// End a chunked answer.
    ///
    /// # Errors
    /// A write the client did not take.
    pub async fn finish(&mut self) -> Result<()> {
        self.put(b"0\r\n\r\n").await
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Status",
    }
}

/// A handler's answer, boxed.
pub type Handled = Pin<Box<dyn Future<Output = ()> + Send>>;

/// A running server; dropping it (or [`Server::stop`]) stops accepting.
pub struct Server {
    /// The port it listens on.
    pub port: u16,
    task: tokio::task::JoinHandle<()>,
}

impl Server {
    /// Listen on `port` (a free one when `None`) and serve every connection with `handler`.
    ///
    /// # Errors
    /// A port that cannot be bound.
    pub async fn start<H>(port: Option<u16>, handler: H) -> Result<Self>
    where
        H: Fn(Request, Conn) -> Handled + Send + Sync + 'static,
    {
        let l = TcpListener::bind(("127.0.0.1", port.unwrap_or(0))).await?;
        let port = l.local_addr()?.port();
        let handler = Arc::new(handler);
        let task = tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let h = handler.clone();
                tokio::spawn(async move {
                    if let Ok(req) = read_request(&s).await {
                        h(req, Conn { stream: s }).await;
                    }
                });
            }
        });
        Ok(Self { port, task })
    }

    /// Stop accepting; connections in flight finish on their own.
    pub fn stop(&self) {
        self.task.abort();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn read_request(s: &TcpStream) -> Result<Request> {
    // `peek`-free: read the stream through a borrowed handle by splitting ownership
    // into a reader on the same socket (tokio's `try_read` keeps `&TcpStream`).
    let go = async {
        let mut raw: Vec<u8> = Vec::new();
        let mut buf = [0u8; 8192];
        let (head_len, method, path, headers) = loop {
            s.readable().await?;
            match s.try_read(&mut buf) {
                Ok(0) => {
                    return Err::<Request, crate::Error>("the client closed before its head".into())
                }
                Ok(n) => raw.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(e) => return Err(e.into()),
            }
            let mut hs = [httparse::EMPTY_HEADER; 96];
            let mut r = httparse::Request::new(&mut hs);
            if let httparse::Status::Complete(n) = r.parse(&raw)? {
                let headers: Vec<(String, String)> = r
                    .headers
                    .iter()
                    .map(|h| {
                        (
                            h.name.to_ascii_lowercase(),
                            String::from_utf8_lossy(h.value).to_string(),
                        )
                    })
                    .collect();
                let path = r
                    .path
                    .unwrap_or("/")
                    .split('?')
                    .next()
                    .unwrap_or("/")
                    .to_string();
                break (n, r.method.unwrap_or("GET").to_string(), path, headers);
            }
        };
        let want: usize = headers
            .iter()
            .find(|(k, _)| k == "content-length")
            .and_then(|(_, v)| v.trim().parse().ok())
            .unwrap_or(0);
        let mut body: Vec<u8> = raw[head_len..].to_vec();
        while body.len() < want {
            s.readable().await?;
            match s.try_read(&mut buf) {
                Ok(0) => break,
                Ok(n) => body.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e.into()),
            }
        }
        body.truncate(want);
        Ok(Request {
            method,
            path,
            headers,
            body,
        })
    };
    tokio::time::timeout(READ_BOUND, go)
        .await
        .map_err(|_| "a request did not arrive in time")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    async fn get(port: u16, path: &str, body: &[u8]) -> crate::http::Response {
        crate::http::request(
            port,
            if body.is_empty() { "GET" } else { "POST" },
            path,
            &[],
            body,
            Duration::from_secs(5),
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn a_request_is_parsed_and_answered() {
        let s = Server::start(None, |req, mut c| {
            Box::pin(async move {
                let echo = json!({"m": req.method, "p": req.path, "len": req.body.len(), "h": req.header("HOST").is_some()});
                let _ = c.json(200, &echo, &[("x-seen".into(), "1".into())]).await;
            })
        })
        .await
        .unwrap();
        let r = get(s.port, "/a/b?q=1", b"hello").await;
        assert_eq!(r.status, 200);
        assert_eq!(
            serde_json::from_slice::<Value>(&r.body).unwrap(),
            json!({"m": "POST", "p": "/a/b", "len": 5, "h": true})
        );
    }

    #[tokio::test]
    async fn streams_and_chunks_reach_the_client_whole() {
        let s = Server::start(None, |req, mut c| {
            Box::pin(async move {
                if req.path == "/s" {
                    let _ = c.stream_head("text/event-stream", &[]).await;
                    let _ = c.write(b"data: 1\n\n").await;
                    let _ = c.write(b"data: 2\n\n").await;
                } else {
                    let _ = c.chunked_head(200, &[]).await;
                    let _ = c.chunk(b"ab").await;
                    let _ = c.chunk(b"cde").await;
                    let _ = c.finish().await;
                }
            })
        })
        .await
        .unwrap();
        assert_eq!(get(s.port, "/s", b"").await.body, b"data: 1\n\ndata: 2\n\n");
        assert_eq!(get(s.port, "/c", b"").await.body, b"abcde");
    }
}
