//! Shared persistent native `grammers-client` runtime so downloads, thumbnails,
//! ZIP exports, and `media_stream.rs` reuse a single pooled session per config.

use std::collections::{HashMap, HashSet};
use std::net::SocketAddrV4;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use grammers_client::Client;
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool, SenderPoolHandle};
use grammers_session::storages::MemorySession;
use grammers_session::types::{DcOption, PeerId, PeerInfo, UpdateState, UpdatesState};
use grammers_session::updates::UpdatesLike;
use grammers_session::{BoxFuture, Session};
use grammers_tl_types as tl;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::mtproto::cooldown::{parse_flood_wait_error, CooldownGate};
use crate::mtproto::proxy_bridge::{self, ProxyBridge};
use crate::mtproto::session;
use crate::proxy::{ProxySettings, ProxyType};

const RUNTIME_RPC_TIMEOUT: Duration = Duration::from_secs(30);

/// Wraps `MemorySession` so `SenderPoolRunner::update_config()` (called on every
/// `InitConnection` / `help.GetConfig`) can NEVER overwrite pinned `ProxyBridge`
/// or WSS `/apiws` loopback endpoints with raw public Telegram IPv4 addresses.
pub(crate) struct PinnedProxySession {
    inner: MemorySession,
    pinned_ipv4: HashMap<i32, SocketAddrV4>,
}

impl PinnedProxySession {
    pub(crate) fn new(session_data: grammers_session::SessionData, pinned_dcs: &[i32]) -> Self {
        let mut pinned = HashMap::new();
        for &dc_id in pinned_dcs {
            if let Some(opt) = session_data.dc_options.get(&dc_id) {
                pinned.insert(dc_id, opt.ipv4);
            }
        }
        Self {
            inner: MemorySession::from(session_data),
            pinned_ipv4: pinned,
        }
    }
}

impl Session for PinnedProxySession {
    type Error = <MemorySession as Session>::Error;

    fn home_dc_id(&self) -> Result<i32, Self::Error> {
        self.inner.home_dc_id()
    }

    fn set_home_dc_id(&self, dc_id: i32) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.set_home_dc_id(dc_id)
    }

    fn dc_option(&self, dc_id: i32) -> Result<Option<DcOption>, Self::Error> {
        let mut opt = self.inner.dc_option(dc_id)?;
        if let Some(ref mut dc_opt) = opt {
            if let Some(&loopback) = self.pinned_ipv4.get(&dc_id) {
                dc_opt.ipv4 = loopback;
            }
        }
        Ok(opt)
    }

    fn set_dc_option(&self, dc_option: &DcOption) -> BoxFuture<'_, Result<(), Self::Error>> {
        let mut patched = dc_option.clone();
        if let Some(&loopback) = self.pinned_ipv4.get(&dc_option.id) {
            patched.ipv4 = loopback;
        }
        Box::pin(async move { self.inner.set_dc_option(&patched).await })
    }

    fn peer(&self, peer: PeerId) -> BoxFuture<'_, Result<Option<PeerInfo>, Self::Error>> {
        self.inner.peer(peer)
    }

    fn cache_peer(&self, peer: PeerInfo) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.cache_peer(peer)
    }

    fn updates_state(&self) -> BoxFuture<'_, Result<UpdatesState, Self::Error>> {
        self.inner.updates_state()
    }

    fn set_update_state(&self, update: UpdateState) -> BoxFuture<'_, Result<(), Self::Error>> {
        self.inner.set_update_state(update)
    }
}

/// Binds a custom proxy bridge when configured, or automatically falls back to
/// `wss://*.web.telegram.org/apiws` when direct TCP port 443 is unreachable.
/// Returns `(bridge, use_abridged_transport, route_label, pinned_dc_ids)`.
pub(crate) async fn prepare_session_bridge(
    session_data: &mut grammers_session::SessionData,
    proxy_settings: &ProxySettings,
    all_dcs: bool,
) -> Result<(Option<ProxyBridge>, bool, String, Vec<i32>), String> {
    let use_proxy = proxy_settings.enabled && proxy_settings.proxy_type != ProxyType::Direct;
    if use_proxy {
        let mut b = ProxyBridge::new(proxy_settings.clone());
        let dc_ids: Vec<i32> = if all_dcs {
            session_data.dc_options.keys().copied().collect()
        } else {
            vec![session_data.home_dc]
        };
        let mut pinned = Vec::new();
        for dc_id in dc_ids {
            if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
                let target_host = dc_opt.ipv4.ip().to_string();
                let target_port = dc_opt.ipv4.port();
                dc_opt.ipv4 = b.bind_dc(dc_id, target_host, target_port).await?;
                pinned.push(dc_id);
            }
        }
        let is_mtproxy = proxy_settings.proxy_type == ProxyType::Mtproxy;
        let label = format!("{:?}", proxy_settings.proxy_type).to_ascii_lowercase();
        return Ok((Some(b), is_mtproxy, label, pinned));
    }

    let tcp_ok = match session_data.dc_options.get(&session_data.home_dc) {
        Some(opt) => proxy_bridge::probe_tcp_reachable(opt.ipv4).await,
        None => true,
    };
    if tcp_ok {
        return Ok((None, false, "direct".to_string(), Vec::new()));
    }

    let mut b = ProxyBridge::new_wss();
    let dc_ids: Vec<i32> = if all_dcs {
        session_data.dc_options.keys().copied().collect()
    } else {
        vec![session_data.home_dc]
    };
    let mut pinned = Vec::new();
    for dc_id in dc_ids {
        if proxy_bridge::dc_wss_host(dc_id).is_none() {
            continue;
        }
        if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
            let target_host = dc_opt.ipv4.ip().to_string();
            let target_port = dc_opt.ipv4.port();
            dc_opt.ipv4 = b.bind_dc(dc_id, target_host, target_port).await?;
            pinned.push(dc_id);
        }
    }
    if !pinned.is_empty() {
        Ok((Some(b), true, "wss".to_string(), pinned))
    } else {
        Ok((None, false, "direct".to_string(), Vec::new()))
    }
}

pub const EVENT_REMOTE_UPDATE: &str = "teledrive-remote-update";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteChannelDelta {
    pub kind: String,
    pub channel_id: String,
}

/// Extracts channel delta events from `grammers` updates, mirroring
/// `extractChannelIdFromUpdate` in `src/lib/sync/realtimeListener.ts`.
pub fn extract_channel_deltas(updates_like: &UpdatesLike) -> Vec<RemoteChannelDelta> {
    let mut out = Vec::new();
    let updates = match updates_like {
        UpdatesLike::Updates(u) => u,
        UpdatesLike::ConnectionClosed => {
            out.push(RemoteChannelDelta {
                kind: "ConnectionClosed".to_string(),
                channel_id: String::new(),
            });
            return out;
        }
        _ => return out,
    };
    let push_msg = |out: &mut Vec<RemoteChannelDelta>, kind: &str, msg: &tl::enums::Message| {
        let peer_opt = match msg {
            tl::enums::Message::Message(m) => Some(&m.peer_id),
            tl::enums::Message::Service(s) => Some(&s.peer_id),
            tl::enums::Message::Empty(_) => None,
        };
        if let Some(tl::enums::Peer::Channel(ch)) = peer_opt {
            out.push(RemoteChannelDelta {
                kind: kind.to_string(),
                channel_id: ch.channel_id.to_string(),
            });
        }
    };
    let push_upd = |out: &mut Vec<RemoteChannelDelta>, upd: &tl::enums::Update| match upd {
        tl::enums::Update::NewChannelMessage(u) => {
            push_msg(out, "UpdateNewChannelMessage", &u.message)
        }
        tl::enums::Update::EditChannelMessage(u) => {
            push_msg(out, "UpdateEditChannelMessage", &u.message)
        }
        tl::enums::Update::DeleteChannelMessages(u) => out.push(RemoteChannelDelta {
            kind: "UpdateDeleteChannelMessages".to_string(),
            channel_id: u.channel_id.to_string(),
        }),
        tl::enums::Update::ChannelTooLong(u) => out.push(RemoteChannelDelta {
            kind: "UpdateChannelTooLong".to_string(),
            channel_id: u.channel_id.to_string(),
        }),
        _ => {}
    };

    match updates {
        tl::enums::Updates::Updates(u) => {
            for upd in &u.updates {
                push_upd(&mut out, upd);
            }
        }
        tl::enums::Updates::Combined(c) => {
            for upd in &c.updates {
                push_upd(&mut out, upd);
            }
        }
        tl::enums::Updates::UpdateShort(s) => push_upd(&mut out, &s.update),
        tl::enums::Updates::TooLong => out.push(RemoteChannelDelta {
            kind: "UpdatesTooLong".to_string(),
            channel_id: String::new(),
        }),
        _ => {}
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct RuntimeKey {
    api_id: i32,
    session_string: String,
    proxy: ProxySettings,
}

fn normalize_proxy_for_key(proxy: &ProxySettings) -> ProxySettings {
    if !proxy.enabled || proxy.proxy_type == ProxyType::Direct {
        return ProxySettings::default();
    }
    proxy.clone()
}

pub struct MtprotoRuntime {
    pub client: Client,
    handle: SenderPoolHandle,
    runner_task: AsyncMutex<Option<JoinHandle<()>>>,
    updates_task: AsyncMutex<Option<JoinHandle<()>>>,
    app_handle: Arc<OnceLock<AppHandle>>,
    _bridge: AsyncMutex<Option<ProxyBridge>>,
    exported_dcs: AsyncMutex<HashSet<i32>>,
    dc_auth_locks: std::sync::Mutex<HashMap<i32, Arc<AsyncMutex<()>>>>,
    pub cooldown: Arc<CooldownGate>,
    home_dc: i32,
    route: String,
}

impl MtprotoRuntime {
    pub fn route(&self) -> &str {
        &self.route
    }

    pub async fn connect(
        api_id: i32,
        session_string: &str,
        proxy_settings: ProxySettings,
        app_handle: Option<AppHandle>,
    ) -> Result<Self, String> {
        let imported = session::decode_gramjs_string_session(session_string)?;
        let mut session_data = session::to_session_data(&imported);
        let home_dc = session_data.home_dc;

        let (bridge, use_abridged, route, pinned_dcs) =
            prepare_session_bridge(&mut session_data, &proxy_settings, true).await?;

        let mem_session = Arc::new(PinnedProxySession::new(session_data, &pinned_dcs));

        let params = ConnectionParams {
            device_model: "TeleDrive Native".to_string(),
            system_version: std::env::consts::OS.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            system_lang_code: "en".to_string(),
            lang_code: "en".to_string(),
            use_ipv6: false,
            // Match PR #309: never sleep silently on FLOOD_WAIT.
            retry_policy: Box::new(NoRetries),
            transport: if use_abridged {
                Box::new(|| Box::new(transport::Abridged::new()))
            } else {
                Box::new(|| Box::new(transport::Full::new()))
            },
            ..Default::default()
        };

        let pool = SenderPool::with_configuration(Arc::clone(&mem_session), api_id, params);
        let handle = pool.handle.thin.clone();
        let client = Client::new(pool.handle);
        let mut updates_rx = pool.updates;
        let app_handle_slot = Arc::new(OnceLock::new());
        if let Some(app) = app_handle {
            let _ = app_handle_slot.set(app);
        }
        let updates_app_slot = Arc::clone(&app_handle_slot);
        let reconnect_client = client.clone();
        let runner_task = tokio::spawn(pool.runner.run());
        let ping_in_flight = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let updates_task = tokio::spawn(async move {
            let mut ping_seq: i64 = 1;
            while let Some(update) = updates_rx.recv().await {
                let deltas = extract_channel_deltas(&update);
                let dropped = deltas.iter().any(|d| d.kind == "ConnectionClosed");
                if let Some(app) = updates_app_slot.get() {
                    for delta in deltas {
                        let _ = app.emit(EVENT_REMOTE_UPDATE, delta);
                    }
                }
                if dropped && !ping_in_flight.swap(true, std::sync::atomic::Ordering::AcqRel) {
                    let c = reconnect_client.clone();
                    let flag = Arc::clone(&ping_in_flight);
                    let pid = ping_seq;
                    ping_seq = ping_seq.wrapping_add(1);
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let _ = tokio::time::timeout(
                            Duration::from_secs(15),
                            c.invoke(&tl::functions::Ping { ping_id: pid }),
                        )
                        .await;
                        flag.store(false, std::sync::atomic::Ordering::Release);
                    });
                }
            }
        });

        Ok(Self {
            client,
            handle,
            runner_task: AsyncMutex::new(Some(runner_task)),
            updates_task: AsyncMutex::new(Some(updates_task)),
            app_handle: app_handle_slot,
            _bridge: AsyncMutex::new(bridge),
            exported_dcs: AsyncMutex::new(HashSet::new()),
            dc_auth_locks: std::sync::Mutex::new(HashMap::new()),
            cooldown: Arc::new(CooldownGate::new()),
            home_dc,
            route,
        })
    }

    fn dc_auth_lock(&self, target_dc: i32) -> Arc<AsyncMutex<()>> {
        let mut map = self.dc_auth_locks.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(
            map.entry(target_dc)
                .or_insert_with(|| Arc::new(AsyncMutex::new(()))),
        )
    }

    /// Invalidates cached DC authorization so the next call re-exports cleanly.
    pub async fn invalidate_dc_auth(&self, target_dc: i32) {
        let mut exported = self.exported_dcs.lock().await;
        exported.remove(&target_dc);
    }

    /// Attaches a Tauri `AppHandle` to an already-connected runtime so realtime
    /// channel deltas start emitting even if `get_or_connect` ran first (e.g.
    /// from `mtproto_m0_smoke_test` during session restore).
    pub fn attach_app_handle(&self, app_handle: AppHandle) {
        let _ = self.app_handle.set(app_handle);
    }

    /// Exports and imports authorization into a media DC once per runtime session,
    /// serialized per target DC with bounded RPC timeouts.
    pub async fn ensure_auth_for_dc(&self, target_dc: i32) -> Result<(), String> {
        if target_dc == self.home_dc {
            return Ok(());
        }
        let dc_lock = self.dc_auth_lock(target_dc);
        let _guard = dc_lock.lock().await;
        if self.exported_dcs.lock().await.contains(&target_dc) {
            return Ok(());
        }
        let tl::enums::auth::ExportedAuthorization::Authorization(auth) =
            tokio::time::timeout(
                RUNTIME_RPC_TIMEOUT,
                self.client
                    .invoke(&tl::functions::auth::ExportAuthorization { dc_id: target_dc }),
            )
            .await
            .map_err(|_| format!("auth.ExportAuthorization({target_dc}) timed out"))?
            .map_err(|e| {
                if let Some(secs) = parse_flood_wait_error(&e) {
                    self.cooldown.record_flood_wait(secs);
                    format!("FLOOD_WAIT_{secs} (auth.ExportAuthorization)")
                } else {
                    format!("auth.ExportAuthorization({target_dc}) failed: {e}")
                }
            })?;

        tokio::time::timeout(
            RUNTIME_RPC_TIMEOUT,
            self.client.invoke_in_dc(
                target_dc,
                &tl::functions::auth::ImportAuthorization {
                    id: auth.id,
                    bytes: auth.bytes,
                },
            ),
        )
        .await
        .map_err(|_| format!("auth.ImportAuthorization({target_dc}) timed out"))?
        .map_err(|e| {
            if let Some(secs) = parse_flood_wait_error(&e) {
                self.cooldown.record_flood_wait(secs);
                format!("FLOOD_WAIT_{secs} (auth.ImportAuthorization)")
            } else {
                format!("auth.ImportAuthorization({target_dc}) failed: {e}")
            }
        })?;

        self.exported_dcs.lock().await.insert(target_dc);
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.handle.quit();
        if let Some(task) = self.updates_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.runner_task.lock().await.take() {
            let abort_handle = task.abort_handle();
            if tokio::time::timeout(Duration::from_secs(3), task)
                .await
                .is_err()
            {
                abort_handle.abort();
            }
        }
        let _ = self._bridge.lock().await.take();
    }
}

struct SharedState {
    key: RuntimeKey,
    runtime: Arc<MtprotoRuntime>,
}

static SHARED: OnceLock<AsyncMutex<Option<SharedState>>> = OnceLock::new();

fn shared_slot() -> &'static AsyncMutex<Option<SharedState>> {
    SHARED.get_or_init(|| AsyncMutex::new(None))
}

/// Returns a shared pooled `MtprotoRuntime`, reconnecting only if credentials or
/// proxy settings changed.
pub async fn get_or_connect(
    api_id: i32,
    session_string: &str,
    proxy_settings: ProxySettings,
) -> Result<Arc<MtprotoRuntime>, String> {
    get_or_connect_with_app(api_id, session_string, proxy_settings, None).await
}

pub async fn get_or_connect_with_app(
    api_id: i32,
    session_string: &str,
    proxy_settings: ProxySettings,
    app_handle: Option<AppHandle>,
) -> Result<Arc<MtprotoRuntime>, String> {
    let key = RuntimeKey {
        api_id,
        session_string: session_string.to_string(),
        proxy: normalize_proxy_for_key(&proxy_settings),
    };
    let mut slot = shared_slot().lock().await;
    if let Some(existing) = slot.as_ref() {
        if existing.key == key {
            if let Some(app) = app_handle {
                existing.runtime.attach_app_handle(app);
            }
            return Ok(Arc::clone(&existing.runtime));
        }
    }
    let old = slot.take();
    if let Some(prev) = old {
        prev.runtime.shutdown().await;
    }
    let rt = Arc::new(
        MtprotoRuntime::connect(api_id, session_string, proxy_settings, app_handle).await?,
    );
    if rt.route() == "wss" {
        eprintln!(
            "[teledrive-mtproto] direct TCP port 443 unreachable; connected via WSS /apiws (DC{})",
            rt.home_dc
        );
    }
    *slot = Some(SharedState {
        key,
        runtime: Arc::clone(&rt),
    });
    Ok(rt)
}

/// Returns the active shared runtime route label (`"direct"`, `"wss"`, `"mtproxy"`, `"socks5"`, `"http"`).
pub async fn active_route() -> Option<String> {
    let slot = shared_slot().lock().await;
    slot.as_ref().map(|s| s.runtime.route().to_string())
}

/// Tears down the shared native runtime cleanly (called on `auth.LogOut`).
pub async fn shutdown_shared() {
    let prev = {
        let mut slot = shared_slot().lock().await;
        slot.take()
    };
    if let Some(state) = prev {
        state.runtime.shutdown().await;
    }
}

/// Tears down the shared native runtime on app exit (called from `RunEvent::Exit`).
pub fn shutdown_shared_sync() {
    if let Some(slot) = SHARED.get() {
        if let Ok(mut guard) = slot.try_lock() {
            if let Some(state) = guard.take() {
                state.runtime.handle.quit();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_channel_deltas_for_delete_and_too_long_updates() {
        let upd = UpdatesLike::Updates(tl::enums::Updates::Updates(tl::types::Updates {
            updates: vec![
                tl::enums::Update::DeleteChannelMessages(tl::types::UpdateDeleteChannelMessages {
                    channel_id: 123456,
                    messages: vec![1, 2],
                    pts: 10,
                    pts_count: 2,
                }),
                tl::enums::Update::ChannelTooLong(tl::types::UpdateChannelTooLong {
                    channel_id: 654321,
                    pts: Some(20),
                }),
            ],
            users: Vec::new(),
            chats: Vec::new(),
            date: 0,
            seq: 0,
        }));
        let deltas = extract_channel_deltas(&upd);
        assert_eq!(
            deltas,
            vec![
                RemoteChannelDelta {
                    kind: "UpdateDeleteChannelMessages".to_string(),
                    channel_id: "123456".to_string(),
                },
                RemoteChannelDelta {
                    kind: "UpdateChannelTooLong".to_string(),
                    channel_id: "654321".to_string(),
                },
            ]
        );
    }

    #[tokio::test]
    async fn pinned_proxy_session_keeps_loopback_ipv4_on_config_update() {
        let loopback = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 41234);
        let public = SocketAddrV4::new(std::net::Ipv4Addr::new(149, 154, 167, 50), 443);
        let mut data = grammers_session::SessionData::default();
        data.home_dc = 2;
        data.dc_options.insert(
            2,
            DcOption {
                id: 2,
                ipv4: loopback,
                ipv6: std::net::SocketAddrV6::new(std::net::Ipv6Addr::UNSPECIFIED, 443, 0, 0),
                auth_key: None,
            },
        );
        let session = PinnedProxySession::new(data, &[2]);
        let key = [7u8; 256];
        session
            .set_dc_option(&DcOption {
                id: 2,
                ipv4: public,
                ipv6: std::net::SocketAddrV6::new(std::net::Ipv6Addr::UNSPECIFIED, 443, 0, 0),
                auth_key: Some(key),
            })
            .await
            .unwrap();
        let after = session.dc_option(2).unwrap().unwrap();
        assert_eq!(after.ipv4, loopback);
        assert_eq!(after.auth_key, Some(key));
    }
}
