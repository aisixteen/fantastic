//! TLS of an outgoing connection: one configuration for every agent that dials by itself
//! (a bridge leg's `wss://`, mail's IMAP). The public roots only; nothing turns the check
//! of a certificate off.

use std::sync::Arc;

use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{crypto, ClientConfig, RootCertStore};

fn trusting(roots: RootCertStore) -> Arc<ClientConfig> {
    Arc::new(
        ClientConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("ring supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

/// The TLS handshake with `host` over `tcp`.
///
/// # Errors
/// `host` is no name a certificate can have, the certificate is not `host`'s or of no public
/// root, or the connection's own error. Nothing of the caller's was sent then.
pub async fn connect(host: &str, tcp: TcpStream) -> std::io::Result<TlsStream<TcpStream>> {
    let public = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    connect_trusting(public, host, tcp).await
}

async fn connect_trusting(
    roots: RootCertStore,
    host: &str,
    tcp: TcpStream,
) -> std::io::Result<TlsStream<TcpStream>> {
    // an IPv6 host stands in brackets in a URL
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let name = ServerName::try_from(bare.to_string()).map_err(std::io::Error::other)?;
    tokio_rustls::TlsConnector::from(trusting(roots))
        .connect(name, tcp)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer};
    use tokio_rustls::rustls::ServerConfig;

    /// One DER value: its tag, its length, what it holds.
    fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
        let body = parts.concat();
        let len = u16::try_from(body.len()).unwrap().to_be_bytes();
        let mut out = vec![tag, 0x82];
        out.extend(len);
        if body.len() < 128 {
            out = vec![tag, len[1]];
        } else if body.len() < 256 {
            out = vec![tag, 0x81, len[1]];
        }
        out.extend(body);
        out
    }

    /// A certificate for `localhost` signed by its own new key, and that key.
    fn certificate() -> (CertificateDer<'static>, PrivatePkcs8KeyDer<'static>) {
        let random = ring::rand::SystemRandom::new();
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&random).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
        let ed25519 = der(0x30, &[&[0x06, 3, 0x2b, 0x65, 0x70]]);
        let common_name = der(0x30, &[&[0x06, 3, 0x55, 4, 3], &der(0x0c, &[b"test"])]);
        let name = der(0x30, &[&der(0x31, &[&common_name])]);
        let valid = der(
            0x30,
            &[
                &der(0x17, &[b"200101000000Z"]),
                &der(0x17, &[b"491231235959Z"]),
            ],
        );
        let public = der(
            0x30,
            &[&ed25519, &der(0x03, &[&[0], key.public_key().as_ref()])],
        );
        let names = der(0x30, &[&der(0x82, &[b"localhost"])]);
        let alt = der(0x30, &[&[0x06, 3, 0x55, 0x1d, 0x11], &der(0x04, &[&names])]);
        let signed = der(
            0x30,
            &[
                &[0xa0, 3, 2, 1, 2],
                &[2, 1, 1],
                &ed25519,
                &name,
                &valid,
                &name,
                &public,
                &der(0xa3, &[&der(0x30, &[&alt])]),
            ],
        );
        let signature = der(0x03, &[&[0], key.sign(&signed).as_ref()]);
        let cert = der(0x30, &[&signed, &ed25519, &signature]);
        (cert.into(), pkcs8.as_ref().to_vec().into())
    }

    /// A server with a certificate of its own, for `localhost`; it says back what it hears.
    async fn server() -> (std::net::SocketAddr, RootCertStore) {
        let (cert, key) = certificate();
        let mut roots = RootCertStore::empty();
        roots.add(cert.clone()).unwrap();
        let config =
            ServerConfig::builder_with_provider(Arc::new(crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert], key.into())
                .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
            while let Ok((tcp, _)) = listener.accept().await {
                if let Ok(mut s) = acceptor.accept(tcp).await {
                    let mut word = [0; 5];
                    s.read_exact(&mut word).await.unwrap();
                    s.write_all(&word).await.unwrap();
                    s.flush().await.unwrap();
                }
            }
        });
        (at, roots)
    }

    #[tokio::test]
    async fn a_certificate_of_a_trusted_root_and_the_right_name_carries_bytes() {
        let (at, roots) = server().await;
        let tcp = TcpStream::connect(at).await.unwrap();
        let mut s = connect_trusting(roots, "localhost", tcp).await.unwrap();
        s.write_all(b"hello").await.unwrap();
        let mut back = [0; 5];
        s.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"hello");
    }

    #[tokio::test]
    async fn another_name_or_an_unknown_root_is_refused() {
        let (at, roots) = server().await;
        let tcp = TcpStream::connect(at).await.unwrap();
        let e = connect_trusting(roots, "example.com", tcp)
            .await
            .unwrap_err();
        assert!(e.to_string().contains("certificate"), "{e}");
        let tcp = TcpStream::connect(at).await.unwrap();
        let e = connect("localhost", tcp).await.unwrap_err();
        assert!(e.to_string().contains("certificate"), "{e}");
    }
}
