use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tauri::async_runtime::JoinHandle;
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::Mutex as AsyncMutex;

pub mod biometrics;
use biometrics::{authenticate_device_owner, check_biometrics_available};
pub mod cache;
mod desktop_settings;
mod drag_out;
mod ios_lazy_picker;
mod media_stream;
#[cfg(feature = "native-mtproto")]
mod mtproto;
mod proxy;
mod search;
pub mod webdav;
pub mod webdav_mount;
mod webdav_native;
mod zip_writer;

const MAX_VAULT_LOG_BYTES: u64 = 1024 * 1024;
const VAULT_LOG_TAIL_BYTES: u64 = 64 * 1024;

#[tauri::command]
async fn log_vault_state(app: tauri::AppHandle, state: String) {
    let Ok(data_dir) = app.path().app_data_dir() else {
        return;
    };
    let log_path = data_dir.join("vault_state.log");
    let _ = tauri::async_runtime::spawn_blocking(move || {
        use std::fs::OpenOptions;
        use std::io::Write;
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        // Rotate at 1 MiB (keeping one .1 backup) so diagnostic logs never grow unboundedly.
        if let Ok(meta) = std::fs::metadata(&log_path) {
            if meta.len() >= MAX_VAULT_LOG_BYTES {
                let backup = log_path.with_extension("log.1");
                let _ = std::fs::rename(&log_path, &backup);
                let _ = restrict_permissions(&backup);
            }
        }
        let mut opts = OpenOptions::new();
        opts.create(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        if let Ok(mut file) = opts.open(&log_path) {
            let _ = restrict_permissions(&log_path);
            let truncated = if state.len() > 16 * 1024 {
                let mut end = 16 * 1024;
                while !state.is_char_boundary(end) {
                    end -= 1;
                }
                &state[..end]
            } else {
                state.as_str()
            };
            let redacted = redact_diagnostics_text(truncated);
            writeln!(file, "{redacted}").ok();
        }
    })
    .await;
}

/// Returns the last N lines of vault_state.log for the diagnostics page.
/// Tails at most `VAULT_LOG_TAIL_BYTES` from EOF so large logs never load fully into RAM.
#[tauri::command]
async fn get_vault_state(app: tauri::AppHandle, lines: Option<usize>) -> Result<String, String> {
    let limit = lines.unwrap_or(200);
    let Ok(data_dir) = app.path().app_data_dir() else {
        return Ok(String::new());
    };
    let log_path = data_dir.join("vault_state.log");
    tauri::async_runtime::spawn_blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(mut file) = std::fs::File::open(&log_path) else {
            return Ok(String::new());
        };
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        let start = len.saturating_sub(VAULT_LOG_TAIL_BYTES);
        if start > 0 {
            let _ = file.seek(SeekFrom::Start(start));
        }
        let mut buf = Vec::with_capacity((len - start) as usize);
        file.read_to_end(&mut buf)
            .map_err(|e| format!("Failed to read vault_state.log: {e}"))?;
        let text = String::from_utf8_lossy(&buf);
        let sliced = if start > 0 {
            text.split_once('\n').map(|(_, rest)| rest).unwrap_or(&text)
        } else {
            &text
        };
        let mut out: Vec<&str> = sliced.lines().rev().take(limit).collect();
        out.reverse();
        Ok(out.join("\n"))
    })
    .await
    .map_err(|e| format!("get_vault_state task join error: {e}"))?
}

/// Redacts session tokens, credentials, phone numbers, and secrets before
/// exporting a diagnostics bundle to a user-selected file.
pub(crate) fn redact_diagnostics_text(input: &str) -> String {
    let mut out = Vec::new();
    for line in input.lines() {
        let lower = line.to_ascii_lowercase();
        let has_secret_key = [
            "sessionstring",
            "session_string",
            "session=",
            "session\":",
            "session:",
            "auth_key",
            "authkey",
            "apihash",
            "api_hash",
            "apikey",
            "api_key",
            "password",
            "passphrase",
            "pass=",
            "pwd=",
            "proxypass",
            "proxyuser",
            "e2eekey",
            "e2ee_key",
            "phone_code_hash",
            "phone=",
            "phone\":",
            "phone:",
            "future_auth_token",
            "access_hash",
            "bot_token",
            "token=",
            "token\":",
            "token:",
            "cookie",
            "lock_hash",
            "tg://login",
            "authorization:",
            "basic ",
            "secret=",
            "secret\":",
            "bearer ",
            "salt\":",
            "salt=",
        ]
        .iter()
        .any(|k| lower.contains(k));
        if has_secret_key {
            out.push("[REDACTED_SECRET_LINE]".to_string());
            continue;
        }
        // Scrub long base64/token/hex blobs, E.164/formatted phone numbers, and OS home paths.
        let mut tokens = Vec::new();
        for tok in line.split_whitespace() {
            let trimmed = tok.trim_matches(|c: char| matches!(c, ',' | ';' | '"' | '\'' | '(' | ')'));
            let digit_count = trimmed.chars().filter(|c| c.is_ascii_digit()).count();
            let is_phone = trimmed.starts_with('+')
                && (8..=16).contains(&digit_count)
                && trimmed[1..]
                    .chars()
                    .all(|c| c.is_ascii_digit() || matches!(c, '-' | '.' | '(' | ')'));
            let is_hex_secret =
                trimmed.len() >= 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit());
            let is_b64_secret = trimmed.len() >= 40
                && trimmed
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=' | '_' | '-'))
                && digit_count > 0
                && trimmed.chars().any(|c| c.is_ascii_uppercase())
                && trimmed.chars().any(|c| c.is_ascii_lowercase());
            let is_home_path = trimmed.starts_with("/Users/")
                || trimmed.starts_with("/home/")
                || trimmed.to_ascii_lowercase().starts_with("c:\\users\\");
            if is_phone {
                tokens.push("[REDACTED_PHONE]");
            } else if is_hex_secret || is_b64_secret {
                tokens.push("[REDACTED_TOKEN]");
            } else if is_home_path {
                tokens.push("[REDACTED_PATH]");
            } else {
                tokens.push(tok);
            }
        }
        out.push(tokens.join(" "));
    }
    out.join("\n")
}

#[tauri::command]
async fn export_diagnostics(
    app: tauri::AppHandle,
    target_path: String,
    extra_summary: Option<String>,
) -> Result<(), String> {
    let log_path = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data dir: {e}"))?
        .join("vault_state.log");
    #[cfg(feature = "native-mtproto")]
    let active_route = mtproto::runtime::active_route()
        .await
        .unwrap_or_else(|| "none".to_string());
    #[cfg(not(feature = "native-mtproto"))]
    let active_route = "gramjs".to_string();

    let version = env!("CARGO_PKG_VERSION").to_string();
    let os = std::env::consts::OS.to_string();
    let arch = std::env::consts::ARCH.to_string();
    let dest = normalize_local_file_path(&target_path)?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, &dest)?;

    tauri::async_runtime::spawn_blocking(move || {
        use std::io::{Read, Seek, SeekFrom};
        let tail = match std::fs::File::open(&log_path) {
            Ok(mut file) => {
                let len = file.metadata().map(|m| m.len()).unwrap_or(0);
                let start = len.saturating_sub(VAULT_LOG_TAIL_BYTES);
                if start > 0 {
                    let _ = file.seek(SeekFrom::Start(start));
                }
                let mut buf = Vec::with_capacity((len - start) as usize);
                let _ = file.read_to_end(&mut buf);
                let text = String::from_utf8_lossy(&buf);
                let sliced = if start > 0 {
                    text.split_once('\n').map(|(_, rest)| rest).unwrap_or(&text)
                } else {
                    &text
                };
                sliced.lines().rev().take(300).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")
            }
            Err(_) => "(no vault_state.log yet)".to_string(),
        };

        let mut report = String::with_capacity(tail.len() + 512);
        report.push_str("=== TeleDrive Diagnostics ===\n");
        report.push_str(&format!("version: {version}\n"));
        report.push_str(&format!("os: {os} ({arch})\n"));
        report.push_str(&format!("active_mtproto_route: {active_route}\n"));
        if let Some(extra) = extra_summary.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            report.push_str(&format!("context: {extra}\n"));
        }
        report.push_str("\n--- vault_state.log (tail, redacted) ---\n");
        report.push_str(&tail);
        report.push('\n');

        let redacted = redact_diagnostics_text(&report);
        atomic_write_with_perms(&dest, redacted.as_bytes(), true)
    })
    .await
    .map_err(|e| format!("export_diagnostics task join error: {e}"))?
}

static SESSION_LOCK: Mutex<()> = Mutex::new(());

fn lock_session() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    SESSION_LOCK
        .lock()
        .map_err(|_| "session lock poisoned".to_string())
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SavedAccountRecord {
    pub id: String,
    pub phone: String,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default)]
    pub is_premium: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub api_hash: Option<String>,
    #[serde(default)]
    pub last_used_at: u64,
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStoreState {
    #[serde(default)]
    pub session: Option<String>,
    #[serde(default)]
    pub phone: Option<String>,
    #[serde(default)]
    pub active_account_id: Option<String>,
    #[serde(default)]
    pub accounts: Vec<SavedAccountRecord>,
}

fn canonical_account_id(phone: &str, user_id: Option<&str>, fallback_id: Option<&str>) -> String {
    let trimmed_phone = phone.trim();
    if !trimmed_phone.is_empty() {
        return trimmed_phone.to_string();
    }
    if let Some(uid) = user_id {
        let trimmed_uid = uid.trim();
        if !trimmed_uid.is_empty() {
            return format!("uid:{trimmed_uid}");
        }
    }
    if let Some(id) = fallback_id {
        let trimmed_id = id.trim();
        if !trimmed_id.is_empty() {
            return trimmed_id.to_string();
        }
    }
    "default".to_string()
}

fn current_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn read_session_store_at(path: &Path) -> Result<SessionStoreState, String> {
    if !path.exists() {
        return Ok(SessionStoreState::default());
    }
    let contents = std::fs::read_to_string(path)
        .map_err(|e| format!("Failed to read session file: {e}"))?;
    let mut state: SessionStoreState = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse session file: {e}"))?;

    // Auto-migrate legacy single-account { session, phone } installs into accounts[]
    if state.accounts.is_empty() {
        if let Some(ref sess) = state.session {
            if !sess.trim().is_empty() {
                let phone = state.phone.clone().unwrap_or_default();
                let id = canonical_account_id(&phone, None, state.active_account_id.as_deref());
                state.active_account_id = Some(id.clone());
                state.accounts.push(SavedAccountRecord {
                    id,
                    phone,
                    session: sess.clone(),
                    display_name: None,
                    username: None,
                    user_id: None,
                    is_premium: false,
                    api_id: None,
                    api_hash: None,
                    last_used_at: current_epoch_ms(),
                });
            }
        }
    }

    Ok(state)
}

fn write_session_store_at(path: &Path, state: &SessionStoreState) -> Result<(), String> {
    let payload = serde_json::to_vec(state)
        .map_err(|e| format!("Failed to encode session store: {e}"))?;
    atomic_write(path, &payload)
        .map_err(|e| format!("Failed to write session file: {e}"))
}

fn upsert_account_at(path: &Path, mut account: SavedAccountRecord) -> Result<SessionStoreState, String> {
    let mut state = read_session_store_at(path)?;
    let normalized_id = canonical_account_id(
        &account.phone,
        account.user_id.as_deref(),
        Some(&account.id),
    );
    account.id = normalized_id.clone();
    account.phone = account.phone.trim().to_string();
    if account.last_used_at == 0 {
        account.last_used_at = current_epoch_ms();
    }

    if let Some(existing) = state.accounts.iter_mut().find(|a| {
        a.id == account.id
            || (!account.phone.is_empty() && a.phone.trim() == account.phone)
            || (account.user_id.is_some() && a.user_id == account.user_id)
    }) {
        // Preserve known profile details if the caller only passed session + phone
        if account.display_name.is_none() {
            account.display_name = existing.display_name.clone();
        }
        if account.username.is_none() {
            account.username = existing.username.clone();
        }
        if account.user_id.is_none() {
            account.user_id = existing.user_id.clone();
        }
        if account.api_id.is_none() {
            account.api_id = existing.api_id;
        }
        if account.api_hash.is_none() {
            account.api_hash = existing.api_hash.clone();
        }
        if !account.is_premium {
            account.is_premium = existing.is_premium;
        }
        *existing = account.clone();
    } else {
        state.accounts.push(account.clone());
    }

    state.active_account_id = Some(account.id.clone());
    state.session = Some(account.session.clone());
    state.phone = if account.phone.is_empty() {
        state.phone.clone()
    } else {
        Some(account.phone.clone())
    };
    write_session_store_at(path, &state)?;
    Ok(state)
}

fn set_active_account_at(path: &Path, account_id: &str) -> Result<SavedAccountRecord, String> {
    let mut state = read_session_store_at(path)?;
    let trimmed = account_id.trim();
    let idx = state
        .accounts
        .iter()
        .position(|a| a.id == trimmed || (!trimmed.is_empty() && a.phone.trim() == trimmed))
        .ok_or_else(|| format!("Saved account '{account_id}' not found"))?;

    state.accounts[idx].last_used_at = current_epoch_ms();
    let target = state.accounts[idx].clone();
    state.active_account_id = Some(target.id.clone());
    state.session = Some(target.session.clone());
    state.phone = if target.phone.is_empty() {
        None
    } else {
        Some(target.phone.clone())
    };
    write_session_store_at(path, &state)?;
    Ok(target)
}

fn remove_account_at(path: &Path, account_id: &str) -> Result<SessionStoreState, String> {
    let mut state = read_session_store_at(path)?;
    let trimmed = account_id.trim();
    let active_id = state.active_account_id.as_deref();
    let active_phone = state.phone.as_deref();
    let mut was_active = active_id == Some(trimmed)
        || (active_id.is_none() && active_phone == Some(trimmed));

    state.accounts.retain(|a| {
        let remove = a.id == trimmed || (!a.phone.trim().is_empty() && a.phone.trim() == trimmed);
        if remove
            && (active_id == Some(a.id.as_str())
                || (active_id.is_none() && active_phone == Some(a.phone.trim())))
        {
            was_active = true;
        }
        !remove
    });

    if was_active {
        state.active_account_id = None;
        state.session = None;
        state.phone = None;
    }

    write_session_store_at(path, &state)?;
    Ok(state)
}

/// Saves the active Telegram session token while preserving any other stored accounts.
#[tauri::command]
async fn save_session(app: tauri::AppHandle, session: String, phone: String) -> Result<(), String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        let id = canonical_account_id(&phone, None, None);
        upsert_account_at(
            &session_path,
            SavedAccountRecord {
                id,
                phone: phone.trim().to_string(),
                session,
                display_name: None,
                username: None,
                user_id: None,
                is_premium: false,
                api_id: None,
                api_hash: None,
                last_used_at: current_epoch_ms(),
            },
        )?;
        Ok(())
    })
    .await
    .map_err(|e| format!("save_session task join error: {e}"))?
}

/// Upserts a rich Telegram account entry into multi-account storage and marks it active.
#[tauri::command]
async fn save_account_session(
    app: tauri::AppHandle,
    account: SavedAccountRecord,
) -> Result<SessionStoreState, String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        upsert_account_at(&session_path, account)
    })
    .await
    .map_err(|e| format!("save_account_session task join error: {e}"))?
}

/// Loads all saved accounts alongside the currently active account ID.
#[tauri::command]
async fn load_accounts(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        let state = read_session_store_at(&session_path)?;
        Ok(serde_json::json!({
            "activeAccountId": state.active_account_id,
            "accounts": state.accounts,
        }))
    })
    .await
    .map_err(|e| format!("load_accounts task join error: {e}"))?
}

/// Switches the active persisted session pointer to another saved account without logging out.
#[tauri::command]
async fn set_active_account(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<SavedAccountRecord, String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        set_active_account_at(&session_path, &account_id)
    })
    .await
    .map_err(|e| format!("set_active_account task join error: {e}"))?
}

/// Removes one saved account by id/phone, leaving all other accounts intact.
#[tauri::command]
async fn remove_account_session(
    app: tauri::AppHandle,
    account_id: String,
) -> Result<serde_json::Value, String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        let state = remove_account_at(&session_path, &account_id)?;
        Ok(serde_json::json!({
            "activeAccountId": state.active_account_id,
            "accounts": state.accounts,
        }))
    })
    .await
    .map_err(|e| format!("remove_account_session task join error: {e}"))?
}

/// Loads the active Telegram session string from the app data directory.
/// Returns null fields if no active session exists.
#[tauri::command]
async fn load_session(app: tauri::AppHandle) -> Result<serde_json::Value, String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        let state = read_session_store_at(&session_path)?;
        Ok(serde_json::json!({
            "session": state.session,
            "phone": state.phone,
            "activeAccountId": state.active_account_id,
        }))
    })
    .await
    .map_err(|e| format!("load_session task join error: {e}"))?
}

/// Clears the active session entry without erasing other saved accounts (removes all only if empty).
#[tauri::command]
async fn clear_session(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(ws) = app.try_state::<webdav::WebdavState>() {
        ws.clear_native_catalog();
    }
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(mgr) = app
            .try_state::<cache::CacheState>()
            .and_then(|s| s.manager(&app).ok())
        {
            let _ = mgr.clear_cache();
        }
        let _guard = lock_session()?;
        let mut state = read_session_store_at(&session_path)?;
        if let Some(active_id) = state.active_account_id.clone() {
            state.accounts.retain(|a| a.id != active_id);
        } else if let Some(ref phone) = state.phone {
            let trimmed = phone.trim().to_string();
            state.accounts.retain(|a| a.phone.trim() != trimmed);
        }
        state.active_account_id = None;
        state.session = None;
        if state.accounts.is_empty() {
            state.phone = None;
            if session_path.exists() {
                std::fs::remove_file(&session_path)
                    .map_err(|e| format!("Failed to delete session file: {e}"))?;
            }
            return Ok(());
        }
        write_session_store_at(&session_path, &state)
    })
    .await
    .map_err(|e| format!("clear_session task join error: {e}"))?
}

/// Clears ONLY the active session token while preserving the phone number and any other saved accounts.
#[tauri::command]
async fn clear_session_only(app: tauri::AppHandle) -> Result<(), String> {
    let session_path = get_session_path(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = lock_session()?;
        let mut state = read_session_store_at(&session_path)?;
        if let Some(active_id) = state.active_account_id.clone() {
            state.accounts.retain(|a| a.id != active_id);
        }
        state.active_account_id = None;
        state.session = None;
        write_session_store_at(&session_path, &state)
    })
    .await
    .map_err(|e| format!("clear_session_only task join error: {e}"))?
}

static VAULT_LOCK: Mutex<()> = Mutex::new(());

fn lock_vault() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    VAULT_LOCK
        .lock()
        .map_err(|_| "vault lock poisoned".to_string())
}

/// Restrict a file to the current user (mode 0600 on Unix). Vault and session
/// files contain Telegram credentials, so they must never be group/world
/// readable. No-op on Windows where the app data directory is already ACL'd
/// to the current user.
fn restrict_permissions(path: &Path) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to restrict permissions on {}: {e}", path.display()))?;
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
    Ok(())
}

fn temp_sibling(path: &Path, suffix: &str) -> Result<PathBuf, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("no parent directory for {}", path.display()))?;
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    Ok(parent.join(format!(".{name}.{suffix}")))
}

/// Write bytes by replacing the destination with a synced temp file.
/// `rename` is atomic on Unix; on Windows it can fail when the destination
/// exists, so fall back to copy + remove without deleting the old file first.
/// When `private` is true the temp and destination are restricted to the
/// current user (mode 0600 on Unix), which is required for credential files.
pub(crate) fn atomic_write_with_perms(path: &Path, bytes: &[u8], private: bool) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("no parent directory for {}", path.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("Failed to create directory {}: {e}", parent.display()))?;
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut rand_bytes = [0u8; 8];
    let _ = getrandom::fill(&mut rand_bytes);
    let rand_hex = u64::from_le_bytes(rand_bytes);
    let tmp = temp_sibling(path, &format!("tmp-{}-{seq}-{rand_hex:016x}", std::process::id()))?;
    let write_result = (|| -> Result<(), String> {
        let mut opts = std::fs::OpenOptions::new();
        opts.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(if private { 0o600 } else { 0o644 });
        }
        let mut file = opts
            .open(&tmp)
            .map_err(|e| format!("Failed to create {}: {e}", tmp.display()))?;
        if private {
            restrict_permissions(&tmp)?;
        }
        file.write_all(bytes)
            .map_err(|e| format!("Failed to write {}: {e}", tmp.display()))?;
        file.sync_all()
            .map_err(|e| format!("Failed to sync {}: {e}", tmp.display()))?;
        Ok(())
    })();
    if let Err(err) = write_result {
        let _ = std::fs::remove_file(&tmp);
        return Err(err);
    }
    replace_file_safely(&tmp, path)?;
    if private {
        restrict_permissions(path)?;
    }
    Ok(())
}

/// Replaces `dest` with sibling `tmp` without truncating `dest` on failure.
/// On Windows, if direct rename fails while `dest` exists, stages `dest` to a
/// sibling backup, moves `tmp` into place, and restores the backup on error.
pub(crate) fn replace_file_safely(tmp: &Path, dest: &Path) -> Result<(), String> {
    if let Err(rename_err) = std::fs::rename(tmp, dest) {
        #[cfg(windows)]
        {
            if dest.exists() {
                static BAK_SEQ: std::sync::atomic::AtomicU64 =
                    std::sync::atomic::AtomicU64::new(0);
                let seq = BAK_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let bak = temp_sibling(dest, &format!("bak-{}-{seq}", std::process::id()))?;
                std::fs::rename(dest, &bak).map_err(|bak_err| {
                    let _ = std::fs::remove_file(tmp);
                    format!(
                        "Failed to stage existing {} for replacement: rename={rename_err}; backup={bak_err}",
                        dest.display()
                    )
                })?;
                if let Err(swap_err) = std::fs::rename(tmp, dest) {
                    let _ = std::fs::rename(&bak, dest);
                    let _ = std::fs::remove_file(tmp);
                    return Err(format!(
                        "Failed to replace {}: rename={rename_err}; swap={swap_err}",
                        dest.display()
                    ));
                }
                let _ = std::fs::remove_file(&bak);
                return Ok(());
            }
        }
        let _ = std::fs::remove_file(tmp);
        return Err(format!(
            "Failed to replace {}: rename={rename_err}",
            dest.display()
        ));
    }
    Ok(())
}

/// Write credential files atomically with owner-only permissions.
fn atomic_write(path: &Path, bytes: &[u8]) -> Result<(), String> {
    atomic_write_with_perms(path, bytes, true)
}

/// Saves a key-value pair to a vault file in the app data directory.
#[tauri::command]
fn save_vault_value(app: tauri::AppHandle, key: String, value: String) -> Result<(), String> {
    let _guard = lock_vault()?;
    let vault_path = get_vault_path(&app)?;
    let mut data = if vault_path.exists() {
        let contents = std::fs::read_to_string(&vault_path)
            .map_err(|e| format!("Failed to read vault file: {e}"))?;
        // Never silently replace a corrupt vault with an empty map: that would
        // destroy every other stored credential on the next save.
        serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&contents)
            .map_err(|e| format!("Vault file is corrupt (refusing to overwrite): {e}"))?
    } else {
        serde_json::Map::new()
    };

    data.insert(key, serde_json::Value::String(value));
    let bytes = serde_json::to_vec(&data).map_err(|e| format!("Failed to encode vault: {e}"))?;
    atomic_write(&vault_path, &bytes)
}

/// Loads a value for a key from the vault file.
#[tauri::command]
fn load_vault_value(app: tauri::AppHandle, key: String) -> Result<Option<String>, String> {
    let _guard = lock_vault()?;
    let vault_path = get_vault_path(&app)?;
    if !vault_path.exists() {
        return Ok(None);
    }
    let contents = std::fs::read_to_string(&vault_path)
        .map_err(|e| format!("Failed to read vault file: {e}"))?;
    let data: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse vault file: {e}"))?;
    
    if let Some(val) = data.get(&key) {
        if let Some(s) = val.as_str() {
            return Ok(Some(s.to_string()));
        }
    }
    Ok(None)
}

/// Deletes a key-value pair from the vault file.
#[tauri::command]
fn delete_vault_value(app: tauri::AppHandle, key: String) -> Result<(), String> {
    let _guard = lock_vault()?;
    let vault_path = get_vault_path(&app)?;
    if !vault_path.exists() {
        return Ok(());
    }
    let contents = std::fs::read_to_string(&vault_path)
        .map_err(|e| format!("Failed to read vault file: {e}"))?;
    let mut data: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse vault file: {e}"))?;

    data.remove(&key);
    let bytes = serde_json::to_vec(&data).map_err(|e| format!("Failed to encode vault: {e}"))?;
    atomic_write(&vault_path, &bytes)
}

/// Quarantines a vault value: reads the value at `key` and copies it under
/// `backup_key` (so it can be inspected/recovered later), then deletes the
/// original. No-op if `key` is missing.
///
/// Used by the backup manifest layer to preserve corrupt JSON instead of
/// silently losing it. The runner checks the sentinel after a failed
/// loadManifest and refuses to upload — the user can manually inspect
/// the quarantined value and decide what to do.
#[tauri::command]
fn quarantine_vault_value(
    app: tauri::AppHandle,
    key: String,
    backup_key: String,
) -> Result<(), String> {
    let _guard = lock_vault()?;
    let vault_path = get_vault_path(&app)?;
    if !vault_path.exists() {
        return Ok(());
    }
    let contents = std::fs::read_to_string(&vault_path)
        .map_err(|e| format!("Failed to read vault file: {e}"))?;
    let mut data: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse vault file: {e}"))?;

    if let Some(value) = data.remove(&key) {
        data.insert(backup_key, value);
    }
    let bytes = serde_json::to_vec(&data).map_err(|e| format!("Failed to encode vault: {e}"))?;
    atomic_write(&vault_path, &bytes)
}

// ============================================================================
// Device backup manifest + journal (v2)
//
// One base JSON file and one append-only JSONL journal per storage channel.
// The journal carries the base generation; a save bumps the generation and
// truncates the journal. Lines from an older generation are ignored, so a
// crash between the rename and the truncate cannot resurrect superseded ids.
// ============================================================================

static BACKUP_MANIFEST_LOCK: Mutex<()> = Mutex::new(());

#[derive(serde::Serialize)]
struct BackupManifestLoad {
    base: Option<String>,
    generation: u64,
    journal: Vec<String>,
}

fn manifest_lock() -> Result<std::sync::MutexGuard<'static, ()>, String> {
    BACKUP_MANIFEST_LOCK
        .lock()
        .map_err(|_| "backup manifest lock poisoned".to_string())
}

fn safe_manifest_segment(channel_id: &str) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    channel_id.hash(&mut hasher);
    let cleaned: String = channel_id
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if cleaned.is_empty() { "channel" } else { &cleaned };
    format!("{prefix}-{:016x}", hasher.finish())
}

fn backup_manifest_paths(
    app: &tauri::AppHandle,
    channel_id: &str,
) -> Result<(PathBuf, PathBuf), String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {e}"))?
        .join("backup_manifests");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create backup manifest dir: {e}"))?;
    let safe = safe_manifest_segment(channel_id);
    Ok((
        dir.join(format!("{safe}.json")),
        dir.join(format!("{safe}.journal.jsonl")),
    ))
}

fn manifest_generation_at(path: &Path) -> Result<u64, String> {
    match std::fs::read_to_string(path) {
        Ok(contents) => Ok(serde_json::from_str::<serde_json::Value>(&contents)
            .ok()
            .and_then(|v| v.get("generation").and_then(|g| g.as_u64()))
            .unwrap_or(0)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(err) => Err(format!("Failed to read {}: {err}", path.display())),
    }
}

fn manifest_generation_cache() -> &'static Mutex<std::collections::HashMap<String, u64>> {
    static CACHE: OnceLock<Mutex<std::collections::HashMap<String, u64>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn cached_manifest_generation(channel_id: &str, base_path: &Path) -> Result<u64, String> {
    if let Ok(map) = manifest_generation_cache().lock() {
        if let Some(&gen) = map.get(channel_id) {
            return Ok(gen);
        }
    }
    let gen = manifest_generation_at(base_path)?;
    if let Ok(mut map) = manifest_generation_cache().lock() {
        map.insert(channel_id.to_string(), gen);
    }
    Ok(gen)
}

fn set_cached_manifest_generation(channel_id: &str, gen: u64) {
    if let Ok(mut map) = manifest_generation_cache().lock() {
        map.insert(channel_id.to_string(), gen);
    }
}

fn remove_cached_manifest_generation(channel_id: &str) {
    if let Ok(mut map) = manifest_generation_cache().lock() {
        map.remove(channel_id);
    }
}

#[tauri::command]
fn load_backup_manifest(
    app: tauri::AppHandle,
    channel_id: String,
) -> Result<BackupManifestLoad, String> {
    let _guard = manifest_lock()?;
    let (base_path, journal_path) = backup_manifest_paths(&app, &channel_id)?;
    let base = match std::fs::read_to_string(&base_path) {
        Ok(contents) => Some(contents),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => None,
        Err(err) => return Err(format!("Failed to read manifest: {err}")),
    };
    let generation = base
        .as_deref()
        .and_then(|contents| {
            serde_json::from_str::<serde_json::Value>(contents)
                .ok()
                .and_then(|v| v.get("generation").and_then(|g| g.as_u64()))
        })
        .unwrap_or(0);
    set_cached_manifest_generation(&channel_id, generation);
    let journal = match std::fs::read_to_string(&journal_path) {
        Ok(contents) => contents.lines().map(|l| l.to_string()).collect(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(format!("Failed to read manifest journal: {err}")),
    };
    Ok(BackupManifestLoad {
        base,
        generation,
        journal,
    })
}

#[tauri::command]
fn save_backup_manifest(
    app: tauri::AppHandle,
    channel_id: String,
    value: String,
    generation: u64,
) -> Result<u64, String> {
    let _guard = manifest_lock()?;
    let (base_path, journal_path) = backup_manifest_paths(&app, &channel_id)?;
    let current = cached_manifest_generation(&channel_id, &base_path)?;
    if current != generation {
        return Err(format!(
            "manifest generation changed (expected {generation}, found {current})"
        ));
    }
    let mut parsed: serde_json::Value = serde_json::from_str(&value)
        .map_err(|e| format!("Failed to parse manifest JSON: {e}"))?;
    let next = generation.saturating_add(1);
    if let Some(obj) = parsed.as_object_mut() {
        obj.insert("generation".to_string(), serde_json::json!(next));
    } else {
        return Err("manifest JSON is not an object".to_string());
    }
    let bytes = serde_json::to_vec(&parsed)
        .map_err(|e| format!("Failed to encode manifest: {e}"))?;
    atomic_write(&base_path, &bytes)?;
    set_cached_manifest_generation(&channel_id, next);
    if let Ok(file) = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&journal_path)
    {
        let _ = file.sync_all();
    }
    Ok(next)
}

#[tauri::command]
fn append_backup_manifest_journal(
    app: tauri::AppHandle,
    channel_id: String,
    generation: u64,
    line: String,
) -> Result<(), String> {
    if line.contains('\n') || line.contains('\r') {
        return Err("Manifest journal line must not contain newlines".to_string());
    }
    if line.len() > 1024 * 1024 {
        return Err("Manifest journal line exceeds maximum length (1 MiB)".to_string());
    }
    let _guard = manifest_lock()?;
    let (base_path, journal_path) = backup_manifest_paths(&app, &channel_id)?;
    let current = cached_manifest_generation(&channel_id, &base_path)?;
    if current != generation {
        return Err(format!(
            "manifest generation changed (expected {generation}, found {current})"
        ));
    }
    let mut opts = std::fs::OpenOptions::new();
    opts.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(&journal_path)
        .map_err(|e| format!("Failed to open manifest journal: {e}"))?;
    let _ = restrict_permissions(&journal_path);
    file.write_all(line.as_bytes())
        .and_then(|_| file.write_all(b"\n"))
        .map_err(|e| format!("Failed to append manifest journal: {e}"))?;
    file.sync_all()
        .map_err(|e| format!("Failed to sync manifest journal: {e}"))
}

#[tauri::command]
fn quarantine_backup_manifest(
    app: tauri::AppHandle,
    channel_id: String,
    suffix: String,
) -> Result<Option<String>, String> {
    let _guard = manifest_lock()?;
    let (base_path, journal_path) = backup_manifest_paths(&app, &channel_id)?;
    let base = match std::fs::read_to_string(&base_path) {
        Ok(contents) => contents,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("Failed to read manifest: {err}")),
    };
    let safe_suffix: String = suffix
        .chars()
        .take(48)
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    let name = base_path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("manifest");
    let dir = base_path
        .parent()
        .ok_or_else(|| "manifest has no parent directory".to_string())?;
    let quarantine_base = dir.join(format!("{name}-corrupt-{safe_suffix}.json"));
    let quarantine_journal = dir.join(format!("{name}-corrupt-{safe_suffix}.jsonl"));
    std::fs::copy(&base_path, &quarantine_base)
        .map_err(|e| format!("Failed to quarantine manifest: {e}"))?;
    let _ = restrict_permissions(&quarantine_base);
    if journal_path.exists()
        && std::fs::copy(&journal_path, &quarantine_journal).is_ok()
    {
        let _ = restrict_permissions(&quarantine_journal);
    }
    std::fs::remove_file(&base_path)
        .map_err(|e| format!("Failed to remove corrupt manifest: {e}"))?;
    let _ = std::fs::remove_file(&journal_path);
    remove_cached_manifest_generation(&channel_id);
    Ok(Some(base))
}

fn get_vault_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {e}"))?;
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed to create app data dir: {e}"))?;
    Ok(data_dir.join("teledrive_vault.json"))
}

fn get_session_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let data_dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to get app data dir: {e}"))?;
    std::fs::create_dir_all(&data_dir)
        .map_err(|e| format!("Failed to create app data dir: {e}"))?;
    Ok(data_dir.join("teledrive_session.json"))
}

// ============================================================================
// Scheduled backup timer (Pro feature)
//
// The desktop owns the actual schedule timer — the backend stores the
// user-configured cadence on the License, but the backend never has the
// Telegram session so it can't run the snapshot. The Rust side is just a
// reliable interval timer that emits a `teledrive://backup-tick` Tauri event
// into the webview; the JS handler in App.tsx does the actual Telegram
// send + audit POST.
//
// Only ONE timer can be active at a time. Calling start_backup_scheduler
// while another timer is running first stops the existing one. This makes
// changing the interval safe and idempotent.
// ============================================================================

#[cfg(desktop)]
mod backup_watch;

#[tauri::command]
fn start_backup_watch(app: AppHandle, id: String, paths: Vec<String>) -> Result<Vec<String>, String> {
    #[cfg(desktop)]
    return backup_watch::start(app, id, paths);
    #[cfg(not(desktop))]
    {
        let _ = (app, id, paths);
        Err("Folder monitoring is only available on desktop".into())
    }
}

#[cfg(desktop)]
mod backup_cleanup;

/// Deletes backed-up files from disk. Each file is re-validated in
/// `backup_cleanup` (inside a backup folder, unchanged since the backup).
#[cfg(desktop)]
#[tauri::command]
async fn delete_backed_up_files(
    roots: Vec<String>,
    files: Vec<backup_cleanup::CleanupFile>,
) -> Result<backup_cleanup::CleanupResult, String> {
    tauri::async_runtime::spawn_blocking(move || backup_cleanup::delete_files(roots, files))
        .await
        .map_err(|e| format!("cleanup join failed: {e}"))
}

#[cfg(not(desktop))]
#[tauri::command]
async fn delete_backed_up_files(
    roots: Vec<String>,
    files: Vec<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let _ = (roots, files);
    Err("Deleting backed-up files is only available on desktop".into())
}

#[tauri::command]
fn stop_backup_watch(id: String) {
    #[cfg(desktop)]
    backup_watch::stop(&id);
    #[cfg(not(desktop))]
    let _ = id;
}

// ============================================================================
// Dedicated Local Sync Folder (`~/TeleDrive`) foundation for desktop OSes.
// Uses its own `notify` watcher slot so Device Backup watching is unaffected.
// ============================================================================

#[cfg(desktop)]
mod sync_folder;

#[tauri::command]
fn get_default_sync_folder(app: AppHandle) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::default_folder(&app);
    #[cfg(not(desktop))]
    {
        let _ = app;
        Err("Local sync folder is only available on desktop".into())
    }
}

#[tauri::command]
fn ensure_sync_folder(path: String) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::ensure_folder(path);
    #[cfg(not(desktop))]
    {
        let _ = path;
        Err("Local sync folder is only available on desktop".into())
    }
}

#[tauri::command]
fn reveal_folder_in_os(app: AppHandle, path: String) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::reveal_in_os(app, path);
    #[cfg(not(desktop))]
    {
        let _ = (app, path);
        Err("Opening folders in the system file manager is only available on desktop".into())
    }
}

#[tauri::command]
fn start_sync_folder_watch(app: AppHandle, path: String) -> Result<serde_json::Value, String> {
    #[cfg(desktop)]
    {
        let status = sync_folder::start_watch(app, path)?;
        serde_json::to_value(status).map_err(|e| e.to_string())
    }
    #[cfg(not(desktop))]
    {
        let _ = (app, path);
        Err("Local sync folder is only available on desktop".into())
    }
}

#[tauri::command]
fn stop_sync_folder_watch() -> Result<serde_json::Value, String> {
    #[cfg(desktop)]
    {
        let status = sync_folder::stop_watch();
        serde_json::to_value(status).map_err(|e| e.to_string())
    }
    #[cfg(not(desktop))]
    {
        Ok(serde_json::json!({ "watching": false, "path": null }))
    }
}

#[tauri::command]
fn get_sync_folder_status() -> Result<serde_json::Value, String> {
    #[cfg(desktop)]
    {
        let status = sync_folder::status();
        serde_json::to_value(status).map_err(|e| e.to_string())
    }
    #[cfg(not(desktop))]
    {
        Ok(serde_json::json!({ "watching": false, "path": null }))
    }
}

#[tauri::command]
fn ensure_sync_subdir(root: String, rel_dir: String) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::ensure_subdir(root, rel_dir);
    #[cfg(not(desktop))]
    {
        let _ = (root, rel_dir);
        Err("Local sync folder is only available on desktop".into())
    }
}

#[tauri::command]
fn commit_sync_temp_file(
    root: String,
    temp_rel: String,
    target_rel: String,
) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::commit_temp_file(root, temp_rel, target_rel);
    #[cfg(not(desktop))]
    {
        let _ = (root, temp_rel, target_rel);
        Err("Local sync folder is only available on desktop".into())
    }
}

#[tauri::command]
fn remove_sync_temp_file(root: String, temp_rel: String) -> Result<(), String> {
    #[cfg(desktop)]
    return sync_folder::remove_temp_file(root, temp_rel);
    #[cfg(not(desktop))]
    {
        let _ = (root, temp_rel);
        Ok(())
    }
}

#[tauri::command]
fn trash_sync_file(root: String, rel_path: String, bucket: String) -> Result<String, String> {
    #[cfg(desktop)]
    return sync_folder::trash_file(root, rel_path, bucket);
    #[cfg(not(desktop))]
    {
        let _ = (root, rel_path, bucket);
        Err("Local sync folder is only available on desktop".into())
    }
}

static SCHEDULED_BACKUP_HANDLE: OnceLock<AsyncMutex<Option<JoinHandle<()>>>> = OnceLock::new();

fn handle_slot() -> &'static AsyncMutex<Option<JoinHandle<()>>> {
    SCHEDULED_BACKUP_HANDLE.get_or_init(|| AsyncMutex::new(None))
}

/// Start the scheduled backup timer. `interval_minutes` must be > 0.
/// Replaces any existing timer. The first tick fires after `interval_minutes`
/// (no immediate fire on start — that would surprise the user right after
/// they click "Daily").
#[tauri::command]
async fn start_backup_scheduler(app: AppHandle, interval_minutes: u64) -> Result<(), String> {
    if interval_minutes == 0 {
        return Err("interval_minutes must be greater than 0".into());
    }

    // Stop any existing timer first so the interval change is honored.
    stop_backup_scheduler_internal(&app).await;

    let app_handle = app.clone();
    let clamped_minutes = interval_minutes.min(60 * 24 * 30);
    let period = Duration::from_secs(clamped_minutes.checked_mul(60).unwrap_or(60 * 60));
    let handle = tauri::async_runtime::spawn(async move {
        let mut ticker = tokio::time::interval(period);
        // First tick fires immediately by default — skip it so we wait one
        // full period before the first backup, matching user expectations.
        ticker.tick().await;
        loop {
            ticker.tick().await;
            if let Err(err) = app_handle.emit("teledrive://backup-tick", ()) {
                eprintln!("[backup_scheduler] failed to emit tick: {err}");
                // Don't break the loop on emit error — keep ticking. The JS
                // side just won't hear this one. The next tick is N minutes
                // away, so it's recoverable.
            }
        }
    });

    let mut guard = handle_slot().lock().await;
    *guard = Some(handle);
    log_vault_state(
        app.clone(),
        format!("BACKUP_SCHEDULER_START interval_minutes={interval_minutes}"),
    )
    .await;
    Ok(())
}

/// Stop the scheduled backup timer. No-op if no timer is running.
#[tauri::command]
async fn stop_backup_scheduler(app: AppHandle) -> Result<(), String> {
    stop_backup_scheduler_internal(&app).await;
    log_vault_state(app, "BACKUP_SCHEDULER_STOP".to_string()).await;
    Ok(())
}

async fn stop_backup_scheduler_internal(_app: &AppHandle) {
    let mut guard = handle_slot().lock().await;
    if let Some(handle) = guard.take() {
        // tauri::async_runtime::JoinHandle has an inherent .abort() that
        // delegates to the underlying Tokio handle. We always spawn on
        // Tokio (via tauri::async_runtime::spawn), so this is safe.
        handle.abort();
    }
}

// ============================================================================
// Device-backup filesystem walker (Pro feature)
//
// Used by the JS-side backup runner to enumerate a user-chosen source
// folder. Tauri's plugin-fs `readDir` returns DirEntry records WITHOUT
// size or mtime — that would force a separate `stat` IPC per file,
// unacceptable for a 100k-file folder. This single Rust command does the
// whole walk in one shot, returning flat entries the JS layer can
// deserialize and diff against its local manifest.
//
// Output shape (matches `RustDirEntry` in src/lib/backup/walker.ts):
//   { absPath: string, relPath: string, isDir: bool, size: number, mtimeMs: number }
//
// We skip symlinks (would loop on `/var -> /private/var`) and unreadable
// files (logged as warnings, walker continues with the rest). The JS side
// does exclude-glob filtering; Rust just returns everything raw so the
// filter happens in one place the user can read.
// ============================================================================

use serde::Serialize;
use std::collections::HashSet;
use std::time::SystemTime;

#[derive(Serialize)]
struct DirEntry {
    abs_path: String,
    rel_path: String,
    is_dir: bool,
    size: u64,
    mtime_ms: u64,
}

#[derive(Serialize)]
struct WalkRoot {
    path: String,
    status: String,
    skipped: u32,
}

#[derive(Serialize)]
struct WalkError {
    path: String,
    code: String,
}

#[derive(Serialize)]
struct WalkOutput {
    entries: Vec<DirEntry>,
    roots: Vec<WalkRoot>,
    cancelled: bool,
    complete: bool,
    errors: Vec<WalkError>,
}

static WALK_CANCELS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
const WALK_ENTRY_CAP: usize = 250_000;
const MAX_WALK_DEPTH: usize = 128;

struct WalkCancelGuard {
    run_id: String,
}

impl Drop for WalkCancelGuard {
    fn drop(&mut self) {
        if let Ok(mut set) = walk_cancels().lock() {
            set.remove(&self.run_id);
        }
    }
}

fn walk_cancels() -> &'static Mutex<HashSet<String>> {
    WALK_CANCELS.get_or_init(|| Mutex::new(HashSet::new()))
}

fn walk_cancelled(run_id: &str) -> bool {
    walk_cancels()
        .lock()
        .map(|set| set.contains(run_id))
        .unwrap_or(false)
}

#[tauri::command]
fn cancel_backup_walk(run_id: String) {
    if let Ok(mut set) = walk_cancels().lock() {
        set.insert(run_id);
    }
}

fn unix_ms(t: SystemTime) -> u64 {
    t.duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

struct WalkState {
    entries: Vec<DirEntry>,
    errors: Vec<WalkError>,
    visited_dirs: HashSet<PathBuf>,
    cancelled: bool,
    truncated: bool,
}

fn walk_recursive(root: &Path, current: &Path, run_id: &str, depth: usize, state: &mut WalkState) {
    if state.cancelled || state.truncated || depth > MAX_WALK_DEPTH {
        if depth > MAX_WALK_DEPTH {
            state.truncated = true;
        }
        return;
    }
    if walk_cancelled(run_id) {
        state.cancelled = true;
        return;
    }
    if let Ok(canon) = std::fs::canonicalize(current) {
        if !state.visited_dirs.insert(canon) {
            return;
        }
    }
    let read_path = to_long_fs_path(current);
    let entries = match std::fs::read_dir(&read_path) {
        Ok(it) => it,
        Err(err) => {
            let code = if err.kind() == std::io::ErrorKind::NotFound {
                "not_found"
            } else if err.kind() == std::io::ErrorKind::PermissionDenied {
                "permission_denied"
            } else {
                "io_error"
            };
            state.errors.push(WalkError {
                path: current.to_string_lossy().into_owned(),
                code: code.to_string(),
            });
            return;
        }
    };

    for entry in entries.flatten() {
        if state.cancelled || state.truncated {
            return;
        }
        if walk_cancelled(run_id) {
            state.cancelled = true;
            return;
        }
        if state.entries.len() >= WALK_ENTRY_CAP {
            state.truncated = true;
            return;
        }
        let path = entry.path();
        let file_name = match entry.file_name().into_string() {
            Ok(s) => s,
            Err(_) => continue,
        };
        // The backup excludes these directories on every platform. Prune
        // them before recursing instead of sending their contents to the UI.
        let entry_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(_) => continue,
        };
        if entry_type.is_symlink() {
            continue;
        }
        if entry_type.is_dir() && matches!(file_name.as_str(), ".git" | "node_modules") {
            continue;
        }
        let meta = match std::fs::metadata(to_long_fs_path(&path)) {
            Ok(m) => m,
            Err(_) => continue,
        };
        let file_type = meta.file_type();
        if file_type.is_symlink() {
            continue;
        }
        let is_dir = file_type.is_dir();
        if !is_dir && !file_type.is_file() {
            continue;
        }
        let size = if is_dir { 0 } else { meta.len() };
        let mtime_ms = unix_ms(meta.modified().unwrap_or(SystemTime::UNIX_EPOCH));
        let rel_path = match path.strip_prefix(root) {
            Ok(p) => p.to_string_lossy().replace('\\', "/"),
            Err(_) => file_name.clone(),
        };
        state.entries.push(DirEntry {
            abs_path: path.to_string_lossy().into_owned(),
            rel_path,
            is_dir,
            size,
            mtime_ms,
        });
        if is_dir {
            walk_recursive(root, &path, run_id, depth + 1, state);
        }
    }
}

#[allow(dead_code)]
fn is_allowed_android_storage_path(candidate: &Path, data_dir: &Path) -> bool {
    if candidate
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return false;
    }
    if !candidate.is_absolute() {
        return false;
    }
    if candidate.starts_with(data_dir) {
        if let Ok(canon) = std::fs::canonicalize(candidate) {
            let canon_data = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
            return canon.starts_with(&canon_data);
        }
        return true;
    }

    let allowed_roots = [
        Path::new("/storage"),
        Path::new("/sdcard"),
        Path::new("/mnt/sdcard"),
    ];
    if !allowed_roots.iter().any(|root| candidate.starts_with(root)) {
        return false;
    }
    // Disallow walking the raw container mounts themselves; require an actual volume/subpath
    // such as /storage/emulated/0/... or /storage/<volume>/... or /sdcard(/...).
    if candidate == Path::new("/storage") || candidate == Path::new("/storage/emulated") {
        return false;
    }

    // If the path already exists, ensure symlink resolution (e.g. /sdcard -> /storage/emulated/0)
    // still lands inside app data or shared storage volumes rather than private OS directories.
    if let Ok(canon) = std::fs::canonicalize(candidate) {
        let canon_data = std::fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf());
        if canon == Path::new("/storage") || canon == Path::new("/storage/emulated") {
            return false;
        }
        return canon.starts_with(&canon_data)
            || canon.starts_with(Path::new("/storage"))
            || canon.starts_with(Path::new("/mnt/sdcard"));
    }

    true
}

#[tauri::command]
async fn read_dir_recursive(
    app: tauri::AppHandle,
    path: String,
    run_id: Option<String>,
) -> Result<WalkOutput, String> {
    #[cfg(target_os = "ios")]
    {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {e}"))?;
        let requested = Path::new(&path);
        let has_parent_dir = requested
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir));
        let canon_data = std::fs::canonicalize(&data_dir).unwrap_or(data_dir);
        let canon_req = std::fs::canonicalize(requested)
            .map_err(|e| format!("iOS: cannot resolve requested directory: {e}"))?;
        if has_parent_dir || !canon_req.starts_with(&canon_data) {
            return Err(format!(
                "iOS: directory access is restricted to the app data directory. Requested: {path}"
            ));
        }
    }
    #[cfg(target_os = "android")]
    {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {e}"))?;
        let requested = Path::new(&path);
        if !is_allowed_android_storage_path(requested, &data_dir) {
            return Err(format!(
                "Android: directory access is restricted to app data and shared storage (/storage/... or /sdcard/...). Requested: {path}"
            ));
        }
    }
    #[cfg(not(mobile))]
    let _ = &app;

    let run_id = run_id.unwrap_or_else(|| "default".to_string());
    let root = Path::new(&path);
    let meta = match std::fs::metadata(root) {
        Ok(m) => m,
        Err(err) => {
            let (status, code) = if err.kind() == std::io::ErrorKind::NotFound {
                ("missing", "missing")
            } else if err.kind() == std::io::ErrorKind::PermissionDenied {
                ("unreadable", "permission_denied")
            } else {
                ("unreadable", "unreadable")
            };
            return Ok(WalkOutput {
                entries: Vec::new(),
                roots: vec![WalkRoot {
                    path: path.clone(),
                    status: status.to_string(),
                    skipped: 0,
                }],
                cancelled: false,
                complete: false,
                errors: vec![WalkError {
                    path: path.clone(),
                    code: code.to_string(),
                }],
            });
        }
    };
    if !meta.is_dir() {
        return Ok(WalkOutput {
            entries: Vec::new(),
            roots: vec![WalkRoot {
                path: path.clone(),
                status: "unreadable".to_string(),
                skipped: 0,
            }],
            cancelled: false,
            complete: false,
            errors: vec![WalkError {
                path: path.clone(),
                code: "not_a_directory".to_string(),
            }],
        });
    }

    let path_owned = path.clone();
    let run_id_owned = run_id.clone();
    let _cancel_guard = WalkCancelGuard {
        run_id: run_id.clone(),
    };
    let output = tauri::async_runtime::spawn_blocking(move || {
        let mut state = WalkState {
            entries: Vec::new(),
            errors: Vec::new(),
            visited_dirs: HashSet::new(),
            cancelled: false,
            truncated: false,
        };
        walk_recursive(
            Path::new(&path_owned),
            Path::new(&path_owned),
            &run_id_owned,
            0,
            &mut state,
        );
        let has_files = state.entries.iter().any(|e| !e.is_dir);
        let root_failed = state.errors.iter().any(|e| e.path == path_owned);
        let status = if state.truncated {
            "truncated"
        } else if root_failed && state.entries.is_empty() {
            "unreadable"
        } else if has_files {
            "ok"
        } else {
            "empty"
        };
        WalkOutput {
            entries: state.entries,
            roots: vec![WalkRoot {
                path: path_owned,
                status: status.to_string(),
                skipped: state.errors.len() as u32,
            }],
            cancelled: state.cancelled,
            complete: !state.cancelled && !state.truncated && state.errors.is_empty(),
            errors: state.errors,
        }
    })
    .await
    .map_err(|e| format!("walker join failed: {e}"))?;

    Ok(output)
}

/// Converts a local path to a Windows extended-length verbatim path (`\\?\...`)
/// so deep nested folder trees (> 260 chars) can be traversed and read on Windows.
fn to_long_fs_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let raw = path.as_os_str().to_string_lossy();
        if raw.starts_with(r"\\?\") {
            return path.to_path_buf();
        }
        if raw.len() >= 240 {
            if let Some(rest) = raw.strip_prefix(r"\\") {
                return PathBuf::from(format!(r"\\?\UNC\{}", rest.replace('/', "\\")));
            }
            if path.is_absolute() {
                return PathBuf::from(format!(r"\\?\{}", raw.replace('/', "\\")));
            }
        }
    }
    path.to_path_buf()
}

/// Strips Windows `\\?\` verbatim prefixes so paths displayed or cached in JS stay clean.
fn display_path_string(path: &Path) -> String {
    let raw = path.to_string_lossy().into_owned();
    #[cfg(windows)]
    {
        if let Some(unc) = raw.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{unc}");
        }
        if let Some(rest) = raw.strip_prefix(r"\\?\") {
            return rest.to_string();
        }
    }
    raw
}

#[derive(Serialize)]
struct CollectedUploadFile {
    abs_path: String,
    name: String,
    size: u64,
    relative_path: Option<String>,
}

#[derive(Serialize)]
struct CollectedUploadResult {
    files: Vec<CollectedUploadFile>,
    empty_folder_paths: Vec<String>,
    skipped_errors: Vec<WalkError>,
    truncated: bool,
}

fn push_walk_error(out: &mut CollectedUploadResult, path: &Path, err: &std::io::Error) {
    let code = if err.kind() == std::io::ErrorKind::NotFound {
        "not_found"
    } else if err.kind() == std::io::ErrorKind::PermissionDenied {
        "permission_denied"
    } else {
        "io_error"
    };
    out.skipped_errors.push(WalkError {
        path: display_path_string(path),
        code: code.to_string(),
    });
}

fn walk_upload_dir(
    fs_current: &Path,
    rel_dir: &str,
    depth: usize,
    visited_dirs: &mut HashSet<PathBuf>,
    total_seen: &mut usize,
    out: &mut CollectedUploadResult,
) {
    if out.truncated || depth > MAX_WALK_DEPTH {
        if depth > MAX_WALK_DEPTH {
            out.truncated = true;
        }
        return;
    }
    if *total_seen >= WALK_ENTRY_CAP {
        out.truncated = true;
        return;
    }
    *total_seen += 1;
    let long_current = to_long_fs_path(fs_current);
    if let Ok(canon) = std::fs::canonicalize(&long_current) {
        if !visited_dirs.insert(canon) {
            return;
        }
    }

    let entries_iter = match std::fs::read_dir(&long_current) {
        Ok(it) => it,
        Err(err) => {
            push_walk_error(out, fs_current, &err);
            return;
        }
    };

    let mut children: Vec<(PathBuf, String, std::fs::FileType)> = Vec::new();
    for entry_res in entries_iter {
        let entry = match entry_res {
            Ok(e) => e,
            Err(err) => {
                push_walk_error(out, fs_current, &err);
                continue;
            }
        };
        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(err) => {
                push_walk_error(out, &entry.path(), &err);
                continue;
            }
        };
        if file_type.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.is_empty() {
            continue;
        }
        children.push((entry.path(), name, file_type));
    }

    children.sort_by(|a, b| a.1.cmp(&b.1));

    let mut has_valid_child = false;
    for (child_path, name, file_type) in children {
        if out.truncated {
            return;
        }
        let rel = format!("{rel_dir}/{name}");
        if file_type.is_dir() {
            has_valid_child = true;
            walk_upload_dir(&child_path, &rel, depth + 1, visited_dirs, total_seen, out);
        } else if file_type.is_file() {
            let meta = match std::fs::metadata(to_long_fs_path(&child_path)) {
                Ok(m) => m,
                Err(err) => {
                    push_walk_error(out, &child_path, &err);
                    continue;
                }
            };
            if *total_seen >= WALK_ENTRY_CAP {
                out.truncated = true;
                return;
            }
            *total_seen += 1;
            has_valid_child = true;
            out.files.push(CollectedUploadFile {
                abs_path: display_path_string(&child_path),
                name,
                size: meta.len(),
                relative_path: Some(rel),
            });
        }
    }

    if !has_valid_child {
        out.empty_folder_paths.push(format!("/{rel_dir}"));
    }
}

fn collect_upload_paths_sync(raw_paths: &[String]) -> CollectedUploadResult {
    let mut out = CollectedUploadResult {
        files: Vec::new(),
        empty_folder_paths: Vec::new(),
        skipped_errors: Vec::new(),
        truncated: false,
    };
    let mut visited_dirs: HashSet<PathBuf> = HashSet::new();
    let mut seen_roots: HashSet<PathBuf> = HashSet::new();
    let mut total_seen: usize = 0;

    for raw in raw_paths {
        if out.truncated {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed = match normalize_local_file_path(trimmed) {
            Ok(p) => p,
            Err(_) => {
                out.skipped_errors.push(WalkError {
                    path: trimmed.to_string(),
                    code: "invalid_path".to_string(),
                });
                continue;
            }
        };
        let long_path = to_long_fs_path(&parsed);
        let dedupe_key = std::fs::canonicalize(&long_path).unwrap_or_else(|_| parsed.clone());
        if !seen_roots.insert(dedupe_key) {
            continue;
        }

        let meta = match std::fs::metadata(&long_path) {
            Ok(m) => m,
            Err(err) => {
                push_walk_error(&mut out, &parsed, &err);
                continue;
            }
        };

        if meta.is_file() {
            if total_seen >= WALK_ENTRY_CAP {
                out.truncated = true;
                break;
            }
            total_seen += 1;
            let name = parsed
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| display_path_string(&parsed));
            out.files.push(CollectedUploadFile {
                abs_path: display_path_string(&parsed),
                name,
                size: meta.len(),
                relative_path: None,
            });
        } else if meta.is_dir() {
            let root_name = parsed
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Folder".to_string());
            walk_upload_dir(&parsed, &root_name, 0, &mut visited_dirs, &mut total_seen, &mut out);
        }
    }

    out
}

/// Collects dropped or dialog-selected local file & folder paths recursively,
/// preserving nested Unicode folder hierarchies and empty subdirectories.
#[tauri::command]
async fn collect_upload_paths(
    app: tauri::AppHandle,
    paths: Vec<String>,
) -> Result<CollectedUploadResult, String> {
    #[cfg(target_os = "ios")]
    {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {e}"))?;
        let canon_data = std::fs::canonicalize(&data_dir).unwrap_or(data_dir);
        for raw in &paths {
            let requested = normalize_local_file_path(raw)?;
            let has_parent_dir = requested
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
            let canon_req = std::fs::canonicalize(&requested)
                .map_err(|e| format!("iOS: cannot resolve requested file: {e}"))?;
            if has_parent_dir || !canon_req.starts_with(&canon_data) {
                return Err(format!(
                    "iOS: file access is restricted to the app data directory. Requested: {raw}"
                ));
            }
        }
    }
    #[cfg(target_os = "android")]
    {
        let data_dir = app
            .path()
            .app_data_dir()
            .map_err(|e| format!("Failed to get app data dir: {e}"))?;
        for raw in &paths {
            let requested = normalize_local_file_path(raw)?;
            if !is_allowed_android_storage_path(&requested, &data_dir) {
                return Err(format!(
                    "Android: file access is restricted to app data and shared storage. Requested: {raw}"
                ));
            }
        }
    }
    #[cfg(not(mobile))]
    let _ = &app;

    tauri::async_runtime::spawn_blocking(move || collect_upload_paths_sync(&paths))
        .await
        .map_err(|e| format!("collect_upload_paths join failed: {e}"))
}

#[tauri::command]
fn get_app_data_dir(app: tauri::AppHandle) -> Result<String, String> {
    app.path()
        .app_data_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(|e| format!("Failed to get app data dir: {e}"))
}

/// Reads `length` bytes from `path` starting at `offset`. Returns the bytes
/// as a Vec<u8>; the JS side wraps them in a Uint8Array for upload chunks.
///
/// This is the Rust-side replacement for `@tauri-apps/plugin-fs`'s `open()`,
/// `seek()`, and `read()`. The JS plugin-fs is constrained by capability
/// scopes (`fs:allow-open` etc.) — for backup source folders the user picks
/// arbitrary paths that are NOT in any scope, so the plugin denies every
/// read. The Rust side runs with full filesystem access (Tauri's Rust
/// commands are not subject to the JS plugin-fs scope), so this command
/// works for any path the OS can read.
const MAX_OPEN_READ_HANDLES: usize =
    if cfg!(any(target_os = "android", target_os = "ios")) { 8 } else { 16 };

type LocalStreamReaderMap = std::collections::HashMap<
    PathBuf,
    (
        std::fs::File,
        u64,
        Option<std::time::SystemTime>,
        std::time::Instant,
    ),
>;

/// Bounded LRU pool of open local reader handles for `read_file_chunk` so
/// sequential 512 KiB upload reads reuse the OS FD instead of paying
/// open/stat/seek/close on every chunk.
fn local_stream_readers() -> &'static Mutex<LocalStreamReaderMap> {
    static READERS: OnceLock<Mutex<LocalStreamReaderMap>> = OnceLock::new();
    READERS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn take_local_stream_reader(
    path: &Path,
) -> Option<(std::fs::File, u64, Option<std::time::SystemTime>)> {
    local_stream_readers().lock().ok().and_then(|mut map| {
        let now = std::time::Instant::now();
        map.retain(|_, (_, _, _, last_used)| now.duration_since(*last_used) < STREAM_HANDLE_IDLE_TTL);
        let (file, len, mtime, _) = map.remove(path)?;
        // Verify on-disk metadata still matches so replaced/rewritten files never reuse a stale FD.
        let disk_meta = std::fs::metadata(path).ok()?;
        if disk_meta.len() != len || disk_meta.modified().ok() != mtime {
            return None;
        }
        Some((file, len, mtime))
    })
}

fn put_local_stream_reader(
    path: PathBuf,
    file: std::fs::File,
    len: u64,
    mtime: Option<std::time::SystemTime>,
) {
    if let Ok(mut map) = local_stream_readers().lock() {
        let now = std::time::Instant::now();
        map.retain(|_, (_, _, _, last_used)| now.duration_since(*last_used) < STREAM_HANDLE_IDLE_TTL);
        while map.len() >= MAX_OPEN_READ_HANDLES {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, (_, _, _, last_used))| *last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
        map.insert(path, (file, len, mtime, now));
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub(crate) fn ensure_mobile_allowed_path(app: &AppHandle, raw: &Path) -> Result<(), String> {
    if raw
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        || !raw.is_absolute()
    {
        return Err(format!(
            "Refusing invalid mobile file path: {}",
            raw.display()
        ));
    }
    let allowed_dirs: Vec<PathBuf> = [
        app.path().app_data_dir().ok(),
        app.path().app_local_data_dir().ok(),
        app.path().app_cache_dir().ok(),
        #[cfg(target_os = "ios")]
        Some(std::env::temp_dir()),
    ]
    .into_iter()
    .flatten()
    .collect();
    let in_allowed_dir = allowed_dirs.iter().any(|dir| {
        if !raw.starts_with(dir) {
            return false;
        }
        let cdir = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.clone());
        if let Ok(canon) = std::fs::canonicalize(raw) {
            return canon.starts_with(&cdir);
        }
        // For new write destinations, canonicalize the deepest existing ancestor to defeat symlink escapes.
        let mut ancestor = raw.parent();
        while let Some(a) = ancestor {
            if let Ok(ca) = std::fs::canonicalize(a) {
                return ca.starts_with(&cdir);
            }
            ancestor = a.parent();
        }
        true
    });
    if in_allowed_dir {
        return Ok(());
    }
    #[cfg(target_os = "android")]
    if let Ok(data_dir) = app.path().app_data_dir() {
        if is_allowed_android_storage_path(raw, &data_dir) {
            return Ok(());
        }
    }
    Err(format!(
        "Mobile file access is restricted to TeleDrive app storage: {}",
        raw.display()
    ))
}

async fn read_file_chunk_inner(
    path: String,
    offset: u64,
    length: u64,
) -> Result<tauri::ipc::Response, String> {
    use std::io::{Read, Seek, SeekFrom};
    tauri::async_runtime::spawn_blocking(move || {
        // Never trust the frontend for allocation size. Uploads use 512 KiB
        // chunks, so 8 MiB is a generous ceiling that prevents an OOM/DoS
        // from a compromised or buggy webview.
        const MAX_CHUNK: u64 = 8 * 1024 * 1024;
        let length = length.min(MAX_CHUNK);
        let open_path = to_long_fs_path(Path::new(&path));
        // Always open fresh at offset 0 so an overwritten file never reuses a stale FD.
        let (mut file, file_len, file_mtime) = if offset > 0 {
            if let Some(cached) = take_local_stream_reader(&open_path) {
                cached
            } else {
                let f = std::fs::File::open(&open_path)
                    .map_err(|e| format!("open({path}) failed: {e}"))?;
                let meta = f
                    .metadata()
                    .map_err(|e| format!("metadata({path}) failed: {e}"))?;
                if !meta.is_file() {
                    return Err(format!("{path} is not a regular file"));
                }
                (f, meta.len(), meta.modified().ok())
            }
        } else {
            let f = std::fs::File::open(&open_path)
                .map_err(|e| format!("open({path}) failed: {e}"))?;
            let meta = f
                .metadata()
                .map_err(|e| format!("metadata({path}) failed: {e}"))?;
            if !meta.is_file() {
                return Err(format!("{path} is not a regular file"));
            }
            (f, meta.len(), meta.modified().ok())
        };
        if offset > file_len || offset.saturating_add(length) > file_len {
            // Re-check file metadata in case the file grew since caching the handle.
            let fresh_meta = file
                .metadata()
                .map_err(|e| format!("metadata({path}) failed: {e}"))?;
            let fresh_len = fresh_meta.len();
            let fresh_mtime = fresh_meta.modified().ok();
            if offset > fresh_len || offset.saturating_add(length) > fresh_len {
                put_local_stream_reader(open_path, file, fresh_len, fresh_mtime);
                return Err(format!(
                    "read({length} bytes @{offset}) is out of bounds for {path} ({fresh_len} bytes)"
                ));
            }
            let _ = file.seek(SeekFrom::Start(offset));
            let mut buf = vec![0u8; length as usize];
            let read_res = file.read_exact(&mut buf);
            put_local_stream_reader(open_path, file, fresh_len, fresh_mtime);
            read_res.map_err(|e| format!("read({length} bytes @{offset}) failed: {e}"))?;
            return Ok::<tauri::ipc::Response, String>(tauri::ipc::Response::new(buf));
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|e| format!("seek({offset}) failed: {e}"))?;
        let mut buf = vec![0u8; length as usize];
        let read_res = file.read_exact(&mut buf);
        // Only keep the handle pooled while more sequential reads may follow.
        if offset.saturating_add(length) < file_len {
            put_local_stream_reader(open_path, file, file_len, file_mtime);
        }
        read_res.map_err(|e| format!("read({length} bytes @{offset}) failed: {e}"))?;
        Ok::<tauri::ipc::Response, String>(tauri::ipc::Response::new(buf))
    })
    .await
    .map_err(|e| format!("read_file_chunk join failed: {e}"))?
}

#[tauri::command]
async fn read_file_chunk(
    #[allow(unused)] app: AppHandle,
    path: String,
    offset: u64,
    length: u64,
) -> Result<tauri::ipc::Response, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, Path::new(&path))?;
    read_file_chunk_inner(path, offset, length).await
}

/// Reads at most `max_bytes` (capped at 8 MiB) from the start of a local file,
/// returning raw binary IPC bytes so oversized offline previews never load the
/// entire file into WebView RAM.
#[tauri::command]
async fn read_file_prefix(
    #[allow(unused)] app: AppHandle,
    path: String,
    max_bytes: u64,
) -> Result<tauri::ipc::Response, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, Path::new(&path))?;
    use std::io::Read;
    tauri::async_runtime::spawn_blocking(move || {
        const MAX_PREFIX: u64 = 8 * 1024 * 1024;
        let cap = max_bytes.min(MAX_PREFIX);
        let open_path = to_long_fs_path(Path::new(&path));
        let mut file = std::fs::File::open(&open_path)
            .map_err(|e| format!("open({path}) failed: {e}"))?;
        let meta = file
            .metadata()
            .map_err(|e| format!("metadata({path}) failed: {e}"))?;
        if !meta.is_file() {
            return Err(format!("read_file_prefix({path}) refused non-regular file"));
        }
        let to_read = meta.len().min(cap) as usize;
        let mut buf = vec![0u8; to_read];
        let mut filled = 0usize;
        while filled < to_read {
            let n = file
                .read(&mut buf[filled..])
                .map_err(|e| format!("read_file_prefix({path}) failed: {e}"))?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        buf.truncate(filled);
        Ok::<tauri::ipc::Response, String>(tauri::ipc::Response::new(buf))
    })
    .await
    .map_err(|e| format!("read_file_prefix join failed: {e}"))?
}

/// Streams `path` in 512 KiB chunks and returns the lowercase hex SHA-256.
/// Used by the backup runner to detect touch-only changes without sending
/// the file to Telegram again.
fn hash_file_sync(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let open_path = to_long_fs_path(path);
    let mut file = std::fs::File::open(&open_path)
        .map_err(|e| format!("open({}) failed: {e}", path.display()))?;
    let meta = file
        .metadata()
        .map_err(|e| format!("metadata({}) failed: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("hash_file({}) refused non-regular file", path.display()));
    }
    // Reuse a 64 KiB thread-local heap buffer instead of allocating & zeroing 512 KiB per file.
    thread_local! {
        static HASH_BUF: std::cell::RefCell<Vec<u8>> = std::cell::RefCell::new(vec![0u8; 64 * 1024]);
    }
    let mut hasher = Sha256::new();
    HASH_BUF.with(|cell| -> Result<(), String> {
        let mut buf = cell.borrow_mut();
        loop {
            let read = file
                .read(&mut buf)
                .map_err(|e| format!("read({}) failed: {e}", path.display()))?;
            if read == 0 {
                break;
            }
            hasher.update(&buf[..read]);
        }
        Ok(())
    })?;
    Ok(format!("{:x}", hasher.finalize()))
}

#[tauri::command]
async fn hash_file(#[allow(unused)] app: AppHandle, path: String) -> Result<String, String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, Path::new(&path))?;
    tauri::async_runtime::spawn_blocking(move || hash_file_sync(Path::new(&path)))
        .await
        .map_err(|e| format!("hash_file join failed: {e}"))?
}

/// Native binary file writer that bypasses tauri-plugin-fs IPC quirks,
/// capability scope limits, and Windows WebView2 payload drops.
/// Automatically creates parent directories if needed.
#[tauri::command]
async fn write_file_binary(
    #[allow(unused)] app: AppHandle,
    path: String,
    data: Vec<u8>,
) -> Result<(), String> {
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, Path::new(&path))?;
    if data.len() > MAX_WRITE_CHUNK_BYTES * 4 {
        return Err(format!("Binary payload too large ({} bytes)", data.len()));
    }
    tauri::async_runtime::spawn_blocking(move || {
        // Atomic replace: a crash mid-write leaves the previous file intact
        // instead of a truncated cache entry.
        atomic_write_with_perms(std::path::Path::new(&path), &data, false)
    })
    .await
    .map_err(|e| format!("write_file_binary task join error: {e}"))?
}

/// Pure-Rust RFC 4648 base64 decoder streaming directly in 4-byte stack groups
/// without allocating an intermediate whitespace-stripped buffer.
fn decode_base64(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let mut out = Vec::with_capacity((input.len() / 4).saturating_mul(3));
    let mut group = [0u8; 4];
    let mut g_len = 0usize;
    let mut saw_pad = false;

    for b in input.bytes() {
        if b.is_ascii_whitespace() {
            continue;
        }
        if saw_pad {
            return Err("Invalid base64 padding".to_string());
        }
        group[g_len] = b;
        g_len += 1;
        if g_len == 4 {
            let a = val(group[0]).ok_or_else(|| "Invalid base64 character".to_string())?;
            let b = val(group[1]).ok_or_else(|| "Invalid base64 character".to_string())?;
            let c = if group[2] == b'=' {
                if group[3] != b'=' {
                    return Err("Invalid base64 padding".to_string());
                }
                saw_pad = true;
                None
            } else {
                Some(val(group[2]).ok_or_else(|| "Invalid base64 character".to_string())?)
            };
            let d = if group[3] == b'=' {
                saw_pad = true;
                None
            } else {
                Some(val(group[3]).ok_or_else(|| "Invalid base64 character".to_string())?)
            };
            out.push((a << 2) | (b >> 4));
            if let Some(c_val) = c {
                out.push((b << 4) | (c_val >> 2));
                if let Some(d_val) = d {
                    out.push((c_val << 6) | d_val);
                }
            }
            g_len = 0;
        }
    }
    if g_len != 0 {
        return Err("Invalid base64 length".to_string());
    }
    Ok(out)
}

const MAX_OPEN_STREAM_HANDLES: usize =
    if cfg!(any(target_os = "android", target_os = "ios")) { 12 } else { 32 };
const STREAM_HANDLE_IDLE_TTL: Duration = Duration::from_secs(300);
const MAX_WRITE_CHUNK_BYTES: usize = 8 * 1024 * 1024;

#[cfg(target_os = "android")]
fn content_uri_handles() -> &'static Mutex<std::collections::HashMap<String, (std::fs::File, std::time::Instant)>> {
    static HANDLES: OnceLock<Mutex<std::collections::HashMap<String, (std::fs::File, std::time::Instant)>>> =
        OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

#[cfg(target_os = "android")]
fn open_content_uri_modes(
    app: &AppHandle,
    url: &tauri::Url,
    candidates: &[tauri_plugin_fs::OpenOptions],
) -> Result<std::fs::File, String> {
    use tauri_plugin_fs::FsExt;
    let mut last_err = String::new();
    for opts in candidates {
        match app
            .fs()
            .open(tauri_plugin_fs::FilePath::Url(url.clone()), opts.clone())
        {
            Ok(file) => return Ok(file),
            Err(e) => last_err = e.to_string(),
        }
    }
    Err(format!(
        "Failed to open content URI {}: {}",
        url, last_err
    ))
}

/// Streams a chunk directly to an Android SAF `content://` URI by holding one open
/// descriptor per active transfer instead of repeatedly re-opening with `wa`/`wt`
/// (which Android 11–16 Downloads/MediaProvider SAF frequently rejects).
#[cfg(target_os = "android")]
fn write_content_uri_chunk_sync(
    app: &AppHandle,
    uri_str: &str,
    data: &[u8],
    append: bool,
    done: bool,
    discard: bool,
    sync: bool,
) -> Result<(), String> {
    use std::io::{Seek, SeekFrom, Write};

    let url = tauri::Url::parse(uri_str)
        .map_err(|e| format!("Invalid content URI {uri_str}: {e}"))?;
    let handles = content_uri_handles();

    if discard {
        let existing = handles
            .lock()
            .map(|mut m| m.remove(uri_str).map(|(f, _)| f))
            .ok()
            .flatten();
        if let Some(file) = existing {
            let _ = file.set_len(0);
            drop(file);
            return Ok(());
        }
        let mut trunc_opts = tauri_plugin_fs::OpenOptions::new();
        trunc_opts.write(true).truncate(true);
        let mut w_opts = tauri_plugin_fs::OpenOptions::new();
        w_opts.write(true);
        if let Ok(file) = open_content_uri_modes(app, &url, &[trunc_opts, w_opts]) {
            let _ = file.set_len(0);
        }
        return Ok(());
    }

    let mut file = if append {
        let existing = handles
            .lock()
            .map_err(|_| "Content URI lock poisoned".to_string())?
            .remove(uri_str)
            .map(|(f, _)| f);
        if let Some(f) = existing {
            f
        } else {
            let mut wa_opts = tauri_plugin_fs::OpenOptions::new();
            wa_opts.write(true).append(true);
            let mut rw_opts = tauri_plugin_fs::OpenOptions::new();
            rw_opts.read(true).write(true);
            let mut w_opts = tauri_plugin_fs::OpenOptions::new();
            w_opts.write(true);
            let mut f = open_content_uri_modes(app, &url, &[wa_opts, rw_opts, w_opts])?;
            let _ = f.seek(SeekFrom::End(0));
            f
        }
    } else {
        if let Ok(mut guard) = handles.lock() {
            guard.remove(uri_str);
        }
        let mut wt_opts = tauri_plugin_fs::OpenOptions::new();
        wt_opts.write(true).truncate(true);
        let mut w_opts = tauri_plugin_fs::OpenOptions::new();
        w_opts.write(true);
        let mut rw_opts = tauri_plugin_fs::OpenOptions::new();
        rw_opts.read(true).write(true);
        let mut f = open_content_uri_modes(app, &url, &[wt_opts, w_opts, rw_opts])?;
        if let Err(seek_err) = f.seek(SeekFrom::Start(0)) {
            if f.metadata().map(|m| m.len()).unwrap_or(0) > 0 {
                return Err(format!("Failed to rewind {uri_str} for overwrite: {seek_err}"));
            }
        }
        if let Err(trunc_err) = f.set_len(0) {
            if f.metadata().map(|m| m.len()).unwrap_or(0) > 0 {
                return Err(format!("Failed to truncate {uri_str} for overwrite: {trunc_err}"));
            }
        }
        f
    };

    if !data.is_empty() {
        file.write_all(data)
            .map_err(|e| format!("Failed to write chunk to {uri_str}: {e}"))?;
    }

    if done {
        file.flush()
            .map_err(|e| format!("Failed to flush {uri_str}: {e}"))?;
        // Some Android SAF DocumentProviders expose pipe-backed descriptors where fsync returns EINVAL/ENOTSUP.
        let _ = file.sync_all();
        drop(file);
    } else {
        if sync {
            let _ = file.flush();
        }
        let mut map = handles
            .lock()
            .map_err(|_| "Content URI lock poisoned".to_string())?;
        let now = std::time::Instant::now();
        map.retain(|_, (_, last_used)| now.duration_since(*last_used) < STREAM_HANDLE_IDLE_TTL);
        while map.len() >= MAX_OPEN_STREAM_HANDLES {
            let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            map.remove(&oldest_key);
        }
        map.insert(uri_str.to_string(), (file, now));
    }
    Ok(())
}

/// Normalizes a filesystem path string, converting `file://` URLs into local paths.
fn normalize_local_file_path(path: &str) -> Result<PathBuf, String> {
    if path.starts_with("file://") {
        let url = tauri::Url::parse(path)
            .map_err(|e| format!("Invalid file URL {path}: {e}"))?;
        return url
            .to_file_path()
            .map_err(|_| format!("Cannot convert file URL to local path: {path}"));
    }
    Ok(PathBuf::from(path))
}

/// Shared pool of open temporary `.part` file descriptors for fast streaming downloads.
/// Keyed by temp `.part` path with idle TTL eviction and max-handle cap so orphaned
/// downloads never leak file descriptors indefinitely.
fn local_stream_writers() -> &'static Mutex<std::collections::HashMap<PathBuf, (std::fs::File, std::time::Instant)>> {
    static WRITERS: OnceLock<Mutex<std::collections::HashMap<PathBuf, (std::fs::File, std::time::Instant)>>> =
        OnceLock::new();
    WRITERS.get_or_init(|| Mutex::new(std::collections::HashMap::new()))
}

fn take_local_stream_writer(tmp: &Path) -> Option<std::fs::File> {
    local_stream_writers()
        .lock()
        .ok()
        .and_then(|mut map| {
            let now = std::time::Instant::now();
            map.retain(|_, (_, last_used)| now.duration_since(*last_used) < STREAM_HANDLE_IDLE_TTL);
            map.remove(tmp).map(|(file, _)| file)
        })
}

fn clear_open_file_handles() {
    if let Ok(mut writers) = local_stream_writers().lock() {
        writers.clear();
    }
    if let Ok(mut readers) = local_stream_readers().lock() {
        readers.clear();
    }
    #[cfg(target_os = "android")]
    if let Ok(mut handles) = content_uri_handles().lock() {
        handles.clear();
    }
}

/// Appends or writes a chunk of binary data to disk.
/// The first chunk truncates a private temp file, subsequent chunks append to
/// it (reusing an open file handle to avoid repeated open/close syscalls),
/// and the final chunk (`done = true`) atomically renames it over the
/// destination. A crash therefore never leaves a half-written file at `path`.
///
/// `discard = true` closes any open handle, removes the temp file, and leaves
/// the destination untouched (used when a download is cancelled or fails), and
/// `sync = false` skips per-chunk fsync so streaming only pays for it at the end.
fn write_file_chunk_sync(
    path: &str,
    data: &[u8],
    append: bool,
    done: bool,
    discard: bool,
    sync: bool,
) -> Result<(), String> {
    use std::io::Write;
    let p = normalize_local_file_path(path)?;
    let tmp = temp_sibling(&p, "part")?;
    // Close any open handle first so Windows allows removing/renaming the temp file.
    let cached = take_local_stream_writer(&tmp);
    if discard {
        drop(cached);
        return match std::fs::remove_file(&tmp) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("Failed to discard {}: {e}", tmp.display())),
        };
    }
    let mut file = if append {
        if let Some(existing) = cached {
            existing
        } else {
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
            }
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&tmp)
                .map_err(|e| format!("Failed to open temp file {}: {e}", tmp.display()))?
        }
    } else {
        drop(cached);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
        }
        std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&tmp)
            .map_err(|e| format!("Failed to open temp file {}: {e}", tmp.display()))?
    };
    if !data.is_empty() {
        file.write_all(data)
            .map_err(|e| format!("Failed to write chunk to {}: {e}", tmp.display()))?;
    }
    if sync {
        file.sync_all()
            .map_err(|e| format!("Failed to sync {}: {e}", tmp.display()))?;
    }
    if done {
        drop(file);
        replace_file_safely(&tmp, &p)?;
    } else if let Ok(mut writers) = local_stream_writers().lock() {
        let now = std::time::Instant::now();
        writers.retain(|_, (_, last_used)| now.duration_since(*last_used) < STREAM_HANDLE_IDLE_TTL);
        while writers.len() >= MAX_OPEN_STREAM_HANDLES {
            let Some(oldest_key) = writers
                .iter()
                .min_by_key(|(_, (_, last_used))| *last_used)
                .map(|(k, _)| k.clone())
            else {
                break;
            };
            writers.remove(&oldest_key);
        }
        writers.insert(tmp, (file, now));
    }
    Ok(())
}

fn parse_raw_write_chunk_headers(
    headers: &tauri::http::HeaderMap,
) -> Result<(String, bool), String> {
    let encoded_path = headers
        .get("x-file-path-b64")
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| "Missing or invalid x-file-path-b64 header.".to_string())?;
    let path_bytes = decode_base64(encoded_path)?;
    let path = String::from_utf8(path_bytes)
        .map_err(|e| format!("Invalid UTF-8 path in x-file-path-b64 header: {e}"))?;
    if path.is_empty() {
        return Err("Empty path in x-file-path-b64 header.".to_string());
    }
    if path.starts_with("content://") {
        return Err("content:// URIs must use write_file_chunk.".to_string());
    }
    let append = headers
        .get("x-append")
        .and_then(|v| v.to_str().ok())
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    Ok((path, append))
}

#[tauri::command]
async fn write_file_chunk_raw(
    #[allow(unused)] app: AppHandle,
    request: tauri::ipc::Request<'_>,
) -> Result<(), String> {
    let (path, append) = parse_raw_write_chunk_headers(request.headers())?;
    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, Path::new(&path))?;
    let bytes: Vec<u8> = match request.body() {
        tauri::ipc::InvokeBody::Raw(raw) => {
            if raw.len() > MAX_WRITE_CHUNK_BYTES {
                return Err(format!("Write chunk too large ({} bytes)", raw.len()));
            }
            raw.clone()
        }
        tauri::ipc::InvokeBody::Json(_) => {
            return Err("Expected raw binary payload for write_file_chunk_raw.".to_string());
        }
    };

    tauri::async_runtime::spawn_blocking(move || {
        write_file_chunk_sync(&path, &bytes, append, false, false, false)
    })
    .await
    .map_err(|e| format!("write_file_chunk_raw task join error: {e}"))?
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn write_file_chunk(
    #[allow(unused)] app: AppHandle,
    path: String,
    data: Option<Vec<u8>>,
    data_b64: Option<String>,
    append: bool,
    done: Option<bool>,
    discard: Option<bool>,
    sync: Option<bool>,
) -> Result<(), String> {
    let done = done.unwrap_or(false);
    let discard = discard.unwrap_or(false);
    let sync = sync.unwrap_or(true);
    let bytes = if let Some(b64) = data_b64 {
        let max_b64_len = (MAX_WRITE_CHUNK_BYTES / 3 + 1) * 4 + 16;
        if b64.len() > max_b64_len {
            return Err(format!("Base64 write chunk too large ({} bytes)", b64.len()));
        }
        decode_base64(&b64)?
    } else {
        data.unwrap_or_default()
    };
    if bytes.len() > MAX_WRITE_CHUNK_BYTES {
        return Err(format!("Write chunk too large ({} bytes)", bytes.len()));
    }

    if path.starts_with("content://") {
        #[cfg(target_os = "android")]
        return tauri::async_runtime::spawn_blocking(move || {
            write_content_uri_chunk_sync(&app, &path, &bytes, append, done, discard, sync)
        })
        .await
        .map_err(|e| format!("write_file_chunk content URI task join error: {e}"))?;

        #[cfg(not(target_os = "android"))]
        return Err("content:// URIs are only supported on Android".to_string());
    }

    #[cfg(any(target_os = "android", target_os = "ios"))]
    ensure_mobile_allowed_path(&app, &normalize_local_file_path(&path)?)?;
    tauri::async_runtime::spawn_blocking(move || {
        write_file_chunk_sync(&path, &bytes, append, done, discard, sync)
    })
    .await
    .map_err(|e| format!("write_file_chunk task join error: {e}"))?
}

fn preview_cache_root(app: &AppHandle) -> Result<PathBuf, String> {
    let base = app
        .path()
        .app_local_data_dir()
        .map_err(|e| format!("Failed to resolve app_local_data_dir: {e}"))?;
    let dir = base.join("preview_cache");
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("Failed to create preview_cache dir: {e}"))?;
    Ok(dir)
}

fn sanitize_preview_cache_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("preview.bin");
    let cleaned: String = base
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control()
            {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('.').trim();
    if trimmed.is_empty() {
        "preview.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

#[tauri::command]
async fn convert_image_for_preview(
    app: AppHandle,
    source_path: String,
    max_dimension: Option<u32>,
    dest_file_name: Option<String>,
    delete_source: Option<bool>,
) -> Result<Option<String>, String> {
    #[cfg(target_os = "macos")]
    {
        use sha2::{Digest, Sha256};
        let src = normalize_local_file_path(&source_path)?;
        let meta = std::fs::metadata(&src)
            .map_err(|e| format!("Source image unreadable {}: {e}", src.display()))?;
        if !meta.is_file() || meta.len() == 0 {
            return Ok(None);
        }
        let max_dim = max_dimension.unwrap_or(2048).clamp(64, 4096);
        let root = preview_cache_root(&app)?;
        let explicit_dest = dest_file_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(sanitize_preview_cache_filename);
        let has_explicit_dest = explicit_dest.is_some();

        let dest = if let Some(name) = explicit_dest {
            root.join(name)
        } else {
            let mtime_secs = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);

            let mut hasher = Sha256::new();
            hasher.update(src.to_string_lossy().as_bytes());
            hasher.update(meta.len().to_le_bytes());
            hasher.update(mtime_secs.to_le_bytes());
            hasher.update(max_dim.to_le_bytes());
            let digest = hasher.finalize();
            let mut key = String::with_capacity(24);
            for b in &digest[..12] {
                use std::fmt::Write;
                let _ = write!(&mut key, "{b:02x}");
            }
            root.join(format!("img_{key}_{max_dim}.jpg"))
        };

        // Safety guard: only delete staged temp sources that live strictly inside preview_cache/.
        let cleanup_src = if delete_source.unwrap_or(false) {
            match (std::fs::canonicalize(&root), std::fs::canonicalize(&src)) {
                (Ok(canon_root), Ok(canon_src))
                    if canon_src.starts_with(&canon_root) && canon_src != dest =>
                {
                    Some(canon_src)
                }
                _ => None,
            }
        } else {
            None
        };

        if std::fs::metadata(&dest).is_ok_and(|m| m.is_file() && m.len() > 0) {
            if let Some(ref temp_src) = cleanup_src {
                if temp_src != &dest {
                    let _ = std::fs::remove_file(temp_src);
                }
            }
            return Ok(Some(dest.to_string_lossy().into_owned()));
        }

        let res = tauri::async_runtime::spawn_blocking(move || {
            struct RemoveOnDrop(Option<PathBuf>);
            impl Drop for RemoveOnDrop {
                fn drop(&mut self) {
                    if let Some(path) = self.0.take() {
                        let _ = std::fs::remove_file(path);
                    }
                }
            }
            let _src_guard = RemoveOnDrop(cleanup_src);
            let src = std::fs::canonicalize(&src)
                .map_err(|e| format!("Failed resolving source image path: {e}"))?;
            if !std::fs::metadata(&src).is_ok_and(|m| m.is_file()) {
                return Err("Source image path is not a regular file".to_string());
            }

            let tmp = temp_sibling(&dest, "jpg")?;
            let dim_str = max_dim.to_string();
            let jpeg_quality = if has_explicit_dest { "80" } else { "86" };
            let sips_ok = std::process::Command::new("/usr/bin/sips")
                .args([
                    "-s",
                    "format",
                    "jpeg",
                    "-s",
                    "formatOptions",
                    jpeg_quality,
                    "-Z",
                    &dim_str,
                ])
                .arg(&src)
                .arg("--out")
                .arg(&tmp)
                .output()
                .is_ok_and(|out| {
                    out.status.success()
                        && std::fs::metadata(&tmp).is_ok_and(|m| m.is_file() && m.len() > 0)
                });

            if sips_ok {
                std::fs::rename(&tmp, &dest)
                    .map_err(|e| format!("Failed caching converted image: {e}"))?;
                return Ok(Some(dest.to_string_lossy().into_owned()));
            }
            let _ = std::fs::remove_file(&tmp);

            // Fallback to QuickLook (`qlmanage -t`) for camera RAW/PSD/Office/iWork/3D variants `sips` declines.
            let ql_dir = temp_sibling(&dest, "qldir")?;
            let _ = std::fs::create_dir_all(&ql_dir);
            let ql_ok = std::process::Command::new("/usr/bin/qlmanage")
                .args(["-t", "-s", &dim_str, "-o"])
                .arg(&ql_dir)
                .arg(&src)
                .output()
                .is_ok_and(|out| out.status.success());

            if ql_ok {
                if let Some(file_name) = src.file_name().and_then(|n| n.to_str()) {
                    let ql_out = ql_dir.join(format!("{file_name}.png"));
                    if std::fs::metadata(&ql_out).is_ok_and(|m| m.is_file() && m.len() > 0) {
                        let wants_jpg = has_explicit_dest
                            && dest
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_some_and(|e| {
                                    e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg")
                                });
                        if wants_jpg {
                            let reencode_ok = std::process::Command::new("/usr/bin/sips")
                                .args([
                                    "-s",
                                    "format",
                                    "jpeg",
                                    "-s",
                                    "formatOptions",
                                    "80",
                                    "-Z",
                                    &dim_str,
                                ])
                                .arg(&ql_out)
                                .arg("--out")
                                .arg(&tmp)
                                .output()
                                .is_ok_and(|out| {
                                    out.status.success()
                                        && std::fs::metadata(&tmp)
                                            .is_ok_and(|m| m.is_file() && m.len() > 0)
                                });
                            if reencode_ok {
                                let _ = std::fs::remove_dir_all(&ql_dir);
                                std::fs::rename(&tmp, &dest)
                                    .map_err(|e| format!("Failed caching QuickLook thumb: {e}"))?;
                                return Ok(Some(dest.to_string_lossy().into_owned()));
                            }
                            let _ = std::fs::remove_file(&tmp);
                        } else {
                            let png_dest = dest.with_extension("png");
                            let _ = std::fs::rename(&ql_out, &png_dest);
                            let _ = std::fs::remove_dir_all(&ql_dir);
                            return Ok(Some(png_dest.to_string_lossy().into_owned()));
                        }
                    }
                }
            }
            let _ = std::fs::remove_dir_all(&ql_dir);
            Ok::<Option<String>, String>(None)
        })
        .await
        .map_err(|e| format!("convert_image_for_preview join error: {e}"))??;

        Ok(res)
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = (app, source_path, max_dimension, dest_file_name, delete_source);
        Ok(None)
    }
}

fn is_stage_cache_filename(name: &str) -> bool {
    name.starts_with("dl_stage_")
        || name.starts_with("up_stage_")
        || name.starts_with("zip_stage_")
}

fn is_temp_preview_cache_filename(name: &str) -> bool {
    name.ends_with(".part")
        || name.contains(".tmp-")
        || name.starts_with("heic_src_")
        || name.starts_with("thumb_src_")
        || name.starts_with("up_thumb_")
        || name.starts_with("buf_")
        || name.starts_with("edit_")
        || is_stage_cache_filename(name)
}

#[tauri::command]
fn get_preview_cache_path(app: AppHandle, file_name: String) -> Result<String, String> {
    let root = preview_cache_root(&app)?;
    let safe = sanitize_preview_cache_filename(&file_name);
    Ok(root.join(safe).to_string_lossy().into_owned())
}

#[tauri::command]
fn check_preview_cache(
    app: AppHandle,
    file_name: String,
    expected_size: Option<u64>,
) -> Result<Option<String>, String> {
    let root = preview_cache_root(&app)?;
    let safe = sanitize_preview_cache_filename(&file_name);
    let path = root.join(safe);
    let Ok(meta) = std::fs::metadata(&path) else {
        return Ok(None);
    };
    if !meta.is_file() || meta.len() == 0 {
        return Ok(None);
    }
    if let Some(expected) = expected_size {
        if expected > 0 && meta.len() != expected {
            return Ok(None);
        }
    }
    Ok(Some(path.to_string_lossy().into_owned()))
}

#[tauri::command]
async fn cleanup_preview_cache(
    app: AppHandle,
    max_bytes: Option<u64>,
    max_part_age_secs: Option<u64>,
) -> Result<(), String> {
    let root = preview_cache_root(&app)?;
    let default_max_bytes: u64 = if cfg!(any(target_os = "android", target_os = "ios")) {
        512 * 1024 * 1024
    } else {
        1_536 * 1024 * 1024
    };
    let max_bytes = max_bytes.unwrap_or(default_max_bytes);
    let max_part_age = Duration::from_secs(max_part_age_secs.unwrap_or(3600));

    tauri::async_runtime::spawn_blocking(move || {
        let Ok(entries) = std::fs::read_dir(&root) else {
            return Ok(());
        };
        let now = std::time::SystemTime::now();
        let mut files: Vec<(PathBuf, u64, std::time::SystemTime)> = Vec::new();
        let mut total_bytes: u64 = 0;

        // Sweep drag_out/ staged hard-links/copies so they cannot bypass max_bytes.
        let drag_out_dir = root.join("drag_out");
        if let Ok(sub_entries) = std::fs::read_dir(&drag_out_dir) {
            for sub in sub_entries.flatten() {
                if !sub.file_type().is_ok_and(|ft| ft.is_dir()) {
                    continue;
                }
                let sub_path = sub.path();
                if let Ok(staged) = std::fs::read_dir(&sub_path) {
                    let mut remaining = 0usize;
                    for item in staged.flatten() {
                        let Ok(meta) = item.metadata() else {
                            continue;
                        };
                        if !meta.is_file() {
                            continue;
                        }
                        let item_path = item.path();
                        let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
                        let expired = now
                            .duration_since(modified)
                            .map(|age| age > max_part_age)
                            .unwrap_or(false);
                        if expired {
                            let _ = std::fs::remove_file(&item_path);
                        } else {
                            remaining += 1;
                            let len = meta.len();
                            total_bytes = total_bytes.saturating_add(len);
                            files.push((item_path, len, modified));
                        }
                    }
                    if remaining == 0 {
                        let _ = std::fs::remove_dir(&sub_path);
                    }
                }
            }
        }

        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if !meta.is_file() {
                continue;
            }
            let path = entry.path();
            let modified = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            let file_name_str = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let is_stage = is_stage_cache_filename(file_name_str);
            let is_temp = is_stage || is_temp_preview_cache_filename(file_name_str);
            if is_temp {
                let age = now.duration_since(modified).unwrap_or_default();
                if age > max_part_age {
                    let _ = std::fs::remove_file(&path);
                    continue;
                }
                // Count staged transfers older than 5 minutes against max_bytes
                // so aborted uploads/downloads/ZIPs cannot bypass the cache cap.
                if is_stage && age > Duration::from_secs(300) {
                    let len = meta.len();
                    total_bytes = total_bytes.saturating_add(len);
                    files.push((path, len, modified));
                }
                continue;
            }
            let len = meta.len();
            total_bytes = total_bytes.saturating_add(len);
            files.push((path, len, modified));
        }

        if total_bytes > max_bytes {
            files.sort_by_key(|(_, _, modified)| *modified);
            for (path, len, _) in files {
                if total_bytes <= max_bytes {
                    break;
                }
                if std::fs::remove_file(&path).is_ok() {
                    total_bytes = total_bytes.saturating_sub(len);
                }
            }
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("cleanup_preview_cache join error: {e}"))?
}

/// Removes all files from `preview_cache/` (including decrypted previews, staged
/// uploads/downloads, and edit temporaries) plus any preserved WinFsp failed
/// staging files on logout or account switch.
#[tauri::command]
async fn clear_preview_cache_all(app: AppHandle) -> Result<(), String> {
    let root = preview_cache_root(&app)?;
    let app_data = app.path().app_data_dir().ok();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(entries) = std::fs::read_dir(&root) {
            for entry in entries.flatten() {
                let path = entry.path();
                if let Ok(meta) = std::fs::symlink_metadata(&path) {
                    if meta.file_type().is_file() || meta.file_type().is_symlink() {
                        let _ = std::fs::remove_file(&path);
                    } else if meta.file_type().is_dir() {
                        let _ = std::fs::remove_dir_all(&path);
                    }
                }
            }
        }
        if let Some(data_dir) = app_data {
            webdav_mount::purge_failed_staging_dir(&data_dir.join("winfsp_staging"));
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("clear_preview_cache_all join error: {e}"))?
}

fn is_blocked_viewer_extension(path: &Path) -> bool {
    let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "exe"
            | "msi"
            | "msp"
            | "msix"
            | "bat"
            | "cmd"
            | "com"
            | "scr"
            | "pif"
            | "ps1"
            | "psm1"
            | "vbs"
            | "vbe"
            | "wsf"
            | "wsh"
            | "hta"
            | "lnk"
            | "url"
            | "reg"
            | "inf"
            | "cpl"
            | "gadget"
            | "js"
            | "jse"
            | "mjs"
            | "cjs"
            | "app"
            | "dmg"
            | "pkg"
            | "command"
            | "tool"
            | "workflow"
            | "action"
            | "scpt"
            | "applescript"
            | "terminal"
            | "inetloc"
            | "webloc"
            | "fileloc"
            | "sh"
            | "bash"
            | "zsh"
            | "csh"
            | "ksh"
            | "run"
            | "py"
            | "rb"
            | "pl"
            | "jar"
            | "jnlp"
            | "desktop"
            | "deb"
            | "rpm"
            | "apk"
            | "ipa"
            | "dll"
            | "so"
            | "dylib"
            | "appimage"
    )
}

fn is_path_in_app_storage(app: &tauri::AppHandle, canon: &Path) -> bool {
    let allowed = [
        app.path().app_data_dir().ok(),
        app.path().app_local_data_dir().ok(),
        app.path().app_cache_dir().ok(),
    ];
    allowed.into_iter().flatten().any(|dir| {
        let cdir = std::fs::canonicalize(&dir).unwrap_or(dir);
        canon.starts_with(&cdir)
    })
}

/// Opens any file with the host system's default viewer application.
/// Uses tauri-plugin-opener on every platform so we never route a
/// user/Telegram-controlled filename through a shell (`cmd /C start`), which
/// is vulnerable to command injection on Windows.
#[tauri::command]
fn open_file_in_system_viewer(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let canon = std::fs::canonicalize(&path)
        .map_err(|e| format!("File not found for system viewer: {e}"))?;
    if !canon.is_file() {
        return Err("System viewer requires a regular file on disk.".to_string());
    }
    if is_blocked_viewer_extension(&canon) {
        return Err(
            "Refusing to launch executable, script, or installer files directly from TeleDrive."
                .to_string(),
        );
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    if !is_path_in_app_storage(&app, &canon) {
        return Err("Refusing to open file outside TeleDrive app storage.".to_string());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_path(canon.to_string_lossy().as_ref(), None::<&str>)
        .map_err(|e| format!("Failed to open file in system viewer: {e}"))
}

/// Opens a staged local file in macOS Quick Look (`qlmanage -p`) so proprietary
/// OS formats (.pages, .key, .numbers, .psd, .raw, .usdz, .stl, etc.) can be
/// previewed natively. Falls back to the default system viewer on other OSes.
#[tauri::command]
fn quick_look_file(app: tauri::AppHandle, path: String) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        let canonical = std::fs::canonicalize(&path)
            .map_err(|e| format!("File not found on disk for Quick Look: {e}"))?;
        if !canonical.is_file() {
            return Err("Quick Look requires a regular file on disk.".into());
        }
        if !is_path_in_app_storage(&app, &canonical) {
            return Err(
                "Quick Look is restricted to staged TeleDrive cache and offline files.".into(),
            );
        }
        let mut child = std::process::Command::new("/usr/bin/qlmanage")
            .arg("-p")
            .arg(&canonical)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed to launch Quick Look: {e}"))?;
        // Reap the child process asynchronously so Quick Look never leaves zombies.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        open_file_in_system_viewer(app, path)
    }
}

/// Launches the native Telegram app via its registered deep-link handler.
/// Uses tauri-plugin-opener (ShellExecute on Windows) instead of `cmd`.
#[tauri::command]
fn open_telegram_app(app: tauri::AppHandle, url: String) -> Result<(), String> {
    let trimmed = url.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Invalid Telegram URL.".to_string());
    }
    let parsed = tauri::Url::parse(trimmed).map_err(|_| "Malformed Telegram URL.".to_string())?;
    let allowed = match parsed.scheme() {
        "tg" => true,
        "https" => parsed.host_str().is_some_and(|h| {
            let lower = h.to_ascii_lowercase();
            matches!(
                lower.as_str(),
                "t.me" | "telegram.org" | "fragment.com" | "teledrive.space"
            ) || lower.ends_with(".t.me")
                || lower.ends_with(".telegram.org")
        }),
        _ => false,
    };
    if !allowed {
        return Err("Only tg:// and allowlisted Telegram https:// URLs are allowed.".to_string());
    }
    use tauri_plugin_opener::OpenerExt;
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|e| format!("Failed to open Telegram app: {e}"))
}

#[cfg(not(mobile))]
static MAIN_WINDOW_HIDDEN: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

#[cfg(not(mobile))]
fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("TeleDrive") {
        let _ = window.show();
        if window.is_minimized().unwrap_or(false) {
            let _ = window.unminimize();
        }
        let _ = window.set_focus();
        MAIN_WINDOW_HIDDEN.store(false, std::sync::atomic::Ordering::Relaxed);
        let _ = window.emit("teledrive://window-visibility", true);
    }
}

/// Desktop shell behaviour: closing the window keeps the process alive in the
/// system tray so uploads/downloads and scheduled backups keep running.
/// Quitting only happens through the tray menu (or Cmd+Q / app exit).
#[cfg(not(mobile))]
fn setup_desktop_shell(app: &tauri::App) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let show_item = MenuItem::with_id(app, "show", "Open TeleDrive", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "Quit TeleDrive", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show_item, &quit_item])?;

    let mut tray = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .tooltip("TeleDrive — Running in background")
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => show_main_window(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });

    let tray_icon = tauri::include_image!("./icons/tray-icon.png");
    tray = tray.icon(tray_icon);
    tray.build(app)?;

    if let Some(window) = app.get_webview_window("TeleDrive") {
        let handle = window.clone();
        MAIN_WINDOW_HIDDEN.store(false, std::sync::atomic::Ordering::Relaxed);
        window.on_window_event(move |event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                api.prevent_close();
                MAIN_WINDOW_HIDDEN.store(true, std::sync::atomic::Ordering::Relaxed);
                let _ = handle.emit("teledrive://window-visibility", false);
                let _ = handle.hide();
            }
            tauri::WindowEvent::Resized(_) => {
                let minimized = handle.is_minimized().unwrap_or(false);
                if minimized {
                    if !MAIN_WINDOW_HIDDEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                        let _ = handle.emit("teledrive://window-visibility", false);
                    }
                } else if handle.is_visible().unwrap_or(true)
                    && MAIN_WINDOW_HIDDEN.swap(false, std::sync::atomic::Ordering::Relaxed)
                {
                    let _ = handle.emit("teledrive://window-visibility", true);
                }
            }
            tauri::WindowEvent::Focused(true)
                if handle.is_visible().unwrap_or(true)
                    && !handle.is_minimized().unwrap_or(false)
                    && MAIN_WINDOW_HIDDEN.swap(false, std::sync::atomic::Ordering::Relaxed) =>
            {
                let _ = handle.emit("teledrive://window-visibility", true);
            }
            _ => {}
        });
    }

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Build the Tauri application.
    // Some plugins are desktop-only (single-instance, shell, process) because they rely on
    // desktop windowing or system APIs that are not available in Android/iOS sandboxes.
    // The cfg(mobile) / cfg(not(mobile)) guards below ensure the correct
    // plugin set is registered at compile time for each target platform.
    let builder = tauri::Builder::default();

    // Register single-instance FIRST on desktop so secondary launches focus the
    // running instance and exit before tray icons or file watchers initialize.
    #[cfg(not(mobile))]
    let builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        show_main_window(app);
    }));

    let builder = builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init());

    // Desktop-only plugin: autostart is not available on Android/iOS
    #[cfg(not(mobile))]
    let builder = builder.plugin(
        tauri_plugin_autostart::Builder::new()
            .app_name("TeleDrive")
            .build(),
    );

    builder
        .manage(proxy::ProxySocketState::default())
        .manage(cache::CacheState::default())
        .manage(webdav::WebdavState::default())
        .manage(webdav_mount::MountState::default())
        .invoke_handler(tauri::generate_handler![
            log_vault_state,
            get_vault_state,
            export_diagnostics,
            save_session,
            save_account_session,
            load_accounts,
            set_active_account,
            remove_account_session,
            load_session,
            clear_session,
            clear_session_only,
            save_vault_value,
            load_vault_value,
            delete_vault_value,
            quarantine_vault_value,
            load_backup_manifest,
            save_backup_manifest,
            append_backup_manifest_journal,
            quarantine_backup_manifest,
            start_backup_watch,
            stop_backup_watch,
            get_default_sync_folder,
            ensure_sync_folder,
            reveal_folder_in_os,
            start_sync_folder_watch,
            stop_sync_folder_watch,
            get_sync_folder_status,
            ensure_sync_subdir,
            commit_sync_temp_file,
            remove_sync_temp_file,
            trash_sync_file,
            delete_backed_up_files,
            start_backup_scheduler,
            stop_backup_scheduler,
            read_dir_recursive,
            collect_upload_paths,
            cancel_backup_walk,
            get_app_data_dir,
            read_file_chunk,
            read_file_prefix,
            zip_writer::zip_writer_open,
            zip_writer::zip_writer_begin_entry,
            zip_writer::zip_writer_write_chunk,
            zip_writer::zip_writer_end_entry,
            zip_writer::zip_writer_finish,
            zip_writer::zip_writer_abort,
            search::search_index_sync,
            search::search_index_query,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_m0_smoke_test,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_download_to_path,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_download_range_to_path,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_download_cancel,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_download_prefix,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_fetch_thumbnails,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_zip_download,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_register_native_stream,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_upload_file,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_upload_cancel,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_upload_checkpoint_load,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_upload_checkpoint_clear,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_gzip_compress,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_gzip_decompress,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_send_code,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_resend_code,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_sign_in,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_check_password,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_export_qr,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_cancel,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_start_realtime_sync,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_shutdown,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_list_channels,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_create_channel,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_resolve_channel,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_resolve_username,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_clone_messages,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_get_messages,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_get_history,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_search_messages,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_send_text_message,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_edit_text_message,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_delete_messages,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_pin_message,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_auth_log_out,
            #[cfg(feature = "native-mtproto")]
            mtproto::mtproto_generate_thumbnail_to_cache,
            hash_file,
            write_file_binary,
            write_file_chunk,
            write_file_chunk_raw,
            convert_image_for_preview,
            get_preview_cache_path,
            check_preview_cache,
            cleanup_preview_cache,
            clear_preview_cache_all,
            drag_out::stage_file_for_drag,
            drag_out::start_native_file_drag,
            ios_lazy_picker::ios_pick_photos_lazy,
            ios_lazy_picker::ios_prepare_lazy_photo,
            ios_lazy_picker::ios_release_lazy_photo,
            media_stream::register_media_stream,
            media_stream::unregister_media_stream,
            media_stream::push_media_stream_chunk,
            media_stream::push_media_stream_error,
            open_file_in_system_viewer,
            quick_look_file,
            open_telegram_app,
            check_biometrics_available,
            authenticate_device_owner,
            desktop_settings::get_desktop_startup_settings,
            desktop_settings::set_launch_at_login,
            desktop_settings::set_start_minimized_to_tray,
            webdav::get_webdav_settings,
            webdav::set_webdav_settings,
            webdav::webdav_bridge_ready,
            webdav::regenerate_webdav_password,
            webdav::webdav_bridge_response,
            webdav::webdav_sync_catalog,
            webdav::webdav_clear_catalog,
            cache::get_cache_settings,
            cache::set_cache_settings,
            cache::clear_cache,
            cache::get_cache_stats,
            cache::cache_get_generation,
            cache::cache_lookup_range,
            cache::cache_store_range,
            cache::cache_invalidate_path,
            webdav_mount::start_webdav_mount,
            webdav_mount::stop_webdav_mount,
            webdav_mount::get_mount_status,
            proxy::get_proxy_settings,
            proxy::save_proxy_settings,
            proxy::test_proxy_connection,
            proxy::discover_telegram_route,
            proxy::proxy_socket_connect,
            proxy::proxy_socket_write,
            proxy::proxy_socket_close,
        ])
        .setup(|app| {
            #[cfg(not(mobile))]
            let start_minimized = desktop_settings::load_sync(app.handle()).start_minimized_to_tray;
            #[cfg(mobile)]
            let start_minimized = false;

            if let Some(window_config) = app.config().app.windows.first().cloned() {
                let mut window_builder =
                    tauri::WebviewWindowBuilder::from_config(app.handle(), &window_config)?;
                if start_minimized {
                    window_builder = window_builder.visible(false);
                }
                window_builder.build()?;
            }

            #[cfg(not(mobile))]
            setup_desktop_shell(app)?;

            cache::initialize(app.handle());
            webdav::initialize(app.handle());
            webdav_mount::initialize(app.handle());

            #[cfg(debug_assertions)]
            {
                #[cfg(not(mobile))]
                if !start_minimized {
                    if let Some(window) = app.get_webview_window("TeleDrive") {
                        window.open_devtools();
                    }
                }
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app_handle, _event| {
            match &_event {
                tauri::RunEvent::Exit => {
                    webdav::shutdown(_app_handle);
                    cache::flush_on_exit(_app_handle);
                    #[cfg(desktop)]
                    backup_watch::stop_all();
                    #[cfg(desktop)]
                    sync_folder::stop_watch();
                    clear_open_file_handles();
                    zip_writer::abort_all();
                    search::clear();
                    #[cfg(feature = "native-mtproto")]
                    mtproto::auth::cancel_auth_sync();
                    #[cfg(feature = "native-mtproto")]
                    mtproto::upload::cancel_all_uploads();
                    #[cfg(feature = "native-mtproto")]
                    mtproto::download::cancel_all_downloads();
                    #[cfg(feature = "native-mtproto")]
                    mtproto::runtime::shutdown_shared_sync();
                }
                #[cfg(target_os = "macos")]
                tauri::RunEvent::Reopen { .. } => show_main_window(_app_handle),
                _ => {}
            }
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "teledrive-{tag}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[test]
    fn atomic_write_replaces_existing_file_without_leftover_temp() {
        let dir = temp_path("atomic");
        let path = dir.join("manifest.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"old").unwrap();

        atomic_write(&path, b"new").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn atomic_write_creates_missing_parent_directories() {
        let dir = temp_path("nested");
        let path = dir.join("a/b/manifest.json");

        atomic_write(&path, b"payload").unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "payload");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hash_file_matches_known_sha256_vector() {
        let dir = temp_path("hash");
        let path = dir.join("abc.txt");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"abc").unwrap();

        assert_eq!(
            hash_file_sync(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn manifest_generation_is_zero_when_file_is_missing() {
        let path = temp_path("missing").join("manifest.json");
        assert_eq!(manifest_generation_at(&path).unwrap(), 0);
    }

    #[test]
    fn manifest_generation_reads_the_persisted_value() {
        let dir = temp_path("generation");
        let path = dir.join("manifest.json");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, br#"{"generation":7}"#).unwrap();

        assert_eq!(manifest_generation_at(&path).unwrap(), 7);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn chunked_write_appends_until_finalized() {
        let dir = temp_path("chunks");
        let path = dir.join("download.bin");
        let path_str = path.to_str().unwrap();

        write_file_chunk_sync(path_str, b"hello ", false, false, false, false).unwrap();
        write_file_chunk_sync(path_str, b"world", true, false, false, false).unwrap();

        assert!(!path.exists(), "destination must stay untouched until done");
        write_file_chunk_sync(path_str, b"", true, true, false, true).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hello world");

        // Starting a fresh non-append stream truncates even if a cached handle existed previously
        write_file_chunk_sync(path_str, b"stale", false, false, false, false).unwrap();
        write_file_chunk_sync(path_str, b"fresh", false, false, false, false).unwrap();
        write_file_chunk_sync(path_str, b"", true, true, false, true).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "fresh");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn discarding_a_chunked_write_leaves_the_destination_untouched() {
        let dir = temp_path("discard");
        let path = dir.join("download.bin");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, b"existing").unwrap();
        let path_str = path.to_str().unwrap();

        write_file_chunk_sync(path_str, b"partial", false, false, false, false).unwrap();
        write_file_chunk_sync(path_str, b"", true, false, true, false).unwrap();

        assert_eq!(std::fs::read_to_string(&path).unwrap(), "existing");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "temp file must be removed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn decode_base64_decodes_valid_and_padded_inputs() {
        assert_eq!(decode_base64("").unwrap(), b"");
        assert_eq!(decode_base64("Zg==").unwrap(), b"f");
        assert_eq!(decode_base64("Zm8=").unwrap(), b"fo");
        assert_eq!(decode_base64("Zm9v").unwrap(), b"foo");
        assert_eq!(decode_base64("SGVs bG8s\nIHdvcmxkIQ==").unwrap(), b"Hello, world!");
        assert!(decode_base64("abc").is_err());
        assert!(decode_base64("ab*=").is_err());
    }

    #[test]
    fn sanitize_preview_cache_filename_strips_traversal_and_unsafe_chars() {
        assert_eq!(sanitize_preview_cache_filename("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_preview_cache_filename("123_clip:2026*final?.mkv"),
            "123_clip_2026_final_.mkv"
        );
        assert_eq!(sanitize_preview_cache_filename("..."), "preview.bin");
    }

    #[test]
    fn android_storage_path_allows_shared_storage_and_blocks_private_paths() {
        let data_dir = Path::new("/data/user/0/com.teledrive.app/files");
        assert!(is_allowed_android_storage_path(
            Path::new("/data/user/0/com.teledrive.app/files/backups"),
            data_dir
        ));
        assert!(is_allowed_android_storage_path(
            Path::new("/storage/emulated/0/DCIM/Camera"),
            data_dir
        ));
        assert!(is_allowed_android_storage_path(
            Path::new("/storage/emulated/0/Download"),
            data_dir
        ));
        assert!(is_allowed_android_storage_path(
            Path::new("/storage/1234-5678/Photos"),
            data_dir
        ));
        assert!(is_allowed_android_storage_path(
            Path::new("/sdcard/Documents"),
            data_dir
        ));

        assert!(!is_allowed_android_storage_path(
            Path::new("relative/folder"),
            data_dir
        ));
        assert!(!is_allowed_android_storage_path(
            Path::new("/storage/emulated/0/../system"),
            data_dir
        ));
        assert!(!is_allowed_android_storage_path(
            Path::new("/storage"),
            data_dir
        ));
        assert!(!is_allowed_android_storage_path(
            Path::new("/storage/emulated"),
            data_dir
        ));
        assert!(!is_allowed_android_storage_path(
            Path::new("/data/user/0/com.other.app/files"),
            data_dir
        ));
        assert!(!is_allowed_android_storage_path(
            Path::new("/etc/passwd"),
            data_dir
        ));
    }

    #[test]
    fn raw_write_headers_decode_utf8_paths_and_reject_content_uris() {
        let mut headers = tauri::http::HeaderMap::new();
        // "/tmp/café 🎬.mkv" UTF-8 -> L3RtcC9jYWbDqSDwn46sLm1rdg==
        headers.insert(
            "x-file-path-b64",
            tauri::http::HeaderValue::from_static("L3RtcC9jYWbDqSDwn46sLm1rdg=="),
        );
        headers.insert("x-append", tauri::http::HeaderValue::from_static("1"));

        let (decoded, append) = parse_raw_write_chunk_headers(&headers).unwrap();
        assert_eq!(decoded, "/tmp/café 🎬.mkv");
        assert!(append);

        // Missing x-append defaults cleanly to false
        let mut no_append = tauri::http::HeaderMap::new();
        no_append.insert(
            "x-file-path-b64",
            tauri::http::HeaderValue::from_static("L3RtcC9maWxlLmJpbg=="),
        );
        assert_eq!(
            parse_raw_write_chunk_headers(&no_append).unwrap(),
            ("/tmp/file.bin".to_string(), false)
        );

        // Rejects Android content:// URIs on raw path command
        let mut content_headers = tauri::http::HeaderMap::new();
        content_headers.insert(
            "x-file-path-b64",
            tauri::http::HeaderValue::from_static("Y29udGVudDovL2Rvd25sb2Fkcy8x"),
        );
        assert!(parse_raw_write_chunk_headers(&content_headers).is_err());
    }

    #[test]
    fn multi_account_session_store_migrates_switches_and_removes_cleanly() {
        let dir = temp_path("multi-accounts");
        let path = dir.join("teledrive_session.json");
        std::fs::create_dir_all(&dir).unwrap();

        // 1. Legacy single-account JSON auto-migrates into accounts[]
        std::fs::write(
            &path,
            br#"{"session":"sess-a","phone":"+911111111111"}"#,
        )
        .unwrap();
        let migrated = read_session_store_at(&path).unwrap();
        assert_eq!(migrated.accounts.len(), 1);
        assert_eq!(migrated.active_account_id.as_deref(), Some("+911111111111"));

        // 2. Adding second (Premium) account preserves first account
        upsert_account_at(
            &path,
            SavedAccountRecord {
                id: "+912222222222".to_string(),
                phone: "+912222222222".to_string(),
                session: "sess-b".to_string(),
                display_name: Some("Alice".to_string()),
                username: Some("alice".to_string()),
                user_id: Some("999".to_string()),
                is_premium: true,
                api_id: None,
                api_hash: None,
                last_used_at: 200,
            },
        )
        .unwrap();

        let after_second = read_session_store_at(&path).unwrap();
        assert_eq!(after_second.accounts.len(), 2);
        assert_eq!(after_second.active_account_id.as_deref(), Some("+912222222222"));
        assert_eq!(after_second.session.as_deref(), Some("sess-b"));

        // 3. Switch back to first account without losing the second
        let switched = set_active_account_at(&path, "+911111111111").unwrap();
        assert_eq!(switched.session, "sess-a");
        let after_switch = read_session_store_at(&path).unwrap();
        assert_eq!(after_switch.active_account_id.as_deref(), Some("+911111111111"));
        assert_eq!(after_switch.accounts.len(), 2);

        // 4. Remove active account preserves inactive account
        let after_remove = remove_account_at(&path, "+911111111111").unwrap();
        assert_eq!(after_remove.accounts.len(), 1);
        assert_eq!(after_remove.accounts[0].id, "+912222222222");
        assert!(after_remove.session.is_none());

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn collect_upload_paths_preserves_nested_cjk_folders_and_empty_dirs() {
        let root = temp_path("collect-upload-cjk");
        let folder = root.join("日本語フォルダ");
        let sub_cn = folder.join("中文目录").join("DeepSub");
        let empty_jp = folder.join("空フォルダ");
        let loose_file = root.join("単体ファイル.txt");
        let empty_root = root.join("EmptyRoot");

        std::fs::create_dir_all(&sub_cn).unwrap();
        std::fs::create_dir_all(&empty_jp).unwrap();
        std::fs::create_dir_all(&empty_root).unwrap();

        let nested_file = sub_cn.join("テスト報告.md");
        std::fs::write(&nested_file, b"hello cjk").unwrap();
        std::fs::write(&loose_file, b"single").unwrap();

        let res = collect_upload_paths_sync(&[
            folder.to_string_lossy().into_owned(),
            loose_file.to_string_lossy().into_owned(),
            empty_root.to_string_lossy().into_owned(),
        ]);

        assert!(res.skipped_errors.is_empty());
        assert!(!res.truncated);
        assert_eq!(res.files.len(), 2);

        let nested_entry = res
            .files
            .iter()
            .find(|f| f.name == "テスト報告.md")
            .expect("nested CJK file collected");
        assert_eq!(
            nested_entry.relative_path.as_deref(),
            Some("日本語フォルダ/中文目录/DeepSub/テスト報告.md")
        );
        assert_eq!(nested_entry.size, 9);

        let loose_entry = res
            .files
            .iter()
            .find(|f| f.name == "単体ファイル.txt")
            .expect("loose CJK file collected");
        assert_eq!(loose_entry.relative_path, None);
        assert_eq!(loose_entry.size, 6);

        assert!(res
            .empty_folder_paths
            .contains(&"/日本語フォルダ/空フォルダ".to_string()));
        assert!(res.empty_folder_paths.contains(&"/EmptyRoot".to_string()));

        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn is_temp_preview_cache_filename_identifies_staged_sources() {
        assert!(is_temp_preview_cache_filename("foo.part"));
        assert!(is_temp_preview_cache_filename("thumb.tmp-1234.jpg"));
        assert!(is_temp_preview_cache_filename("heic_src_abc_IMG_0159.HEIC"));
        assert!(is_temp_preview_cache_filename("thumb_src_-1004372075300_5509.heic"));
        assert!(!is_temp_preview_cache_filename("thumb_-1004372075300_5509.jpg"));
        assert!(!is_temp_preview_cache_filename("img_4a288e7a65e142609d4bf4ed_320.jpg"));
    }

    #[test]
    fn read_file_chunk_enforces_exact_eof_boundaries() {
        use tauri::ipc::IpcResponse;
        let dir = temp_path("read-file-chunk-bounds");
        std::fs::create_dir_all(&dir).unwrap();
        let chunk_sz: usize = 512 * 1024;
        for (name, len) in [
            ("empty.bin", 0usize),
            ("under.bin", chunk_sz - 1),
            ("exact.bin", chunk_sz),
            ("over.bin", chunk_sz + 1),
        ] {
            let p = dir.join(name);
            let data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            std::fs::write(&p, &data).unwrap();
            let path_str = p.to_string_lossy().into_owned();

            // Reading 0 bytes at offset 0 succeeds on every size including 0.
            let zero_res = tauri::async_runtime::block_on(read_file_chunk_inner(path_str.clone(), 0, 0))
                .expect("zero read");
            match zero_res.body().expect("zero body") {
                tauri::ipc::InvokeResponseBody::Raw(b) => assert!(b.is_empty()),
                _ => panic!("expected raw body"),
            }

            // Reading past EOF fails cleanly instead of panicking or truncating silently.
            let oob = tauri::async_runtime::block_on(read_file_chunk_inner(
                path_str.clone(),
                0,
                (len as u64) + 1,
            ));
            assert!(oob.is_err(), "{name} should reject length past EOF");

            if len > 0 {
                let first_len = (chunk_sz.min(len)) as u64;
                let res = tauri::async_runtime::block_on(read_file_chunk_inner(
                    path_str.clone(),
                    0,
                    first_len,
                ))
                .expect("first chunk");
                match res.body().expect("first body") {
                    tauri::ipc::InvokeResponseBody::Raw(b) => {
                        assert_eq!(b.as_slice(), &data[..first_len as usize]);
                    }
                    _ => panic!("expected raw body"),
                }
                if len > chunk_sz {
                    let tail = tauri::async_runtime::block_on(read_file_chunk_inner(
                        path_str,
                        chunk_sz as u64,
                        (len - chunk_sz) as u64,
                    ))
                    .expect("tail chunk");
                    match tail.body().expect("tail body") {
                        tauri::ipc::InvokeResponseBody::Raw(b) => {
                            assert_eq!(b.as_slice(), &data[chunk_sz..]);
                        }
                        _ => panic!("expected raw body"),
                    }
                }
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn redact_diagnostics_text_strips_secrets_tokens_and_phones() {
        let session = format!("1{}", "A".repeat(120));
        let input = format!(
            "ok line: DC2 route=wss\n\
             sessionString={session}\n\
             apiHash=abcdef123456\n\
             password: my-secret\n\
             user +919876543210 connected with {session}\n\
             proxy secret=\"deadbeef\"\n\
             token=abc123 phone_code_hash=xyz789\n\
             rawkey 0123456789abcdef0123456789abcdef\n"
        );
        let redacted = redact_diagnostics_text(&input);
        assert!(redacted.contains("ok line: DC2 route=wss"));
        assert!(!redacted.contains(&session));
        assert!(!redacted.contains("abcdef123456"));
        assert!(!redacted.contains("my-secret"));
        assert!(!redacted.contains("+919876543210"));
        assert!(!redacted.contains("deadbeef"));
        assert!(!redacted.contains("abc123"));
        assert!(!redacted.contains("xyz789"));
        assert!(!redacted.contains("0123456789abcdef0123456789abcdef"));
        assert!(redacted.contains("[REDACTED_SECRET_LINE]"));
        assert!(redacted.contains("[REDACTED_PHONE]"));
        assert!(redacted.contains("[REDACTED_TOKEN]"));
        assert!(redacted.contains("[REDACTED_TOKEN]"));
    }
}
