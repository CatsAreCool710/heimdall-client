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
/// Over the WebSocket, the server pings every 25 seconds: nothing at all
/// for this long, and it is gone, though nothing said so. Without it a
/// dead server was only noticed when something was sent.
const WS_SILENCE: Duration = Duration::from_secs(60);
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
        /// When the server was last heard: the silence allowed counts
        /// from there, not from each wait, which other work interrupts.
        heard: tokio::time::Instant,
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
    Ok(Link::Ws {
        tx,
        rx,
        heard: tokio::time::Instant::now(),
    })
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

/// How well one of our turns went out, to judge whether the connection
/// keeps up with the quality it was sent at: over QUIC, by the packets
/// lost and the round trip, as quinn counts them; over the WebSocket, by
/// audio that took long to hand over, as TCP backs up.
#[derive(Debug, Default)]
pub(crate) struct TurnHealth {
    /// QUIC's lost and sent packets when the turn began.
    start: Option<(u64, u64)>,
    sends: u32,
    slow: u32,
}

impl TurnHealth {
    /// A send of audio taking longer than this is slow: TCP is backed up.
    const SLOW_SEND: Duration = Duration::from_millis(60);
    /// More than this share of packets lost, or of sends slow, is poor.
    const POOR_SHARE: f64 = 0.05;
    /// A round trip longer than this is poor.
    const POOR_RTT: Duration = Duration::from_millis(500);
    /// Fewer packets than this say too little to judge by.
    const LEAST_SENDS: u32 = 10;

    /// A turn starts going out on `link`.
    pub(crate) fn begin(link: &Link) -> Self {
        TurnHealth {
            start: link.quic_counts(),
            ..Default::default()
        }
    }

    /// A packet of audio was handed over, in `took`.
    pub(crate) fn sent(&mut self, took: Duration) {
        self.sends += 1;
        if took > Self::SLOW_SEND {
            self.slow += 1;
        }
    }

    /// Whether the connection did not keep up; `None` when the turn was
    /// too short to tell.
    pub(crate) fn poor(&self, link: &Link) -> Option<bool> {
        let quic = match (self.start, link.quic_counts(), link.rtt()) {
            (Some((lost0, sent0)), Some((lost, sent)), Some(rtt)) => {
                Some((lost.saturating_sub(lost0), sent.saturating_sub(sent0), rtt))
            }
            _ => None,
        };
        Self::judge(self.sends, self.slow, quic)
    }

    /// The judgement: from the audio sends and how many were slow, and
    /// over QUIC the packets lost and sent meanwhile and the round trip.
    fn judge(sends: u32, slow: u32, quic: Option<(u64, u64, Duration)>) -> Option<bool> {
        if sends < Self::LEAST_SENDS {
            return None;
        }
        let slow = f64::from(slow) / f64::from(sends) > Self::POOR_SHARE;
        let quic = quic.is_some_and(|(lost, sent, rtt)| {
            lost as f64 / sent.max(1) as f64 > Self::POOR_SHARE || rtt > Self::POOR_RTT
        });
        Some(slow || quic)
    }
}

impl Link {
    /// QUIC's lost and sent packets so far, as quinn counts them.
    fn quic_counts(&self) -> Option<(u64, u64)> {
        match self {
            Link::Quic { conn, .. } => {
                let path = conn.stats().path;
                Some((path.lost_packets, path.sent_packets))
            }
            Link::Ws { .. } => None,
        }
    }

    /// QUIC's round trip now, as quinn estimates it.
    fn rtt(&self) -> Option<Duration> {
        match self {
            Link::Quic { conn, .. } => Some(conn.rtt()),
            Link::Ws { .. } => None,
        }
    }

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
            Link::Ws { rx, heard, .. } => loop {
                let Ok(next) = tokio::time::timeout_at(*heard + WS_SILENCE, rx.next()).await else {
                    return Some(Err("the server stopped answering".into()));
                };
                *heard = tokio::time::Instant::now();
                return match next? {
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

#[cfg(test)]
mod health_tests {
    use super::*;

    #[test]
    fn a_turn_is_poor_when_audio_is_lost_late_or_slow() {
        let ms = Duration::from_millis;
        // Too short to tell.
        assert_eq!(TurnHealth::judge(5, 5, None), None);
        // Over the WebSocket: a few slow sends are fine, many are not.
        assert_eq!(TurnHealth::judge(100, 3, None), Some(false));
        assert_eq!(TurnHealth::judge(100, 10, None), Some(true));
        // Over QUIC: packets lost, or a long round trip.
        assert_eq!(
            TurnHealth::judge(100, 0, Some((2, 120, ms(80)))),
            Some(false)
        );
        assert_eq!(
            TurnHealth::judge(100, 0, Some((12, 120, ms(80)))),
            Some(true)
        );
        assert_eq!(
            TurnHealth::judge(100, 0, Some((0, 120, ms(700)))),
            Some(true)
        );
    }
}
