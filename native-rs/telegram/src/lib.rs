//! Telegram transport. Authentication/protocol and rate limits are handled by grammers.
#![forbid(unsafe_code)]
#[cfg(feature = "native-proxy")]
pub use grammers_mtsender::{Connector, Stream};
mod channel;
mod files;
mod session;
pub use channel::{
    ChannelTarget, DriveCreateOutcome, DriveCreation, StorageChannel, StorageMessage,
    matches_storage_title, parse_channel_target,
};
pub use files::{RemoteFile, validate_range};
pub use re_teledrive_transfer::{Config as DownloadConfig, Control as DownloadControl};
pub use session::{AccountIdentity, LoginState, QrState, Telegram, prepare_session_directory};
mod self_avatar;
pub use self_avatar::{MAX_SELF_AVATAR_ENCODED, SelfAvatarBytes};

use std::{fmt, io};
pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Protocol(grammers_client::InvocationError),
    SignIn(grammers_client::SignInError),
    Io(io::Error),
    Session(String),
    Transfer(re_teledrive_transfer::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(s) => f.write_str(s),
            Self::Protocol(e) => write!(f, "Telegram: {e}"),
            Self::SignIn(e) => write!(f, "Sign-in: {e}"),
            Self::Io(e) => write!(f, "I/O: {e}"),
            Self::Transfer(e) => write!(f, "{e}"),
            Self::Session(s) => write!(f, "Session storage: {s}"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<grammers_client::InvocationError> for Error {
    fn from(e: grammers_client::InvocationError) -> Self {
        Self::Protocol(e)
    }
}
impl From<grammers_client::SignInError> for Error {
    fn from(e: grammers_client::SignInError) -> Self {
        Self::SignIn(e)
    }
}
