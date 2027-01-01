//! Native phone / code / 2FA / QR login state machine (Phase 2 M3).
//!
//! Exports a 100% GramJS-compatible `StringSession` string on completion so
//! multi-account switching and rollback to GramJS remain completely lossless.

use std::collections::HashMap;
use std::net::SocketAddrV4;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use grammers_client::client::{LoginToken, PasswordToken};
use grammers_client::{Client, SignInError};
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool, SenderPoolHandle};
use grammers_session::storages::MemorySession;
use grammers_session::{Session, SessionData};
use grammers_tl_types as tl;
use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::mtproto::proxy_bridge::ProxyBridge;
use crate::mtproto::session;
use crate::proxy::{ProxySettings, ProxyType};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthUserProfile {
    pub user_id: String,
    pub phone: String,
    pub username: Option<String>,
    pub display_name: String,
    pub is_premium: bool,
    pub session_string: String,
    pub dc_id: i32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum AuthOutcome {
    Authorized { profile: AuthUserProfile },
    PasswordRequired { hint: Option<String> },
    SignUpRequired,
    InvalidCode,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum QrLoginStep {
    Token { url: String, expires: i32 },
    PasswordRequired { hint: Option<String> },
    Authorized { profile: AuthUserProfile },
}

struct PendingAuth {
    client: Client,
    handle: SenderPoolHandle,
    runner_task: JoinHandle<()>,
    session: Arc<MemorySession>,
    canonical_dcs: HashMap<i32, SocketAddrV4>,
    _bridge: Option<ProxyBridge>,
    api_id: i32,
    api_hash: String,
    phone: Option<String>,
    login_token: Option<LoginToken>,
    password_token: Option<PasswordToken>,
}

fn resolve_export_endpoint(
    dc_id: i32,
    current_ipv4: SocketAddrV4,
    canonical_dcs: &HashMap<i32, SocketAddrV4>,
) -> SocketAddrV4 {
    if !current_ipv4.ip().is_loopback() {
        return current_ipv4;
    }
    canonical_dcs
        .get(&dc_id)
        .copied()
        .or_else(|| session::canonical_dc_ipv4(dc_id))
        .unwrap_or(current_ipv4)
}

impl PendingAuth {
    async fn shutdown(self) {
        self.handle.quit();
        let _ = tokio::time::timeout(Duration::from_secs(3), self.runner_task).await;
        drop(self._bridge);
    }

    async fn export_profile(&self, fallback_phone: &str) -> Result<AuthUserProfile, String> {
        let dc_id = self
            .session
            .home_dc_id()
            .map_err(|e| format!("Failed reading home DC: {e}"))?;
        let dc_opt = self
            .session
            .dc_option(dc_id)
            .map_err(|e| format!("Failed reading DC option: {e}"))?
            .ok_or_else(|| format!("Missing DC {dc_id} option after login."))?;
        let auth_key = dc_opt
            .auth_key
            .ok_or_else(|| "Missing auth key after login.".to_string())?;
        let export_addr = resolve_export_endpoint(dc_id, dc_opt.ipv4, &self.canonical_dcs);
        let server_addr = export_addr.ip().to_string();
        let port = export_addr.port();
        let session_string =
            session::encode_gramjs_string_session(dc_id, &server_addr, port, &auth_key)?;

        let users = self
            .client
            .invoke(&tl::functions::users::GetUsers {
                id: vec![tl::enums::InputUser::UserSelf],
            })
            .await
            .map_err(|e| format!("users.GetUsers failed: {e}"))?;
        let tl::enums::User::User(u) = users
            .into_iter()
            .next()
            .ok_or_else(|| "users.GetUsers returned empty user list.".to_string())?
        else {
            return Err("users.GetUsers returned empty user.".to_string());
        };

        let first = u.first_name.unwrap_or_default();
        let last = u.last_name.unwrap_or_default();
        let display_name = format!("{first} {last}").trim().to_string();
        let phone = u
            .phone
            .filter(|p| !p.is_empty())
            .unwrap_or_else(|| fallback_phone.to_string());

        Ok(AuthUserProfile {
            user_id: u.id.to_string(),
            phone,
            username: u.username,
            display_name: if display_name.is_empty() {
                "Telegram User".to_string()
            } else {
                display_name
            },
            is_premium: u.premium,
            session_string,
            dc_id,
        })
    }
}

static AUTH_SLOT: OnceLock<AsyncMutex<Option<PendingAuth>>> = OnceLock::new();

fn auth_slot() -> &'static AsyncMutex<Option<PendingAuth>> {
    AUTH_SLOT.get_or_init(|| AsyncMutex::new(None))
}

async fn start_pending_auth(
    api_id: i32,
    api_hash: String,
    proxy_settings: ProxySettings,
) -> Result<PendingAuth, String> {
    let mut session_data = SessionData::default();
    let canonical_dcs: HashMap<i32, SocketAddrV4> = session_data
        .dc_options
        .iter()
        .map(|(&dc_id, opt)| (dc_id, opt.ipv4))
        .collect();
    let use_bridge = proxy_settings.enabled && proxy_settings.proxy_type != ProxyType::Direct;
    let bridge = if use_bridge {
        let mut b = ProxyBridge::new(proxy_settings.clone());
        let dc_ids: Vec<i32> = session_data.dc_options.keys().copied().collect();
        for dc_id in dc_ids {
            if let Some(dc_opt) = session_data.dc_options.get_mut(&dc_id) {
                let target_host = dc_opt.ipv4.ip().to_string();
                let target_port = dc_opt.ipv4.port();
                dc_opt.ipv4 = b.bind_dc(dc_id, target_host, target_port).await?;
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

    Ok(PendingAuth {
        client,
        handle,
        runner_task,
        session: mem_session,
        canonical_dcs,
        _bridge: bridge,
        api_id,
        api_hash,
        phone: None,
        login_token: None,
        password_token: None,
    })
}

pub fn format_qr_login_url(token: &[u8]) -> String {
    let b64 = session::encode_base64(token)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string();
    format!("tg://login?token={b64}")
}

pub async fn send_code(
    api_id: i32,
    api_hash: String,
    phone: String,
    proxy_settings: ProxySettings,
) -> Result<(), String> {
    let mut slot = auth_slot().lock().await;
    if let Some(prev) = slot.take() {
        prev.shutdown().await;
    }
    let mut pending = start_pending_auth(api_id, api_hash.clone(), proxy_settings).await?;
    let token = pending
        .client
        .request_login_code(&phone, &api_hash)
        .await
        .map_err(|e| format!("request_login_code failed: {e}"))?;
    pending.phone = Some(phone);
    pending.login_token = Some(token);
    *slot = Some(pending);
    Ok(())
}

pub async fn sign_in_code(code: String) -> Result<AuthOutcome, String> {
    let mut slot = auth_slot().lock().await;
    let pending = slot
        .as_mut()
        .ok_or_else(|| "No active login session. Call send_code first.".to_string())?;
    let token = pending
        .login_token
        .take()
        .ok_or_else(|| "Missing login token.".to_string())?;

    match pending.client.sign_in(&token, code.trim()).await {
        Ok(_) => {
            let phone = pending.phone.clone().unwrap_or_default();
            let profile = pending.export_profile(&phone).await?;
            if let Some(done) = slot.take() {
                done.shutdown().await;
            }
            Ok(AuthOutcome::Authorized { profile })
        }
        Err(SignInError::PasswordRequired(pw_token)) => {
            let hint = pw_token.hint().map(str::to_string);
            pending.password_token = Some(pw_token);
            Ok(AuthOutcome::PasswordRequired { hint })
        }
        Err(SignInError::SignUpRequired) => Ok(AuthOutcome::SignUpRequired),
        Err(SignInError::InvalidCode) => {
            pending.login_token = Some(token);
            Ok(AuthOutcome::InvalidCode)
        }
        Err(SignInError::InvalidPassword(pw_token)) => {
            pending.password_token = Some(pw_token);
            Err("Invalid 2FA password.".to_string())
        }
        Err(SignInError::Other(e)) => Err(format!("sign_in failed: {e}")),
    }
}

pub async fn check_password(password: String) -> Result<AuthOutcome, String> {
    let mut slot = auth_slot().lock().await;
    let pending = slot
        .as_mut()
        .ok_or_else(|| "No active 2FA session.".to_string())?;
    let pw_token = pending
        .password_token
        .take()
        .ok_or_else(|| "No pending 2FA password challenge.".to_string())?;

    match pending.client.check_password(pw_token, password).await {
        Ok(_) => {
            let phone = pending.phone.clone().unwrap_or_default();
            let profile = pending.export_profile(&phone).await?;
            if let Some(done) = slot.take() {
                done.shutdown().await;
            }
            Ok(AuthOutcome::Authorized { profile })
        }
        Err(SignInError::PasswordRequired(next_token)) => {
            let hint = next_token.hint().map(str::to_string);
            pending.password_token = Some(next_token);
            Ok(AuthOutcome::PasswordRequired { hint })
        }
        Err(SignInError::InvalidPassword(pw_token)) => {
            pending.password_token = Some(pw_token);
            Err("Invalid 2FA password.".to_string())
        }
        Err(SignInError::Other(e)) => Err(format!("check_password failed: {e}")),
        Err(_) => Err("Unexpected 2FA sign-in response.".to_string()),
    }
}

pub async fn export_qr_login(
    api_id: i32,
    api_hash: String,
    except_ids: Vec<i64>,
    proxy_settings: ProxySettings,
) -> Result<QrLoginStep, String> {
    let mut slot = auth_slot().lock().await;
    if slot.is_none() {
        let pending = start_pending_auth(api_id, api_hash, proxy_settings).await?;
        *slot = Some(pending);
    }
    let Some(pending) = slot.as_mut() else {
        return Err("Failed to initialize QR login state.".to_string());
    };

    let mut res = match pending
        .client
        .invoke(&tl::functions::auth::ExportLoginToken {
            api_id: pending.api_id,
            api_hash: pending.api_hash.clone(),
            except_ids,
        })
        .await
    {
        Ok(r) => r,
        Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
            let tl::enums::account::Password::Password(pw) = pending
                .client
                .invoke(&tl::functions::account::GetPassword {})
                .await
                .map_err(|pe| format!("account.GetPassword failed after QR scan: {pe}"))?;
            let pw_token = PasswordToken::new(pw);
            let hint = pw_token.hint().map(str::to_string);
            pending.password_token = Some(pw_token);
            return Ok(QrLoginStep::PasswordRequired { hint });
        }
        Err(e) => return Err(format!("auth.ExportLoginToken failed: {e}")),
    };

    if let tl::enums::auth::LoginToken::MigrateTo(mig) = res {
        let old_dc = pending.session.home_dc_id().unwrap_or(2);
        pending.handle.disconnect_from_dc(old_dc);
        let _ = pending.session.set_home_dc_id(mig.dc_id).await;
        res = match pending
            .client
            .invoke(&tl::functions::auth::ImportLoginToken { token: mig.token })
            .await
        {
            Ok(r) => r,
            Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
                let tl::enums::account::Password::Password(pw) = pending
                    .client
                    .invoke(&tl::functions::account::GetPassword {})
                    .await
                    .map_err(|pe| format!("account.GetPassword failed after QR migrate: {pe}"))?;
                let pw_token = PasswordToken::new(pw);
                let hint = pw_token.hint().map(str::to_string);
                pending.password_token = Some(pw_token);
                return Ok(QrLoginStep::PasswordRequired { hint });
            }
            Err(e) => return Err(format!("auth.ImportLoginToken failed: {e}")),
        };
    }

    match res {
        tl::enums::auth::LoginToken::Token(tok) => Ok(QrLoginStep::Token {
            url: format_qr_login_url(&tok.token),
            expires: tok.expires,
        }),
        tl::enums::auth::LoginToken::Success(_) => {
            let profile = pending.export_profile("").await?;
            if let Some(done) = slot.take() {
                done.shutdown().await;
            }
            Ok(QrLoginStep::Authorized { profile })
        }
        tl::enums::auth::LoginToken::MigrateTo(_) => {
            Err("Unexpected repeated QR DC migration.".to_string())
        }
    }
}

pub async fn cancel_auth() {
    let mut slot = auth_slot().lock().await;
    if let Some(prev) = slot.take() {
        prev.shutdown().await;
    }
}

pub fn cancel_auth_sync() {
    if let Some(slot) = AUTH_SLOT.get() {
        if let Ok(mut guard) = slot.try_lock() {
            if let Some(prev) = guard.take() {
                prev.handle.quit();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_qr_login_url_as_base64url_without_padding() {
        // 0xfb, 0xff, 0xfe -> standard "+/+/"? -> base64 "+/++" -> base64url "-_-_" (no '=')
        let url = format_qr_login_url(&[0xfb, 0xef, 0xbe, 0xff]);
        let token_part = url.strip_prefix("tg://login?token=").expect("prefix");
        assert!(!token_part.is_empty());
        assert!(!token_part.contains('+'));
        assert!(!token_part.contains('/'));
        assert!(!token_part.contains('='));
    }

    #[test]
    fn resolve_export_endpoint_heals_loopback_to_canonical_dc() {
        let mut canonical = HashMap::new();
        let dc2 = SocketAddrV4::new(std::net::Ipv4Addr::new(149, 154, 167, 51), 443);
        canonical.insert(2, dc2);

        let proxy_addr = SocketAddrV4::new(std::net::Ipv4Addr::LOCALHOST, 54321);
        assert_eq!(resolve_export_endpoint(2, proxy_addr, &canonical), dc2);

        // Falls back to built-in canonical DC map when absent from pending map.
        let dc4_fallback = resolve_export_endpoint(4, proxy_addr, &canonical);
        assert!(!dc4_fallback.ip().is_loopback());
        assert_eq!(dc4_fallback, session::canonical_dc_ipv4(4).unwrap());

        // Non-loopback endpoints remain untouched.
        let custom = SocketAddrV4::new(std::net::Ipv4Addr::new(91, 108, 56, 130), 443);
        assert_eq!(resolve_export_endpoint(5, custom, &canonical), custom);
    }
}
