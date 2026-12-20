//! In-process offline host for the WebView. No Telegram client is opened.
use crate::{E, host, storage};
use std::path::PathBuf;

/// Owns the loopback HTTP listener and its single app-local profile.
pub struct MobileHost {
    task: tokio::task::JoinHandle<()>,
    origin: String,
    launch_url: String,
}
impl MobileHost {
    /// The one-time entry point. Do not log, persist, or open this URL outside
    /// the application-owned WebView.
    pub fn launch_url(&self) -> &str {
        &self.launch_url
    }
    /// Exact allowed HTTP origin including ephemeral port.
    pub fn origin(&self) -> &str {
        &self.origin
    }
}
impl Drop for MobileHost {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Start the normal Rust UI host with a dedicated application-private profile.
pub async fn start_offline(profile: PathBuf, assets: PathBuf) -> Result<MobileHost, E> {
    if !profile.try_exists()? {
        storage::create(&profile, Vec::new())?;
    }
    let access = host::MobileAccess::new();
    let (listener, router) =
        host::prepare(profile, assets, 0, false, false, Some(access.clone())).await?;
    let origin = format!("http://{}", listener.local_addr()?);
    let launch_url = access.launch_url(&origin);
    let task = tokio::spawn(async move {
        if axum::serve(listener, router).await.is_err() {
            eprintln!("The RE-TeleDrive mobile host stopped unexpectedly.");
        }
    });
    Ok(MobileHost {
        task,
        origin,
        launch_url,
    })
}
