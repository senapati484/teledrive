//! The receiving thread owns all file I/O. Each worker has at most one outstanding
//! job. A slow first chunk cannot make later ready chunks accumulate indefinitely.
use std::{
    fmt,
    io::{self, Read, Seek, SeekFrom, Write},
    ops::Range,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_millis(20);
#[derive(Clone, Default, Debug)]
pub struct Control(std::sync::Arc<Flags>);
#[derive(Default, Debug)]
struct Flags {
    cancel: AtomicBool,
    pause: AtomicBool,
}
impl Control {
    pub fn cancel(&self) {
        self.0.cancel.store(true, Ordering::Release)
    }
    pub fn set_paused(&self, value: bool) {
        self.0.pause.store(value, Ordering::Release)
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.cancel.load(Ordering::Acquire)
    }
    pub(crate) fn is_paused(&self) -> bool {
        self.0.pause.load(Ordering::Acquire)
    }
    fn ready(&self, stop: &AtomicBool) -> Result<(), Error> {
        loop {
            if self.is_cancelled() || stop.load(Ordering::Acquire) {
                return Err(Error::Cancelled);
            }
            if !self.is_paused() {
                return Ok(());
            }
            thread::sleep(TICK);
        }
    }
}
#[derive(Debug, Clone)]
pub enum PartError {
    RetryAfter(Duration),
    Transient(String),
    Fatal(String),
}
/// Implementations must use bounded timeouts for blocking calls. Respect API
/// file-reference and DC routing semantics in the SDK-specific adapter.
pub trait DownloadSource: Sync {
    fn fetch(&self, offset: u64, limit: usize) -> Result<Vec<u8>, PartError>;
}
/// An indexed write must be idempotent for a given upload handle, index and
/// bytes. Publishing the final file/message is a separate operation.
pub trait UploadTarget: Sync {
    fn store(&self, index: u64, bytes: &[u8]) -> Result<(), PartError>;
}
#[derive(Debug)]
pub enum Error {
    Invalid(&'static str),
    Cancelled,
    Io(io::Error),
    Remote(PartError),
    Length { expected: u64, actual: u64 },
    WorkerStopped,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "I/O: {e}"),
            Self::Invalid(e) => write!(f, "invalid transfer: {e}"),
            Self::Cancelled => write!(f, "transfer cancelled"),
            Self::Remote(e) => write!(f, "transport failure: {e:?}"),
            Self::Length { expected, actual } => {
                write!(f, "length mismatch: expected {expected}, received {actual}")
            }
            Self::WorkerStopped => write!(f, "transfer worker stopped"),
        }
    }
}
impl std::error::Error for Error {}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
#[derive(Debug, Clone)]
pub struct Config {
    pub chunk_size: usize,
    pub parallelism: usize,
    pub max_retries: u8,
    pub max_auto_wait: Duration,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            chunk_size: 512 * 1024,
            parallelism: 4,
            max_retries: 3,
            max_auto_wait: Duration::from_secs(60),
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<(), Error> {
        if !(4096..=524288).contains(&self.chunk_size) || 524288 % self.chunk_size != 0 {
            return Err(Error::Invalid(
                "chunk size must divide 512 KiB, minimum 4 KiB",
            ));
        }
        if !(1..=6).contains(&self.parallelism) {
            return Err(Error::Invalid("parallelism must be 1..=6"));
        }
        if self.max_retries > 12 {
            return Err(Error::Invalid("maximum of 12 retries"));
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Default)]
pub struct Metrics {
    pub bytes: u64,
    pub parts: u64,
    pub retries: u64,
    pub elapsed: Duration,
}
#[derive(Default)]
struct Gate {
    active: usize,
    serialized: bool,
    until: Option<Instant>,
    terminal_wait: Option<Duration>,
}
fn delay(d: Duration, c: &Control, stop: &AtomicBool) -> Result<(), Error> {
    let from = Instant::now();
    while let Some(left) = d.checked_sub(from.elapsed()) {
        c.ready(stop)?;
        thread::sleep(left.min(TICK));
    }
    Ok(())
}
fn invoke<T>(
    call: impl Fn() -> Result<T, PartError>,
    gate: &Mutex<Gate>,
    retries: &AtomicU64,
    config: &Config,
    c: &Control,
    stop: &AtomicBool,
) -> Result<T, Error> {
    let mut attempt = 0;
    loop {
        loop {
            c.ready(stop)?;
            {
                let mut g = gate.lock().map_err(|_| Error::WorkerStopped)?;
                if let Some(d) = g.terminal_wait {
                    return Err(Error::Remote(PartError::RetryAfter(d)));
                }
                if g.until.map_or(true, |t| t <= Instant::now()) && (!g.serialized || g.active == 0)
                {
                    g.active += 1;
                    break;
                }
            }
            thread::sleep(TICK);
        }
        let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(&call));
        let result = match caught {
            Ok(result) => result,
            Err(_) => {
                gate.lock().map_err(|_| Error::WorkerStopped)?.active -= 1;
                return Err(Error::WorkerStopped);
            }
        };
        {
            let mut g = gate.lock().map_err(|_| Error::WorkerStopped)?;
            g.active -= 1;
            if let Err(PartError::RetryAfter(d)) = &result {
                g.serialized = true;
                // Do not cap and retry earlier than the server allowed.
                if *d > config.max_auto_wait
                    || attempt >= config.max_retries
                    || Instant::now().checked_add(*d).is_none()
                {
                    g.terminal_wait = Some(g.terminal_wait.unwrap_or_default().max(*d));
                } else {
                    let t = Instant::now()
                        .checked_add(*d)
                        .ok_or(Error::Invalid("unrepresentable wait"))?;
                    g.until = Some(g.until.map_or(t, |old| old.max(t)));
                }
            }
        }
        match result {
            Ok(v) => return Ok(v),
            Err(e @ PartError::Fatal(_)) => return Err(Error::Remote(e)),
            Err(e) if attempt >= config.max_retries => return Err(Error::Remote(e)),
            Err(PartError::RetryAfter(d)) if d > config.max_auto_wait => {
                return Err(Error::Remote(PartError::RetryAfter(d)))
            }
            Err(PartError::RetryAfter(_)) => {}
            Err(PartError::Transient(_)) => {
                delay(Duration::from_millis(100u64 << attempt.min(4)), c, stop)?
            }
        }
        attempt += 1;
        retries.fetch_add(1, Ordering::Relaxed);
    }
}
fn run<I: Send, O: Send>(
    parts: Range<u64>,
    config: &Config,
    control: &Control,
    mut produce: impl FnMut(u64) -> Result<I, Error>,
    call: impl Fn(u64, &I) -> Result<O, PartError> + Sync,
    mut emit: impl FnMut(u64, O) -> Result<u64, Error>,
) -> Result<Metrics, Error> {
    config.validate()?;
    let start = Instant::now();
    let stop = AtomicBool::new(false);
    control.ready(&stop)?;
    let gate = Mutex::new(Gate::default());
    let retries = AtomicU64::new(0);
    let mut metrics = Metrics::default();
    let n = (parts.end - parts.start).min(config.parallelism as u64) as usize;
    if n == 0 {
        return Ok(metrics);
    }
    thread::scope(|scope| -> Result<(), Error> {
        let mut senders = Vec::with_capacity(n);
        let mut receivers = Vec::with_capacity(n);
        for _ in 0..n {
            let (tx, rx) = mpsc::sync_channel::<(u64, I)>(1);
            let (out, resp) = mpsc::sync_channel(1);
            let (gate, retries, call, stop) = (&gate, &retries, &call, &stop);
            thread::Builder::new()
                .name("teledrive-io".into())
                .spawn_scoped(scope, move || {
                    while let Ok((idx, item)) = rx.recv() {
                        if stop.load(Ordering::Acquire) {
                            break;
                        }
                        let value = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            invoke(|| call(idx, &item), gate, retries, config, control, stop)
                        }))
                        .unwrap_or(Err(Error::WorkerStopped));
                        if out.send(value).is_err() {
                            break;
                        }
                    }
                })?;
            senders.push(tx);
            receivers.push(resp);
        }
        let result = (|| {
            let mut next = parts.start;
            for tx in &senders {
                control.ready(&stop)?;
                let job = produce(next)?;
                tx.send((next, job)).map_err(|_| Error::WorkerStopped)?;
                next += 1;
            }
            for idx in parts.clone() {
                let slot = ((idx - parts.start) % n as u64) as usize;
                let value = loop {
                    control.ready(&stop)?;
                    match receivers[slot].recv_timeout(TICK) {
                        Ok(result) => break result?,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(_) => return Err(Error::WorkerStopped),
                    }
                };
                control.ready(&stop)?;
                metrics.bytes += emit(idx, value)?;
                metrics.parts += 1;
                if next < parts.end {
                    let job = produce(next)?;
                    senders[slot]
                        .send((next, job))
                        .map_err(|_| Error::WorkerStopped)?;
                    next += 1;
                }
            }
            Ok(())
        })();
        stop.store(true, Ordering::Release);
        drop(senders);
        drop(receivers);
        result
    })?;
    metrics.elapsed = start.elapsed();
    metrics.retries = retries.load(Ordering::Relaxed);
    Ok(metrics)
}
/// Download a half-open byte range and return only after all selected bytes were written.
pub fn download<S: DownloadSource + ?Sized, W: Write + ?Sized>(
    source: &S,
    size: u64,
    range: Range<u64>,
    out: &mut W,
    config: &Config,
    ctrl: &Control,
) -> Result<Metrics, Error> {
    config.validate()?;
    if range.start > range.end || range.end > size {
        return Err(Error::Invalid("range outside file"));
    }
    let chunk = config.chunk_size as u64;
    let first = range.start / chunk;
    let last = if range.is_empty() {
        first
    } else {
        range.end / chunk + u64::from(range.end % chunk != 0)
    };
    let stats = run(
        first..last,
        config,
        ctrl,
        |_| Ok(()),
        |i, _| source.fetch(i * chunk, config.chunk_size),
        |i, bytes| {
            let offset = i * chunk;
            let expected = (size - offset).min(chunk);
            if bytes.len() as u64 != expected {
                return Err(Error::Length {
                    expected,
                    actual: bytes.len() as u64,
                });
            }
            let from = range.start.saturating_sub(offset) as usize;
            let to = expected.min(range.end - offset) as usize;
            out.write_all(&bytes[from..to])?;
            Ok((to - from) as u64)
        },
    )?;
    out.flush()?;
    Ok(stats)
}
/// Upload starting at an already acknowledged contiguous prefix. Callback receives
/// the exclusive number of parts completed, in order, never a speculative index.
pub fn upload<T: UploadTarget + ?Sized, R: Read + Seek>(
    target: &T,
    input: &mut R,
    size: u64,
    start_part: u64,
    config: &Config,
    ctrl: &Control,
    mut ack: impl FnMut(u64) -> io::Result<()>,
) -> Result<Metrics, Error> {
    config.validate()?;
    let chunk = config.chunk_size as u64;
    let parts = size / chunk + u64::from(size % chunk != 0);
    if start_part > parts {
        return Err(Error::Invalid("resume prefix exceeds part count"));
    }
    let actual = input.seek(SeekFrom::End(0))?;
    if actual != size {
        return Err(Error::Length {
            expected: size,
            actual,
        });
    }
    input.seek(SeekFrom::Start(if start_part == parts {
        size
    } else {
        start_part * chunk
    }))?;
    run(
        start_part..parts,
        config,
        ctrl,
        |i| {
            let len = (size - i * chunk).min(chunk) as usize;
            let mut b = vec![0; len];
            input.read_exact(&mut b)?;
            Ok(b)
        },
        |i, bytes| {
            target.store(i, bytes)?;
            Ok(bytes.len())
        },
        |idx, len| {
            ack(idx + 1)?;
            Ok(len as u64)
        },
    )
}
