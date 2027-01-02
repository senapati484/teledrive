use aes::Aes256;
use ctr::cipher::{KeyIvInit, StreamCipher};
use futures_util::{SinkExt, StreamExt};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::sync::{Arc, Once};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::AbortHandle;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message;

use crate::proxy::{self, ProxySettings, ProxyType};

type Aes256Ctr = ctr::Ctr128BE<Aes256>;

const RELAY_BUF_BYTES: usize =
    if cfg!(any(target_os = "android", target_os = "ios")) { 32 * 1024 } else { 64 * 1024 };
const ABRIDGED_TAG: [u8; 4] = [0xef, 0xef, 0xef, 0xef];
const TCP_PROBE_TIMEOUT: Duration = Duration::from_secs(4);

static RUSTLS_INIT: Once = Once::new();

#[allow(deprecated)] // Keep pure-Rust ring backend to avoid CMake/aws-lc-rs cross-compile overhead on mobile/desktop.
fn ensure_rustls_provider() {
    RUSTLS_INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Maps production Telegram DC IDs to official `wss://*.web.telegram.org/apiws` hosts.
pub fn dc_wss_host(dc_id: i32) -> Option<&'static str> {
    match dc_id {
        1 => Some("pluto.web.telegram.org"),
        2 => Some("venus.web.telegram.org"),
        3 => Some("aurora.web.telegram.org"),
        4 => Some("vesta.web.telegram.org"),
        5 => Some("flora.web.telegram.org"),
        _ => None,
    }
}

/// Lightweight TCP reachability probe used to decide whether direct port 443
/// is blocked before falling back to `wss://*.web.telegram.org/apiws`.
pub async fn probe_tcp_reachable(addr: SocketAddrV4) -> bool {
    matches!(
        tokio::time::timeout(TCP_PROBE_TIMEOUT, TcpStream::connect(addr)).await,
        Ok(Ok(_))
    )
}

#[derive(Clone)]
enum BridgeMode {
    Proxy(Arc<ProxySettings>),
    Wss {
        /// Optional loopback override for deterministic unit tests.
        url_override: Option<Arc<String>>,
    },
}

/// Ephemeral loopback TCP bridge that tunnels unmodified `grammers-mtsender`
/// connections through TeleDrive's existing `proxy.rs` transports (`SOCKS5`,
/// `HTTP CONNECT`, standard `MTProxy`, padded `dd...`, Fake-TLS `ee...`) or
/// `wss://*.web.telegram.org/apiws` when raw TCP port 443 is blocked.
///
/// Dropping the bridge aborts all bound listener tasks cleanly.
const WSS_CONNECT_TIMEOUT: Duration = Duration::from_secs(12);
const BRIDGE_INIT_TAG_TIMEOUT: Duration = Duration::from_secs(5);
const WSS_CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_BRIDGE_CONNS: usize = 32;
const WSS_MAX_MESSAGE_BYTES: usize = 4 * 1024 * 1024;
const WSS_MAX_FRAME_BYTES: usize = 2 * 1024 * 1024;

pub struct ProxyBridge {
    mode: BridgeMode,
    listeners: HashMap<i32, (SocketAddrV4, AbortHandle)>,
    shutdown_tx: tokio::sync::watch::Sender<bool>,
    conn_sem: Arc<tokio::sync::Semaphore>,
}

impl ProxyBridge {
    pub fn new(settings: ProxySettings) -> Self {
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        Self {
            mode: BridgeMode::Proxy(Arc::new(settings)),
            listeners: HashMap::new(),
            shutdown_tx,
            conn_sem: Arc::new(tokio::sync::Semaphore::new(MAX_BRIDGE_CONNS)),
        }
    }

    pub fn new_wss() -> Self {
        ensure_rustls_provider();
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        Self {
            mode: BridgeMode::Wss { url_override: None },
            listeners: HashMap::new(),
            shutdown_tx,
            conn_sem: Arc::new(tokio::sync::Semaphore::new(MAX_BRIDGE_CONNS)),
        }
    }

    #[cfg(test)]
    pub fn new_wss_with_url(url: String) -> Self {
        ensure_rustls_provider();
        let (shutdown_tx, _) = tokio::sync::watch::channel(false);
        Self {
            mode: BridgeMode::Wss {
                url_override: Some(Arc::new(url)),
            },
            listeners: HashMap::new(),
            shutdown_tx,
            conn_sem: Arc::new(tokio::sync::Semaphore::new(MAX_BRIDGE_CONNS)),
        }
    }

    /// Binds (or returns an existing) loopback listener forwarding to the given
    /// Telegram DC endpoint via `self.mode`.
    pub async fn bind_dc(
        &mut self,
        dc_id: i32,
        target_host: String,
        target_port: u16,
    ) -> Result<SocketAddrV4, String> {
        if let Some((addr, _)) = self.listeners.get(&dc_id) {
            return Ok(*addr);
        }

        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0))
            .await
            .map_err(|e| format!("Failed to bind MTProto proxy bridge listener: {e}"))?;
        let local_addr = match listener
            .local_addr()
            .map_err(|e| format!("Failed to read bridge listener addr: {e}"))?
        {
            SocketAddr::V4(v4) => v4,
            SocketAddr::V6(_) => {
                return Err("Unexpected IPv6 socket on localhost IPv4 bind.".to_string());
            }
        };

        let mode = self.mode.clone();
        let mut accept_shutdown_rx = self.shutdown_tx.subscribe();
        let conn_sem = Arc::clone(&self.conn_sem);
        let handle = tokio::spawn(async move {
            loop {
                let client = tokio::select! {
                    _ = accept_shutdown_rx.changed() => break,
                    res = listener.accept() => match res {
                        Ok((stream, _)) => stream,
                        Err(_) => break,
                    },
                };
                let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
                    eprintln!("[teledrive-bridge] max connections reached for DC{dc_id}; dropping socket");
                    drop(client);
                    continue;
                };
                let mode_conn = mode.clone();
                let host_conn = target_host.clone();
                let mut relay_shutdown_rx = accept_shutdown_rx.clone();
                tokio::spawn(async move {
                    let _permit = permit;
                    let relay_fut = async {
                        match mode_conn {
                            BridgeMode::Proxy(settings) => {
                                relay_connection(client, &settings, dc_id, &host_conn, target_port)
                                    .await
                            }
                            BridgeMode::Wss { url_override } => {
                                let ws_url = match url_override {
                                    Some(u) => u.as_ref().clone(),
                                    None => match dc_wss_host(dc_id) {
                                        Some(h) => format!("wss://{h}/apiws"),
                                        None => return Ok(()),
                                    },
                                };
                                relay_wss_connection(client, dc_id, &ws_url).await
                            }
                        }
                    };
                    tokio::select! {
                        _ = relay_shutdown_rx.changed() => {}
                        res = relay_fut => {
                            if let Err(err) = res {
                                eprintln!("[teledrive-bridge] DC{dc_id} relay error: {err}");
                            }
                        }
                    }
                });
            }
        });

        self.listeners.insert(dc_id, (local_addr, handle.abort_handle()));
        Ok(local_addr)
    }
}

impl Drop for ProxyBridge {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send(true);
        for (_, (_, handle)) in self.listeners.drain() {
            handle.abort();
        }
    }
}

fn init_obfuscated_header_with_secret(
    secret: Option<&[u8; 16]>,
    dc_id: i16,
) -> Result<([u8; 64], Aes256Ctr, Aes256Ctr), String> {
    let mut header = [0u8; 64];
    loop {
        proxy::fill_random(&mut header)?;
        let first = header[0];
        let head4 = &header[0..4];
        if first != 0xef
            && header[4..8] != [0, 0, 0, 0]
            && head4 != b"PVrG"
            && head4 != b"GET "
            && head4 != b"POST"
            && head4 != b"HEAD"
            && head4 != b"OPTI"
            && head4 != [0x16, 0x03, 0x01, 0x02]
            && head4 != [0xdd, 0xdd, 0xdd, 0xdd]
            && head4 != [0xee, 0xee, 0xee, 0xee]
        {
            break;
        }
    }

    let mut reversed = header[8..56].to_vec();
    reversed.reverse();

    let (enc_key, dec_key): ([u8; 32], [u8; 32]) = if let Some(sec) = secret {
        let mut enc_in = [0u8; 48];
        enc_in[..32].copy_from_slice(&header[8..40]);
        enc_in[32..48].copy_from_slice(sec);
        let mut dec_in = [0u8; 48];
        dec_in[..32].copy_from_slice(&reversed[..32]);
        dec_in[32..48].copy_from_slice(sec);
        (Sha256::digest(enc_in).into(), Sha256::digest(dec_in).into())
    } else {
        let mut ek = [0u8; 32];
        ek.copy_from_slice(&header[8..40]);
        let mut dk = [0u8; 32];
        dk.copy_from_slice(&reversed[..32]);
        (ek, dk)
    };

    let mut enc_iv = [0u8; 16];
    enc_iv.copy_from_slice(&header[40..56]);
    let mut dec_iv = [0u8; 16];
    dec_iv.copy_from_slice(&reversed[32..48]);

    let mut encryptor = Aes256Ctr::new(&enc_key.into(), &enc_iv.into());
    let decryptor = Aes256Ctr::new(&dec_key.into(), &dec_iv.into());

    header[56..60].copy_from_slice(&ABRIDGED_TAG);
    header[60..62].copy_from_slice(&dc_id.to_le_bytes());

    let mut enc_header = header;
    encryptor.apply_keystream(&mut enc_header);
    header[56..64].copy_from_slice(&enc_header[56..64]);

    Ok((header, encryptor, decryptor))
}

/// Builds an MTProxy-salted Obfuscated2 Abridged init header + AES-256-CTR cipher pair.
pub(crate) fn init_mtproxy_obfuscated_header(
    secret: &[u8; 16],
    dc_id: i16,
) -> Result<([u8; 64], Aes256Ctr, Aes256Ctr), String> {
    init_obfuscated_header_with_secret(Some(secret), dc_id)
}

/// Builds a standard unsalted Obfuscated2 Abridged init header for `wss://*.web.telegram.org/apiws`.
pub(crate) fn init_plain_obfuscated_header(
    dc_id: i16,
) -> Result<([u8; 64], Aes256Ctr, Aes256Ctr), String> {
    init_obfuscated_header_with_secret(None, dc_id)
}

async fn relay_wss_connection(
    client: TcpStream,
    dc_id: i32,
    ws_url: &str,
) -> Result<(), String> {
    let _ = client.set_nodelay(true);
    let mut req = ws_url
        .into_client_request()
        .map_err(|e| format!("Invalid WSS URL {ws_url}: {e}"))?;
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static("binary"),
    );

    let mut ws_config = tokio_tungstenite::tungstenite::protocol::WebSocketConfig::default();
    ws_config.max_message_size = Some(WSS_MAX_MESSAGE_BYTES);
    ws_config.max_frame_size = Some(WSS_MAX_FRAME_BYTES);
    let (ws_stream, _) = tokio::time::timeout(
        WSS_CONNECT_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(req, Some(ws_config), true),
    )
    .await
    .map_err(|_| format!("WSS connect to {ws_url} timed out."))?
    .map_err(|e| format!("WSS connect to {ws_url} failed: {e}"))?;

    let (mut ws_write, mut ws_read) = ws_stream.split();
    let (mut client_read, mut client_write) = client.into_split();

    // Consume the single 0xef Abridged init byte emitted by `grammers_mtproto::transport::Abridged`
    // before sending the 64-byte Obfuscated2 header over binary WebSocket frames.
    let mut init_tag = [0u8; 1];
    tokio::time::timeout(BRIDGE_INIT_TAG_TIMEOUT, client_read.read_exact(&mut init_tag))
        .await
        .map_err(|_| "Timed out reading Abridged init byte.".to_string())?
        .map_err(|e| format!("Failed reading Abridged init byte: {e}"))?;
    if init_tag[0] != 0xef {
        return Err(format!(
            "Expected Abridged init byte 0xef from grammers, got 0x{:02x}.",
            init_tag[0]
        ));
    }

    let (header, mut encryptor, mut decryptor) = init_plain_obfuscated_header(dc_id as i16)?;
    ws_write
        .send(Message::Binary(header.to_vec().into()))
        .await
        .map_err(|e| format!("WSS header send failed: {e}"))?;

    let uplink = async move {
        let mut buf = vec![0u8; RELAY_BUF_BYTES];
        loop {
            let n = match client_read.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            encryptor.apply_keystream(&mut buf[..n]);
            if ws_write
                .send(Message::Binary(buf[..n].to_vec().into()))
                .await
                .is_err()
            {
                break;
            }
        }
        let _ = tokio::time::timeout(WSS_CLOSE_TIMEOUT, ws_write.close()).await;
    };

    let downlink = async move {
        while let Some(msg_res) = ws_read.next().await {
            let Ok(msg) = msg_res else {
                break;
            };
            match msg {
                Message::Binary(data) => {
                    let mut bytes = data.to_vec();
                    decryptor.apply_keystream(&mut bytes);
                    if client_write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
                Message::Close(_) => break,
                _ => {}
            }
        }
        let _ = client_write.shutdown().await;
    };

    tokio::select! {
        _ = uplink => {}
        _ = downlink => {}
    }
    Ok(())
}

async fn relay_connection(
    client: TcpStream,
    settings: &ProxySettings,
    dc_id: i32,
    target_host: &str,
    target_port: u16,
) -> Result<(), String> {
    let _ = client.set_nodelay(true);
    let (mut proxy_read, mut proxy_write, mtproxy_secret) =
        proxy::connect_through_proxy(settings, target_host, target_port).await?;

    let (mut client_read, mut client_write) = client.into_split();

    let (mut encryptor, mut decryptor) = if settings.proxy_type == ProxyType::Mtproxy {
        let secret = mtproxy_secret
            .ok_or_else(|| "MTProxy connection missing parsed secret.".to_string())?;
        // Consume the single 0xef Abridged init byte emitted by `grammers_mtproto::transport::Abridged`
        // before sending the salted 64-byte MTProxy Obfuscated2 header.
        let mut init_tag = [0u8; 1];
        tokio::time::timeout(BRIDGE_INIT_TAG_TIMEOUT, client_read.read_exact(&mut init_tag))
            .await
            .map_err(|_| "Timed out reading Abridged init byte.".to_string())?
            .map_err(|e| format!("Failed reading Abridged init byte: {e}"))?;
        if init_tag[0] != 0xef {
            return Err(format!(
                "Expected Abridged init byte 0xef from grammers, got 0x{:02x}.",
                init_tag[0]
            ));
        }
        let (header, enc, dec) = init_mtproxy_obfuscated_header(&secret, dc_id as i16)?;
        proxy_write.write_all_and_flush(&header).await?;
        (Some(enc), Some(dec))
    } else {
        (None, None)
    };

    let uplink = async move {
        let mut buf = vec![0u8; RELAY_BUF_BYTES];
        loop {
            let n = match client_read.read(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            if let Some(enc) = encryptor.as_mut() {
                enc.apply_keystream(&mut buf[..n]);
            }
            if proxy_write.write_all_and_flush(&buf[..n]).await.is_err() {
                break;
            }
        }
        proxy_write.shutdown().await;
    };

    let downlink = async move {
        let mut buf = vec![0u8; RELAY_BUF_BYTES];
        loop {
            let n = match proxy_read.read_chunk(&mut buf).await {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => break,
            };
            if let Some(dec) = decryptor.as_mut() {
                dec.apply_keystream(&mut buf[..n]);
            }
            if client_write.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
        let _ = client_write.shutdown().await;
    };

    tokio::select! {
        _ = uplink => {}
        _ = downlink => {}
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mtproxy_obfuscated_header_avoids_forbidden_prefixes_and_sets_dc_roundtrip() {
        let secret = [0x42u8; 16];
        let (header, _enc, _dec) = init_mtproxy_obfuscated_header(&secret, 4).expect("header");
        assert_ne!(header[0], 0xef);
        assert_ne!(&header[4..8], &[0, 0, 0, 0]);

        // Re-derive the server-side decryptor from the transmitted bytes [8..56] + secret
        // and confirm bytes [56..62] decrypt to ABRIDGED_TAG + DC 4 LE.
        let mut enc_in = [0u8; 48];
        enc_in[..32].copy_from_slice(&header[8..40]);
        enc_in[32..48].copy_from_slice(&secret);
        let key: [u8; 32] = Sha256::digest(enc_in).into();
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&header[40..56]);
        let mut server_dec = Aes256Ctr::new(&key.into(), &iv.into());

        let mut plain = header;
        server_dec.apply_keystream(&mut plain);
        assert_eq!(&plain[56..60], &ABRIDGED_TAG);
        assert_eq!(i16::from_le_bytes([plain[60], plain[61]]), 4);
    }

    #[tokio::test]
    async fn direct_bridge_relays_tcp_echo_end_to_end() {
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_addr = echo.local_addr().unwrap();
        let server_task = tokio::spawn(async move {
            let (mut sock, _) = echo.accept().await.unwrap();
            let mut buf = [0u8; 16];
            let n = sock.read(&mut buf).await.unwrap();
            sock.write_all(&buf[..n]).await.unwrap();
        });

        let mut bridge = ProxyBridge::new(ProxySettings {
            enabled: true,
            proxy_type: ProxyType::Direct,
            ..Default::default()
        });
        let local = bridge
            .bind_dc(4, echo_addr.ip().to_string(), echo_addr.port())
            .await
            .unwrap();

        let mut client = TcpStream::connect(local).await.unwrap();
        client.write_all(b"ping-m0").await.unwrap();
        let mut out = [0u8; 7];
        client.read_exact(&mut out).await.unwrap();
        assert_eq!(&out, b"ping-m0");

        server_task.await.unwrap();
    }

    #[tokio::test]
    async fn mtproxy_bridge_strips_abridged_tag_and_encrypts_stream() {
        let secret = [0x11u8; 16];
        let fake_proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_addr = fake_proxy.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (mut sock, _) = fake_proxy.accept().await.unwrap();
            // 1. Receive 64-byte MTProxy Obfuscated2 header
            let mut hdr = [0u8; 64];
            sock.read_exact(&mut hdr).await.unwrap();

            // 2. Derive server-side decryption (client->server) & encryption (server->client)
            let mut enc_in = [0u8; 48];
            enc_in[..32].copy_from_slice(&hdr[8..40]);
            enc_in[32..48].copy_from_slice(&secret);
            let c2s_key: [u8; 32] = Sha256::digest(enc_in).into();
            let mut c2s_iv = [0u8; 16];
            c2s_iv.copy_from_slice(&hdr[40..56]);
            let mut c2s_dec = Aes256Ctr::new(&c2s_key.into(), &c2s_iv.into());

            let mut rev = hdr[8..56].to_vec();
            rev.reverse();
            let mut dec_in = [0u8; 48];
            dec_in[..32].copy_from_slice(&rev[..32]);
            dec_in[32..48].copy_from_slice(&secret);
            let s2c_key: [u8; 32] = Sha256::digest(dec_in).into();
            let mut s2c_iv = [0u8; 16];
            s2c_iv.copy_from_slice(&rev[32..48]);
            let mut s2c_enc = Aes256Ctr::new(&s2c_key.into(), &s2c_iv.into());

            let mut plain_hdr = hdr;
            c2s_dec.apply_keystream(&mut plain_hdr);
            assert_eq!(&plain_hdr[56..60], &ABRIDGED_TAG);
            assert_eq!(i16::from_le_bytes([plain_hdr[60], plain_hdr[61]]), 4);

            // 3. Read encrypted payload (0xef byte was stripped by bridge) and echo back encrypted
            let mut payload = [0u8; 4];
            sock.read_exact(&mut payload).await.unwrap();
            c2s_dec.apply_keystream(&mut payload);
            assert_eq!(&payload, b"test");

            let mut reply = *b"pong";
            s2c_enc.apply_keystream(&mut reply);
            sock.write_all(&reply).await.unwrap();
        });

        let mut bridge = ProxyBridge::new(ProxySettings {
            enabled: true,
            proxy_type: ProxyType::Mtproxy,
            host: proxy_addr.ip().to_string(),
            port: proxy_addr.port(),
            secret: "11".repeat(16),
            ..Default::default()
        });
        let local = bridge.bind_dc(4, "149.154.167.91".to_string(), 443).await.unwrap();

        let mut client = TcpStream::connect(local).await.unwrap();
        // Send grammers's Abridged init byte + first payload together in one write
        client.write_all(b"\xef\x74\x65\x73\x74").await.unwrap();
        let mut resp = [0u8; 4];
        client.read_exact(&mut resp).await.unwrap();
        assert_eq!(&resp, b"pong");

        server_task.await.unwrap();
    }

    #[test]
    fn plain_obfuscated_header_and_dc_wss_host_roundtrip() {
        assert_eq!(dc_wss_host(1), Some("pluto.web.telegram.org"));
        assert_eq!(dc_wss_host(2), Some("venus.web.telegram.org"));
        assert_eq!(dc_wss_host(3), Some("aurora.web.telegram.org"));
        assert_eq!(dc_wss_host(4), Some("vesta.web.telegram.org"));
        assert_eq!(dc_wss_host(5), Some("flora.web.telegram.org"));
        assert_eq!(dc_wss_host(99), None);

        let (header, _enc, _dec) = init_plain_obfuscated_header(2).expect("plain header");
        assert_ne!(header[0], 0xef);
        assert_ne!(&header[4..8], &[0, 0, 0, 0]);

        let mut key = [0u8; 32];
        key.copy_from_slice(&header[8..40]);
        let mut iv = [0u8; 16];
        iv.copy_from_slice(&header[40..56]);
        let mut server_dec = Aes256Ctr::new(&key.into(), &iv.into());
        let mut plain = header;
        server_dec.apply_keystream(&mut plain);
        assert_eq!(&plain[56..60], &ABRIDGED_TAG);
        assert_eq!(i16::from_le_bytes([plain[60], plain[61]]), 2);
    }

    #[tokio::test]
    #[allow(clippy::result_large_err)]
    async fn wss_bridge_strips_abridged_tag_and_relays_binary_frames() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ws_addr = listener.local_addr().unwrap();

        let server_task = tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            let mut proto_ok = false;
            let ws = tokio_tungstenite::accept_hdr_async(
                sock,
                |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    if let Some(val) = req.headers().get("Sec-WebSocket-Protocol") {
                        if val == "binary" {
                            proto_ok = true;
                            resp.headers_mut().insert(
                                "Sec-WebSocket-Protocol",
                                HeaderValue::from_static("binary"),
                            );
                        }
                    }
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            assert!(proto_ok, "WSS handshake must request Sec-WebSocket-Protocol: binary");

            let (mut tx, mut rx) = ws.split();
            let Message::Binary(hdr_bytes) = rx.next().await.unwrap().unwrap() else {
                panic!("expected binary header frame");
            };
            assert_eq!(hdr_bytes.len(), 64);

            let mut c2s_key = [0u8; 32];
            c2s_key.copy_from_slice(&hdr_bytes[8..40]);
            let mut c2s_iv = [0u8; 16];
            c2s_iv.copy_from_slice(&hdr_bytes[40..56]);
            let mut c2s_dec = Aes256Ctr::new(&c2s_key.into(), &c2s_iv.into());

            let mut rev = hdr_bytes[8..56].to_vec();
            rev.reverse();
            let mut s2c_key = [0u8; 32];
            s2c_key.copy_from_slice(&rev[..32]);
            let mut s2c_iv = [0u8; 16];
            s2c_iv.copy_from_slice(&rev[32..48]);
            let mut s2c_enc = Aes256Ctr::new(&s2c_key.into(), &s2c_iv.into());

            let mut plain_hdr = hdr_bytes.to_vec();
            c2s_dec.apply_keystream(&mut plain_hdr);
            assert_eq!(&plain_hdr[56..60], &ABRIDGED_TAG);
            assert_eq!(i16::from_le_bytes([plain_hdr[60], plain_hdr[61]]), 2);

            let Message::Binary(payload) = rx.next().await.unwrap().unwrap() else {
                panic!("expected binary payload frame");
            };
            let mut dec_payload = payload.to_vec();
            c2s_dec.apply_keystream(&mut dec_payload);
            assert_eq!(&dec_payload, b"hello");

            let mut reply = *b"world";
            s2c_enc.apply_keystream(&mut reply);
            tx.send(Message::Binary(reply.to_vec().into()))
                .await
                .unwrap();
        });

        let mut bridge = ProxyBridge::new_wss_with_url(format!("ws://{ws_addr}/apiws"));
        let local = bridge.bind_dc(2, "149.154.167.51".to_string(), 443).await.unwrap();

        let mut client = TcpStream::connect(local).await.unwrap();
        client.write_all(b"\xefhello").await.unwrap();
        let mut resp = [0u8; 5];
        client.read_exact(&mut resp).await.unwrap();
        assert_eq!(&resp, b"world");

        server_task.await.unwrap();
    }
}
