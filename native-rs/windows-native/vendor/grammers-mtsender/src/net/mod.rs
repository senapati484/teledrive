// Copyright 2020 - developers of the `grammers` project.
//
// Licensed under the Apache License, Version 2.0 <LICENSE-APACHE or
// https://www.apache.org/licenses/LICENSE-2.0> or the MIT license
// <LICENSE-MIT or https://opensource.org/licenses/MIT>, at your
// option. This file may not be copied, modified, or distributed
// except according to those terms.

mod tcp;

use std::{fmt::Debug, future::Future, io, net::SocketAddr, pin::Pin, sync::Arc};
use tokio::io::{AsyncRead, AsyncWrite};

/// A connected, bidirectional stream carrying Grammers' Full transport.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// A per-pool dialer. No global registration or fallback to TCP.
pub trait Connector: Debug + Send + Sync {
    /// Connect to the requested Telegram data center.
    ///
    /// # Errors
    /// Returns an I/O error when connection or proxy negotiation fails.
    fn connect(
        &self,
        dc: i32,
        address: SocketAddr,
    ) -> Pin<Box<dyn Future<Output = io::Result<Box<dyn Stream>>> + Send + '_>>;
}

pub use tcp::NetStream;

/// Represents a socket address which may be proxied.
#[derive(Debug, Clone)]
pub enum ServerAddr {
    /// Application-supplied route, including the actual DC for migrations.
    Custom {
        dc: i32,
        address: SocketAddr,
        connector: Arc<dyn Connector>,
    },
    /// Socket address whose connection should be proxied.
    #[cfg(feature = "proxy")]
    Proxied {
        address: std::net::SocketAddr,
        proxy: String,
    },
    /// Proxy address for direct connection.
    Tcp { address: std::net::SocketAddr },
}
