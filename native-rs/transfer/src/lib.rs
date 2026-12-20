//! Bounded, ordered transfers. No network, authentication or crypto implementation
//! is embedded in this crate. A caller supplies its authenticated transport.
#![forbid(unsafe_code)]
mod async_stream;
pub mod checkpoint;
mod pipeline;
pub mod stream;
pub mod tde1;
pub use async_stream::{async_download, async_download_with_progress, DownloadProgress};
pub use pipeline::{
    download, upload, Config, Control, DownloadSource, Error, Metrics, PartError, UploadTarget,
};
