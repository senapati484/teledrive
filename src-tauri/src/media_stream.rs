use serde::Serialize;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Semaphore};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 16 * 1024;
const STREAM_CHANNEL_CAPACITY: usize = 4;
const MAX_MEDIA_CHUNK_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONCURRENT_STREAMS: usize = 16;
const MAX_REGISTERED_STREAMS: usize = 128;
const STREAM_TTL: Duration = Duration::from_secs(12 * 3600);
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(15);
const SOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const CHUNK_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RegisteredMediaStream {
    pub stream_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RangeRequestPayload {
    request_id: String,
    stream_id: String,
    start: u64,
    end: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RangeCancelPayload {
    request_id: String,
}

#[derive(Clone)]
struct StreamEntry {
    token: String,
    total_size: u64,
    mime: String,
    created_at: std::time::Instant,
    #[cfg(feature = "native-mtproto")]
    native: Option<Arc<crate::mtproto::download::NativeStreamSource>>,
}

enum StreamChunk {
    Data(Vec<u8>),
    Done,
    Error,
}

struct PendingRequest {
    stream_id: String,
    tx: mpsc::Sender<StreamChunk>,
    cancel_tx: watch::Sender<bool>,
}

struct MediaStreamRegistry {
    app: AppHandle,
    port: u16,
    streams: Mutex<HashMap<String, StreamEntry>>,
    pending: Mutex<HashMap<String, PendingRequest>>,
    native_cancels: Mutex<HashMap<String, Vec<watch::Sender<bool>>>>,
}

static REGISTRY: tokio::sync::OnceCell<Arc<MediaStreamRegistry>> =
    tokio::sync::OnceCell::const_new();

fn current_registry() -> Option<Arc<MediaStreamRegistry>> {
    REGISTRY.get().cloned()
}

fn random_hex(num_bytes: usize) -> Result<String, String> {
    let mut buf = vec![0u8; num_bytes];
    getrandom::fill(&mut buf).map_err(|e| format!("CSPRNG error: {e}"))?;
    let mut out = String::with_capacity(num_bytes * 2);
    for b in buf {
        use std::fmt::Write;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn constant_time_eq(a: &str, b: &str) -> bool {
    use sha2::{Digest, Sha256};
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    let mut diff: u8 = 0;
    for (x, y) in ha.iter().zip(hb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn sanitize_url_filename(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .take(96)
        .collect();
    if cleaned.is_empty() {
        "media.bin".to_string()
    } else {
        cleaned
    }
}

fn sanitize_mime(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.contains('\r')
        || trimmed.contains('\n')
        || trimmed.len() > 128
    {
        "application/octet-stream".to_string()
    } else {
        trimmed.to_string()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum RangeParseResult {
    Full,
    Partial { start: u64, end: u64 },
    Invalid,
}

pub(crate) fn parse_range_header(header: Option<&str>, total_size: u64) -> RangeParseResult {
    let Some(raw) = header else {
        return RangeParseResult::Full;
    };
    let trimmed = raw.trim();
    let Some(spec) = trimmed.strip_prefix("bytes=") else {
        return RangeParseResult::Invalid;
    };
    if spec.contains(',') || total_size == 0 {
        return RangeParseResult::Invalid;
    }
    let Some((start_str, end_str)) = spec.split_once('-') else {
        return RangeParseResult::Invalid;
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if start_str.is_empty() {
        // Suffix range: bytes=-N
        let Ok(suffix) = end_str.parse::<u64>() else {
            return RangeParseResult::Invalid;
        };
        if suffix == 0 {
            return RangeParseResult::Invalid;
        }
        let start = total_size.saturating_sub(suffix);
        return RangeParseResult::Partial {
            start,
            end: total_size - 1,
        };
    }

    let Ok(start) = start_str.parse::<u64>() else {
        return RangeParseResult::Invalid;
    };
    if start >= total_size {
        return RangeParseResult::Invalid;
    }

    if end_str.is_empty() {
        return RangeParseResult::Partial {
            start,
            end: total_size - 1,
        };
    }

    let Ok(raw_end) = end_str.parse::<u64>() else {
        return RangeParseResult::Invalid;
    };
    if raw_end < start {
        return RangeParseResult::Invalid;
    }
    RangeParseResult::Partial {
        start,
        end: raw_end.min(total_size - 1),
    }
}

async fn ensure_server(app: &AppHandle) -> Result<Arc<MediaStreamRegistry>, String> {
    if let Some(existing) = current_registry() {
        return Ok(existing);
    }
    let app = app.clone();
    REGISTRY
        .get_or_try_init(|| async move {
            let listener = TcpListener::bind("127.0.0.1:0")
                .await
                .map_err(|e| format!("Failed to bind loopback media stream port: {e}"))?;
            let port = listener
                .local_addr()
                .map_err(|e| format!("Failed to read media stream address: {e}"))?
                .port();

            let registry = Arc::new(MediaStreamRegistry {
                app,
                port,
                streams: Mutex::new(HashMap::new()),
                pending: Mutex::new(HashMap::new()),
                native_cancels: Mutex::new(HashMap::new()),
            });

            let accept_registry = registry.clone();
            let conn_semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_STREAMS));
            tauri::async_runtime::spawn(async move {
                loop {
                    let (socket, _) = match listener.accept().await {
                        Ok(pair) => pair,
                        Err(err) => {
                            eprintln!("[media_stream] accept error (retrying): {err}");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                            continue;
                        }
                    };
                    let _ = socket.set_nodelay(true);
                    let Ok(permit) = conn_semaphore.clone().try_acquire_owned() else {
                        drop(socket);
                        continue;
                    };
                    let conn_registry = accept_registry.clone();
                    tauri::async_runtime::spawn(async move {
                        let _permit = permit;
                        let _ = handle_connection(socket, conn_registry).await;
                    });
                }
            });

            Ok::<Arc<MediaStreamRegistry>, String>(registry)
        })
        .await
        .cloned()
}

async fn read_http_headers(socket: &mut TcpStream) -> Result<Vec<u8>, String> {
    let mut buf = Vec::with_capacity(1024);
    let mut temp = [0u8; 1024];
    let deadline = tokio::time::Instant::now() + HEADER_READ_TIMEOUT;
    loop {
        let prev_len = buf.len();
        let n = tokio::time::timeout_at(deadline, socket.read(&mut temp))
            .await
            .map_err(|_| "header read timeout".to_string())?
            .map_err(|e| format!("read error: {e}"))?;
        if n == 0 {
            return Err("unexpected EOF".to_string());
        }
        buf.extend_from_slice(&temp[..n]);
        let scan_start = prev_len.saturating_sub(3);
        if buf[scan_start..].windows(4).any(|w| w == b"\r\n\r\n") {
            return Ok(buf);
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err("headers too large".to_string());
        }
    }
}

async fn write_simple_response(
    socket: &mut TcpStream,
    status: &str,
    extra_headers: &str,
    body: &[u8],
) -> Result<(), String> {
    let header = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\
         {extra_headers}\r\n",
        body.len()
    );
    tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.write_all(header.as_bytes()))
        .await
        .map_err(|_| "write header timeout".to_string())?
        .map_err(|e| format!("write header error: {e}"))?;
    if !body.is_empty() {
        tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.write_all(body))
            .await
            .map_err(|_| "write body timeout".to_string())?
            .map_err(|e| format!("write body error: {e}"))?;
    }
    let _ = tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.flush()).await;
    Ok(())
}

fn cors_headers_for_origin(origin: Option<&str>) -> String {
    let allowed = origin.filter(|raw| {
        matches!(
            *raw,
            "tauri://localhost" | "http://tauri.localhost" | "https://tauri.localhost"
        ) || (cfg!(debug_assertions)
            && matches!(*raw, "http://localhost:1420" | "http://127.0.0.1:1420"))
    });
    let mut out = String::from(
        "Access-Control-Allow-Methods: GET, HEAD, OPTIONS\r\n\
         Access-Control-Allow-Headers: Range\r\n\
         Access-Control-Expose-Headers: Accept-Ranges, Content-Range, Content-Length\r\n\
         Referrer-Policy: no-referrer\r\n\
         Content-Security-Policy: sandbox\r\n",
    );
    if let Some(o) = allowed {
        out.push_str("Access-Control-Allow-Origin: ");
        out.push_str(o);
        out.push_str("\r\nVary: Origin\r\n");
    }
    out
}

fn is_valid_loopback_host(host: Option<&str>, port: u16) -> bool {
    let Some(raw) = host else {
        return true;
    };
    let expected_ip = format!("127.0.0.1:{port}");
    let expected_lh = format!("localhost:{port}");
    raw.eq_ignore_ascii_case(&expected_ip) || raw.eq_ignore_ascii_case(&expected_lh)
}

fn is_active_mime(mime: &str) -> bool {
    let lower = mime.to_ascii_lowercase();
    lower.starts_with("text/html")
        || lower.starts_with("image/svg+xml")
        || lower.starts_with("application/xhtml+xml")
        || lower.starts_with("text/xml")
}

fn is_preflight_method(method: &str) -> bool {
    method == "OPTIONS"
}

async fn handle_connection(
    mut socket: TcpStream,
    registry: Arc<MediaStreamRegistry>,
) -> Result<(), String> {
    let raw = read_http_headers(&mut socket).await?;
    let text = String::from_utf8_lossy(&raw);
    let mut lines = text.split("\r\n");
    let request_line = lines.next().unwrap_or("");
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");

    let mut range_header: Option<&str> = None;
    let mut origin_header: Option<&str> = None;
    let mut host_header: Option<&str> = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            let key = k.trim();
            let val = v.trim();
            if key.eq_ignore_ascii_case("range") {
                range_header = Some(val);
            } else if key.eq_ignore_ascii_case("origin") {
                origin_header = Some(val);
            } else if key.eq_ignore_ascii_case("host") {
                host_header = Some(val);
            }
        }
    }

    let cors_headers = cors_headers_for_origin(origin_header);
    if !is_valid_loopback_host(host_header, registry.port) {
        return write_simple_response(&mut socket, "403 Forbidden", &cors_headers, b"").await;
    }

    if is_preflight_method(method) {
        let extra = format!("{cors_headers}Access-Control-Max-Age: 600\r\n");
        return write_simple_response(&mut socket, "204 No Content", &extra, b"").await;
    }

    if method != "GET" && method != "HEAD" {
        return write_simple_response(
            &mut socket,
            "405 Method Not Allowed",
            &cors_headers,
            b"",
        )
        .await;
    }

    let path_only = target.split('?').next().unwrap_or("");
    let mut segs = path_only.trim_start_matches('/').splitn(3, '/');
    let prefix = segs.next().unwrap_or("");
    let token = segs.next().unwrap_or("");
    if prefix != "stream" || token.is_empty() {
        return write_simple_response(&mut socket, "404 Not Found", &cors_headers, b"").await;
    }

    let entry = {
        let mut map = registry.streams.lock().map_err(|_| "lock poisoned")?;
        map.retain(|_, v| v.created_at.elapsed() < STREAM_TTL);
        map.iter()
            .find(|(_, v)| constant_time_eq(&v.token, token))
            .map(|(id, v)| (id.clone(), v.clone()))
    };

    let Some((stream_id, stream)) = entry else {
        return write_simple_response(&mut socket, "404 Not Found", &cors_headers, b"").await;
    };

    let total = stream.total_size;
    let disposition = if is_active_mime(&stream.mime) {
        "Content-Disposition: attachment\r\n"
    } else {
        ""
    };
    let (status, start, end, is_partial) = match parse_range_header(range_header, total) {
        RangeParseResult::Full => {
            if total == 0 {
                let extra = format!(
                    "Content-Type: {}\r\nAccept-Ranges: bytes\r\n{disposition}{cors_headers}",
                    stream.mime
                );
                return write_simple_response(&mut socket, "200 OK", &extra, b"").await;
            }
            ("200 OK", 0, total - 1, false)
        }
        RangeParseResult::Partial { start, end } => ("206 Partial Content", start, end, true),
        RangeParseResult::Invalid => {
            let extra = format!("{cors_headers}Content-Range: bytes */{total}\r\n");
            return write_simple_response(
                &mut socket,
                "416 Range Not Satisfiable",
                &extra,
                b"",
            )
            .await;
        }
    };

    let content_len = end.saturating_sub(start).saturating_add(1);
    let mut headers = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {}\r\n\
         Content-Length: {content_len}\r\n\
         Accept-Ranges: bytes\r\n\
         Cache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\n\
         {disposition}{cors_headers}\
         Connection: close\r\n",
        stream.mime
    );
    if is_partial {
        headers.push_str(&format!("Content-Range: bytes {start}-{end}/{total}\r\n"));
    }
    headers.push_str("\r\n");

    tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.write_all(headers.as_bytes()))
        .await
        .map_err(|_| "write headers timeout".to_string())?
        .map_err(|e| format!("write headers failed: {e}"))?;
    let _ = tokio::time::timeout(SOCKET_WRITE_TIMEOUT, socket.flush()).await;

    if method == "HEAD" {
        return Ok(());
    }

    #[cfg(feature = "native-mtproto")]
    if let Some(native_source) = stream.native.clone() {
        return serve_native_stream_range(&mut socket, &registry, &stream_id, native_source, start, end).await;
    }

    let request_id = random_hex(12)?;
    let (tx, mut rx) = mpsc::channel::<StreamChunk>(STREAM_CHANNEL_CAPACITY);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    {
        let mut pending = registry.pending.lock().map_err(|_| "lock poisoned")?;
        pending.insert(
            request_id.clone(),
            PendingRequest {
                stream_id: stream_id.clone(),
                tx,
                cancel_tx,
            },
        );
    }

    let _ = registry.app.emit(
        "teledrive-media-range-request",
        RangeRequestPayload {
            request_id: request_id.clone(),
            stream_id,
            start,
            end,
        },
    );

    let mut aborted = false;
    let mut last_activity = tokio::time::Instant::now();
    loop {
        let next_chunk = match tokio::time::timeout(Duration::from_millis(250), rx.recv()).await {
            Ok(chunk) => chunk,
            Err(_) => {
                if *cancel_rx.borrow() {
                    aborted = true;
                    break;
                }
                if last_activity.elapsed() >= CHUNK_IDLE_TIMEOUT {
                    aborted = true;
                    break;
                }
                continue;
            }
        };

        last_activity = tokio::time::Instant::now();
        let Some(chunk) = next_chunk else {
            break;
        };
        match chunk {
            StreamChunk::Data(bytes) => {
                if !bytes.is_empty() {
                    let write_res = tokio::time::timeout(
                        SOCKET_WRITE_TIMEOUT,
                        socket.write_all(&bytes),
                    )
                    .await;
                    if !matches!(write_res, Ok(Ok(()))) {
                        aborted = true;
                        break;
                    }
                }
            }
            StreamChunk::Done => break,
            StreamChunk::Error => {
                aborted = true;
                break;
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.flush()).await;

    if let Ok(mut pending) = registry.pending.lock() {
        pending.remove(&request_id);
    }
    if aborted {
        let _ = registry.app.emit(
            "teledrive-media-range-cancel",
            RangeCancelPayload { request_id },
        );
    }

    Ok(())
}

#[tauri::command]
pub async fn register_media_stream(
    app: AppHandle,
    total_size: u64,
    mime: String,
    file_name: String,
) -> Result<RegisteredMediaStream, String> {
    let registry = ensure_server(&app).await?;
    let stream_id = random_hex(12)?;
    let token = random_hex(32)?;
    let safe_name = sanitize_url_filename(&file_name);
    let safe_mime = sanitize_mime(&mime);

    {
        let mut streams = registry.streams.lock().map_err(|_| "lock poisoned")?;
        streams.retain(|_, v| v.created_at.elapsed() < STREAM_TTL);
        if streams.len() >= MAX_REGISTERED_STREAMS {
            if let Some(oldest_key) = streams
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                streams.remove(&oldest_key);
            }
        }
        streams.insert(
            stream_id.clone(),
            StreamEntry {
                token: token.clone(),
                total_size,
                mime: safe_mime,
                created_at: std::time::Instant::now(),
                #[cfg(feature = "native-mtproto")]
                native: None,
            },
        );
    }

    let url = format!("http://127.0.0.1:{}/stream/{token}/{safe_name}", registry.port);
    Ok(RegisteredMediaStream { stream_id, url })
}

#[cfg(feature = "native-mtproto")]
async fn serve_native_stream_range(
    socket: &mut TcpStream,
    registry: &Arc<MediaStreamRegistry>,
    stream_id: &str,
    source: Arc<crate::mtproto::download::NativeStreamSource>,
    start: u64,
    end: u64,
) -> Result<(), String> {
    let (tx, mut rx) = mpsc::channel::<StreamChunk>(STREAM_CHANNEL_CAPACITY);
    let (cancel_tx, cancel_rx) = watch::channel(false);
    if let Ok(mut map) = registry.native_cancels.lock() {
        map.entry(stream_id.to_string())
            .or_default()
            .push(cancel_tx.clone());
    }

    struct NativeRangeGuard<'a> {
        registry: &'a MediaStreamRegistry,
        stream_id: &'a str,
        cancel_tx: watch::Sender<bool>,
        producer: Option<tokio::task::JoinHandle<()>>,
    }

    impl Drop for NativeRangeGuard<'_> {
        fn drop(&mut self) {
            let _ = self.cancel_tx.send(true);
            if let Some(producer) = self.producer.take() {
                producer.abort();
            }
            if let Ok(mut map) = self.registry.native_cancels.lock() {
                if let Some(list) = map.get_mut(self.stream_id) {
                    list.retain(|tx| !tx.same_channel(&self.cancel_tx));
                    if list.is_empty() {
                        map.remove(self.stream_id);
                    }
                }
            }
        }
    }

    let mut guard = NativeRangeGuard {
        registry,
        stream_id,
        cancel_tx,
        producer: None,
    };

    let producer = tokio::spawn(async move {
        let mut segments = match source.segments().await {
            Ok(s) => s,
            Err(err) => {
                eprintln!("[media_stream] native resolve segments failed ({start}-{end}): {err}");
                let _ = tx.send(StreamChunk::Error).await;
                return;
            }
        };
        let mut refreshed_once = false;
        let final_res = loop {
            let mut emitted_any = false;
            let tx_sink = tx.clone();
            let cancel_sink = cancel_rx.clone();
            let attempt_res = crate::mtproto::download::stream_plaintext_range(
                &source.runtime,
                &segments,
                source.spec.plain_size,
                source.key.as_ref(),
                start,
                end,
                Some(&cancel_rx),
                |chunk| {
                    emitted_any = true;
                    let tx_inner = tx_sink.clone();
                    let mut cancel_inner = cancel_sink.clone();
                    async move {
                        tokio::select! {
                            biased;
                            _ = cancel_inner.changed() => Err("cancelled".to_string()),
                            res = tx_inner.send(StreamChunk::Data(chunk)) => {
                                res.map_err(|_| "closed".to_string())
                            }
                        }
                    }
                },
            )
            .await;
            drop(cancel_sink);

            let is_stale_ref = attempt_res.as_ref().err().is_some_and(|e| {
                e.contains("FILE_REFERENCE_EXPIRED")
                    || e.contains("FILE_REFERENCE_EMPTY")
                    || e.contains("FILEREF_UPGRADE_NEEDED")
            });
            if is_stale_ref && !refreshed_once && !emitted_any {
                refreshed_once = true;
                match source.refresh_segments().await {
                    Ok(fresh) => {
                        segments = fresh;
                        continue;
                    }
                    Err(refresh_err) => {
                        break Err(refresh_err);
                    }
                }
            }
            break attempt_res;
        };
        match final_res {
            Ok(()) => {
                let _ = tx.send(StreamChunk::Done).await;
            }
            Err(err) => {
                if !matches!(err.as_str(), "cancelled" | "closed" | "Transfer cancelled.") {
                    eprintln!("[media_stream] native stream range failed ({start}-{end}): {err}");
                }
                let _ = tx.send(StreamChunk::Error).await;
            }
        }
    });
    guard.producer = Some(producer);

    let mut last_activity = tokio::time::Instant::now();
    loop {
        let next_chunk = match tokio::time::timeout(Duration::from_millis(500), rx.recv()).await {
            Ok(chunk) => chunk,
            Err(_) => {
                // Do not abort on socket.peek() == Ok(0): AVPlayer / WKWebView may
                // half-close the HTTP/1.1 write side while waiting for Content-Length bytes.
                if last_activity.elapsed() >= CHUNK_IDLE_TIMEOUT {
                    break;
                }
                continue;
            }
        };
        last_activity = tokio::time::Instant::now();
        let Some(chunk) = next_chunk else {
            break;
        };
        match chunk {
            StreamChunk::Data(bytes) => {
                if !bytes.is_empty() {
                    let write_res = tokio::time::timeout(
                        SOCKET_WRITE_TIMEOUT,
                        socket.write_all(&bytes),
                    )
                    .await;
                    if !matches!(write_res, Ok(Ok(()))) {
                        break;
                    }
                }
            }
            StreamChunk::Done | StreamChunk::Error => break,
        }
    }
    // Cancel and abort producer before flushing so upstream transfer stops immediately.
    drop(rx);
    drop(guard);
    let _ = tokio::time::timeout(Duration::from_secs(5), socket.flush()).await;
    Ok(())
}

#[cfg(feature = "native-mtproto")]
pub async fn register_native_media_stream(
    app: &AppHandle,
    total_size: u64,
    mime: String,
    file_name: String,
    source: Arc<crate::mtproto::download::NativeStreamSource>,
) -> Result<RegisteredMediaStream, String> {
    let registry = ensure_server(app).await?;
    let stream_id = random_hex(12)?;
    let token = random_hex(32)?;
    let safe_name = sanitize_url_filename(&file_name);
    let safe_mime = sanitize_mime(&mime);

    {
        let mut streams = registry.streams.lock().map_err(|_| "lock poisoned")?;
        streams.retain(|_, v| v.created_at.elapsed() < STREAM_TTL);
        if streams.len() >= MAX_REGISTERED_STREAMS {
            if let Some(oldest_key) = streams
                .iter()
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
            {
                streams.remove(&oldest_key);
            }
        }
        streams.insert(
            stream_id.clone(),
            StreamEntry {
                token: token.clone(),
                total_size,
                mime: safe_mime,
                created_at: std::time::Instant::now(),
                native: Some(source),
            },
        );
    }

    let url = format!("http://127.0.0.1:{}/stream/{token}/{safe_name}", registry.port);
    Ok(RegisteredMediaStream { stream_id, url })
}

#[tauri::command]
pub async fn unregister_media_stream(stream_id: String) -> Result<(), String> {
    let Some(registry) = current_registry() else {
        return Ok(());
    };

    if let Ok(mut streams) = registry.streams.lock() {
        streams.remove(&stream_id);
    }
    if let Ok(mut cancels) = registry.native_cancels.lock() {
        if let Some(list) = cancels.remove(&stream_id) {
            for tx in list {
                let _ = tx.send(true);
            }
        }
    }

    let cancelled_ids: Vec<(String, mpsc::Sender<StreamChunk>, watch::Sender<bool>)> = registry
        .pending
        .lock()
        .map(|mut map| {
            let ids: Vec<String> = map
                .iter()
                .filter(|(_, p)| p.stream_id == stream_id)
                .map(|(k, _)| k.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| map.remove(&id).map(|p| (id, p.tx, p.cancel_tx)))
                .collect()
        })
        .unwrap_or_default();

    for (request_id, tx, cancel_tx) in cancelled_ids {
        let _ = cancel_tx.send(true);
        let _ = tx.try_send(StreamChunk::Error);
        let _ = registry.app.emit(
            "teledrive-media-range-cancel",
            RangeCancelPayload { request_id },
        );
    }

    Ok(())
}

fn decode_media_stream_body_with_limit(
    body: &tauri::ipc::InvokeBody,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    match body {
        tauri::ipc::InvokeBody::Raw(raw) => {
            if raw.len() > max_bytes {
                return Err(format!("Media stream chunk too large ({} bytes)", raw.len()));
            }
            Ok(raw.clone())
        }
        tauri::ipc::InvokeBody::Json(serde_json::Value::Array(items)) => {
            if items.len() > max_bytes {
                return Err(format!(
                    "Media stream chunk too large ({} bytes)",
                    items.len()
                ));
            }
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                let byte = item
                    .as_u64()
                    .and_then(|value| u8::try_from(value).ok())
                    .ok_or_else(|| {
                        "Expected byte array payload for push_media_stream_chunk.".to_string()
                    })?;
                out.push(byte);
            }
            Ok(out)
        }
        tauri::ipc::InvokeBody::Json(_) => Err(
            "Expected raw binary payload or byte array for push_media_stream_chunk.".to_string(),
        ),
    }
}

fn decode_media_stream_body(body: &tauri::ipc::InvokeBody) -> Result<Vec<u8>, String> {
    decode_media_stream_body_with_limit(body, MAX_MEDIA_CHUNK_BYTES)
}

#[tauri::command]
pub async fn push_media_stream_chunk(request: tauri::ipc::Request<'_>) -> Result<(), String> {
    let request_id = request
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Missing x-request-id header".to_string())?
        .to_string();
    let done = request
        .headers()
        .get("x-done")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let bytes = decode_media_stream_body(request.body())?;

    let Some(registry) = current_registry() else {
        return Ok(());
    };
    let sender = registry
        .pending
        .lock()
        .ok()
        .and_then(|m| m.get(&request_id).map(|p| (p.tx.clone(), p.cancel_tx.subscribe())));
    let Some((tx, cancel_rx)) = sender else {
        return Ok(());
    };

    if !bytes.is_empty() {
        let mut pending = Some(StreamChunk::Data(bytes));
        while let Some(chunk) = pending.take() {
            if *cancel_rx.borrow() {
                return Err("client disconnected".to_string());
            }
            match tokio::time::timeout(Duration::from_millis(200), tx.reserve()).await {
                Ok(Ok(permit)) => permit.send(chunk),
                Ok(Err(_)) => return Err("client disconnected".to_string()),
                Err(_) => pending = Some(chunk),
            }
        }
    }
    if done {
        loop {
            if *cancel_rx.borrow() {
                return Ok(());
            }
            match tokio::time::timeout(Duration::from_millis(200), tx.reserve()).await {
                Ok(Ok(permit)) => {
                    permit.send(StreamChunk::Done);
                    break;
                }
                Ok(Err(_)) => break,
                Err(_) => continue,
            }
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn push_media_stream_error(request_id: String, message: String) -> Result<(), String> {
    let _ = &message;
    let Some(registry) = current_registry() else {
        return Ok(());
    };
    let removed = registry
        .pending
        .lock()
        .ok()
        .and_then(|mut map| map.remove(&request_id));
    if let Some(pending) = removed {
        let _ = pending.cancel_tx.send(true);
        let _ = pending.tx.try_send(StreamChunk::Error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_ranges() {
        assert_eq!(parse_range_header(None, 1000), RangeParseResult::Full);
        assert_eq!(
            parse_range_header(Some("bytes=0-1023"), 1000),
            RangeParseResult::Partial { start: 0, end: 999 }
        );
        assert_eq!(
            parse_range_header(Some("bytes=500-"), 1000),
            RangeParseResult::Partial {
                start: 500,
                end: 999
            }
        );
        assert_eq!(
            parse_range_header(Some("bytes=-200"), 1000),
            RangeParseResult::Partial {
                start: 800,
                end: 999
            }
        );
        assert_eq!(
            parse_range_header(Some("bytes=-5000"), 1000),
            RangeParseResult::Partial { start: 0, end: 999 }
        );
    }

    #[test]
    fn rejects_invalid_and_oob_ranges() {
        assert_eq!(
            parse_range_header(Some("bytes=1000-1200"), 1000),
            RangeParseResult::Invalid
        );
        assert_eq!(
            parse_range_header(Some("bytes=200-100"), 1000),
            RangeParseResult::Invalid
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-10,20-30"), 1000),
            RangeParseResult::Invalid
        );
        assert_eq!(
            parse_range_header(Some("items=0-5"), 1000),
            RangeParseResult::Invalid
        );
        assert_eq!(
            parse_range_header(Some("bytes=0-1"), 0),
            RangeParseResult::Invalid
        );
    }

    #[test]
    fn sanitizes_filenames_and_checks_tokens() {
        assert_eq!(sanitize_url_filename("My Movie (4K)!.mp4"), "MyMovie4K.mp4");
        assert_eq!(sanitize_url_filename("///"), "media.bin");
        assert!(constant_time_eq("abc123", "abc123"));
        assert!(!constant_time_eq("abc123", "abc124"));
        assert!(!constant_time_eq("abc", "abcd"));
    }

    #[test]
    fn decodes_raw_and_json_media_stream_bodies_and_enforces_limit() {
        use tauri::ipc::InvokeBody;

        assert_eq!(
            decode_media_stream_body(&InvokeBody::Raw(vec![0, 1, 2, 255])).unwrap(),
            vec![0, 1, 2, 255]
        );
        assert_eq!(
            decode_media_stream_body(&InvokeBody::Json(serde_json::json!([1, 2, 255]))).unwrap(),
            vec![1, 2, 255]
        );
        assert!(
            decode_media_stream_body(&InvokeBody::Json(serde_json::json!([])))
                .unwrap()
                .is_empty()
        );
        assert!(decode_media_stream_body(&InvokeBody::Json(serde_json::json!([256]))).is_err());
        assert!(
            decode_media_stream_body(&InvokeBody::Json(serde_json::json!({"bytes": [1]}))).is_err()
        );
        assert!(
            decode_media_stream_body_with_limit(&InvokeBody::Raw(vec![1, 2, 3, 4]), 3).is_err()
        );
        assert!(
            decode_media_stream_body_with_limit(
                &InvokeBody::Json(serde_json::json!([1, 2, 3, 4])),
                3
            )
            .is_err()
        );
    }

    #[test]
    fn cors_headers_expose_range_metadata_for_pdf_streaming() {
        assert!(is_preflight_method("OPTIONS"));
        assert!(!is_preflight_method("GET"));
        let tauri_cors = cors_headers_for_origin(Some("tauri://localhost"));
        assert!(tauri_cors.contains("Access-Control-Allow-Origin: tauri://localhost"));
        assert!(tauri_cors.contains("Access-Control-Allow-Headers: Range"));
        assert!(tauri_cors.contains("Access-Control-Expose-Headers: Accept-Ranges, Content-Range, Content-Length"));
        assert!(tauri_cors.contains("Content-Security-Policy: sandbox"));
        assert!(tauri_cors.contains("Referrer-Policy: no-referrer"));
        let untrusted = cors_headers_for_origin(Some("https://untrusted.example"));
        assert!(!untrusted.contains("Access-Control-Allow-Origin:"));
        assert!(!untrusted.contains("Access-Control-Allow-Origin: *"));
    }
}
