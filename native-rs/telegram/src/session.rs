use crate::{Error, Result};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use grammers_client::{
    Client, SignInError,
    types::{LoginToken, PasswordToken},
};
use grammers_client::{
    grammers_tl_types as tl,
    types::{Peer, User},
};
use grammers_mtsender::{ConnectionParams, SenderPool};
use grammers_session::storages::SqliteSession;
use grammers_session::{
    Session,
    defs::{PeerInfo, PeerRef},
};
use std::{
    collections::HashSet,
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};
use tokio::sync::Mutex;

/// Minimal profile identity for a local confirmation. No phone number or credential.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountIdentity {
    pub id: i64,
    pub display_name: String,
    pub username: Option<String>,
}

pub(crate) struct CreationGate {
    pub(crate) scope: Arc<()>,
    pub(crate) attempted: HashSet<i64>,
}
impl Default for CreationGate {
    fn default() -> Self {
        Self {
            scope: Arc::new(()),
            attempted: HashSet::new(),
        }
    }
}
impl CreationGate {
    fn invalidate(&mut self) {
        self.scope = Arc::new(());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginState {
    Ready,
    PasswordNeeded,
}
/// Display the URL only locally; the short-lived device authorization token is sensitive.
pub enum QrState {
    Waiting { url: String, expires_unix: i32 },
    PasswordNeeded,
    Ready,
}
enum Pending<C = LoginToken, P = PasswordToken> {
    None,
    Code(C),
    Password(P),
}
impl<C, P> Pending<C, P> {
    fn discard_code(&mut self) -> bool {
        if !matches!(self, Self::Code(_)) {
            return false;
        }
        *self = Self::None;
        true
    }
}

/// A newly-created, application-owned account directory. Caller supplies a private OS
/// app-data parent; do not pass a public/shared directory or a network filesystem.
pub fn prepare_session_directory(dir: &Path) -> Result<PathBuf> {
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    match builder.create(dir) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    let meta = fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::Invalid("account path must be a private directory"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(Error::Invalid(
                "account directory is not private (use mode 0700)",
            ));
        }
    }
    let path = dir.join("telegram.session");
    for suffix in [
        "telegram.session",
        "telegram.session-shm",
        "telegram.session-wal",
        "telegram.session-journal",
    ] {
        match fs::symlink_metadata(dir.join(suffix)) {
            Ok(m) if !m.is_file() || m.file_type().is_symlink() => {
                return Err(Error::Invalid("session storage must be an ordinary file"));
            }
            #[cfg(unix)]
            Ok(m) => {
                use std::os::unix::fs::{MetadataExt, PermissionsExt};
                if m.nlink() != 1 || m.permissions().mode() & 0o077 != 0 {
                    return Err(Error::Invalid(
                        "session file must be private and not hard-linked",
                    ));
                }
            }
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    // SQLite may inherit ambient umask defaults; allocate a new database with
    // restrictive permissions before handing it to the vendor library.
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    match opts.open(&path) {
        Ok(_) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e.into()),
    }
    Ok(path)
}

pub struct Telegram {
    pub(crate) client: Client,
    pub(crate) download_client: Client,
    pub(crate) transfer_cooldown: std::sync::Mutex<Option<std::time::Instant>>,
    pending: Mutex<Pending>,
    session: Arc<SqliteSession>,
    api_id: i32,
    pub(crate) create_guard: Mutex<CreationGate>,
}
impl Telegram {
    /// No network credentials are embedded. This must run inside a Tokio runtime.
    pub fn open(dir: impl AsRef<Path>, api_id: i32) -> Result<Self> {
        Self::open_with_proxy(dir, api_id, None)
    }
    /// Opt-in, app-configured SOCKS5 endpoint. Credentials must never be logged.
    pub fn open_with_proxy(
        dir: impl AsRef<Path>,
        api_id: i32,
        proxy: Option<&str>,
    ) -> Result<Self> {
        if proxy.is_some_and(|p| !p.starts_with("socks5://")) {
            return Err(Error::Invalid("only SOCKS5 proxy URLs are supported"));
        }
        Self::open_pool(
            dir.as_ref(),
            api_id,
            ConnectionParams {
                proxy_url: proxy.map(str::to_owned),
                ..Default::default()
            },
        )
    }

    /// Open a pool whose every data center uses the supplied route.
    ///
    /// # Errors
    /// Fails on invalid application id, missing runtime or session storage errors.
    #[cfg(feature = "native-proxy")]
    pub fn open_routed(
        dir: &Path,
        api_id: i32,
        connector: Arc<dyn grammers_mtsender::Connector>,
    ) -> Result<Self> {
        Self::open_pool(
            dir,
            api_id,
            ConnectionParams {
                connector: Some(connector),
                ..Default::default()
            },
        )
    }

    fn open_pool(dir: &Path, api_id: i32, params: ConnectionParams) -> Result<Self> {
        if api_id <= 0 {
            return Err(Error::Invalid("invalid Telegram application id"));
        }
        let rt = tokio::runtime::Handle::try_current()
            .map_err(|_| Error::Invalid("Tokio runtime required"))?;
        let path = prepare_session_directory(dir)?;
        let session =
            Arc::new(SqliteSession::open(path).map_err(|e| Error::Session(e.to_string()))?);
        let pool = SenderPool::with_configuration(Arc::clone(&session), api_id, params);
        let client = Client::new(&pool);
        // Same authorized connection pool; expose waits to the transfer-wide limiter
        // rather than allowing independent SDK tasks to sleep/retry on their own.
        let download_client = Client::with_configuration(
            &pool,
            grammers_client::ClientConfiguration {
                flood_sleep_threshold: 0,
            },
        );
        rt.spawn(pool.runner.run());
        Ok(Self {
            client,
            download_client,
            transfer_cooldown: std::sync::Mutex::default(),
            session,
            api_id,
            pending: Mutex::new(Pending::None),
            create_guard: Mutex::default(),
        })
    }
    pub async fn is_authorized(&self) -> Result<bool> {
        Ok(self.client.is_authorized().await?)
    }
    /// This makes an authenticated, read-only self query. Only return identity
    /// of the currently authorized human account. The SDK owns the session.
    pub async fn account_identity(&self) -> Result<AccountIdentity> {
        let res = self
            .client
            .invoke(&tl::functions::users::GetUsers {
                id: vec![tl::enums::InputUser::UserSelf],
            })
            .await?;
        let [tl::enums::User::User(raw)] = res.as_slice() else {
            return Err(Error::Invalid("missing Telegram account identity"));
        };
        if !raw.is_self || raw.bot || raw.deleted || raw.id <= 0 {
            return Err(Error::Invalid(
                "an authorized Telegram user account is required",
            ));
        }
        let clean = |s: &str| {
            s.chars()
                .filter(|c| !c.is_control())
                .take(128)
                .collect::<String>()
                .trim()
                .to_owned()
        };
        let display = [raw.first_name.as_deref(), raw.last_name.as_deref()]
            .into_iter()
            .flatten()
            .map(clean)
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        Ok(AccountIdentity {
            id: raw.id,
            display_name: if display.is_empty() {
                "Telegram account".into()
            } else {
                display
            },
            username: raw.username.as_deref().map(clean).filter(|s| !s.is_empty()),
        })
    }
    pub async fn request_login_code(&self, phone: &str, api_hash: &str) -> Result<()> {
        // Prevent an old confirmation from surviving an authentication transition.
        let mut creation = self.create_guard.lock().await;
        creation.invalidate();
        if phone.trim().is_empty() || api_hash.is_empty() {
            return Err(Error::Invalid("phone and API hash required"));
        }
        let mut p = self.pending.lock().await;
        *p = Pending::Code(self.client.request_login_code(phone, api_hash).await?);
        Ok(())
    }
    /// Forget the local in-progress phone-code challenge only. No remote
    /// cancellation, replacement code request, or sign-out is sent.
    pub async fn discard_pending_login_code(&self) -> Result<()> {
        // Match the lock order of code requests, sign-in, 2FA and QR. A
        // concurrently polled SDK authentication operation must settle first.
        let mut creation = self.create_guard.lock().await;
        let mut pending = self.pending.lock().await;
        if !pending.discard_code() {
            return Err(Error::Invalid("no pending phone code to discard"));
        }
        creation.invalidate();
        Ok(())
    }

    pub async fn sign_in(&self, code: &str) -> Result<LoginState> {
        // Prevent an old confirmation from surviving an authentication transition.
        let mut creation = self.create_guard.lock().await;
        creation.invalidate();
        let mut p = self.pending.lock().await;
        let Pending::Code(token) = &*p else {
            return Err(Error::Invalid("request a login code first"));
        };
        match self.client.sign_in(token, code.trim()).await {
            Ok(_) => {
                *p = Pending::None;
                Ok(LoginState::Ready)
            }
            Err(SignInError::PasswordRequired(t)) => {
                *p = Pending::Password(t);
                Ok(LoginState::PasswordNeeded)
            }
            Err(e) => Err(e.into()),
        }
    }
    pub async fn check_password(&self, password: &str) -> Result<()> {
        // Prevent an old confirmation from surviving an authentication transition.
        let mut creation = self.create_guard.lock().await;
        creation.invalidate();
        let mut p = self.pending.lock().await;
        let Pending::Password(token) = &*p else {
            return Err(Error::Invalid("no pending two-factor challenge"));
        };
        self.client.check_password(token.clone(), password).await?;
        *p = Pending::None;
        Ok(())
    }
    /// Start or refresh a QR login. The UI shows the link as a local QR; do not
    /// send it to a remote QR rendering service. Refresh only on a scan or expiry.
    pub async fn qr_login(&self, api_hash: &str) -> Result<QrState> {
        // Prevent an old confirmation from surviving an authentication transition.
        let mut creation = self.create_guard.lock().await;
        creation.invalidate();
        let mut pending = self.pending.lock().await;
        let mut result = self
            .client
            .invoke(&tl::functions::auth::ExportLoginToken {
                api_id: self.api_id,
                api_hash: api_hash.to_owned(),
                except_ids: Vec::new(),
            })
            .await;
        if let Ok(tl::enums::auth::LoginToken::MigrateTo(v)) = &result {
            // Telegram selected this DC for this explicit sign-in. No credentials
            // are exported from another login or account.
            let dc_id = v.dc_id;
            if self.session.dc_option(dc_id).is_none() {
                return Err(Error::Invalid("unknown login datacenter"));
            }
            self.session.set_home_dc_id(dc_id);
            result = self
                .client
                .invoke_in_dc(
                    dc_id,
                    &tl::functions::auth::ImportLoginToken {
                        token: v.token.clone(),
                    },
                )
                .await;
        }
        match result {
            Err(e) if e.is("SESSION_PASSWORD_NEEDED") => {
                let challenge = self
                    .client
                    .invoke(&tl::functions::account::GetPassword {})
                    .await?;
                *pending = Pending::Password(PasswordToken::new(challenge.into()));
                Ok(QrState::PasswordNeeded)
            }
            Err(e) => Err(e.into()),
            Ok(tl::enums::auth::LoginToken::Token(v)) => Ok(QrState::Waiting {
                url: format!("tg://login?token={}", URL_SAFE_NO_PAD.encode(v.token)),
                expires_unix: v.expires,
            }),
            Ok(tl::enums::auth::LoginToken::Success(v)) => {
                let tl::enums::auth::Authorization::Authorization(a) = v.authorization else {
                    return Err(Error::Invalid(
                        "register using the official Telegram app first",
                    ));
                };
                let user = User::from_raw(a.user);
                let id = user.bare_id();
                let bot = user.is_bot();
                let this: PeerRef = Peer::User(user).into();
                self.session.cache_peer(&PeerInfo::User {
                    id,
                    auth: Some(this.auth),
                    bot: Some(bot),
                    is_self: Some(true),
                });
                *pending = Pending::None;
                Ok(QrState::Ready)
            }
            Ok(tl::enums::auth::LoginToken::MigrateTo(_)) => {
                Err(Error::Invalid("unexpected repeated QR migration"))
            }
        }
    }
    pub async fn sign_out(&self) -> Result<()> {
        // Prevent an old confirmation from surviving an authentication transition.
        let mut creation = self.create_guard.lock().await;
        creation.invalidate();
        let mut p = self.pending.lock().await;
        self.client.sign_out().await?;
        *p = Pending::None;
        Ok(())
    }
    pub fn disconnect(&self) {
        self.client.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::Pending;
    use std::cell::Cell;

    struct DropMarker<'a>(&'a Cell<usize>);
    impl Drop for DropMarker<'_> {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }

    #[test]
    fn discarding_phone_code_drops_its_token_and_leaves_other_challenges_alone() {
        let old = Cell::new(0);
        let new = Cell::new(0);
        let two_factor = Cell::new(0);
        let mut pending: Pending<DropMarker<'_>, DropMarker<'_>> = Pending::Code(DropMarker(&old));
        assert!(pending.discard_code());
        assert_eq!(old.get(), 1);
        assert!(matches!(pending, Pending::None));
        assert!(!pending.discard_code());

        pending = Pending::Code(DropMarker(&new));
        assert!(pending.discard_code());
        assert_eq!((old.get(), new.get()), (1, 1));

        pending = Pending::Password(DropMarker(&two_factor));
        assert!(!pending.discard_code());
        assert!(matches!(pending, Pending::Password(_)));
        assert_eq!(two_factor.get(), 0);
        drop(pending);
        assert_eq!(two_factor.get(), 1);
    }
}
