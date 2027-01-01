//! Shared persistent native `grammers-client` runtime so downloads, thumbnails,
//! ZIP exports, and `media_stream.rs` reuse a single pooled session per config.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use grammers_client::Client;
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool, SenderPoolHandle};
use grammers_session::storages::MemorySession;
use grammers_session::updates::UpdatesLike;
use grammers_tl_types as tl;
use serde::Serialize;
use tauri::{AppHandle, Emitter};
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::mtproto::proxy_bridge::{self, ProxyBridge};
use crate::mtproto::session;
use crate::proxy::{ProxySettings, ProxyType};

/// Binds a custom proxy bridge when configured, or automatically falls back to
/// `wss://*.web.telegram.org/apiws` when direct TCP port 443 is unreachable.
/// Returns `(bridge, use_abridged_transport, route_label)`.
pub(crate) async fn prepare_session_bridge(
    session_data: &mut grammers_session::SessionData,
    proxy_settings: &ProxySettings,
    all_dcs: bool,
) -> Result<(Option<ProxyBridge>, bool, String), String> {
    let use_proxy = proxy_settings.enabled && proxy_settings.proxy_type != ProxyType::Direct;
    if use_proxy {
        let mut b = ProxyBridge::new(proxy_settings.clone());
        let dc_ids: Vec<i32> = if all_dcs {
            session_data.dc_options.keys().copied().collect()
        } else {
            vec![session_data.home_dc]
        };
        for dc_id in dc_ids {
            if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
                let target_host = dc_opt.ipv4.ip().to_string();
                let target_port = dc_opt.ipv4.port();
                dc_opt.ipv4 = b.bind_dc(dc_id, target_host, target_port).await?;
            }
        }
        let is_mtproxy = proxy_settings.proxy_type == ProxyType::Mtproxy;
        let label = format!("{:?}", proxy_settings.proxy_type).to_ascii_lowercase();
        return Ok((Some(b), is_mtproxy, label));
    }

    let tcp_ok = match session_data.dc_options.get(&session_data.home_dc) {
        Some(opt) => proxy_bridge::probe_tcp_reachable(opt.ipv4).await,
        None => true,
    };
    if tcp_ok {
        return Ok((None, false, "direct".to_string()));
    }

    let mut b = ProxyBridge::new_wss();
    let dc_ids: Vec<i32> = if all_dcs {
        session_data.dc_options.keys().copied().collect()
    } else {
        vec![session_data.home_dc]
    };
    let mut bound_any = false;
    for dc_id in dc_ids {
        if proxy_bridge::dc_wss_host(dc_id).is_none() {
            continue;
        }
        if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
            let target_host = dc_opt.ipv4.ip().to_string();
            let target_port = dc_opt.ipv4.port();
            dc_opt.ipv4 = b.bind_dc(dc_id, target_host, target_port).await?;
            bound_any = true;
        }
    }
    if bound_any {
        Ok((Some(b), true, "wss".to_string()))
    } else {
        Ok((None, false, "direct".to_string()))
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
    let UpdatesLike::Updates(updates) = updates_like else {
        return out;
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

pub struct MtprotoRuntime {
    pub client: Client,
    handle: SenderPoolHandle,
    runner_task: AsyncMutex<Option<JoinHandle<()>>>,
    updates_task: AsyncMutex<Option<JoinHandle<()>>>,
    app_handle: Arc<std::sync::Mutex<Option<AppHandle>>>,
    _bridge: AsyncMutex<Option<ProxyBridge>>,
    exported_dcs: AsyncMutex<HashSet<i32>>,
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

        let (bridge, use_abridged, route) =
            prepare_session_bridge(&mut session_data, &proxy_settings, true).await?;

        let mem_session = Arc::new(MemorySession::from(session_data));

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
        let app_handle_slot = Arc::new(std::sync::Mutex::new(app_handle));
        let updates_app_slot = Arc::clone(&app_handle_slot);
        let runner_task = tokio::spawn(pool.runner.run());
        let updates_task = tokio::spawn(async move {
            while let Some(update) = updates_rx.recv().await {
                let maybe_app = updates_app_slot.lock().ok().and_then(|g| g.clone());
                if let Some(app) = maybe_app.as_ref() {
                    for delta in extract_channel_deltas(&update) {
                        let _ = app.emit(EVENT_REMOTE_UPDATE, delta);
                    }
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
            home_dc,
            route,
        })
    }

    /// Attaches a Tauri `AppHandle` to an already-connected runtime so realtime
    /// channel deltas start emitting even if `get_or_connect` ran first (e.g.
    /// from `mtproto_m0_smoke_test` during session restore).
    pub fn attach_app_handle(&self, app_handle: AppHandle) {
        if let Ok(mut guard) = self.app_handle.lock() {
            if guard.is_none() {
                *guard = Some(app_handle);
            }
        }
    }

    /// Exports and imports authorization into a media DC once per runtime session.
    pub async fn ensure_auth_for_dc(&self, target_dc: i32) -> Result<(), String> {
        if target_dc == self.home_dc {
            return Ok(());
        }
        let mut exported = self.exported_dcs.lock().await;
        if exported.contains(&target_dc) {
            return Ok(());
        }
        let tl::enums::auth::ExportedAuthorization::Authorization(auth) = self
            .client
            .invoke(&tl::functions::auth::ExportAuthorization { dc_id: target_dc })
            .await
            .map_err(|e| format!("auth.ExportAuthorization({target_dc}) failed: {e}"))?;

        self.client
            .invoke_in_dc(
                target_dc,
                &tl::functions::auth::ImportAuthorization {
                    id: auth.id,
                    bytes: auth.bytes,
                },
            )
            .await
            .map_err(|e| format!("auth.ImportAuthorization({target_dc}) failed: {e}"))?;

        exported.insert(target_dc);
        Ok(())
    }

    pub async fn shutdown(&self) {
        self.handle.quit();
        if let Some(task) = self.updates_task.lock().await.take() {
            task.abort();
        }
        if let Some(task) = self.runner_task.lock().await.take() {
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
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
        proxy: proxy_settings.clone(),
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
}
