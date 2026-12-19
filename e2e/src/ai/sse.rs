//! Raw HTTP to an inference endpoint — for the `backends` group's WIRE probes.
//!
//! No kernel, no provider: what the endpoint itself sends, event by event, so a wire
//! fault is told apart from a provider fault. Both calls return everything measured —
//! status, content type, the parsed body or the ordered SSE events — and never fail on
//! an HTTP error: a refusal is a measurement too.
//!
//! The ONE place the harness reaches a host it did not spawn, and therefore the only
//! client with TLS (rustls, the webpki roots): the operator names the endpoint
//! (`probe.rs` declares the variable; nothing is guessed), and an https one must work.

use serde_json::{json, Map, Value};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};
use tokio_rustls::TlsConnector;

/// One request's read ceiling. A reasoning model thinks before its first byte, and the
/// shared GPU may queue the request behind other sessions.
pub const READ_TIMEOUT: Duration = Duration::from_secs(300);
/// The connect ceiling.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// What was measured.
#[derive(Debug, Clone, Default)]
pub struct Reply {
    /// The HTTP status.
    pub status: u16,
    /// The content type.
    pub ctype: String,
    /// The parsed JSON body (`post_json`, or an error body of a stream).
    pub body: Option<Value>,
    /// SSE events in arrival order, each `{"event": <name|null>, …data}`.
    pub events: Vec<Value>,
    /// True when the server ended the stream (the body finished).
    pub closed: bool,
    /// The raw text, cut to 2000 characters, where there is no stream to read.
    pub text: String,
}

/// `(scheme, host, port, path)` of an http(s) URL.
///
/// # Errors
/// A URL that is not `http(s)://host[:port]/path`.
pub fn split_url(url: &str) -> crate::Result<(String, String, u16, String)> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| format!("{url:?} is not an http(s) URL"))?;
    let scheme = scheme.to_lowercase();
    if scheme != "http" && scheme != "https" {
        return Err(format!("{url:?} is not an http(s) URL").into());
    }
    let (netloc, path) = rest
        .split_once('/')
        .map_or((rest, "/".to_string()), |(n, p)| (n, format!("/{p}")));
    let (host, port) = match netloc.rsplit_once(':') {
        Some((h, p)) if p.chars().all(|c| c.is_ascii_digit()) && !p.is_empty() => (h, p.parse()?),
        _ => (netloc, if scheme == "https" { 443 } else { 80 }),
    };
    if host.is_empty() {
        return Err(format!("{url:?} names no host").into());
    }
    Ok((
        scheme,
        host.trim_matches(['[', ']']).to_string(),
        port,
        path,
    ))
}

fn tls() -> TlsConnector {
    static C: OnceLock<TlsConnector> = OnceLock::new();
    C.get_or_init(|| {
        let roots = RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
        let cfg = ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("the ring provider speaks the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        TlsConnector::from(Arc::new(cfg))
    })
    .clone()
}

/// The whole raw answer to one request: connect, send, read to the end of the stream.
/// `Connection: close`, so the end of the body is the server closing; `closed` is false
/// when a read stalled past [`READ_TIMEOUT`] instead.
async fn exchange(
    url: &str,
    headers: &[(String, String)],
    body: &[u8],
) -> crate::Result<(Vec<u8>, bool)> {
    let (scheme, host, port, path) = split_url(url)?;
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((host.as_str(), port)))
        .await
        .map_err(|_| {
            format!(
                "connect {host}:{port}: no answer in {}s",
                CONNECT_TIMEOUT.as_secs()
            )
        })??;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let shown = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.clone()
    };
    let authority = if port == default_port {
        shown
    } else {
        format!("{shown}:{port}")
    };
    let mut head = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nConnection: close\r\nContent-Length: {}\r\n",
        body.len()
    );
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str("\r\n");
    if scheme == "https" {
        let name = ServerName::try_from(host.clone()).map_err(|e| format!("{host}: {e}"))?;
        let s = tls().connect(name, tcp).await?;
        talk(s, head, body).await
    } else {
        talk(tcp, head, body).await
    }
}

async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    head: String,
    body: &[u8],
) -> crate::Result<(Vec<u8>, bool)> {
    s.write_all(head.as_bytes()).await?;
    s.write_all(body).await?;
    s.flush().await?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        match tokio::time::timeout(READ_TIMEOUT, s.read(&mut buf)).await {
            Err(_) => return Ok((raw, false)),
            Ok(Ok(0)) => return Ok((raw, true)),
            Ok(Ok(n)) => raw.extend_from_slice(&buf[..n]),
            // a TLS peer that closes without close_notify still ended its stream
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok((raw, true)),
            Ok(Err(e)) => return Err(e.into()),
        }
    }
}

/// What came back, however far it got: the status, the content type, the body (a chunked
/// body de-chunked as far as it arrived, a stalled stream's partial last chunk kept), and
/// whether the body is COMPLETE (the terminal chunk, or the declared length, was read).
struct Raw {
    status: u16,
    ctype: String,
    body: Vec<u8>,
    complete: bool,
}

fn split_response(raw: &[u8]) -> crate::Result<Raw> {
    let mut hs = [httparse::EMPTY_HEADER; 64];
    let mut r = httparse::Response::new(&mut hs);
    let n = match r.parse(raw)? {
        httparse::Status::Complete(n) => n,
        httparse::Status::Partial => return Err("an incomplete HTTP head".into()),
    };
    let status = r.code.ok_or("no status")?;
    let (mut chunked, mut length, mut ctype) = (false, None, String::new());
    for h in r.headers.iter() {
        let v = String::from_utf8_lossy(h.value).to_string();
        if h.name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = v.to_ascii_lowercase().contains("chunked");
        } else if h.name.eq_ignore_ascii_case("content-length") {
            length = v.trim().parse::<usize>().ok();
        } else if h.name.eq_ignore_ascii_case("content-type") {
            ctype = v;
        }
    }
    let rest = &raw[n..];
    let (body, complete) = if chunked {
        dechunk(rest)
    } else if let Some(len) = length {
        (rest[..len.min(rest.len())].to_vec(), rest.len() >= len)
    } else {
        (rest.to_vec(), true)
    };
    Ok(Raw {
        status,
        ctype,
        body,
        complete,
    })
}

/// De-chunk whatever arrived: every whole chunk, then the part of the next one that came.
/// `complete` only when the terminal chunk was read.
fn dechunk(mut b: &[u8]) -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    loop {
        let Some(eol) = b.windows(2).position(|w| w == b"\r\n") else {
            return (out, false);
        };
        let size_txt = String::from_utf8_lossy(&b[..eol]).to_string();
        let Ok(size) = usize::from_str_radix(size_txt.split(';').next().unwrap_or("").trim(), 16)
        else {
            return (out, false);
        };
        b = &b[eol + 2..];
        if size == 0 {
            return (out, true);
        }
        if b.len() < size {
            out.extend_from_slice(b);
            return (out, false);
        }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).unwrap_or(&[]);
    }
}

fn request_headers(headers: &Map<String, Value>) -> Vec<(String, String)> {
    headers
        .iter()
        .map(|(k, v)| {
            (
                k.clone(),
                v.as_str().map_or_else(|| v.to_string(), str::to_string),
            )
        })
        .collect()
}

/// `POST` `body` as JSON; the answer whole.
///
/// # Errors
/// A transport failure (a refusal is an answer, not an error).
pub async fn post_json(
    url: &str,
    headers: &Map<String, Value>,
    body: &Value,
) -> crate::Result<Reply> {
    let (raw, closed) =
        exchange(url, &request_headers(headers), body.to_string().as_bytes()).await?;
    let r = split_response(&raw)?;
    let text = String::from_utf8_lossy(&r.body).to_string();
    Ok(Reply {
        status: r.status,
        ctype: r.ctype,
        body: serde_json::from_str(&text).ok(),
        events: Vec::new(),
        closed: closed && r.complete,
        text: text.chars().take(2000).collect(),
    })
}

/// The SSE events of a stream's text, in order: `event:` names the next `data:`;
/// `[DONE]` and empty data are skipped; data that is not JSON is `{"_unparsed": …}`.
#[must_use]
pub fn parse_events(text: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut name: Option<String> = None;
    for line in text.lines() {
        if let Some(n) = line.strip_prefix("event:") {
            name = Some(n.trim().to_string());
        } else if let Some(d) = line.strip_prefix("data:") {
            let data = d.trim();
            if data.is_empty() || data == "[DONE]" {
                continue;
            }
            let obj =
                serde_json::from_str::<Value>(data).unwrap_or_else(|_| json!({"_unparsed": data}));
            let mut ev = Map::new();
            ev.insert(
                "event".into(),
                name.take().map_or(Value::Null, Value::String),
            );
            match obj {
                Value::Object(m) => ev.extend(m),
                other => {
                    ev.insert("_data".into(), other);
                }
            }
            out.push(Value::Object(ev));
        }
    }
    out
}

/// `POST` `body` as JSON and read the answer as an SSE stream. A status of 400 or more
/// is a refusal read as JSON instead.
///
/// # Errors
/// A transport failure.
pub async fn post_sse(
    url: &str,
    headers: &Map<String, Value>,
    body: &Value,
) -> crate::Result<Reply> {
    let (raw, closed) =
        exchange(url, &request_headers(headers), body.to_string().as_bytes()).await?;
    let r = split_response(&raw)?;
    let text = String::from_utf8_lossy(&r.body).to_string();
    let ctype = r.ctype.clone();
    if r.status >= 400 {
        return Ok(Reply {
            status: r.status,
            ctype,
            body: serde_json::from_str(&text).ok(),
            events: Vec::new(),
            closed: false,
            text: text.chars().take(2000).collect(),
        });
    }
    Ok(Reply {
        status: r.status,
        ctype,
        body: None,
        events: parse_events(&text),
        closed: closed && r.complete,
        text: String::new(),
    })
}

/// Print one named check with what was measured, and file it.
pub fn check(checks: &mut Vec<(String, bool)>, name: &str, ok: bool, detail: &str) -> bool {
    checks.push((name.to_string(), ok));
    println!(
        "  [{}] {name}{}",
        if ok { "ok" } else { "XX" },
        if detail.is_empty() {
            String::new()
        } else {
            format!("  — {detail}")
        }
    );
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncReadExt;
    use tokio::net::TcpListener;

    #[test]
    fn a_url_splits_into_where_it_goes() {
        assert_eq!(
            split_url("https://api.openai.com/v1/responses").unwrap(),
            (
                "https".into(),
                "api.openai.com".into(),
                443,
                "/v1/responses".into()
            )
        );
        assert_eq!(
            split_url("http://127.0.0.1:8000/v1/messages?x=1").unwrap(),
            (
                "http".into(),
                "127.0.0.1".into(),
                8000,
                "/v1/messages?x=1".into()
            )
        );
        assert_eq!(split_url("http://h").unwrap().3, "/");
        assert_eq!(split_url("http://[::1]:9/a").unwrap().1, "::1");
        for bad in ["h/v1", "ftp://h/x", "http:///x"] {
            assert!(split_url(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn events_keep_their_names_and_skip_the_end_marker() {
        let t = "event: response.created\ndata: {\"type\":\"response.created\",\"sequence_number\":0}\n\ndata: {\"n\":2}\n\ndata: not json\n\ndata: [DONE]\n\ndata: [1]\n";
        let ev = parse_events(t);
        assert_eq!(ev.len(), 4);
        assert_eq!(
            ev[0],
            json!({"event": "response.created", "type": "response.created", "sequence_number": 0})
        );
        assert_eq!(ev[1], json!({"event": null, "n": 2}));
        assert_eq!(ev[2], json!({"event": null, "_unparsed": "not json"}));
        assert_eq!(ev[3], json!({"event": null, "_data": [1]}));
    }

    async fn serve(answer: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let h = tokio::spawn(async move {
            let (mut s, _) = l.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut got = Vec::new();
            while !got.windows(4).any(|w| w == b"\r\n\r\n")
                || !String::from_utf8_lossy(&got).contains("\"ping\"")
            {
                let n = s.read(&mut buf).await.unwrap();
                assert!(n > 0, "the client hung up");
                got.extend_from_slice(&buf[..n]);
            }
            s.write_all(answer.as_bytes()).await.unwrap();
            String::from_utf8_lossy(&got).to_string()
        });
        (port, h)
    }

    #[tokio::test]
    async fn json_and_a_refusal_are_both_measurements() {
        let (port, srv) = serve("HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: 21\r\n\r\n{\"error\":\"no tools\"}\n").await;
        let mut h = Map::new();
        h.insert("authorization".into(), json!("Bearer k"));
        let r = post_json(
            &format!("http://127.0.0.1:{port}/v1/responses"),
            &h,
            &json!({"ping": 1}),
        )
        .await
        .unwrap();
        assert_eq!((r.status, r.ctype.as_str()), (400, "application/json"));
        assert_eq!(r.body.unwrap()["error"], "no tools");
        assert!(r.closed);
        let req = srv.await.unwrap();
        assert!(
            req.starts_with("POST /v1/responses HTTP/1.1\r\n")
                && req.contains("authorization: Bearer k\r\n"),
            "{req}"
        );
    }

    #[tokio::test]
    async fn a_stream_is_read_until_the_server_closes_it() {
        let sse = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        let body = "data: {\"type\":\"a\",\"sequence_number\":0}\n\ndata: {\"type\":\"b\",\"sequence_number\":1}\n\n";
        let answer: &'static str =
            Box::leak(format!("{sse}{:x}\r\n{body}\r\n0\r\n\r\n", body.len()).into_boxed_str());
        let (port, srv) = serve(answer).await;
        let r = post_sse(
            &format!("http://127.0.0.1:{port}/s"),
            &Map::new(),
            &json!({"ping": 1}),
        )
        .await
        .unwrap();
        assert_eq!(r.status, 200);
        assert!(r.ctype.contains("event-stream") && r.closed);
        assert_eq!(
            r.events
                .iter()
                .map(|e| e["type"].as_str().unwrap())
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        srv.await.unwrap();
        // a refusal on a stream is JSON
        let (port, srv) =
            serve("HTTP/1.1 401 Unauthorized\r\ncontent-length: 17\r\n\r\n{\"error\":\"nope\"}\n")
                .await;
        let r = post_sse(
            &format!("http://127.0.0.1:{port}/s"),
            &Map::new(),
            &json!({"ping": 1}),
        )
        .await
        .unwrap();
        assert_eq!(
            (r.status, r.events.len(), r.body.unwrap()["error"].clone()),
            (401, 0, json!("nope"))
        );
        srv.await.unwrap();
    }

    #[test]
    fn a_stalled_chunked_stream_keeps_what_arrived_and_is_not_closed() {
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ntransfer-encoding: chunked\r\n\r\n";
        let whole = format!("{head}8\r\ndata: a\n\r\n");
        let r = split_response(whole.as_bytes()).unwrap();
        assert_eq!((r.body.as_slice(), r.complete), (&b"data: a\n"[..], false));
        // a chunk cut mid-way: its first bytes are kept
        let cut = format!("{head}8\r\ndata: a\n\r\n9\r\ndata: b");
        let r = split_response(cut.as_bytes()).unwrap();
        assert_eq!(
            (r.body.as_slice(), r.complete),
            (&b"data: a\ndata: b"[..], false)
        );
        // the terminal chunk makes it whole
        let done = format!("{head}8\r\ndata: a\n\r\n0\r\n\r\n");
        assert!(split_response(done.as_bytes()).unwrap().complete);
        let short = "HTTP/1.1 200 OK\r\ncontent-length: 10\r\n\r\nabc";
        let r = split_response(short.as_bytes()).unwrap();
        assert_eq!((r.body.len(), r.complete), (3, false));
    }

    #[test]
    fn checks_are_filed_and_printed() {
        let mut c = Vec::new();
        assert!(check(&mut c, "a", true, ""));
        assert!(!check(&mut c, "b", false, "why"));
        assert_eq!(c, [("a".to_string(), true), ("b".to_string(), false)]);
    }
}
