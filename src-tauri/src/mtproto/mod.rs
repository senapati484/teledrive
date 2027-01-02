pub mod auth;
pub mod checkpoints;
pub mod cooldown;
pub mod download;
pub mod gzip_index;
pub mod proxy_bridge;
pub mod rpc;
pub mod runtime;
pub mod session;
pub mod tde1;
pub mod upload;

use std::sync::Arc;
use std::time::{Duration, Instant};

use grammers_client::Client;
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool};
use grammers_tl_types as tl;
use serde::Serialize;
use tauri::Manager;

use crate::proxy::ProxySettings;

const SMOKE_TIMEOUT: Duration = Duration::from_secs(20);

/// Result of the Phase 2 M0 headless native MTProto connectivity smoke test.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MtprotoSmokeResult {
    pub ok: bool,
    pub dc_id: i32,
    pub route: String,
    pub user_id: i64,
    pub username: Option<String>,
    pub display_name: String,
    pub is_premium: bool,
    pub dc_option_count: usize,
    pub latency_ms: u64,
}

/// Connects an existing GramJS/Telethon `StringSession` natively via `grammers-client`
/// (with zero re-login and `NoRetries` so `FLOOD_WAIT` surfaces immediately), runs
/// `help.GetConfig` + `users.GetFullUser`, and tears the pool down cleanly.
pub async fn run_smoke_test(
    api_id: i32,
    session_string: &str,
    proxy_settings: ProxySettings,
) -> Result<MtprotoSmokeResult, String> {
    let started = Instant::now();
    let imported = session::decode_gramjs_string_session(session_string)?;
    let mut session_data = session::to_session_data(&imported);
    let home_dc = session_data.home_dc;

    let (mut bridge, use_abridged, route_label, pinned_dcs) =
        runtime::prepare_session_bridge(&mut session_data, &proxy_settings, false).await?;

    let mem_session = Arc::new(runtime::PinnedProxySession::new(session_data, &pinned_dcs));

    let params = ConnectionParams {
        device_model: "TeleDrive Native M0".to_string(),
        system_version: std::env::consts::OS.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        system_lang_code: "en".to_string(),
        lang_code: "en".to_string(),
        use_ipv6: false,
        // Match PR #309: disable silent FLOOD_WAIT sleeping completely.
        retry_policy: Box::new(NoRetries),
        transport: if use_abridged {
            Box::new(|| Box::new(transport::Abridged::new()))
        } else {
            Box::new(|| Box::new(transport::Full::new()))
        },
        ..Default::default()
    };

    let pool = SenderPool::with_configuration(Arc::clone(&mem_session), api_id, params);
    let handle = pool.handle.clone();
    let client = Client::new(pool.handle);
    let runner_task = tokio::spawn(pool.runner.run());

    let result = tokio::time::timeout(SMOKE_TIMEOUT, async {
        let config_enum = client
            .invoke(&tl::functions::help::GetConfig {})
            .await
            .map_err(|e| format!("help.GetConfig failed: {e}"))?;
        let tl::enums::Config::Config(cfg) = config_enum;

        let full_enum = client
            .invoke(&tl::functions::users::GetFullUser {
                id: tl::enums::InputUser::UserSelf,
            })
            .await
            .map_err(|e| format!("users.GetFullUser failed: {e}"))?;
        let tl::enums::users::UserFull::Full(full) = full_enum;

        let (user_id, username, display_name, is_premium) = full
            .users
            .into_iter()
            .find_map(|u| match u {
                tl::enums::User::User(user) if user.is_self => {
                    let first = user.first_name.unwrap_or_default();
                    let last = user.last_name.unwrap_or_default();
                    let name = format!("{first} {last}").trim().to_string();
                    Some((user.id, user.username, name, user.premium))
                }
                _ => None,
            })
            .ok_or_else(|| "users.GetFullUser response did not contain self user.".to_string())?;

        Ok::<MtprotoSmokeResult, String>(MtprotoSmokeResult {
            ok: true,
            dc_id: home_dc,
            route: route_label,
            user_id,
            username,
            display_name,
            is_premium,
            dc_option_count: cfg.dc_options.len(),
            latency_ms: started.elapsed().as_millis() as u64,
        })
    })
    .await
    .map_err(|_| "Native MTProto M0 smoke test timed out.".to_string());

    handle.quit();
    let abort_handle = runner_task.abort_handle();
    if tokio::time::timeout(Duration::from_secs(3), runner_task)
        .await
        .is_err()
    {
        abort_handle.abort();
    }
    drop(bridge.take());

    result?
}

/// Optional Phase 2 M0 Tauri command (only compiled when `--features native-mtproto` is set).
#[tauri::command]
pub async fn mtproto_m0_smoke_test(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
) -> Result<MtprotoSmokeResult, String> {
    run_smoke_test(api_id, &session_string, proxy_settings).await
}

#[tauri::command]
pub async fn mtproto_download_to_path(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    spec: download::NativeFileSpec,
    dest_path: String,
    transfer_id: Option<String>,
) -> Result<u64, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::ensure_mobile_allowed_path(&app, std::path::Path::new(&dest_path))?;
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    download::download_to_path_tracked(&rt, &spec, &dest_path, Some(&app), transfer_id.as_deref())
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mtproto_download_range_to_path(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    spec: download::NativeFileSpec,
    range_start: u64,
    range_end: u64,
    dest_path: String,
    transfer_id: Option<String>,
) -> Result<u64, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::ensure_mobile_allowed_path(&app, std::path::Path::new(&dest_path))?;
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    download::download_range_to_path_tracked(
        &rt,
        &spec,
        range_start,
        range_end,
        &dest_path,
        Some(&app),
        transfer_id.as_deref(),
    )
    .await
}

#[tauri::command]
pub fn mtproto_download_cancel(transfer_id: String) -> bool {
    download::cancel_download(&transfer_id)
}

#[tauri::command]
pub async fn mtproto_download_prefix(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    spec: download::NativeFileSpec,
    max_bytes: usize,
) -> Result<tauri::ipc::Response, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    let bytes = download::download_prefix(&rt, &spec, max_bytes).await?;
    Ok(tauri::ipc::Response::new(bytes))
}

#[tauri::command]
pub async fn mtproto_fetch_thumbnails(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_ids: Vec<i32>,
) -> Result<Vec<download::ThumbnailBatchItem>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    download::fetch_thumbnail_batch(rt, channel, message_ids).await
}

#[tauri::command]
pub async fn mtproto_zip_download(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    dest_zip_path: String,
    entries: Vec<download::ZipEntrySpec>,
    transfer_id: Option<String>,
) -> Result<u64, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    crate::ensure_mobile_allowed_path(&app, std::path::Path::new(&dest_zip_path))?;
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    download::zip_download_entries_tracked(
        &rt,
        &dest_zip_path,
        &entries,
        Some(&app),
        transfer_id.as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn mtproto_register_native_stream(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    spec: download::NativeFileSpec,
    mime: String,
    file_name: String,
) -> Result<crate::media_stream::RegisteredMediaStream, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    let total_size = spec.plain_size;
    let source = Arc::new(download::NativeStreamSource::new(Arc::clone(&rt), spec)?);
    // Pre-resolve segment locations so the first AVPlayer Range probe responds instantly
    // (and surface missing/inaccessible media errors before returning a dead stream URL).
    let segments = source.segments().await?;
    if let Some(first) = segments.first() {
        let _ = rt.ensure_auth_for_dc(first.dc_id).await;
    }
    crate::media_stream::register_native_media_stream(&app, total_size, mime, file_name, source).await
}

#[tauri::command]
pub async fn mtproto_upload_file(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    request: upload::NativeUploadRequest,
) -> Result<upload::NativeUploadResult, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        crate::ensure_mobile_allowed_path(&app, std::path::Path::new(&request.file_path))?;
        if let Some(thumb) = request.thumb_path.as_deref().filter(|s| !s.is_empty()) {
            crate::ensure_mobile_allowed_path(&app, std::path::Path::new(thumb))?;
        }
    }
    let rt = runtime::get_or_connect_with_app(api_id, &session_string, proxy_settings, Some(app.clone())).await?;
    upload::upload_file_native(&app, rt, request).await
}

#[tauri::command]
pub async fn mtproto_auth_send_code(
    api_id: i32,
    api_hash: String,
    phone: String,
    proxy_settings: ProxySettings,
    logout_tokens: Option<Vec<Vec<u8>>>,
) -> Result<auth::SendCodeOutcome, String> {
    auth::send_code(api_id, api_hash, phone, proxy_settings, logout_tokens).await
}

#[tauri::command]
pub async fn mtproto_auth_resend_code(
    reason: Option<String>,
) -> Result<auth::SendCodeOutcome, String> {
    auth::resend_code(reason).await
}

#[tauri::command]
pub async fn mtproto_auth_sign_in(code: String) -> Result<auth::AuthOutcome, String> {
    auth::sign_in_code(code).await
}

#[tauri::command]
pub async fn mtproto_auth_check_password(password: String) -> Result<auth::AuthOutcome, String> {
    auth::check_password(password).await
}

#[tauri::command]
pub async fn mtproto_auth_export_qr(
    api_id: i32,
    api_hash: String,
    except_ids: Vec<i64>,
    proxy_settings: ProxySettings,
) -> Result<auth::QrLoginStep, String> {
    auth::export_qr_login(api_id, api_hash, except_ids, proxy_settings).await
}

#[tauri::command]
pub async fn mtproto_auth_cancel() {
    auth::cancel_auth().await;
}

#[tauri::command]
pub async fn mtproto_start_realtime_sync(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
) -> Result<(), String> {
    let _ = runtime::get_or_connect_with_app(api_id, &session_string, proxy_settings, Some(app)).await?;
    Ok(())
}

#[tauri::command]
pub async fn mtproto_shutdown() {
    runtime::shutdown_shared().await;
}

#[tauri::command]
pub async fn mtproto_list_channels(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    limit: Option<usize>,
    folder_id: Option<i32>,
) -> Result<Vec<rpc::NativeChannelInfo>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::list_channels(&rt, limit.unwrap_or(100), folder_id).await
}

#[tauri::command]
pub async fn mtproto_create_channel(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    title: String,
    about: String,
    megagroup: Option<bool>,
) -> Result<rpc::NativeChannelInfo, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::create_channel(&rt, title, about, megagroup.unwrap_or(false)).await
}

#[tauri::command]
pub async fn mtproto_resolve_channel(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
) -> Result<rpc::NativeChannelInfo, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::resolve_channel(&rt, &channel).await
}

#[tauri::command]
pub async fn mtproto_resolve_username(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    username: String,
) -> Result<rpc::NativeChannelInfo, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::resolve_username(&rt, &username).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mtproto_clone_messages(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    source_message_ids: Vec<i32>,
    folder_path: String,
    file_name: String,
    encrypted: Option<bool>,
) -> Result<Vec<rpc::NativeClonedSegment>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::clone_messages(
        &rt,
        &channel,
        &source_message_ids,
        &folder_path,
        &file_name,
        encrypted.unwrap_or(false),
    )
    .await
}

#[tauri::command]
pub async fn mtproto_get_messages(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_ids: Vec<i32>,
) -> Result<Vec<rpc::NativeMessageMeta>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::get_messages_by_ids(&rt, &channel, &message_ids).await
}

#[tauri::command]
pub async fn mtproto_get_history(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    offset_id: Option<i32>,
    limit: Option<i32>,
    min_id: Option<i32>,
) -> Result<Vec<rpc::NativeMessageMeta>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::get_history(
        &rt,
        &channel,
        offset_id.unwrap_or(0),
        limit.unwrap_or(100),
        min_id,
    )
    .await
}

#[tauri::command]
pub async fn mtproto_send_text_message(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    text: String,
    silent: Option<bool>,
) -> Result<rpc::NativeSentMessage, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::send_text_message(&rt, &channel, text, silent.unwrap_or(true)).await
}

#[tauri::command]
pub async fn mtproto_edit_text_message(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_id: i32,
    text: String,
) -> Result<rpc::NativeSentMessage, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::edit_text_message(&rt, &channel, message_id, text).await
}

#[tauri::command]
pub async fn mtproto_delete_messages(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_ids: Vec<i32>,
) -> Result<i32, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::delete_messages(&rt, &channel, &message_ids).await
}

#[tauri::command]
pub async fn mtproto_pin_message(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_id: i32,
    unpin: Option<bool>,
) -> Result<(), String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::pin_message(&rt, &channel, message_id, unpin.unwrap_or(false)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mtproto_search_messages(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    query: Option<String>,
    filter: Option<String>,
    offset_id: Option<i32>,
    limit: Option<i32>,
    min_id: Option<i32>,
) -> Result<Vec<rpc::NativeMessageMeta>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::search_messages(
        &rt,
        &channel,
        query.unwrap_or_default(),
        filter.as_deref(),
        offset_id.unwrap_or(0),
        limit.unwrap_or(100),
        min_id,
    )
    .await
}

#[tauri::command]
pub async fn mtproto_auth_log_out(
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
) -> Result<Option<String>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    let res = rpc::auth_log_out(&rt).await;
    runtime::shutdown_shared().await;
    res
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn mtproto_generate_thumbnail_to_cache(
    app: tauri::AppHandle,
    api_id: i32,
    session_string: String,
    proxy_settings: ProxySettings,
    channel: download::ChannelRef,
    message_id: i32,
    file_name: String,
    dest_file_name: Option<String>,
    max_dimension: Option<u32>,
) -> Result<Option<String>, String> {
    let rt = runtime::get_or_connect(api_id, &session_string, proxy_settings).await?;
    rpc::generate_thumbnail_to_cache(
        app,
        rt,
        channel,
        message_id,
        file_name,
        dest_file_name,
        max_dimension,
    )
    .await
}

#[tauri::command]
pub fn mtproto_upload_cancel(transfer_id: String) -> bool {
    upload::cancel_upload(&transfer_id)
}

#[tauri::command]
pub async fn mtproto_upload_checkpoint_load(
    app: tauri::AppHandle,
    key: String,
) -> Option<checkpoints::UploadCheckpoint> {
    let Ok(app_dir) = app.path().app_data_dir() else {
        return None;
    };
    let cp_path = app_dir.join(checkpoints::CHECKPOINTS_FILE_NAME);
    tauri::async_runtime::spawn_blocking(move || {
        checkpoints::CheckpointStore::new(cp_path).load(&key, checkpoints::now_unix_ms())
    })
    .await
    .ok()
    .flatten()
}

#[tauri::command]
pub async fn mtproto_upload_checkpoint_clear(
    app: tauri::AppHandle,
    key: String,
) -> Result<(), String> {
    let cp_path = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir for checkpoints: {e}"))?
        .join(checkpoints::CHECKPOINTS_FILE_NAME);
    tauri::async_runtime::spawn_blocking(move || {
        checkpoints::CheckpointStore::new(cp_path).clear(&key)
    })
    .await
    .map_err(|e| format!("checkpoint clear join failed: {e}"))?
}

fn extract_raw_bytes(body: &tauri::ipc::InvokeBody, max_bytes: usize) -> Result<Vec<u8>, String> {
    match body {
        tauri::ipc::InvokeBody::Raw(raw) => {
            if raw.len() > max_bytes {
                return Err(format!("Gzip payload too large ({} bytes).", raw.len()));
            }
            Ok(raw.clone())
        }
        tauri::ipc::InvokeBody::Json(_) => {
            Err("Expected raw binary body (JSON byte arrays are rejected).".to_string())
        }
    }
}

#[tauri::command]
pub async fn mtproto_gzip_compress(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let bytes = extract_raw_bytes(request.body(), gzip_index::DEFAULT_MAX_GUNZIP_BYTES)?;
    let out = tauri::async_runtime::spawn_blocking(move || gzip_index::gzip_compress(&bytes))
        .await
        .map_err(|e| format!("gzip compress join failed: {e}"))??;
    Ok(tauri::ipc::Response::new(out))
}

#[tauri::command]
pub async fn mtproto_gzip_decompress(
    request: tauri::ipc::Request<'_>,
) -> Result<tauri::ipc::Response, String> {
    let limit = request
        .headers()
        .get("x-max-output-bytes")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(gzip_index::DEFAULT_MAX_GUNZIP_BYTES)
        .min(gzip_index::DEFAULT_MAX_GUNZIP_BYTES);
    let bytes = extract_raw_bytes(request.body(), gzip_index::DEFAULT_MAX_GUNZIP_BYTES)?;
    let out = tauri::async_runtime::spawn_blocking(move || {
        gzip_index::gzip_decompress_bounded(&bytes, limit)
    })
    .await
    .map_err(|e| format!("gzip decompress join failed: {e}"))??;
    Ok(tauri::ipc::Response::new(out))
}
