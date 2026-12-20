//! Shared native RE-TeleDrive host for the CLI and in-process mobile shell.
type E = Box<dyn std::error::Error + Send + Sync>;
mod commit;
mod host;
pub mod mobile;
#[cfg(feature = "native-thumbnails")]
pub mod native_avatar;
pub mod native_session;
mod qr;
mod remote;
mod storage;

#[doc(hidden)]
pub mod cli {
    pub use crate::host::{export_local, fetch, print_preview, serve};
    pub use crate::storage::{create, read_message};
}
