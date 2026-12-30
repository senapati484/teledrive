//! Shared persistent native `grammers-client` runtime so downloads, thumbnails,
//! ZIP exports, and `media_stream.rs` reuse a single pooled session per config.

use std::collections::HashSet;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use grammers_client::Client;
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool, SenderPoolHandle};
use grammers_session::storages::MemorySession;
use grammers_tl_types as tl;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::mtproto::proxy_bridge::ProxyBridge;
use crate::mtproto::session;
use crate::proxy::{ProxySettings, ProxyType};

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
    _bridge: AsyncMutex<Option<ProxyBridge>>,
    exported_dcs: AsyncMutex<HashSet<i32>>,
    home_dc: i32,
}

impl MtprotoRuntime {
    pub async fn connect(
        api_id: i32,
        session_string: &str,
        proxy_settings: ProxySettings,
    ) -> Result<Self, String> {
        let imported = session::decode_gramjs_string_session(session_string)?;
        let mut session_data = session::to_session_data(&imported);
        let home_dc = session_data.home_dc;

        let use_bridge = proxy_settings.enabled && proxy_settings.proxy_type != ProxyType::Direct;
        let bridge = if use_bridge {
            let mut b = ProxyBridge::new(proxy_settings.clone());
            // Bind loopback listeners for all known production DCs so cross-DC media
            // downloads (`FILE_MIGRATE_X`) stay cleanly tunnelled through `proxy.rs`.
            let dc_ids: Vec<i32> = session_data.dc_options.keys().copied().collect();
            for dc_id in dc_ids {
                if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
                    let target_host = dc_opt.ipv4.ip().to_string();
                    let target_port = dc_opt.ipv4.port();
                    let local_addr = b.bind_dc(dc_id, target_host, target_port).await?;
                    dc_opt.ipv4 = local_addr;
                }
            }
            Some(b)
        } else {
            None
        };

        let mem_session = Arc::new(MemorySession::from(session_data));
        let is_mtproxy = use_bridge && proxy_settings.proxy_type == ProxyType::Mtproxy;

        let params = ConnectionParams {
            device_model: "TeleDrive Native".to_string(),
            system_version: std::env::consts::OS.to_string(),
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            system_lang_code: "en".to_string(),
            lang_code: "en".to_string(),
            use_ipv6: false,
            // Match PR #309: never sleep silently on FLOOD_WAIT.
            retry_policy: Box::new(NoRetries),
            transport: if is_mtproxy {
                Box::new(|| Box::new(transport::Abridged::new()))
            } else {
                Box::new(|| Box::new(transport::Full::new()))
            },
            ..Default::default()
        };

        let pool = SenderPool::with_configuration(Arc::clone(&mem_session), api_id, params);
        let handle = pool.handle.thin.clone();
        let client = Client::new(pool.handle);
        let runner_task = tokio::spawn(pool.runner.run());

        Ok(Self {
            client,
            handle,
            runner_task: AsyncMutex::new(Some(runner_task)),
            _bridge: AsyncMutex::new(bridge),
            exported_dcs: AsyncMutex::new(HashSet::new()),
            home_dc,
        })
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
    let key = RuntimeKey {
        api_id,
        session_string: session_string.to_string(),
        proxy: proxy_settings.clone(),
    };
    let mut slot = shared_slot().lock().await;
    if let Some(existing) = slot.as_ref() {
        if existing.key == key {
            return Ok(Arc::clone(&existing.runtime));
        }
    }
    let old = slot.take();
    if let Some(prev) = old {
        prev.runtime.shutdown().await;
    }
    let rt = Arc::new(MtprotoRuntime::connect(api_id, session_string, proxy_settings).await?);
    *slot = Some(SharedState {
        key,
        runtime: Arc::clone(&rt),
    });
    Ok(rt)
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
