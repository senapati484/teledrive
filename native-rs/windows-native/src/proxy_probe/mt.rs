// SPDX-License-Identifier: GPL-3.0-only
//! Adapt Grammers Full frames to MTProxy Intermediate or Padded Intermediate.
use super::{ProbeError, ProxyEndpoint, Stream, greeting};
use aes::Aes256;
use ctr::cipher::{KeyIvInit, StreamCipher};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::{
    io,
    pin::Pin,
    task::{Context, Poll},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf},
    net::TcpStream,
    task::JoinHandle,
};

type Cipher = ctr::Ctr128BE<Aes256>;
const MAX: usize = 1024 * 1024 + 8192;
fn invalid() -> io::Error {
    io::Error::from(io::ErrorKind::InvalidData)
}
fn random(bytes: &mut [u8]) -> io::Result<()> {
    SystemRandom::new()
        .fill(bytes)
        .map_err(|_| io::Error::other("system randomness failed"))
}
fn cipher(seed: &[u8], key: &[u8; 16]) -> Cipher {
    let hash = Sha256::new()
        .chain_update(&seed[..32])
        .chain_update(key)
        .finalize();
    Cipher::new(&hash, (&seed[32..48]).into())
}
fn header(dc: i32, key: &[u8; 16], padded: bool) -> io::Result<([u8; 64], Cipher, Cipher)> {
    let mut bytes = [0; 64];
    loop {
        random(&mut bytes)?;
        if bytes[0] != 0xef
            && bytes[4..8] != [0; 4]
            && !matches!(
                &bytes[..4],
                b"HEAD"
                    | b"POST"
                    | b"GET "
                    | b"PVrG"
                    | b"\x16\x03\x01\x02"
                    | b"\xee\xee\xee\xee"
                    | b"\xdd\xdd\xdd\xdd"
            )
        {
            break;
        }
    }
    let mut out = cipher(&bytes[8..56], key);
    let mut reverse = bytes[8..56].to_vec();
    reverse.reverse();
    let incoming = cipher(&reverse, key);
    bytes[56..60].fill(if padded { 0xdd } else { 0xee });
    bytes[60..62].copy_from_slice(&i16::try_from(dc).map_err(|_| invalid())?.to_le_bytes());
    let mut scrambled = bytes;
    out.apply_keystream(&mut scrambled);
    bytes[56..].copy_from_slice(&scrambled[56..]);
    Ok((bytes, out, incoming))
}

async fn send(w: &mut (impl AsyncWrite + Unpin), tls: bool, data: &[u8]) -> io::Result<()> {
    if !tls {
        return w.write_all(data).await;
    }
    for chunk in data.chunks(16 * 1024) {
        let len = u16::try_from(chunk.len())
            .map_err(|_| invalid())?
            .to_be_bytes();
        w.write_all(&[23, 3, 3, len[0], len[1]]).await?;
        w.write_all(chunk).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn proxy_echoes_nonce_across_full_and_both_intermediate_transports() {
        for padded in [false, true] {
            let server = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let key = [0x42; 16];
            let ep = ProxyEndpoint::manual(
                crate::proxy_config::ProxyKind::MtProto,
                "127.0.0.1",
                "443",
                "",
                &format!("{}{}", if padded { "dd" } else { "" }, hex::encode(key)),
            )
            .unwrap();
            let client = TcpStream::connect(server.local_addr().unwrap())
                .await
                .unwrap();
            let fixture = tokio::spawn(async move {
                let (mut socket, _) = server.accept().await.unwrap();
                let mut init = [0; 64];
                socket.read_exact(&mut init).await.unwrap();
                let mut dec = cipher(&init[8..56], &key);
                let mut seed = init[8..56].to_vec();
                seed.reverse();
                let mut enc = cipher(&seed, &key);
                dec.apply_keystream(&mut init);
                assert_eq!(&init[56..60], if padded { &[0xdd; 4] } else { &[0xee; 4] });
                assert_eq!(&init[60..62], &[5, 0]);
                let mut size = [0; 4];
                socket.read_exact(&mut size).await.unwrap();
                dec.apply_keystream(&mut size);
                let n = u32::from_le_bytes(size) as usize;
                assert!((40..=55).contains(&n));
                let mut body = vec![0; n];
                socket.read_exact(&mut body).await.unwrap();
                dec.apply_keystream(&mut body);
                assert_eq!(&body[20..24], &[0xf1, 0x8e, 0x7e, 0xbe]);
                body[20..24].copy_from_slice(&[0x63, 0x24, 0x16, 0x05]);
                body.resize(if padded { 55 } else { 40 }, 0);
                let mut reply = (body.len() as u32).to_le_bytes().to_vec();
                reply.extend(body);
                enc.apply_keystream(&mut reply);
                socket.write_all(&reply).await.unwrap();
            });
            let stream = connect(client, &ep, 5).await.unwrap();
            tokio::time::timeout(std::time::Duration::from_secs(2), probe(stream))
                .await
                .unwrap()
                .unwrap();
            fixture.await.unwrap();
        }
    }
    #[tokio::test]
    async fn record_reader_handles_split_length_and_retains_next_frame() {
        let wire = &[23u8, 3, 3, 0, 2, 1, 2, 23, 3, 3, 0, 3, 3, 4, 5][..];
        let mut records = Records {
            wire,
            tls: true,
            left: 0,
        };
        let mut size = [0; 4];
        records.read(&mut size).await.unwrap();
        assert_eq!(size, [1, 2, 3, 4]);
        let mut last = [0];
        records.read(&mut last).await.unwrap();
        assert_eq!(last, [5]);
    }
    #[test]
    fn encrypted_padding_removes_zero_through_fifteen_bytes() {
        for n in 0..16 {
            assert_eq!(payload_len(&vec![1; 72 + n], true).unwrap(), 72)
        }
        assert!(payload_len(&[0; 16], true).is_err());
    }
}

async fn upload(
    mut local: impl AsyncRead + Unpin,
    mut wire: impl AsyncWrite + Unpin,
    mut enc: Cipher,
    padded: bool,
    tls: bool,
) -> io::Result<()> {
    let mut frame = Vec::new();
    let mut seq = 0u32;
    loop {
        let len = local.read_u32_le().await? as usize;
        if !(16..=MAX).contains(&len) || !len.is_multiple_of(4) {
            return Err(invalid());
        }
        frame.resize(len, 0);
        frame[..4].copy_from_slice(&u32::try_from(len).map_err(|_| invalid())?.to_le_bytes());
        local.read_exact(&mut frame[4..]).await?;
        if frame[4..8] != seq.to_le_bytes()
            || frame[len - 4..] != crc32fast::hash(&frame[..len - 4]).to_le_bytes()
        {
            return Err(invalid());
        }
        seq = seq.wrapping_add(1);
        frame.truncate(len - 4);
        if padded {
            let mut pad = [0; 16];
            random(&mut pad)?;
            frame.extend_from_slice(&pad[1..=usize::from(pad[0] & 15)]);
        }
        let size = u32::try_from(frame.len() - 8).map_err(|_| invalid())?;
        frame[4..8].copy_from_slice(&size.to_le_bytes());
        enc.apply_keystream(&mut frame[4..]);
        send(&mut wire, tls, &frame[4..]).await?;
    }
}

// A record may contain multiple frames, or only part of a length word.
struct Records<R> {
    wire: R,
    tls: bool,
    left: usize,
}
impl<R: AsyncRead + Unpin> Records<R> {
    async fn read(&mut self, mut buf: &mut [u8]) -> io::Result<()> {
        if !self.tls {
            self.wire.read_exact(buf).await?;
            return Ok(());
        }
        while !buf.is_empty() {
            if self.left == 0 {
                let mut hdr = [0; 5];
                self.wire.read_exact(&mut hdr).await?;
                self.left = usize::from(u16::from_be_bytes([hdr[3], hdr[4]]));
                if hdr[..3] != [23, 3, 3] || !(1..=16384).contains(&self.left) {
                    return Err(invalid());
                }
            }
            let n = buf.len().min(self.left);
            self.wire.read_exact(&mut buf[..n]).await?;
            self.left -= n;
            buf = &mut buf[n..];
        }
        Ok(())
    }
}
fn payload_len(data: &[u8], padded: bool) -> io::Result<usize> {
    if !padded && data.len().is_multiple_of(4) {
        return Ok(data.len());
    }
    if !padded || data.len() < 20 {
        return Err(invalid());
    }
    let len = if data[..8] == [0; 8] {
        let size = u32::from_le_bytes(data[16..20].try_into().map_err(|_| invalid())?) as usize;
        size.checked_add(20).ok_or_else(invalid)?
    } else {
        24 + data.len().saturating_sub(24) / 16 * 16
    };
    if !len.is_multiple_of(4) || len > data.len() || data.len() - len > 15 {
        return Err(invalid());
    }
    Ok(len)
}
fn full_frame(seq: u32, payload: &[u8]) -> io::Result<Vec<u8>> {
    let len = u32::try_from(payload.len() + 12).map_err(|_| invalid())?;
    let mut frame = Vec::with_capacity(len as usize);
    frame.extend_from_slice(&len.to_le_bytes());
    frame.extend_from_slice(&seq.to_le_bytes());
    frame.extend_from_slice(payload);
    frame.extend_from_slice(&crc32fast::hash(&frame).to_le_bytes());
    Ok(frame)
}
async fn download(
    mut wire: Records<impl AsyncRead + Unpin>,
    mut local: impl AsyncWrite + Unpin,
    mut dec: Cipher,
    padded: bool,
) -> io::Result<()> {
    let mut seq = 0u32;
    let mut body = Vec::new();
    loop {
        let mut size = [0; 4];
        wire.read(&mut size).await?;
        dec.apply_keystream(&mut size);
        let n = u32::from_le_bytes(size) as usize;
        if !(4..=MAX + 3).contains(&n) {
            return Err(invalid());
        }
        body.resize(n, 0);
        wire.read(&mut body).await?;
        dec.apply_keystream(&mut body);
        if n < 20 {
            let status = i32::from_le_bytes(body[..4].try_into().map_err(|_| invalid())?);
            if (-999..=-1).contains(&status) {
                local.write_all(&body[..4]).await?;
            }
            return Err(invalid());
        }
        let len = payload_len(&body, padded)?;
        if len > MAX - 12 {
            return Err(invalid());
        }
        local.write_all(&full_frame(seq, &body[..len])?).await?;
        seq = seq.wrapping_add(1);
    }
}

// Closing a session or cancelling a probe also stops a blocked network write.
struct Tunnel {
    local: DuplexStream,
    task: JoinHandle<()>,
}
impl Drop for Tunnel {
    fn drop(&mut self) {
        self.task.abort()
    }
}
impl AsyncRead for Tunnel {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_read(cx, buf)
    }
}
impl AsyncWrite for Tunnel {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.local).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.local).poll_shutdown(cx)
    }
}

pub(super) async fn connect(
    mut tcp: TcpStream,
    ep: &ProxyEndpoint,
    dc: i32,
) -> Result<Box<dyn Stream>, ProbeError> {
    let mt = ep.mt.as_ref().ok_or(ProbeError::Unreachable)?;
    let padded = mt.padded;
    let tls = mt.domain.is_some();
    if let Some(domain) = &mt.domain {
        greeting::negotiate(&mut tcp, &mt.key, domain)
            .await
            .map_err(|_| ProbeError::Unreachable)?;
        tcp.write_all(&[20, 3, 3, 0, 1, 1])
            .await
            .map_err(|_| ProbeError::Unreachable)?;
    }
    let (init, enc, dec) = header(dc, &mt.key, padded).map_err(|_| ProbeError::Unreachable)?;
    send(&mut tcp, tls, &init)
        .await
        .map_err(|_| ProbeError::Unreachable)?;
    let (local, bridge) = tokio::io::duplex(64 * 1024);
    let task = tokio::spawn(async move {
        let (input, output) = tokio::io::split(bridge);
        let (read, write) = tcp.into_split();
        // Both directions terminate together: a partial frame cannot be resumed.
        tokio::select! {
            _=upload(input,write,enc,padded,tls)=>{},
            _=download(Records{wire:read,tls,left:0},output,dec,padded)=>{},
        }
    });
    Ok(Box::new(Tunnel { local, task }))
}

/// Verify resPQ and the fresh nonce without accessing the Telegram session.
pub(super) async fn probe(mut stream: Box<dyn Stream>) -> io::Result<()> {
    let mut packet = [0; 40];
    let time = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid())?;
    let id = (time.as_secs() << 32) | ((u64::from(time.subsec_nanos()) << 32) / 1_000_000_000 & !3);
    packet[8..16].copy_from_slice(&id.to_le_bytes());
    packet[16..20].copy_from_slice(&20u32.to_le_bytes());
    packet[20..24].copy_from_slice(&0xbe7e8ef1u32.to_le_bytes());
    random(&mut packet[24..])?;
    stream.write_all(&full_frame(0, &packet)?).await?;
    let len = stream.read_u32_le().await? as usize;
    if !(52..=4096).contains(&len) {
        return Err(invalid());
    }
    let mut reply = vec![0; len - 4];
    stream.read_exact(&mut reply).await?;
    if reply[4..12] != [0; 8]
        || reply[24..28] != 0x05162463u32.to_le_bytes()
        || reply[28..44] != packet[24..]
    {
        return Err(invalid());
    }
    Ok(())
}
