use re_teledrive_transfer::{
    checkpoint::{Checkpoint, MAX_AGE_SECS},
    stream::{OnConflict, StagedFile},
    *,
};
use std::{
    fs,
    io::{Cursor, Write},
    sync::{
        atomic::{AtomicUsize, Ordering::SeqCst},
        Mutex,
    },
    thread,
    time::{Duration, Instant},
};
const CH: usize = 4096;
fn cfg() -> Config {
    Config {
        chunk_size: CH,
        parallelism: 3,
        ..Default::default()
    }
}
struct Src<F>(F);
impl<F> DownloadSource for Src<F>
where
    F: Fn(u64, usize) -> Result<Vec<u8>, PartError> + Sync,
{
    fn fetch(&self, offset: u64, limit: usize) -> Result<Vec<u8>, PartError> {
        (self.0)(offset, limit)
    }
}
struct Dst<F>(F);
impl<F> UploadTarget for Dst<F>
where
    F: Fn(u64, &[u8]) -> Result<(), PartError> + Sync,
{
    fn store(&self, i: u64, b: &[u8]) -> Result<(), PartError> {
        (self.0)(i, b)
    }
}
#[test]
fn exact_misaligned_download_out_of_order_but_window_bounded() {
    let bytes = (0..(CH * 16 + 27))
        .map(|i| (i % 239) as u8)
        .collect::<Vec<_>>();
    let ahead = AtomicUsize::new(0);
    let can_finish = std::sync::Barrier::new(3);
    let finished = std::sync::atomic::AtomicBool::new(false);
    let s = Src(|offset: u64, limit: usize| {
        if offset <= 2 * CH as u64 {
            can_finish.wait();
        }
        if offset == 0 {
            thread::sleep(Duration::from_millis(35));
            finished.store(true, SeqCst);
        } else if !finished.load(SeqCst) {
            ahead.fetch_add(1, SeqCst);
        }
        let p = offset as usize;
        Ok(bytes[p..(p + limit).min(bytes.len())].to_vec())
    });
    let mut out = vec![];
    let n = bytes.len() as u64;
    let m = download(&s, n, 17..n - 5, &mut out, &cfg(), &Control::default()).unwrap();
    assert_eq!(out, &bytes[17..bytes.len() - 5]);
    assert_eq!(m.bytes, n - 22);
    assert_eq!(m.parts, 17);
    assert!(ahead.load(SeqCst) <= 2);
}
#[test]
fn invalid_and_empty_range_no_requests() {
    let s = Src(|_, _| -> Result<Vec<u8>, PartError> { panic!("must not call transport") });
    let mut out = vec![];
    assert!(download(&s, 0, 0..0, &mut out, &cfg(), &Control::default()).is_ok());
    assert!(matches!(
        download(&s, 10, 9..11, &mut out, &cfg(), &Control::default()),
        Err(Error::Invalid(_))
    ));
    assert!(matches!(
        download(
            &s,
            50,
            1..2,
            &mut out,
            &Config {
                parallelism: 7,
                ..cfg()
            },
            &Control::default()
        ),
        Err(Error::Invalid(_))
    ));
}
#[test]
fn flood_wait_obeyed_and_not_truncated() {
    let tries = AtomicUsize::new(0);
    let start = Instant::now();
    let s = Src(|_, limit| {
        if tries.fetch_add(1, SeqCst) == 0 {
            Err(PartError::RetryAfter(Duration::from_millis(35)))
        } else {
            Ok(vec![0; limit])
        }
    });
    let m = download(
        &s,
        CH as u64,
        0..CH as u64,
        &mut vec![],
        &cfg(),
        &Control::default(),
    )
    .unwrap();
    assert!(start.elapsed() >= Duration::from_millis(35));
    assert_eq!(m.retries, 1);
    let s = Src(|_, _| Err(PartError::RetryAfter(Duration::from_secs(120))));
    assert!(
        matches!(download(&s,1,0..1,&mut vec![],&cfg(),&Control::default()),Err(Error::Remote(PartError::RetryAfter(d))) if d==Duration::from_secs(120))
    );
}
#[test]
fn short_transport_and_panics_report_errors() {
    let s = Src(|_, _| Ok(vec![0; 2]));
    assert!(matches!(
        download(&s, 4, 0..4, &mut vec![], &cfg(), &Control::default()),
        Err(Error::Length {
            expected: 4,
            actual: 2
        })
    ));
    let s = Src(|_, _| -> Result<Vec<u8>, PartError> { panic!("faulty adapter") });
    assert!(matches!(
        download(&s, 4, 0..4, &mut vec![], &cfg(), &Control::default()),
        Err(Error::WorkerStopped)
    ));
}
#[test]
fn resume_upload_emits_contiguous_prefix() {
    let input = (0..CH * 9 + 2).map(|i| (i % 249) as u8).collect::<Vec<_>>();
    let actual = Mutex::new(Vec::new());
    let target = Dst(|idx, b: &[u8]| {
        if idx == 2 {
            thread::sleep(Duration::from_millis(30));
        }
        actual.lock().unwrap().push((idx, b.to_vec()));
        Ok(())
    });
    let mut prefixes = Vec::new();
    let n = input.len() as u64;
    let m = upload(
        &target,
        &mut Cursor::new(&input),
        n,
        2,
        &cfg(),
        &Control::default(),
        |i| {
            prefixes.push(i);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(prefixes, (3..=10).collect::<Vec<_>>());
    assert_eq!(m.parts, 8);
    assert_eq!(m.bytes, n - 2 * CH as u64);
    let mut actual = actual.into_inner().unwrap();
    actual.sort_by_key(|v| v.0);
    assert_eq!(
        actual.into_iter().flat_map(|(_, v)| v).collect::<Vec<_>>(),
        &input[2 * CH..]
    );
}
#[test]
fn failed_upload_never_acks_past_error() {
    let target = Dst(|i, _: &[u8]| {
        if i == 1 {
            Err(PartError::Fatal("rejected".into()))
        } else {
            Ok(())
        }
    });
    let mut acks = vec![];
    let b = vec![17; CH * 5];
    assert!(matches!(
        upload(
            &target,
            &mut Cursor::new(&b),
            b.len() as u64,
            0,
            &cfg(),
            &Control::default(),
            |i| {
                acks.push(i);
                Ok(())
            }
        ),
        Err(Error::Remote(PartError::Fatal(_)))
    ));
    assert_eq!(acks, vec![1]);
}
#[test]
fn cancellation_interrupts_pause_and_wait() {
    let ctrl = Control::default();
    ctrl.set_paused(true);
    let s = Src(|_, _| -> Result<Vec<u8>, PartError> { panic!("must not run when paused") });
    thread::scope(|t| {
        let h = t.spawn(|| download(&s, 4, 0..4, &mut vec![], &cfg(), &ctrl));
        thread::sleep(Duration::from_millis(15));
        ctrl.cancel();
        assert!(matches!(h.join().unwrap(), Err(Error::Cancelled)))
    });
    let ctrl = Control::default();
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let tx = Mutex::new(tx);
    let s = Src(|_, _| {
        tx.lock().unwrap().send(()).unwrap();
        Err(PartError::RetryAfter(Duration::from_secs(45)))
    });
    thread::scope(|t| {
        let h = t.spawn(|| download(&s, 4, 0..4, &mut vec![], &cfg(), &ctrl));
        rx.recv_timeout(Duration::from_secs(2)).unwrap();
        let start = Instant::now();
        ctrl.cancel();
        assert!(matches!(h.join().unwrap(), Err(Error::Cancelled)));
        assert!(start.elapsed() < Duration::from_secs(2));
    });
}
struct Temp(std::path::PathBuf);
impl Temp {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        loop {
            let p = std::env::temp_dir().join(format!(
                "retd-transfer-test-{}-{}",
                std::process::id(),
                ID.fetch_add(1, SeqCst)
            ));
            match fs::create_dir(&p) {
                Ok(()) => return Self(p),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("test dir: {e}"),
            }
        }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
#[test]
fn staging_publication_and_cleanup() {
    let d = Temp::new();
    let p = d.0.join("file");
    fs::write(&p, b"old").unwrap();
    {
        let mut s = StagedFile::create(&p).unwrap();
        s.write_all(b"discard").unwrap();
    }
    assert_eq!(fs::read(&p).unwrap(), b"old");
    assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    let mut s = StagedFile::create(&p).unwrap();
    s.write_all(b"fail").unwrap();
    assert!(s.commit(OnConflict::Fail).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"old");
    let mut s = StagedFile::create(&p).unwrap();
    s.write_all(b"new").unwrap();
    s.commit(OnConflict::Replace).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"new");
    let p = d.0.join("other");
    let mut s = StagedFile::create(&p).unwrap();
    s.write_all(b"new").unwrap();
    s.commit(OnConflict::Fail).unwrap();
    assert_eq!(fs::read(&p).unwrap(), b"new");
}
#[test]
fn scope_expiry_and_checkpoint_validation() {
    let d = Temp::new();
    let p = d.0.join("resume");
    let scope = "account/channel/file-fingerprint";
    let c = Checkpoint {
        scope: scope.into(),
        size: CH as u64 * 5,
        chunk_size: CH as u32,
        updated_at_secs: 123,
        upload_id: -77,
        completed_parts: 3,
    };
    let load = |scope, now| Checkpoint::load(&p, scope, c.size, c.chunk_size, now);
    assert_eq!(load(scope, 123).unwrap(), None);
    c.persist(&p).unwrap();
    assert_eq!(load(scope, 124).unwrap(), Some(c.clone()));
    assert_eq!(load("another-account", 124).unwrap(), None);
    assert_eq!(load(scope, 123 + MAX_AGE_SECS).unwrap(), None);
    assert_eq!(load(scope, 122).unwrap(), None);
    let b = fs::read(&p).unwrap();
    fs::write(&p, &b[..b.len() - 1]).unwrap();
    assert!(load(scope, 124).is_err());
    let mut bad = c.clone();
    bad.completed_parts = 6;
    assert!(bad.persist(&p).is_err());
}

#[test]
fn rate_wait_serializes_following_requests_across_workers() {
    let initial = std::sync::Barrier::new(3);
    let first = AtomicUsize::new(0);
    let later_active = AtomicUsize::new(0);
    let max_later_active = AtomicUsize::new(0);
    let wait_started = Mutex::new(None::<Instant>);
    let wait = Duration::from_millis(30);
    let s = Src(|offset: u64, limit: usize| {
        let i = offset / CH as u64;
        if i == 0 && first.fetch_add(1, SeqCst) == 0 {
            initial.wait();
            *wait_started.lock().unwrap() = Some(Instant::now());
            return Err(PartError::RetryAfter(wait));
        }
        if i == 1 || i == 2 {
            initial.wait();
            return Ok(vec![i as u8; limit]);
        }
        let t = wait_started.lock().unwrap().expect("initial wait");
        if t.elapsed() < wait {
            return Err(PartError::Fatal("early retry".into()));
        }
        let num = later_active.fetch_add(1, SeqCst) + 1;
        max_later_active.fetch_max(num, SeqCst);
        thread::sleep(Duration::from_millis(6));
        later_active.fetch_sub(1, SeqCst);
        Ok(vec![i as u8; limit])
    });
    let size = (CH * 9) as u64;
    let mut out = Vec::new();
    let m = download(&s, size, 0..size, &mut out, &cfg(), &Control::default()).unwrap();
    assert_eq!(max_later_active.load(SeqCst), 1);
    assert_eq!(m.retries, 1);
    for (i, chunk) in out.chunks(CH).enumerate() {
        assert!(chunk.iter().all(|b| *b == i as u8));
    }
}

fn run_async<T>(test: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            tokio::time::timeout(Duration::from_secs(10), test)
                .await
                .unwrap()
        })
}

#[test]
fn async_reorders_and_bounds_prefetch() {
    run_async(async {
        let requested = std::cell::RefCell::new(Vec::<u64>::new());
        let completed = std::cell::RefCell::new(Vec::<u64>::new());
        let sz = CH as u64 * 12 + 9;
        let range = 98..sz - 4;
        let mut out = Vec::new();
        let m = async_download(
            sz,
            range.clone(),
            &mut out,
            &cfg(),
            &Control::default(),
            |offset, limit| {
                let i = offset / CH as u64;
                let (requested, completed) = (&requested, &completed);
                async move {
                    requested.borrow_mut().push(i);
                    if i == 0 {
                        tokio::time::sleep(Duration::from_millis(70)).await;
                        let mut got = requested.borrow().clone();
                        got.sort_unstable();
                        assert_eq!(got, vec![0, 1, 2], "slow head must bound the window");
                    }
                    completed.borrow_mut().push(i);
                    Ok(vec![i as u8; limit.min((sz - offset) as usize)])
                }
            },
        )
        .await
        .unwrap();
        assert_ne!(
            completed.borrow()[0],
            0,
            "replies must actually finish out of order"
        );
        let expected = range
            .clone()
            .map(|off| (off / CH as u64) as u8)
            .collect::<Vec<_>>();
        assert_eq!(out, expected);
        assert_eq!(m.parts, 13);
        assert_eq!(m.bytes, range.end - range.start);
    });
}

#[test]
fn async_short_reply_only_writes_previous_valid_bytes() {
    run_async(async {
        let mut out = Vec::new();
        let sz = CH as u64 * 2;
        let err = async_download(
            sz,
            0..sz,
            &mut out,
            &Config {
                parallelism: 1,
                ..cfg()
            },
            &Control::default(),
            |offset, limit| async move { Ok(vec![42; if offset == 0 { limit } else { 1 }]) },
        )
        .await
        .unwrap_err();
        assert!(matches!(err, Error::Length { expected, actual: 1 } if expected==CH as u64));
        assert_eq!(out, vec![42; CH]);
    });
}

#[test]
fn async_cancel_drops_inflight_requests_without_background_tasks() {
    run_async(async {
        let ctrl = Control::default();
        let started = std::cell::Cell::new(0);
        let dropped = std::cell::Cell::new(0);
        struct DropGuard<'a>(&'a std::cell::Cell<u32>);
        impl Drop for DropGuard<'_> {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        let sz = CH as u64 * 16;
        let mut out = Vec::new();
        let cfg = cfg();
        let run = async_download(sz, 0..sz, &mut out, &cfg, &ctrl, |_, _| {
            let (started, dropped) = (&started, &dropped);
            async move {
                let _guard = DropGuard(dropped);
                started.set(started.get() + 1);
                std::future::pending::<Result<Vec<u8>, PartError>>().await
            }
        });
        let cancel = async {
            while started.get() < 3 {
                tokio::task::yield_now().await;
            }
            ctrl.cancel();
        };
        let (result, ()) = futures_util::future::join(run, cancel).await;
        assert!(matches!(result, Err(Error::Cancelled)));
        assert_eq!(dropped.get(), 3);
        assert!(out.is_empty());
    });
}

#[test]
fn async_rate_wait_does_not_schedule_new_rpcs_and_serializes_after() {
    run_async(async {
        let requested = std::cell::RefCell::new(Vec::<u64>::new());
        let first = std::cell::Cell::new(true);
        let wait_begin = std::cell::Cell::new(None::<tokio::time::Instant>);
        let ongoing = std::cell::Cell::new(0);
        let peak = std::cell::Cell::new(0);
        let wait = Duration::from_millis(60);
        let sz = CH as u64 * 11;
        let mut out = Vec::new();
        let m = async_download(
            sz,
            0..sz,
            &mut out,
            &cfg(),
            &Control::default(),
            |off, limit| {
                let idx = off / CH as u64;
                let (requested, first, wait_begin, ongoing, peak) =
                    (&requested, &first, &wait_begin, &ongoing, &peak);
                async move {
                    requested.borrow_mut().push(idx);
                    if idx == 0 && first.replace(false) {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        wait_begin.set(Some(tokio::time::Instant::now()));
                        return Err(PartError::RetryAfter(wait));
                    }
                    if idx == 1 || idx == 2 {
                        return Ok(vec![idx as u8; limit]);
                    }
                    assert!(wait_begin.get().unwrap().elapsed() >= wait);
                    ongoing.set(ongoing.get() + 1);
                    peak.set(peak.get().max(ongoing.get()));
                    tokio::time::sleep(Duration::from_millis(3)).await;
                    ongoing.set(ongoing.get() - 1);
                    Ok(vec![idx as u8; limit])
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(m.retries, 1);
        assert_eq!(peak.get(), 1);
        assert_eq!(out.len(), sz as usize);
        let e = async_download(
            1,
            0..1,
            &mut vec![],
            &cfg(),
            &Control::default(),
            |_, _| async { Err(PartError::RetryAfter(Duration::from_secs(90))) },
        )
        .await;
        assert!(
            matches!(e,Err(Error::Remote(PartError::RetryAfter(d))) if d==Duration::from_secs(90))
        );
    });
}

#[test]
fn async_output_backpressure_never_issues_next_window() {
    use std::{
        cell::Cell,
        future::Future,
        pin::Pin,
        task::{Context, Poll},
    };
    use tokio::io::AsyncWrite;
    struct Sink<'a> {
        delay: Pin<Box<tokio::time::Sleep>>,
        started: &'a Cell<usize>,
        written: usize,
    }
    impl AsyncWrite for Sink<'_> {
        fn poll_write(
            mut self: Pin<&mut Self>,
            cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<std::io::Result<usize>> {
            if self.written == 0 {
                assert!(self.started.get() <= 3);
                if self.delay.as_mut().poll(cx).is_pending() {
                    return Poll::Pending;
                }
            }
            self.written += bytes.len();
            Poll::Ready(Ok(bytes.len()))
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
        fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }
    run_async(async {
        let started = Cell::new(0usize);
        let mut out = Sink {
            started: &started,
            written: 0,
            delay: Box::pin(tokio::time::sleep(Duration::from_millis(85))),
        };
        let size = CH as u64 * 30;
        let m = async_download(
            size,
            0..size,
            &mut out,
            &cfg(),
            &Control::default(),
            |_, limit| {
                let started = &started;
                async move {
                    started.set(started.get() + 1);
                    Ok(vec![0; limit])
                }
            },
        )
        .await
        .unwrap();
        assert_eq!(m.bytes, size);
        assert_eq!(started.get(), 30);
    });
}

#[test]
fn resume_reopens_durable_prefix_discards_uncommitted_tail_and_publishes() {
    use re_teledrive_transfer::stream::ResumableDownload;
    let d = Temp::new();
    let dir = d.0.join("job");
    let dest = d.0.join("complete");
    let scope = "fixture:owner:channel:document-v1";
    let total = (CH * 4 + 19) as u64;
    let source = Src(|offset: u64, limit: usize| {
        let n = (total - offset).min(limit as u64) as usize;
        Ok((0..n).map(|j| ((offset + j as u64) % 127) as u8).collect())
    });
    {
        let mut stage = ResumableDownload::open(&dir, &dest, scope, total).unwrap();
        {
            let mut writer = stage.writer().unwrap();
            download(
                &source,
                total,
                0..CH as u64,
                &mut writer,
                &cfg(),
                &Control::default(),
            )
            .unwrap();
            writer.flush().unwrap();
        }
        stage.checkpoint(CH as u64).unwrap();
        {
            let mut extra = stage.writer().unwrap();
            extra.write_all(b"never checkpointed").unwrap();
        }
        assert!(!dest.exists());
        assert!(stage.writer().is_err());
    }
    assert!(!dest.exists());
    let mut stage = ResumableDownload::open(&dir, &dest, scope, total).unwrap();
    assert_eq!(stage.durable_bytes(), CH as u64);
    {
        let mut writer = stage.writer().unwrap();
        let m = download(
            &source,
            total,
            stage.durable_bytes()..total,
            &mut writer,
            &cfg(),
            &Control::default(),
        )
        .unwrap();
        assert_eq!(m.bytes, total - CH as u64);
        writer.flush().unwrap();
    }
    stage.checkpoint(total).unwrap();
    stage.publish().unwrap();
    assert_eq!(
        fs::read(&dest).unwrap(),
        (0..total).map(|i| (i % 127) as u8).collect::<Vec<_>>()
    );
    assert_eq!(
        fs::read_dir(dir).unwrap().count(),
        1,
        "only the inactive job lock is left"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
}

#[test]
fn resume_rejects_active_job_wrong_identity_and_publish_conflict_without_clobber() {
    use re_teledrive_transfer::stream::ResumableDownload;
    let d = Temp::new();
    let dir = d.0.join("job");
    let dest = d.0.join("complete");
    let total = 4;
    let mut stage = ResumableDownload::open(&dir, &dest, "scope", total).unwrap();
    assert!(ResumableDownload::open(&dir, &dest, "scope", total).is_err());
    assert!(stage.checkpoint(total).is_err());
    {
        let mut out = stage.writer().unwrap();
        out.write_all(b"test").unwrap();
        out.flush().unwrap();
    }
    stage.checkpoint(total).unwrap();
    assert!(stage.checkpoint(total - 2).is_err());
    drop(stage);
    assert!(ResumableDownload::open(&dir, &dest, "other file", total).is_err());
    assert!(ResumableDownload::open(&dir, &dest, "scope", total + 1).is_err());
    assert!(ResumableDownload::open(&dir, d.0.join("wrong-destination"), "scope", total).is_err());
    let stage = ResumableDownload::open(&dir, &dest, "scope", total).unwrap();
    fs::write(&dest, b"existing").unwrap();
    assert!(stage.publish().is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"existing");
    assert_eq!(fs::read(dir.join("data")).unwrap(), b"test");
}

#[test]
fn resume_refuses_truncated_checkpointed_stage_and_untrusted_entries() {
    use re_teledrive_transfer::stream::ResumableDownload;
    let d = Temp::new();
    let dir = d.0.join("job");
    let dest = d.0.join("dest");
    let mut stage = ResumableDownload::open(&dir, &dest, "scope", 10).unwrap();
    {
        let mut out = stage.writer().unwrap();
        out.write_all(b"good").unwrap();
        out.flush().unwrap();
    }
    stage.checkpoint(4).unwrap();
    drop(stage);
    fs::OpenOptions::new()
        .write(true)
        .open(dir.join("data"))
        .unwrap()
        .set_len(2)
        .unwrap();
    assert!(ResumableDownload::open(&dir, &dest, "scope", 10).is_err());
    assert!(!dest.exists());
    #[cfg(unix)]
    {
        let redirected = d.0.join("redirect");
        std::os::unix::fs::symlink(&dir, &redirected).unwrap();
        assert!(ResumableDownload::open(&redirected, &dest, "scope", 10).is_err());
    }
}

#[cfg(unix)]
#[test]
fn resume_refuses_to_touch_data_with_an_external_link() {
    use re_teledrive_transfer::stream::ResumableDownload;
    let parent = Temp::new();
    let job = parent.0.join("job");
    let dest = parent.0.join("dest");
    let preserved = parent.0.join("preserved");
    let stage = ResumableDownload::open(&job, &dest, "scope", 5).unwrap();
    {
        let mut out = stage.writer().unwrap();
        out.write_all(b"saved").unwrap();
        out.flush().unwrap();
    }
    drop(stage);
    fs::hard_link(job.join("data"), &preserved).unwrap();
    assert!(ResumableDownload::open(&job, &dest, "scope", 5).is_err());
    assert_eq!(fs::read(preserved).unwrap(), b"saved");
}

#[test]
fn async_progress_reports_only_the_bytes_written_before_a_short_response() {
    run_async(async {
        let size = 3 * CH as u64;
        let range = 13..size - 5;
        let mut out = Vec::new();
        let mut events = Vec::new();
        let err =
            async_download_with_progress(
                size,
                range.clone(),
                &mut out,
                &Config {
                    parallelism: 1,
                    ..cfg()
                },
                &Control::default(),
                |offset, limit| async move {
                    Ok(vec![0; if offset == 2 * CH as u64 { 11 } else { limit }])
                },
                |p| {
                    events.push(p);
                    Ok(())
                },
            )
            .await
            .unwrap_err();
        assert!(matches!(err, Error::Length { actual: 11, .. }));
        assert_eq!(out.len(), 2 * CH - 13);
        let total = range.end - range.start;
        assert_eq!(
            events,
            vec![
                DownloadProgress {
                    accepted_bytes: CH as u64 - 13,
                    total_bytes: total,
                    retries: 0
                },
                DownloadProgress {
                    accepted_bytes: 2 * CH as u64 - 13,
                    total_bytes: total,
                    retries: 0
                },
            ]
        );
    });
}
