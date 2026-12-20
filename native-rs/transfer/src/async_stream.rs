//! Bounded range downloads without extra tasks/threads or a file-sized buffer.
use crate::{Config, Control, Error, Metrics, PartError};
use futures_util::{
    future::{select, Either},
    stream::{FuturesUnordered, StreamExt},
    FutureExt,
};
use std::{collections::BTreeMap, future::Future, ops::Range, time::Duration};
use tokio::{
    io::{AsyncWrite, AsyncWriteExt},
    time::{sleep, Instant},
};

const TICK: Duration = Duration::from_millis(20);

async fn ready(ctrl: &Control) -> Result<(), Error> {
    loop {
        if ctrl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if !ctrl.is_paused() {
            return Ok(());
        }
        sleep(TICK).await;
    }
}

async fn cancellable<T>(ctrl: &Control, future: impl Future<Output = T>) -> Result<T, Error> {
    let mut future = std::pin::pin!(future);
    loop {
        if ctrl.is_cancelled() {
            return Err(Error::Cancelled);
        }
        if let Either::Left((value, _)) = select(future.as_mut(), Box::pin(sleep(TICK))).await {
            return if ctrl.is_cancelled() {
                Err(Error::Cancelled)
            } else {
                Ok(value)
            };
        }
    }
}

#[derive(Clone, Copy)]
struct Job {
    idx: u64,
    retries: u8,
    due: Instant,
}

struct State<'a> {
    size: u64,
    chunk: u64,
    gate: Instant,
    serial: bool,
    config: &'a Config,
    completed: BTreeMap<u64, Vec<u8>>,
    retries: BTreeMap<u64, Job>,
}

impl State<'_> {
    fn report(&mut self, mut job: Job, result: Result<Vec<u8>, PartError>) -> Result<(), Error> {
        let now = Instant::now();
        let error = match result {
            Ok(bytes) => {
                let expected = self.chunk.min(self.size - job.idx * self.chunk);
                if bytes.len() as u64 != expected {
                    return Err(Error::Length {
                        expected,
                        actual: bytes.len() as u64,
                    });
                }
                self.completed.insert(job.idx, bytes);
                return Ok(());
            }
            Err(e) => e,
        };
        if job.retries >= self.config.max_retries {
            return Err(Error::Remote(error));
        }
        match error {
            e @ PartError::Fatal(_) => return Err(Error::Remote(e)),
            PartError::RetryAfter(d) => {
                // Never shorten a wait. Already in-flight requests can finish;
                // from now on no new requests are admitted before the deadline
                // and long waits are reported, not silently retried sooner.
                if d > self.config.max_auto_wait {
                    return Err(Error::Remote(PartError::RetryAfter(d)));
                }
                let end = now
                    .checked_add(d)
                    .ok_or(Error::Remote(PartError::RetryAfter(d)))?;
                self.gate = self.gate.max(end);
                self.serial = true;
                job.due = self.gate;
            }
            PartError::Transient(_) => {
                job.due = now + Duration::from_millis(100u64 << job.retries.min(4));
            }
        }
        job.retries += 1;
        self.retries.insert(job.idx, job);
        Ok(())
    }
}

async fn execute<Fut>(job: Job, future: Fut) -> (Job, Result<Vec<u8>, PartError>)
where
    Fut: Future<Output = Result<Vec<u8>, PartError>>,
{
    (job, future.await)
}

/// Progress of bytes successfully accepted by the active writer. These counts
/// are relative to the requested range, including on a resumed transfer. They
/// do not imply a flush, fsync, or successful final publication.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DownloadProgress {
    pub accepted_bytes: u64,
    pub total_bytes: u64,
    pub retries: u64,
}

/// Download a half-open byte range from a known-length file in ascending order.
///
/// `fetch` receives an aligned offset and the full request limit, even for the
/// last chunk; it must return exactly min(limit, size - offset) bytes. An SDK
/// adapter should reuse a resolved immutable media handle, enforce its own
/// timeouts and account-wide cooldown, and refresh any expired file reference
/// without silently switching file identity.
///
/// The number of in-flight plus buffered chunks is bounded by parallelism,
/// including when a low-offset chunk or the output writer is slow. Cancellation
/// drops outstanding futures (not necessarily server-side RPCs). A pause stops
/// scheduling and writing new chunks. Bytes already written are not rolled back;
/// callers needing atomic publication should write to a temporary destination.
pub async fn async_download<W, F, Fut>(
    size: u64,
    range: Range<u64>,
    output: &mut W,
    config: &Config,
    ctrl: &Control,
    fetch: F,
) -> Result<Metrics, Error>
where
    W: AsyncWrite + Unpin + ?Sized,
    F: Fn(u64, usize) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, PartError>>,
{
    async_download_with_progress(size, range, output, config, ctrl, fetch, |_| Ok(())).await
}

/// Variant of [async_download] that reports accepted bytes after each part.
/// Return an I/O error from the callback to abort; no queued chunk is published
/// by this function. Flush and checkpoint separately when resuming on disk.
pub async fn async_download_with_progress<W, F, Fut, P>(
    size: u64,
    range: Range<u64>,
    output: &mut W,
    config: &Config,
    ctrl: &Control,
    fetch: F,
    mut progress: P,
) -> Result<Metrics, Error>
where
    W: AsyncWrite + Unpin + ?Sized,
    F: Fn(u64, usize) -> Fut,
    Fut: Future<Output = Result<Vec<u8>, PartError>>,
    P: FnMut(DownloadProgress) -> std::io::Result<()>,
{
    config.validate()?;
    if range.start > range.end || range.end > size {
        return Err(Error::Invalid("range outside file"));
    }
    let start = Instant::now();
    let chunk = config.chunk_size as u64;
    let mut cursor = range.start / chunk;
    let mut next = cursor;
    let end = if range.is_empty() {
        cursor
    } else {
        range.end.div_ceil(chunk)
    };
    let mut state = State {
        size,
        chunk,
        gate: start,
        serial: false,
        config,
        completed: BTreeMap::new(),
        retries: BTreeMap::new(),
    };
    let mut metrics = Metrics::default();
    let mut running = FuturesUnordered::new();

    while cursor != end {
        ready(ctrl).await?;

        // Observe ready results before issuing more work, particularly shared
        // rate-limit signals. Pending futures remain owned by the same set.
        while let Some(Some((job, response))) = running.next().now_or_never() {
            state.report(job, response)?;
        }
        if let Some(bytes) = state.completed.remove(&cursor) {
            let offset = cursor * chunk;
            let from = range.start.saturating_sub(offset) as usize;
            let to = bytes
                .len()
                .min((range.end - offset).try_into().unwrap_or(usize::MAX));
            ready(ctrl).await?;
            cancellable(ctrl, output.write_all(&bytes[from..to])).await??;
            metrics.bytes += (to - from) as u64;
            metrics.parts += 1;
            progress(DownloadProgress {
                accepted_bytes: metrics.bytes,
                total_bytes: range.end - range.start,
                retries: metrics.retries,
            })?;
            cursor += 1;
            continue;
        }

        let now = Instant::now();
        let width = if state.serial { 1 } else { config.parallelism };
        if now >= state.gate {
            while running.len() < width {
                let retry = state.retries.values().find(|j| j.due <= now).copied();
                let job = if let Some(job) = retry {
                    state.retries.remove(&job.idx);
                    metrics.retries += 1;
                    job
                } else if next < end && next - cursor < config.parallelism as u64 {
                    let job = Job {
                        idx: next,
                        retries: 0,
                        due: now,
                    };
                    next += 1;
                    job
                } else {
                    break;
                };
                running.push(execute(job, fetch(job.idx * chunk, config.chunk_size)));
            }
        }
        if running.is_empty() {
            sleep(TICK).await;
        } else if let Either::Left((Some((job, response)), _)) =
            select(running.next(), Box::pin(sleep(TICK))).await
        {
            state.report(job, response)?;
        }
    }

    ready(ctrl).await?;
    cancellable(ctrl, output.flush()).await??;
    metrics.elapsed = start.elapsed();
    Ok(metrics)
}
