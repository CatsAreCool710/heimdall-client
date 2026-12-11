//! The connection to the server: QUIC when it gets through, else the
//! WebSocket. Both carry the same messages; over QUIC audio goes as
//! datagrams, so a lost frame is skipped instead of holding up the rest,
//! and the connection survives moving between networks.
//!
//! The server's QUIC certificate is checked like any HTTPS site's (a Let's
//! Encrypt certificate, say), or, when the discovery document gives a
//! SHA-256, must be exactly that one: a server that made its own.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use bytes::{BufMut, Bytes, BytesMut};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
use heimdall_proto::{FRAME_BINARY, FRAME_TEXT, MAX_FRAME, QUIC_ALPN};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::CryptoProvider;
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, SignatureScheme};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

/// How long a message may wait to be taken by the server.
const SEND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// How long QUIC gets to answer before the WebSocket is used instead.
const QUIC_WAIT: Duration = Duration::from_secs(3);
/// Keep-alives keep NAT mappings open and notice a dead link: a server
/// that vanished without closing the connection (a crash, a cable) sends
/// nothing, and silence for [`IDLE`] is the only sign. Short, so that
/// the app says the connection is lost, and starts coming back, within
/// seconds and not a minute.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
const IDLE: Duration = Duration::from_secs(20);
/// A stream message waits this long after the last datagram, so the end of
/// a turn cannot overtake the turn's last audio.
const AFTER_AUDIO: Duration = Duration::from_millis(60);

/// A message either way.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Frame {
    Text(String),
    Binary(Vec<u8>),
}

/// Where a server takes QUIC, from its discovery document.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct QuicDoc {
    pub port: u16,
    /// The host, when not the WebSocket's.
    #[serde(default)]
    pub host: Option<String>,
    /// The certificate's SHA-256 (hex) when the server made its own.
    #[serde(default)]
    pub cert_sha256: Option<String>,
}

type Ws = WebSocketStream<MaybeTlsStream<TcpStream>>;

// One per connection, so the QUIC variant's size does not matter.
#[allow(clippy::large_enum_variant)]
pub(crate) enum Link {
    Quic {
        endpoint: quinn::Endpoint,
        conn: quinn::Connection,
        out: FramedWrite<quinn::SendStream, LengthDelimitedCodec>,
        inc: FramedRead<quinn::RecvStream, LengthDelimitedCodec>,
        /// When audio last went as a datagram.
        last_audio: Option<tokio::time::Instant>,
        /// The server closed the connection: what it sent before that is
        /// still read from the stream, then the link is over.
        over: bool,
    },
    Ws {
        tx: SplitSink<Ws, Message>,
        rx: SplitStream<Ws>,
    },
}

/// Connects to the server at `websocket`, over QUIC first when `quic`
/// says how.
pub(crate) async fn connect(websocket: &str, quic: Option<&QuicDoc>) -> anyhow::Result<Link> {
    if let Some(doc) = quic {
        match tokio::time::timeout(QUIC_WAIT, connect_quic(websocket, doc)).await {
            Ok(Ok(link)) => {
                tracing::info!("connected over QUIC");
                return Ok(link);
            }
            Ok(Err(e)) => tracing::info!("QUIC failed, using the WebSocket: {e:#}"),
            Err(_) => tracing::info!("no QUIC answer, using the WebSocket (UDP blocked?)"),
        }
    }
    // Nothing bigger than the protocol allows is taken in.
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME + 1))
        .max_frame_size(Some(MAX_FRAME + 1));
    // On Android the system checks the certificate (see `platform_tls`);
    // elsewhere native-tls does.
    #[cfg(target_os = "android")]
    let connector = Some(tokio_tungstenite::Connector::Rustls(Arc::new(
        platform_tls()?,
    )));
    #[cfg(not(target_os = "android"))]
    let connector = None;
    let (ws, _) =
        tokio_tungstenite::connect_async_tls_with_config(websocket, Some(config), false, connector)
            .await
            .with_context(|| format!("Could not connect to {websocket}"))?;
    tracing::info!("connected over the WebSocket");
    let (tx, rx) = ws.split();
    Ok(Link::Ws { tx, rx })
}

/// TLS checked by the system's own certificate checks, through
/// rustls-platform-verifier: on Android, where OpenSSL has no trust store.
#[cfg(target_os = "android")]
fn platform_tls() -> anyhow::Result<rustls::ClientConfig> {
    use rustls_platform_verifier::BuilderVerifierExt;
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_platform_verifier()?
        .with_no_client_auth())
}

/// An HTTP client builder; on Android its TLS is rustls with the system's
/// certificate checks, as for the WebSocket.
pub(crate) fn http_client() -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder();
    #[cfg(target_os = "android")]
    let builder = builder.tls_backend_rustls();
    builder
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_type::<u32>()
        .max_frame_length(MAX_FRAME + 1)
        .new_codec()
}

fn frame(kind: u8, body: &[u8]) -> Bytes {
    let mut f = BytesMut::with_capacity(body.len() + 1);
    f.put_u8(kind);
    f.put_slice(body);
    f.freeze()
}

/// A SHA-256 fingerprint in hex.
fn unhex(text: &str) -> Option<Vec<u8>> {
    (text.len() == 64).then(|| hex::decode(text).ok()).flatten()
}

async fn connect_quic(websocket: &str, doc: &QuicDoc) -> anyhow::Result<Link> {
    let url = reqwest::Url::parse(websocket)?;
    let host = match &doc.host {
        Some(h) => h.clone(),
        None => url
            .host_str()
            .context("no host")?
            .trim_matches(['[', ']'])
            .to_string(),
    };
    let addr: SocketAddr = tokio::net::lookup_host((host.as_str(), doc.port))
        .await?
        .next()
        .context("the QUIC host has no address")?;

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = rustls::ClientConfig::builder_with_provider(provider.clone())
        .with_protocol_versions(&[&rustls::version::TLS13])?;
    let mut tls = match &doc.cert_sha256 {
        Some(hex) => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(Pin {
                sha256: unhex(hex).context("the certificate fingerprint is not valid")?,
                provider,
            }))
            .with_no_client_auth(),
        None => {
            use rustls_platform_verifier::BuilderVerifierExt;
            builder.with_platform_verifier()?.with_no_client_auth()
        }
    };
    tls.alpn_protocols = vec![QUIC_ALPN.to_vec()];
    let mut config = quinn::ClientConfig::new(Arc::new(
        quinn::crypto::rustls::QuicClientConfig::try_from(tls)?,
    ));
    let mut transport = quinn::TransportConfig::default();
    transport
        .keep_alive_interval(Some(KEEP_ALIVE))
        .max_idle_timeout(Some(IDLE.try_into()?))
        // We open the one stream; the server may not open any.
        .max_concurrent_bidi_streams(0u32.into())
        .max_concurrent_uni_streams(0u32.into());
    config.transport_config(Arc::new(transport));

    let local: SocketAddr = if addr.is_ipv6() {
        "[::]:0".parse()?
    } else {
        "0.0.0.0:0".parse()?
    };
    let mut endpoint = quinn::Endpoint::client(local)?;
    endpoint.set_default_client_config(config);
    let conn = endpoint.connect(addr, &host)?.await?;
    let (send, recv) = conn.open_bi().await?;
    Ok(Link::Quic {
        endpoint,
        conn,
        out: FramedWrite::new(send, codec()),
        inc: FramedRead::new(recv, codec()),
        last_audio: None,
        over: false,
    })
}

impl Link {
    pub(crate) fn is_quic(&self) -> bool {
        matches!(self, Link::Quic { .. })
    }

    /// Sends a message. A server that stops taking them (a full TCP
    /// window, no QUIC stream credit) would otherwise stop the app from
    /// doing anything else, logging out included: after a while the
    /// session ends instead.
    pub(crate) async fn send(&mut self, f: Frame) -> anyhow::Result<()> {
        tokio::time::timeout(SEND_TIMEOUT, self.send_now(f))
            .await
            .map_err(|_| anyhow::anyhow!("the server stopped taking messages"))?
    }

    async fn send_now(&mut self, f: Frame) -> anyhow::Result<()> {
        match self {
            Link::Ws { tx, .. } => {
                let msg = match f {
                    Frame::Text(t) => Message::Text(t.into()),
                    Frame::Binary(b) => Message::Binary(b.into()),
                };
                tx.send(msg).await?;
            }
            Link::Quic {
                conn,
                out,
                last_audio,
                ..
            } => match f {
                Frame::Text(t) => {
                    if let Some(at) = last_audio.take() {
                        tokio::time::sleep_until(at + AFTER_AUDIO).await;
                    }
                    out.send(frame(FRAME_TEXT, t.as_bytes())).await?
                }
                Frame::Binary(b) => {
                    if conn.send_datagram(Bytes::copy_from_slice(&b)).is_ok() {
                        *last_audio = Some(tokio::time::Instant::now());
                    } else {
                        out.send(frame(FRAME_BINARY, &b)).await?;
                    }
                }
            },
        }
        Ok(())
    }

    /// The next message; None once the server closed the connection, an
    /// error when it broke.
    pub(crate) async fn recv(&mut self) -> Option<Result<Frame, String>> {
        match self {
            Link::Ws { rx, .. } => loop {
                return match rx.next().await? {
                    Ok(Message::Text(t)) => Some(Ok(Frame::Text(t.to_string()))),
                    Ok(Message::Binary(b)) => Some(Ok(Frame::Binary(b.to_vec()))),
                    Ok(Message::Close(_)) => None,
                    Ok(_) => continue,
                    Err(e) => Some(Err(e.to_string())),
                };
            },
            Link::Quic {
                conn, inc, over, ..
            } => loop {
                tokio::select! {
                    // Audio that has arrived goes first: the message ending
                    // a turn is sent after its audio, and must not be taken
                    // ahead of it when both are waiting.
                    biased;
                    d = conn.read_datagram(), if !*over => match d {
                        Ok(d) => return Some(Ok(Frame::Binary(d.to_vec()))),
                        // The connection is over: closed by the server, or
                        // broken. What the server sent before closing (why
                        // it closed, say) may still wait in the stream, and
                        // is read first.
                        Err(
                            quinn::ConnectionError::ApplicationClosed(_)
                            | quinn::ConnectionError::LocallyClosed,
                        ) => *over = true,
                        Err(e) => return Some(Err(e.to_string())),
                    },
                    f = inc.next() => return match f? {
                        // Nothing more in a stream whose connection closed.
                        Err(_) if *over => None,
                        Ok(f) => match f.split_first() {
                            Some((&FRAME_TEXT, body)) => match std::str::from_utf8(body) {
                                Ok(t) => Some(Ok(Frame::Text(t.to_string()))),
                                Err(_) => continue,
                            },
                            Some((&FRAME_BINARY, body)) => Some(Ok(Frame::Binary(body.to_vec()))),
                            _ => continue,
                        },
                        Err(e) => Some(Err(e.to_string())),
                    },
                }
            },
        }
    }

    pub(crate) async fn close(&mut self) {
        match self {
            Link::Ws { tx, .. } => {
                let _ = tx.send(Message::Close(None)).await;
            }
            Link::Quic {
                endpoint,
                conn,
                out,
                ..
            } => {
                let _ = out.get_mut().finish();
                conn.close(0u32.into(), b"bye");
                let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
            }
        }
    }
}

/// Accepts exactly the certificate with this SHA-256: a server's own,
/// vouched for by its discovery document.
#[derive(Debug)]
struct Pin {
    sha256: Vec<u8>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Pin {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        use sha2::Digest;
        if sha2::Sha256::digest(end_entity).as_slice() == self.sha256 {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(
                "the server's certificate is not the one its discovery document gives".into(),
            ))
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::General("TLS 1.3 only".into()))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        // The server must still prove it holds the certificate's key.
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints() {
        assert_eq!(unhex(&"ab".repeat(32)), Some(vec![0xab; 32]));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex(&"zz".repeat(32)), None);
    }
}
