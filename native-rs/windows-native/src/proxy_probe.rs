// SPDX-License-Identifier: GPL-3.0-only
//! Session-free, credential-free SOCKS5 CONNECT check for an explicit GUI action.

use crate::proxy_config::ProxyEndpoint;
use grammers_session::SessionData;
use std::{
    fmt,
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant},
};
use tokio::{net::lookup_host, time::timeout};
use tokio_socks::tcp::Socks5Stream;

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
            Self::Resolve => "Could not resolve SOCKS5 host",
            Self::TimedOut => "SOCKS5 proxy check timed out",
            Self::Unreachable => "SOCKS5 proxy could not establish a TCP connection to Telegram",
        })
    }
}

impl std::error::Error for ProbeError {}

/// Only contacts the configured SOCKS5 proxy, asking it for a TCP connection
/// to grammers' default Telegram bootstrap address. The proxy can see the
/// destination and caller's IP. No Telegram credentials, protocol payload,
/// account state, or persisted configuration participate in this check.
/// Success means a CONNECT acknowledgement, not Telegram identity or login.
pub(crate) async fn probe_socks5(endpoint: &ProxyEndpoint) -> Result<Duration, ProbeError> {
    probe_target(endpoint, bootstrap_target()?, PROBE_LIMIT).await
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
        let proxy = resolve(endpoint).await?;
        // Grammers uses this same SOCKS client. There is no direct-target
        // socket/fallback, no authentication, and no raw error text to leak.
        // A successful stream is dropped without sending any application data.
        Socks5Stream::connect(proxy, target)
            .await
            .map_err(|_| ProbeError::Unreachable)?;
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
            assert!(probe_socks5(&endpoint).await.is_ok());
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
}
