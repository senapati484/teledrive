//! Native phone / code / 2FA / QR login state machine (Phase 2 M3).
//!
//! Exports a 100% GramJS-compatible `StringSession` string on completion so
//! multi-account switching and rollback to GramJS remain completely lossless.

use std::collections::HashMap;
use std::net::SocketAddrV4;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use grammers_client::client::PasswordToken;
use grammers_client::{Client, SignInError};
use grammers_mtsender::InvocationError;
use grammers_mtproto::transport;
use grammers_mtsender::{ConnectionParams, NoRetries, SenderPool, SenderPoolHandle};
use grammers_session::{Session, SessionData};
use grammers_tl_types as tl;
use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio::task::JoinHandle;

use crate::mtproto::cooldown::parse_flood_wait_error;
use crate::mtproto::proxy_bridge::ProxyBridge;
use crate::mtproto::runtime::{prepare_session_bridge, PinnedProxySession};
use crate::mtproto::session;
use crate::proxy::ProxySettings;

const AUTH_RPC_TIMEOUT: Duration = Duration::from_secs(30);

fn format_auth_err(prefix: &str, err: &InvocationError) -> String {
    if let Some(secs) = parse_flood_wait_error(err) {
        format!("FLOOD_WAIT_{secs} ({prefix})")
    } else {
        format!("{prefix}: {err}")
    }
}

static AUTH_CANCEL_HANDLE: OnceLock<std::sync::Mutex<Option<SenderPoolHandle>>> = OnceLock::new();

fn auth_cancel_slot() -> &'static std::sync::Mutex<Option<SenderPoolHandle>> {
    AUTH_CANCEL_HANDLE.get_or_init(|| std::sync::Mutex::new(None))
}

fn set_cancel_handle(handle: Option<SenderPoolHandle>) {
    if let Ok(mut g) = auth_cancel_slot().lock() {
        *g = handle;
    }
}

fn quit_active_cancel_handle() {
    if let Ok(mut g) = auth_cancel_slot().lock() {
        if let Some(h) = g.take() {
            h.quit();
        }
    }
}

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
#[serde(rename_all = "camelCase")]
pub struct SentCodeMeta {
    pub delivery: String,
    pub type_name: String,
    pub code_length: i32,
    pub phone_code_hash: String,
    pub next_delivery: Option<String>,
    pub next_type_name: Option<String>,
    pub timeout_seconds: i32,
    pub email_pattern: Option<String>,
    pub reset_available_period: Option<i32>,
    pub reset_pending_date: Option<i32>,
    pub fragment_url: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SendCodeOutcome {
    Sent { meta: SentCodeMeta },
    Authorized { profile: AuthUserProfile },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum AuthOutcome {
    Authorized { profile: AuthUserProfile },
    PasswordRequired { hint: Option<String> },
    SignUpRequired,
    InvalidCode,
    CodeExpired,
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
    runner_task: Option<JoinHandle<()>>,
    session: Arc<PinnedProxySession>,
    canonical_dcs: HashMap<i32, SocketAddrV4>,
    _bridge: Option<ProxyBridge>,
    api_id: i32,
    api_hash: String,
    proxy_settings: ProxySettings,
    mode: &'static str,
    phone: Option<String>,
    phone_code_hash: Option<String>,
    password_token: Option<PasswordToken>,
}

impl Drop for PendingAuth {
    fn drop(&mut self) {
        self.handle.quit();
        if let Some(task) = self.runner_task.take() {
            task.abort();
        }
    }
}

fn map_sent_code_meta(sc: tl::types::auth::SentCode) -> SentCodeMeta {
    use tl::enums::auth::{CodeType as CT, SentCodeType as SCT};
    let (delivery, type_name, code_length, email_pattern, reset_available_period, reset_pending_date, fragment_url) =
        match sc.r#type {
            SCT::App(t) => ("app", "auth.SentCodeTypeApp", t.length, None, None, None, None),
            SCT::Sms(t) => ("sms", "auth.SentCodeTypeSms", t.length, None, None, None, None),
            SCT::FirebaseSms(t) => ("sms", "auth.SentCodeTypeFirebaseSms", t.length, None, None, None, None),
            SCT::Call(t) => ("call", "auth.SentCodeTypeCall", t.length, None, None, None, None),
            SCT::FlashCall(_) => ("call", "auth.SentCodeTypeFlashCall", 0, None, None, None, None),
            SCT::MissedCall(t) => ("call", "auth.SentCodeTypeMissedCall", t.length, None, None, None, None),
            SCT::EmailCode(t) => (
                "email",
                "auth.SentCodeTypeEmailCode",
                t.length,
                Some(t.email_pattern),
                t.reset_available_period,
                t.reset_pending_date,
                None,
            ),
            SCT::SetUpEmailRequired(_) => (
                "emailSetup",
                "auth.SentCodeTypeSetUpEmailRequired",
                0,
                None,
                None,
                None,
                None,
            ),
            SCT::FragmentSms(t) => (
                "fragment",
                "auth.SentCodeTypeFragmentSms",
                t.length,
                None,
                None,
                None,
                Some(t.url),
            ),
            SCT::SmsWord(_) => ("sms", "auth.SentCodeTypeSmsWord", 0, None, None, None, None),
            SCT::SmsPhrase(_) => ("sms", "auth.SentCodeTypeSmsPhrase", 0, None, None, None, None),
        };
    let (next_delivery, next_type_name) = match sc.next_type {
        Some(CT::Sms) => (Some("sms".to_string()), Some("auth.CodeTypeSms".to_string())),
        Some(CT::Call) => (Some("call".to_string()), Some("auth.CodeTypeCall".to_string())),
        Some(CT::FlashCall) => (Some("call".to_string()), Some("auth.CodeTypeFlashCall".to_string())),
        Some(CT::MissedCall) => (Some("call".to_string()), Some("auth.CodeTypeMissedCall".to_string())),
        Some(CT::FragmentSms) => (Some("fragment".to_string()), Some("auth.CodeTypeFragmentSms".to_string())),
        None => (None, None),
    };
    SentCodeMeta {
        delivery: delivery.to_string(),
        type_name: type_name.to_string(),
        code_length,
        phone_code_hash: sc.phone_code_hash,
        next_delivery,
        next_type_name,
        timeout_seconds: sc.timeout.unwrap_or(0),
        email_pattern,
        reset_available_period,
        reset_pending_date,
        fragment_url,
    }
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
    async fn shutdown(mut self) {
        quit_active_cancel_handle();
        self.handle.quit();
        if let Some(runner_task) = self.runner_task.take() {
            let abort_handle = runner_task.abort_handle();
            if tokio::time::timeout(Duration::from_secs(3), runner_task)
                .await
                .is_err()
            {
                abort_handle.abort();
            }
        }
        drop(self._bridge.take());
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

        let users = tokio::time::timeout(
            AUTH_RPC_TIMEOUT,
            self.client.invoke(&tl::functions::users::GetUsers {
                id: vec![tl::enums::InputUser::UserSelf],
            }),
        )
        .await
        .map_err(|_| "users.GetUsers timed out.".to_string())?
        .map_err(|e| format_auth_err("users.GetUsers failed", &e))?;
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
    mode: &'static str,
) -> Result<PendingAuth, String> {
    let mut session_data = SessionData::default();
    let canonical_dcs: HashMap<i32, SocketAddrV4> = session_data
        .dc_options
        .iter()
        .map(|(&dc_id, opt)| (dc_id, opt.ipv4))
        .collect();
    let (bridge, use_abridged, _route, pinned_dcs) =
        tokio::time::timeout(
            AUTH_RPC_TIMEOUT,
            prepare_session_bridge(&mut session_data, &proxy_settings, true),
        )
        .await
        .map_err(|_| "Timed out preparing Telegram connection bridge.".to_string())??;

    let mem_session = Arc::new(PinnedProxySession::new(session_data, &pinned_dcs));
    let params = ConnectionParams {
        device_model: "TeleDrive Native".to_string(),
        system_version: std::env::consts::OS.to_string(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        system_lang_code: "en".to_string(),
        lang_code: "en".to_string(),
        use_ipv6: false,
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
    set_cancel_handle(Some(handle.clone()));
    let client = Client::new(pool.handle);
    let runner_task = tokio::spawn(pool.runner.run());

    Ok(PendingAuth {
        client,
        handle,
        runner_task: Some(runner_task),
        session: mem_session,
        canonical_dcs,
        _bridge: bridge,
        api_id,
        api_hash,
        proxy_settings,
        mode,
        phone: None,
        phone_code_hash: None,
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
    logout_tokens: Option<Vec<Vec<u8>>>,
) -> Result<SendCodeOutcome, String> {
    let mut slot = auth_slot().lock().await;
    if let Some(prev) = slot.take() {
        prev.shutdown().await;
    }
    let mut pending = start_pending_auth(api_id, api_hash.clone(), proxy_settings, "phone").await?;
    let clean_tokens = logout_tokens
        .map(|list| list.into_iter().filter(|t| !t.is_empty()).take(5).collect::<Vec<_>>())
        .filter(|list| !list.is_empty());

    let req = tl::functions::auth::SendCode {
        phone_number: phone.clone(),
        api_id,
        api_hash,
        settings: tl::types::CodeSettings {
            allow_flashcall: false,
            current_number: false,
            allow_app_hash: false,
            allow_missed_call: true,
            allow_firebase: false,
            logout_tokens: clean_tokens,
            token: None,
            app_sandbox: None,
            unknown_number: false,
        }
        .into(),
    };

    let sent = match tokio::time::timeout(AUTH_RPC_TIMEOUT, pending.client.invoke(&req)).await {
        Ok(Ok(sc)) => sc,
        Err(_) => {
            pending.shutdown().await;
            return Err("auth.SendCode timed out.".to_string());
        }
        Ok(Err(InvocationError::Rpc(err))) if err.code == 303 => {
            let old_dc = pending.session.home_dc_id().unwrap_or(2);
            let Some(new_dc_u32) = err.value else {
                pending.shutdown().await;
                return Err(format!("DC migrate error missing target DC: {err}"));
            };
            let new_dc = new_dc_u32 as i32;
            if !(1..=5).contains(&new_dc) {
                pending.shutdown().await;
                return Err(format!("Invalid Telegram DC migrate target: {new_dc}"));
            }
            pending.handle.disconnect_from_dc(old_dc);
            pending
                .session
                .set_home_dc_id(new_dc)
                .await
                .map_err(|e| format!("Failed updating home DC to {new_dc}: {e}"))?;
            match tokio::time::timeout(AUTH_RPC_TIMEOUT, pending.client.invoke(&req)).await {
                Ok(Ok(sc)) => sc,
                Err(_) => {
                    pending.shutdown().await;
                    return Err("auth.SendCode after DC migrate timed out.".to_string());
                }
                Ok(Err(e)) => {
                    pending.shutdown().await;
                    return Err(format_auth_err("auth.SendCode after DC migrate failed", &e));
                }
            }
        }
        Ok(Err(e)) => {
            pending.shutdown().await;
            return Err(format_auth_err("auth.SendCode failed", &e));
        }
    };

    match sent {
        tl::enums::auth::SentCode::Code(sc) => {
            let meta = map_sent_code_meta(sc);
            pending.phone = Some(phone);
            pending.phone_code_hash = Some(meta.phone_code_hash.clone());
            *slot = Some(pending);
            Ok(SendCodeOutcome::Sent { meta })
        }
        tl::enums::auth::SentCode::Success(success) => match success.authorization {
            tl::enums::auth::Authorization::Authorization(_) => {
                let profile = pending.export_profile(&phone).await?;
                pending.shutdown().await;
                Ok(SendCodeOutcome::Authorized { profile })
            }
            tl::enums::auth::Authorization::SignUpRequired(_) => {
                pending.shutdown().await;
                Err("SIGN_UP_REQUIRED".to_string())
            }
        },
        tl::enums::auth::SentCode::PaymentRequired(_) => {
            pending.shutdown().await;
            Err("Telegram requires payment verification for this phone number.".to_string())
        }
    }
}

pub async fn resend_code(reason: Option<String>) -> Result<SendCodeOutcome, String> {
    let mut slot = auth_slot().lock().await;
    let pending = slot
        .as_mut()
        .ok_or_else(|| "No active login session. Call send_code first.".to_string())?;
    let phone = pending
        .phone
        .clone()
        .ok_or_else(|| "Missing phone number for resend.".to_string())?;
    let phone_code_hash = pending
        .phone_code_hash
        .clone()
        .ok_or_else(|| "Missing phone_code_hash for resend.".to_string())?;

    let sent = tokio::time::timeout(
        AUTH_RPC_TIMEOUT,
        pending.client.invoke(&tl::functions::auth::ResendCode {
            phone_number: phone.clone(),
            phone_code_hash,
            reason,
        }),
    )
    .await
    .map_err(|_| "auth.ResendCode timed out.".to_string())?
    .map_err(|e| format_auth_err("auth.ResendCode failed", &e))?;

    match sent {
        tl::enums::auth::SentCode::Code(sc) => {
            let meta = map_sent_code_meta(sc);
            pending.phone_code_hash = Some(meta.phone_code_hash.clone());
            Ok(SendCodeOutcome::Sent { meta })
        }
        tl::enums::auth::SentCode::Success(success) => match success.authorization {
            tl::enums::auth::Authorization::Authorization(_) => {
                let profile = pending.export_profile(&phone).await?;
                if let Some(done) = slot.take() {
                    done.shutdown().await;
                }
                Ok(SendCodeOutcome::Authorized { profile })
            }
            tl::enums::auth::Authorization::SignUpRequired(_) => Err("SIGN_UP_REQUIRED".to_string()),
        },
        tl::enums::auth::SentCode::PaymentRequired(_) => {
            Err("Telegram requires payment verification for this phone number.".to_string())
        }
    }
}

pub async fn sign_in_code(code: String) -> Result<AuthOutcome, String> {
    let mut slot = auth_slot().lock().await;
    let pending = slot
        .as_mut()
        .ok_or_else(|| "No active login session. Call send_code first.".to_string())?;
    let phone = pending
        .phone
        .clone()
        .ok_or_else(|| "Missing phone number.".to_string())?;
    let phone_code_hash = pending
        .phone_code_hash
        .clone()
        .ok_or_else(|| "Missing phone_code_hash.".to_string())?;

    match tokio::time::timeout(
        AUTH_RPC_TIMEOUT,
        pending.client.invoke(&tl::functions::auth::SignIn {
            phone_number: phone.clone(),
            phone_code_hash,
            phone_code: Some(code.trim().to_string()),
            email_verification: None,
        }),
    )
    .await
    {
        Err(_) => Err("sign_in timed out.".to_string()),
        Ok(Ok(tl::enums::auth::Authorization::Authorization(_))) => {
            let profile = pending.export_profile(&phone).await?;
            if let Some(done) = slot.take() {
                done.shutdown().await;
            }
            Ok(AuthOutcome::Authorized { profile })
        }
        Ok(Ok(tl::enums::auth::Authorization::SignUpRequired(_))) => Ok(AuthOutcome::SignUpRequired),
        Ok(Err(e)) if e.is("SESSION_PASSWORD_NEEDED") => {
            let tl::enums::account::Password::Password(pw) = tokio::time::timeout(
                AUTH_RPC_TIMEOUT,
                pending.client.invoke(&tl::functions::account::GetPassword {}),
            )
            .await
            .map_err(|_| "account.GetPassword timed out.".to_string())?
            .map_err(|pe| format!("account.GetPassword failed: {pe}"))?;
            let pw_token = PasswordToken::new(pw);
            let hint = pw_token.hint().map(str::to_string);
            pending.password_token = Some(pw_token);
            Ok(AuthOutcome::PasswordRequired { hint })
        }
        Ok(Err(e)) if e.is("PHONE_CODE_EXPIRED") => Ok(AuthOutcome::CodeExpired),
        Ok(Err(e)) if e.is("PHONE_CODE_*") => Ok(AuthOutcome::InvalidCode),
        Ok(Err(e)) => Err(format_auth_err("sign_in failed", &e)),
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

    match tokio::time::timeout(AUTH_RPC_TIMEOUT, pending.client.check_password(pw_token, password)).await {
        Err(_) => Err("check_password timed out.".to_string()),
        Ok(Ok(_)) => {
            let phone = pending.phone.clone().unwrap_or_default();
            let profile = pending.export_profile(&phone).await?;
            if let Some(done) = slot.take() {
                done.shutdown().await;
            }
            Ok(AuthOutcome::Authorized { profile })
        }
        Ok(Err(SignInError::PasswordRequired(next_token))) => {
            let hint = next_token.hint().map(str::to_string);
            pending.password_token = Some(next_token);
            Ok(AuthOutcome::PasswordRequired { hint })
        }
        Ok(Err(SignInError::InvalidPassword(pw_token))) => {
            pending.password_token = Some(pw_token);
            Err("Invalid 2FA password.".to_string())
        }
        Ok(Err(SignInError::Other(e))) => Err(format_auth_err("check_password failed", &e)),
        Ok(Err(_)) => Err("Unexpected 2FA sign-in response.".to_string()),
    }
}

pub async fn export_qr_login(
    api_id: i32,
    api_hash: String,
    except_ids: Vec<i64>,
    proxy_settings: ProxySettings,
) -> Result<QrLoginStep, String> {
    let mut slot = auth_slot().lock().await;
    let needs_reset = slot.as_ref().is_some_and(|p| {
        p.mode != "qr"
            || p.api_id != api_id
            || p.api_hash != api_hash
            || p.proxy_settings != proxy_settings
    });
    if needs_reset {
        if let Some(prev) = slot.take() {
            prev.shutdown().await;
        }
    }
    if slot.is_none() {
        let pending = start_pending_auth(api_id, api_hash, proxy_settings, "qr").await?;
        *slot = Some(pending);
    }
    let Some(pending) = slot.as_mut() else {
        return Err("Failed to initialize QR login state.".to_string());
    };

    let mut res = match tokio::time::timeout(
        AUTH_RPC_TIMEOUT,
        pending.client.invoke(&tl::functions::auth::ExportLoginToken {
            api_id: pending.api_id,
            api_hash: pending.api_hash.clone(),
            except_ids,
        }),
    )
    .await
    {
        Err(_) => return Err("auth.ExportLoginToken timed out.".to_string()),
        Ok(Ok(r)) => r,
        Ok(Err(e)) if e.is("SESSION_PASSWORD_NEEDED") => {
            let tl::enums::account::Password::Password(pw) = tokio::time::timeout(
                AUTH_RPC_TIMEOUT,
                pending.client.invoke(&tl::functions::account::GetPassword {}),
            )
            .await
            .map_err(|_| "account.GetPassword timed out.".to_string())?
            .map_err(|pe| format_auth_err("account.GetPassword failed after QR scan", &pe))?;
            let pw_token = PasswordToken::new(pw);
            let hint = pw_token.hint().map(str::to_string);
            pending.password_token = Some(pw_token);
            return Ok(QrLoginStep::PasswordRequired { hint });
        }
        Ok(Err(e)) => return Err(format_auth_err("auth.ExportLoginToken failed", &e)),
    };

    if let tl::enums::auth::LoginToken::MigrateTo(mig) = res {
        if !(1..=5).contains(&mig.dc_id) {
            return Err(format!("Telegram returned invalid migration DC {}.", mig.dc_id));
        }
        let old_dc = pending.session.home_dc_id().unwrap_or(2);
        pending.handle.disconnect_from_dc(old_dc);
        pending
            .session
            .set_home_dc_id(mig.dc_id)
            .await
            .map_err(|e| format!("Failed updating home DC to {}: {e}", mig.dc_id))?;
        res = match tokio::time::timeout(
            AUTH_RPC_TIMEOUT,
            pending
                .client
                .invoke(&tl::functions::auth::ImportLoginToken { token: mig.token }),
        )
        .await
        {
            Err(_) => return Err("auth.ImportLoginToken timed out.".to_string()),
            Ok(Ok(r)) => r,
            Ok(Err(e)) if e.is("SESSION_PASSWORD_NEEDED") => {
                let tl::enums::account::Password::Password(pw) = tokio::time::timeout(
                    AUTH_RPC_TIMEOUT,
                    pending.client.invoke(&tl::functions::account::GetPassword {}),
                )
                .await
                .map_err(|_| "account.GetPassword timed out.".to_string())?
                .map_err(|pe| format_auth_err("account.GetPassword failed after QR migrate", &pe))?;
                let pw_token = PasswordToken::new(pw);
                let hint = pw_token.hint().map(str::to_string);
                pending.password_token = Some(pw_token);
                return Ok(QrLoginStep::PasswordRequired { hint });
            }
            Ok(Err(e)) => return Err(format_auth_err("auth.ImportLoginToken failed", &e)),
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
    // Quit any active SenderPool immediately even if AUTH_SLOT is blocked in an RPC.
    quit_active_cancel_handle();
    if let Ok(mut slot) = auth_slot().try_lock() {
        if let Some(prev) = slot.take() {
            prev.shutdown().await;
        }
    }
}

pub fn cancel_auth_sync() {
    quit_active_cancel_handle();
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

    #[test]
    fn maps_sent_code_metadata_and_next_delivery() {
        let sc = tl::types::auth::SentCode {
            r#type: tl::enums::auth::SentCodeType::Sms(tl::types::auth::SentCodeTypeSms {
                length: 6,
            }),
            phone_code_hash: "hash-123".to_string(),
            next_type: Some(tl::enums::auth::CodeType::Call),
            timeout: Some(45),
        };
        let meta = map_sent_code_meta(sc);
        assert_eq!(meta.delivery, "sms");
        assert_eq!(meta.code_length, 6);
        assert_eq!(meta.phone_code_hash, "hash-123");
        assert_eq!(meta.next_delivery.as_deref(), Some("call"));
        assert_eq!(meta.timeout_seconds, 45);
    }
}
