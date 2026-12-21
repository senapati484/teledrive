// SPDX-License-Identifier: GPL-3.0-only
//! Use the same per-DC connector for explicit tests and real Telegram sessions.
mod greeting;
mod mt;
use crate::proxy_config::{ProxyEndpoint, ProxyKind};
use base64::{Engine, engine::general_purpose::STANDARD};
use grammers_session::SessionData;
use re_teledrive::native_session::{Connector, Stream};
use std::{
    fmt,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use std::{future::Future, io, pin::Pin, sync::Arc};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpStream,
};
use tokio::{net::lookup_host, time::timeout};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};
use tokio_socks::tcp::Socks5Stream;
use zeroize::Zeroizing;

const PROBE_LIMIT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ProbeError {
    BootstrapUnavailable,
    Resolve,
    TimedOut,
    Unreachable,
}

impl fmt::Display for ProbeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::BootstrapUnavailable => "Telegram bootstrap endpoint unavailable",
            Self::Resolve => "Could not resolve proxy host",
            Self::TimedOut => "proxy check timed out",
            Self::Unreachable => "proxy could not establish a TCP connection to Telegram",
        })
    }
}

impl std::error::Error for ProbeError {}

/// Uses only public SDK defaults, never an account or login credentials.
pub(crate) async fn probe(endpoint: &ProxyEndpoint) -> Result<Duration, ProbeError> {
    probe_target(endpoint, bootstrap_target()?, PROBE_LIMIT).await
}

impl Connector for ProxyEndpoint {
    fn connect(
        &self,
        dc: i32,
        address: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = io::Result<Box<dyn Stream>>> + Send + '_>> {
        Box::pin(async move {
            timeout(Duration::from_secs(12), dial(self, dc, address))
                .await
                .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
                .map_err(io::Error::other)
        })
    }
}

async fn dial(
    ep: &ProxyEndpoint,
    dc: i32,
    target: SocketAddr,
) -> Result<Box<dyn Stream>, ProbeError> {
    let proxy = resolve(ep).await?;
    let tcp = TcpStream::connect(proxy)
        .await
        .map_err(|_| ProbeError::Unreachable)?;
    match ep.kind() {
        ProxyKind::Socks5 => {
            let stream = if ep.username().is_empty() {
                Socks5Stream::connect_with_socket(tcp, target).await
            } else {
                Socks5Stream::connect_with_password_and_socket(
                    tcp,
                    target,
                    ep.username(),
                    ep.password(),
                )
                .await
            }
            .map_err(|_| ProbeError::Unreachable)?;
            Ok(Box::new(stream))
        }
        ProxyKind::Http | ProxyKind::Https => {
            let socket: Box<dyn Stream> = if ep.kind() == ProxyKind::Https {
                let roots =
                    RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
                let config = ClientConfig::builder_with_provider(Arc::new(
                    tokio_rustls::rustls::crypto::ring::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .map_err(|_| ProbeError::Unreachable)?
                .with_root_certificates(roots)
                .with_no_client_auth();
                let name = ServerName::try_from(ep.host().to_owned())
                    .map_err(|_| ProbeError::Unreachable)?;
                Box::new(
                    TlsConnector::from(Arc::new(config))
                        .connect(name, tcp)
                        .await
                        .map_err(|_| ProbeError::Unreachable)?,
                )
            } else {
                Box::new(tcp)
            };
            http_connect(socket, ep, target)
                .await
                .map_err(|_| ProbeError::Unreachable)
        }
        ProxyKind::MtProto => mt::connect(tcp, ep, dc).await,
    }
}

async fn http_connect(
    mut stream: Box<dyn Stream>,
    ep: &ProxyEndpoint,
    target: SocketAddr,
) -> io::Result<Box<dyn Stream>> {
    let mut request = Zeroizing::new(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n"));
    if !ep.username().is_empty() {
        let pair = Zeroizing::new(format!("{}:{}", ep.username(), ep.password()));
        request.push_str("Proxy-Authorization: Basic ");
        STANDARD.encode_string(pair.as_bytes(), &mut request);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).await?;
    stream.flush().await?;
    // Return the reader itself: bytes beyond the CONNECT headers belong to Telegram.
    let mut stream = BufReader::new(stream);
    let mut headers = Vec::with_capacity(512);
    while headers.len() < 16 * 1024 {
        headers.push(stream.read_u8().await?);
        if headers.ends_with(b"\r\n\r\n") {
            let mut fields = headers
                .split(|b| *b == b'\r')
                .next()
                .unwrap_or_default()
                .split(|b| *b == b' ');
            if matches!(fields.next(), Some(b"HTTP/1.1" | b"HTTP/1.0"))
                && fields.next() == Some(b"200")
            {
                return Ok(Box::new(stream));
            }
            break;
        }
    }
    Err(io::Error::other("proxy rejected CONNECT"))
}

fn bootstrap_target() -> Result<SocketAddr, ProbeError> {
    // Read only the public in-memory SDK defaults, not the active session.
    // Grammers-session 0.8.0 declares this in src/dc_options.rs as DC 2,
    // 149.154.167.41:443. Use the SDK so its actual default remains authoritative.
    let defaults = SessionData::default();
    defaults
        .dc_options
        .get(&defaults.home_dc)
        .map(|dc| SocketAddr::V4(dc.ipv4))
        .filter(|target| target.port() != 0 && !target.ip().is_unspecified())
        .ok_or(ProbeError::BootstrapUnavailable)
}

async fn resolve(endpoint: &ProxyEndpoint) -> Result<SocketAddr, ProbeError> {
    let host = endpoint.host();
    let port = endpoint.port();
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(SocketAddr::new(ip, port));
    }
    // OS DNS, for the supplied proxy hostname only. It may finish independently
    // after the awaited deadline; it cannot establish a late SOCKS connection.
    lookup_host((host, port))
        .await
        .map_err(|_| ProbeError::Resolve)?
        .next()
        .ok_or(ProbeError::Resolve)
}

async fn probe_target(
    endpoint: &ProxyEndpoint,
    target: SocketAddr,
    limit: Duration,
) -> Result<Duration, ProbeError> {
    let start = Instant::now();
    timeout(limit, async {
        let stream = dial(endpoint, SessionData::default().home_dc, target).await?;
        if endpoint.kind() == ProxyKind::MtProto {
            mt::probe(stream)
                .await
                .map_err(|_| ProbeError::Unreachable)?;
        }
        Ok(start.elapsed())
    })
    .await
    .map_err(|_| ProbeError::TimedOut)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{future::Future, net::IpAddr};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    fn run(test: impl Future<Output = ()>) {
        tokio::runtime::Builder::new_current_thread()
            .enable_io()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                timeout(Duration::from_secs(3), test).await.unwrap();
            });
    }

    fn endpoint(listener: &TcpListener) -> ProxyEndpoint {
        ProxyEndpoint::parse(&format!("socks5://{}", listener.local_addr().unwrap())).unwrap()
    }

    #[test]
    fn default_target_is_the_pinned_sdk_bootstrap() {
        assert_eq!(
            bootstrap_target().unwrap(),
            "149.154.167.41:443".parse::<SocketAddr>().unwrap()
        );
    }

    #[test]
    fn numeric_ipv4_and_ipv6_do_not_need_dns() {
        run(async {
            for (route, expected) in [
                ("socks5://127.0.0.1:1080", "127.0.0.1"),
                ("socks5://[::1]:1080", "::1"),
            ] {
                let endpoint = ProxyEndpoint::parse(route).unwrap();
                let address = resolve(&endpoint).await.unwrap();
                assert_eq!(
                    address,
                    SocketAddr::new(expected.parse::<IpAddr>().unwrap(), 1080)
                );
            }
        });
    }

    // Scripted, non-forwarding loopback fixture, not a second proxy
    // implementation. Check that the production client put the exact target
    // on the wire, send a canned status, and confirm no application payload.
    async fn response(listener: TcpListener, expected: SocketAddr, status: u8) {
        let SocketAddr::V4(expected) = expected else {
            panic!("fixture uses IPv4 target");
        };
        let (mut conn, _) = listener.accept().await.unwrap();
        let mut greeting = [0; 3];
        conn.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 1, 0]); // client offers no authentication
        conn.write_all(&[5, 0]).await.unwrap();
        let mut request = [0; 10];
        conn.read_exact(&mut request).await.unwrap();
        assert_eq!(&request[..4], &[5, 1, 0, 1]); // IPv4 CONNECT
        assert_eq!(&request[4..8], &expected.ip().octets());
        assert_eq!(&request[8..10], &expected.port().to_be_bytes());
        conn.write_all(&[5, status, 0, 1, 127, 0, 0, 1, 0, 0])
            .await
            .unwrap();
        match conn.read(&mut [0]).await {
            Ok(0) => {}
            // The SDK can reject a failure response after its four-byte
            // header. Closing with unread reply bytes can reset this socket.
            Err(err) if status != 0 && err.kind() == std::io::ErrorKind::ConnectionReset => {}
            result => panic!("expected closed probe with no payload, got {result:?}"),
        }
    }

    #[test]
    fn public_probe_requests_the_sdk_bootstrap_over_loopback_without_account_state() {
        run(async {
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = endpoint(&proxy);
            let fixture = tokio::spawn(response(proxy, bootstrap_target().unwrap(), 0));
            assert!(probe(&endpoint).await.is_ok());
            fixture.await.unwrap();
        });
    }

    #[test]
    fn proxy_rejection_does_not_fall_back_to_the_live_loopback_target() {
        run(async {
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = target.local_addr().unwrap();
            let endpoint = endpoint(&proxy);
            let fixture = tokio::spawn(response(proxy, address, 5));
            let err = probe_target(&endpoint, address, PROBE_LIMIT)
                .await
                .unwrap_err();
            assert_eq!(err, ProbeError::Unreachable);
            fixture.await.unwrap();
            assert!(
                timeout(Duration::from_millis(40), target.accept())
                    .await
                    .is_err()
            );
        });
    }

    #[test]
    fn stalled_handshake_times_out_and_closes_the_proxy_connection() {
        run(async {
            let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let endpoint = endpoint(&proxy);
            let fixture = tokio::spawn(async move {
                let (mut conn, _) = proxy.accept().await.unwrap();
                let mut greeting = [0; 3];
                conn.read_exact(&mut greeting).await.unwrap();
                assert_eq!(greeting, [5, 1, 0]);
                // Never answer the greeting. The total deadline must cancel it.
                assert_eq!(conn.read(&mut [0]).await.unwrap(), 0);
            });
            let target = "127.0.0.1:9".parse().unwrap();
            let err = probe_target(&endpoint, target, Duration::from_millis(250))
                .await
                .unwrap_err();
            assert_eq!(err, ProbeError::TimedOut);
            fixture.await.unwrap();
        });
    }

    #[tokio::test]
    async fn authenticated_http_preserves_coalesced_payload_and_rejects_407() {
        for code in [200, 407] {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let ep =
                ProxyEndpoint::parse(&format!("http://u:p@{}", listener.local_addr().unwrap()))
                    .unwrap();
            let fixture = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(socket.read_u8().await.unwrap());
                }
                assert_eq!(request,b"CONNECT [::1]:443 HTTP/1.1\r\nHost: [::1]:443\r\nProxy-Authorization: Basic dTpw\r\n\r\n");
                socket
                    .write_all(format!("HTTP/1.1 {code} Status\r\n\r\nhello").as_bytes())
                    .await
                    .unwrap();
            });
            let result = ep.connect(3, "[::1]:443".parse().unwrap()).await;
            if code == 200 {
                let mut data = [0; 5];
                result.unwrap().read_exact(&mut data).await.unwrap();
                assert_eq!(&data, b"hello");
            } else {
                assert!(result.is_err())
            }
            fixture.await.unwrap();
        }
    }

    #[tokio::test]
    async fn socks_credentials_reach_only_the_selected_proxy() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ep = ProxyEndpoint::parse(&format!("socks5://u:p@{}", listener.local_addr().unwrap()))
            .unwrap();
        let fixture = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 10];
            socket.read_exact(&mut request[..4]).await.unwrap();
            assert_eq!(&request[..4], &[5, 2, 0, 2]);
            socket.write_all(&[5, 2]).await.unwrap();
            socket.read_exact(&mut request[..5]).await.unwrap();
            assert_eq!(&request[..5], &[1, 1, b'u', 1, b'p']);
            socket.write_all(&[1, 0]).await.unwrap();
            socket.read_exact(&mut request).await.unwrap();
            assert_eq!(request, [5, 1, 0, 1, 192, 0, 2, 9, 1, 187]);
            socket
                .write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])
                .await
                .unwrap();
        });
        ep.connect(5, "192.0.2.9:443".parse().unwrap())
            .await
            .unwrap();
        fixture.await.unwrap();
    }
}
