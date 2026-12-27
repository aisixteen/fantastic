//! Every expected value below is the `websockets` library's: the negotiation vectors were measured
//! against uvicorn 0.46 / websockets 16.0 with raw
//! upgrade requests, the frame payloads were produced by websockets'
//! `PerMessageDeflate.encode`.

use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn p(rnct: bool, lnct: bool, rbits: u8, lbits: u8) -> Params {
    Params {
        remote_no_context_takeover: rnct,
        local_no_context_takeover: lnct,
        remote_max_window_bits: rbits,
        local_max_window_bits: lbits,
    }
}

/// The `101`'s `Sec-WebSocket-Extensions` value and what it settles, or none.
type Answer<'a> = Option<(&'a str, Params)>;

/// uvicorn's answer (`Sec-WebSocket-Extensions` on the 101) to each offer.
#[test]
fn the_server_answers_each_offer_as_uvicorn_does() {
    let cases: Vec<(&[&str], Answer)> = vec![
        (&[], None),
        (
            &["permessage-deflate"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (
            &["permessage-deflate; client_max_window_bits"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (
            &["permessage-deflate; server_max_window_bits=10"],
            Some((
                "permessage-deflate; server_max_window_bits=10",
                p(false, false, 15, 10),
            )),
        ),
        (
            &["permessage-deflate; client_max_window_bits=9"],
            Some((
                "permessage-deflate; client_max_window_bits=9",
                p(false, false, 9, 15),
            )),
        ),
        (
            &["permessage-deflate; server_no_context_takeover; client_no_context_takeover"],
            Some((
                "permessage-deflate; server_no_context_takeover; client_no_context_takeover",
                p(true, true, 15, 15),
            )),
        ),
        (&["x-webkit-deflate-frame"], None),
        (
            &["foo, permessage-deflate; client_max_window_bits"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (&["permessage-deflate; bogus"], None),
        (
            &["permessage-deflate; server_max_window_bits=16, permessage-deflate"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (&["permessage-deflate; server_max_window_bits"], None),
        (
            &["permessage-deflate; client_max_window_bits=\"12\""],
            Some((
                "permessage-deflate; client_max_window_bits=12",
                p(false, false, 12, 15),
            )),
        ),
        (
            &["permessage-deflate, permessage-deflate; client_no_context_takeover"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (
            &[", permessage-deflate ,"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
        (&["permessage-deflate; server_no_context_takeover=1"], None),
        (&["PERMESSAGE-DEFLATE"], None),
        // two header lines are one list
        (
            &["foo", "permessage-deflate"],
            Some(("permessage-deflate", p(false, false, 15, 15))),
        ),
    ];
    for (offer, want) in cases {
        let got = server_negotiate(offer).unwrap_or_else(|e| panic!("{offer:?}: {e:?}"));
        let want = want.map(|(h, p)| (h.to_string(), p));
        assert_eq!(got, want, "{offer:?}");
    }
}

/// What uvicorn refuses, and its body: an unparsable header is a `400`, a
/// 256-byte server window a `500` (zlib cannot build that compressor).
#[test]
fn the_server_refuses_what_uvicorn_refuses() {
    for (offer, want) in [
        (
            ";;",
            Refused::BadRequest(
                "Failed to open a WebSocket connection: invalid Sec-WebSocket-Extensions header: \
                 expected token at 0 in ;;.\n"
                    .to_string(),
            ),
        ),
        (
            "permessage-deflate;",
            Refused::BadRequest(
                "Failed to open a WebSocket connection: invalid Sec-WebSocket-Extensions header: \
                 expected token at 19 in permessage-deflate;.\n"
                    .to_string(),
            ),
        ),
        (
            "permessage-deflate; a=\"b c\"",
            Refused::BadRequest(
                "Failed to open a WebSocket connection: invalid Sec-WebSocket-Extensions header: \
                 invalid quoted header content at 22 in permessage-deflate; a=\"b c\".\n"
                    .to_string(),
            ),
        ),
        (
            "permessage-deflate; server_max_window_bits=8",
            Refused::ServerError(
                "Failed to open a WebSocket connection.\nSee server log for more information.\n"
                    .to_string(),
            ),
        ),
    ] {
        assert_eq!(server_negotiate(&[offer]), Err(want), "{offer:?}");
    }
    // a 256-byte window the server only builds per message passes the handshake
    assert!(matches!(
        server_negotiate(&[
            "permessage-deflate; server_max_window_bits=8; server_no_context_takeover"
        ]),
        Ok(Some(_))
    ));
}

/// The client offers what `websockets.connect` offers and accepts the answers a
/// uvicorn server gives.
#[test]
fn the_client_offers_and_accepts_as_websockets_does() {
    assert_eq!(CLIENT_OFFER, "permessage-deflate; client_max_window_bits");
    assert_eq!(client_accept(&[]), Ok(None));
    // uvicorn's answer
    assert_eq!(
        client_accept(&["permessage-deflate"]),
        Ok(Some(p(false, false, 15, 15)))
    );
    // `websockets.serve`'s default answer (the parity stub peer)
    assert_eq!(
        client_accept(&[
            "permessage-deflate; server_max_window_bits=12; client_max_window_bits=12"
        ]),
        Ok(Some(p(false, false, 12, 12)))
    );
    assert_eq!(
        client_accept(&["permessage-deflate; server_no_context_takeover"]),
        Ok(Some(p(true, false, 15, 15)))
    );
    assert_eq!(
        client_accept(&["foo; a=1"]),
        Err("Unsupported extension: name = foo, params = [('a', '1')]".to_string())
    );
    assert_eq!(
        client_accept(&["permessage-deflate, permessage-deflate"]),
        Err("Unsupported extension: name = permessage-deflate, params = []".to_string())
    );
    assert_eq!(
        client_accept(&["permessage-deflate; client_max_window_bits"]),
        Err(
            "Unsupported extension: name = permessage-deflate, params = \
             [('client_max_window_bits', None)]"
                .to_string()
        )
    );
}

#[test]
fn the_header_grammar_is_websockets_headers() {
    assert_eq!(
        parse_extension("a; b=1; c, d").unwrap(),
        vec![
            (
                "a".to_string(),
                vec![
                    ("b".to_string(), Some("1".to_string())),
                    ("c".to_string(), None)
                ]
            ),
            ("d".to_string(), vec![])
        ]
    );
    assert_eq!(
        parse_extension("a b").unwrap_err(),
        "invalid Sec-WebSocket-Extensions header: expected comma at 2 in a b"
    );
    assert_eq!(
        build_extension(&parse_extension("x ; y = 2 ,z").unwrap()),
        "x; y=2, z"
    );
}

/// `websockets`' `PerMessageDeflate.encode` output, decoded here: a context kept
/// across messages, one reset per message, a 4096-window, an empty message and
/// a fragmented one.
#[test]
fn websockets_compressed_frames_inflate_here() {
    let call1 =
        br#"{"type": "call", "id": "1", "target": "readings", "payload": {"type": "reflect"}}"#;
    let call2 =
        br#"{"type": "call", "id": "2", "target": "readings", "payload": {"type": "reflect"}}"#;
    let first = "aa562aa92c4855b252504a4eccc951d25150ca4c01f10c41cc92c4a2f4d41210b728353125332fbd18245a905899939f0852550dd75c949a96939a5ca2545b0b00";
    let big = vec![b'x'; 3000];
    for (params, frames) in [
        (
            p(false, false, 15, 15),
            vec![first, "aac661a011b9060200", "00", "ecc13101000000c2a0dac65f0d0f600000c0bd00"],
        ),
        (
            p(false, false, 12, 12),
            vec![first, "aac661a011b9060200", "00", "ecc13101000000c2a0dac65f0d0f600000c0bd00"],
        ),
        (
            p(true, true, 15, 15),
            vec![
                first,
                "aa562aa92c4855b252504a4eccc951d25150ca4c01f18c40cc92c4a2f4d41210b728353125332fbd18245a905899939f0852550dd75c949a96939a5ca2545b0b00",
                "00",
                "ecc13101000000c2a0da8b6f0d0fa00000807703",
            ],
        ),
    ] {
        let mut pmd = PerMessageDeflate::new(params).unwrap();
        let want: [&[u8]; 4] = [call1, call2, b"", &big];
        for (f, w) in frames.iter().zip(want) {
            let got = pmd.decode(0x1, true, true, &hex(f)).unwrap().expect("compressed");
            assert_eq!(got, w, "{params:?}");
        }
        // an uncompressed message (no RSV1) passes as it is
        assert_eq!(pmd.decode(0x1, true, false, b"plain").unwrap(), None);
        // control frames are never touched
        assert_eq!(pmd.decode(0x9, true, false, b"ping").unwrap(), None);
    }
    let mut pmd = PerMessageDeflate::new(p(false, false, 15, 15)).unwrap();
    let a = pmd
        .decode(0x1, false, true, &hex("ca48cdc9c95700000000ffff"))
        .unwrap()
        .unwrap();
    let b = pmd
        .decode(0x0, true, false, &hex("2acf2fca490100"))
        .unwrap()
        .unwrap();
    assert_eq!([a, b].concat(), b"hello world");
    // after the message, a continuation is no longer this message's
    assert_eq!(pmd.decode(0x0, true, false, b"x").unwrap(), None);
}

/// What this side sends inflates back to the message — every data frame
/// compressed and marked RSV1 on its first frame, the sync marker cut.
#[test]
fn every_outgoing_data_frame_is_compressed() {
    for params in [
        p(false, false, 15, 15),
        p(true, true, 12, 9),
        p(false, false, 9, 9),
    ] {
        let mirror = Params {
            remote_no_context_takeover: params.local_no_context_takeover,
            local_no_context_takeover: params.remote_no_context_takeover,
            remote_max_window_bits: params.local_max_window_bits,
            local_max_window_bits: params.remote_max_window_bits,
        };
        let mut tx = PerMessageDeflate::new(params).unwrap();
        let mut rx = PerMessageDeflate::new(mirror).unwrap();
        for msg in [&b"one message"[..], b"", &vec![7u8; 70_000], b"one message"] {
            let (wire, rsv1) = tx.encode(0x2, true, msg).unwrap().expect("a data frame");
            assert!(rsv1);
            assert!(
                !wire.ends_with(&[0, 0, 0xff, 0xff]),
                "the sync marker is cut"
            );
            assert_eq!(rx.decode(0x2, true, true, &wire).unwrap().unwrap(), msg);
        }
        assert_eq!(tx.encode(0x8, true, b"\x03\xe8").unwrap(), None);
    }
    // a 256-byte compressor is zlib's refusal, built at once or per message
    assert!(PerMessageDeflate::new(p(false, false, 15, 8)).is_err());
    let mut later = PerMessageDeflate::new(p(false, true, 15, 8)).unwrap();
    assert_eq!(
        later.encode(0x1, true, b"x").unwrap_err().to_string(),
        "Invalid initialization option"
    );
}

/// A frame head + payload, masked when `mask` is given.
fn frame(b0: u8, mask: Option<[u8; 4]>, payload: &[u8]) -> Vec<u8> {
    let mut out = vec![b0];
    let m = if mask.is_some() { 0x80 } else { 0 };
    assert!(payload.len() < 126);
    out.push(m | payload.len() as u8);
    match mask {
        None => out.extend_from_slice(payload),
        Some(k) => {
            out.extend_from_slice(&k);
            out.extend(payload.iter().enumerate().map(|(i, b)| b ^ k[i & 3]));
        }
    }
    out
}

/// End to end over a socket pair: a client frame leaves deflated (RSV1, the same
/// mask), the server stream hands its reader the original frame; a ping passes
/// untouched.
#[tokio::test]
async fn frames_cross_the_stream_deflated_and_come_out_whole() {
    let (a, b) = tokio::io::duplex(64 * 1024);
    let params = p(false, false, 15, 15);
    let mut client = DeflateStream::negotiated(a, Some(params)).unwrap();
    let mut server = DeflateStream::negotiated(b, Some(params)).unwrap();
    let k = [1, 2, 3, 4];
    let text = frame(0x81, Some(k), b"hello hello hello");
    let ping = frame(0x89, Some(k), b"p");
    client.write_all(&text).await.unwrap();
    client.write_all(&ping).await.unwrap();
    client.flush().await.unwrap();
    let mut got = vec![0u8; text.len() + ping.len()];
    server.read_exact(&mut got).await.unwrap();
    assert_eq!(got, [text, ping].concat());
}

/// The client sniffs the server's 101: what it negotiated applies to the very
/// first frame, even one that arrives in the same read as the head.
#[tokio::test]
async fn the_client_negotiates_from_the_response_head() {
    let (a, mut b) = tokio::io::duplex(64 * 1024);
    let mut client = DeflateStream::client(a);
    client.write_all(b"GET / HTTP/1.1\r\n\r\n").await.unwrap();
    client.flush().await.unwrap();
    let mut req = vec![0u8; 18];
    b.read_exact(&mut req).await.unwrap();
    assert_eq!(
        req, b"GET / HTTP/1.1\r\n\r\n",
        "the request goes out as written"
    );
    let head = b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\
                 Sec-WebSocket-Extensions: permessage-deflate; server_max_window_bits=12; \
                 client_max_window_bits=12\r\n\r\n";
    // the first message, as `websockets.serve` sends it (unmasked)
    let mut pmd = PerMessageDeflate::new(p(false, false, 12, 12)).unwrap();
    let (wire, _) = pmd.encode(0x1, true, b"{\"ok\": 1}").unwrap().unwrap();
    let mut first = vec![0xc1, wire.len() as u8];
    first.extend_from_slice(&wire);
    b.write_all(&[&head[..], &first].concat()).await.unwrap();
    let mut got = vec![0u8; head.len()];
    client.read_exact(&mut got).await.unwrap();
    assert_eq!(got, head);
    assert!(client.deflating());
    let mut got = vec![0u8; 2 + 9];
    client.read_exact(&mut got).await.unwrap();
    assert_eq!(
        got,
        frame(0x81, None, b"{\"ok\": 1}"),
        "RSV1 cleared, payload inflated"
    );
}

/// A quoted parameter value is read with its escapes taken off; one that is never
/// closed, or that holds what a quoted string may not, is refused where it starts.
#[test]
fn a_quoted_parameter_is_unescaped_or_refused_where_it_starts() {
    assert_eq!(
        parse_extension(r#"a; b="1\2""#).unwrap(),
        vec![(
            "a".to_string(),
            vec![("b".to_string(), Some("12".to_string()))]
        )]
    );
    for bad in [
        "a; b=\"12",
        "a; b=\"12\\",
        "a; b=\"\\\u{7f}\"",
        "a; b=\"\u{1}\"",
    ] {
        assert_eq!(
            parse_extension(bad).unwrap_err(),
            format!(
                "invalid Sec-WebSocket-Extensions header: expected quoted string at 5 in {bad}"
            )
        );
    }
}

/// A parameter given twice, or a flag with a value, makes no extension: the server skips
/// that offer and takes the next good one, the client fails the connection naming it.
#[test]
fn a_repeated_parameter_is_no_extension() {
    for params in [
        "server_no_context_takeover; server_no_context_takeover",
        "client_no_context_takeover; client_no_context_takeover",
        "client_no_context_takeover=1",
        "server_max_window_bits=10; server_max_window_bits=10",
        "client_max_window_bits=10; client_max_window_bits=10",
    ] {
        let offer = format!("permessage-deflate; {params}");
        assert_eq!(server_negotiate(&[&offer]), Ok(None), "{offer}");
        assert_eq!(
            server_negotiate(&[&offer, "permessage-deflate; server_max_window_bits=11"]),
            Ok(Some((
                "permessage-deflate; server_max_window_bits=11".to_string(),
                p(false, false, 15, 11)
            ))),
            "{offer}"
        );
        let refused = client_accept(&[&offer]).unwrap_err();
        assert!(
            refused.starts_with("Unsupported extension: name = permessage-deflate, params = [('"),
            "{offer}: {refused}"
        );
    }
}

/// A server that asks the client for a 256-byte window fails the connection with zlib's
/// refusal, unless the client builds its compressor per message.
#[test]
fn the_client_refuses_a_window_its_compressor_cannot_have() {
    assert_eq!(
        client_accept(&["permessage-deflate; client_max_window_bits=8"]),
        Err("Invalid initialization option".to_string())
    );
    assert_eq!(
        client_accept(&[
            "permessage-deflate; client_max_window_bits=8; client_no_context_takeover"
        ]),
        Ok(Some(p(false, true, 15, 8)))
    );
}

/// A small frame cannot unpack into more than one message may hold: exactly
/// [`MAX_SIZE`] passes, one byte more is refused.
#[test]
fn a_message_that_inflates_past_the_cap_is_refused() {
    let params = p(true, true, 15, 15);
    let mut pmd = PerMessageDeflate::new(params).unwrap();
    let mut packed = |len: usize| pmd.encode(0x2, true, &vec![0u8; len]).unwrap().unwrap().0;
    let (fits, over) = (packed(MAX_SIZE), packed(MAX_SIZE + 1));
    assert!(over.len() < MAX_SIZE / 100, "the frame itself is small");
    let mut rx = PerMessageDeflate::new(params).unwrap();
    let got = rx.decode(0x2, true, true, &fits).unwrap().unwrap();
    assert_eq!(got.len(), MAX_SIZE);
    let e = rx.decode(0x2, true, true, &over).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    assert_eq!(e.to_string(), "message too big: over 16777216 bytes");
}

/// Bytes marked compressed that are no deflate stream are an error, not a message.
#[test]
fn a_frame_that_does_not_inflate_is_refused() {
    let mut pmd = PerMessageDeflate::new(p(true, true, 15, 15)).unwrap();
    let e = pmd.decode(0x1, true, true, &[0xff; 8]).unwrap_err();
    assert_eq!(e.kind(), std::io::ErrorKind::InvalidData);
    assert!(e.to_string().starts_with("decompression failed: "), "{e}");
}

/// The head of a frame that says it carries `len` bytes (the 64-bit length form).
fn head_of(len: u64) -> Vec<u8> {
    let mut out = vec![0x82, 127];
    out.extend_from_slice(&len.to_be_bytes());
    out
}

/// A frame that says it is larger than a message may be ends the connection at its head,
/// before any of it is held: from the peer on a read, from this side on a write.
#[tokio::test]
async fn a_frame_too_big_is_refused_at_its_head() {
    let params = p(false, false, 15, 15);
    for len in [MAX_SIZE as u64 + 1, u64::MAX] {
        let want = format!("frame too big: {len} bytes");
        let (a, mut b) = tokio::io::duplex(1024);
        let mut stream = DeflateStream::negotiated(a, Some(params)).unwrap();
        b.write_all(&head_of(len)).await.unwrap();
        // refused at the head: a reader that went on to the payload would wait for it
        let read = tokio::time::timeout(std::time::Duration::from_secs(5), stream.read_u8());
        let e = read.await.expect("refused at its head").unwrap_err();
        assert_eq!(
            (e.kind(), e.to_string()),
            (std::io::ErrorKind::InvalidData, want.clone())
        );
        let e = stream.write_all(&head_of(len)).await.unwrap_err();
        assert_eq!(e.to_string(), want);
    }
}

/// The inner stream of a connection whose write half is over: it takes `takes` bytes,
/// then answers every write with `then` (`None` = a write of 0 bytes).
struct Ended {
    took: Vec<u8>,
    takes: usize,
    then: Option<std::io::ErrorKind>,
}

impl tokio::io::AsyncRead for Ended {
    fn poll_read(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        _buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

impl tokio::io::AsyncWrite for Ended {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        let n = buf.len().min(self.takes - self.took.len());
        if n == 0 {
            return std::task::Poll::Ready(match self.then {
                Some(kind) => Err(kind.into()),
                None => Ok(0),
            });
        }
        self.took.extend_from_slice(&buf[..n]);
        std::task::Poll::Ready(Ok(n))
    }
    fn poll_flush(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
    fn poll_shutdown(
        self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::task::Poll::Ready(Ok(()))
    }
}

/// A socket that takes no more bytes fails the write that met it, with the socket's own
/// error, or `WriteZero` where it only stops taking; the bytes it did take are the
/// deflated frame's first.
#[tokio::test]
async fn a_write_to_an_ended_socket_fails_with_why() {
    let text = frame(0x81, Some([1, 2, 3, 4]), b"hello hello hello");
    for (then, want) in [
        (None, std::io::ErrorKind::WriteZero),
        (
            Some(std::io::ErrorKind::BrokenPipe),
            std::io::ErrorKind::BrokenPipe,
        ),
    ] {
        let inner = Ended {
            took: Vec::new(),
            takes: 3,
            then,
        };
        let mut stream = DeflateStream::negotiated(inner, Some(p(false, false, 15, 15))).unwrap();
        let e = stream.write_all(&text).await.unwrap_err();
        assert_eq!(e.kind(), want);
        let took = &stream.get_ref().took;
        assert_eq!(took.len(), 3);
        assert_eq!(
            took[0], 0xc1,
            "RSV1 set: the deflated frame, not the plain one"
        );
    }
}

/// The client's read of the server's answer: one that names an extension the client did
/// not offer fails the connection, and a refused upgrade settles nothing, whatever its
/// headers say.
#[tokio::test]
async fn the_client_fails_on_a_foreign_extension_and_ignores_a_refused_upgrade() {
    let answer = |status: &str, extensions: &str| {
        format!("HTTP/1.1 {status}\r\nSec-WebSocket-Extensions: {extensions}\r\n\r\n")
    };
    let (a, mut b) = tokio::io::duplex(1024);
    let mut client = DeflateStream::client(a);
    b.write_all(answer("101 Switching Protocols", "foo; a=1").as_bytes())
        .await
        .unwrap();
    let e = client.read_u8().await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "Unsupported extension: name = foo, params = [('a', '1')]"
    );
    assert!(!client.deflating());

    let (a, mut b) = tokio::io::duplex(1024);
    let mut client = DeflateStream::client(a);
    let refused = answer("403 Forbidden", "permessage-deflate");
    b.write_all(refused.as_bytes()).await.unwrap();
    let mut got = vec![0u8; refused.len()];
    client.read_exact(&mut got).await.unwrap();
    assert_eq!(got, refused.as_bytes(), "the answer passes as it came");
    assert!(!client.deflating());
}
