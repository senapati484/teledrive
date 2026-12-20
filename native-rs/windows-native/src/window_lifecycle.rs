// SPDX-License-Identifier: GPL-3.0-only
//! Opt-in, local-only report. Only fixed lifecycle codes enter the file.
//! No window titles, paths, inputs, process arguments, errors, or crash dumps.
use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    path::Path,
    sync::{Mutex, OnceLock},
    time::Instant,
};

#[derive(Clone, Copy)]
pub(crate) enum Event {
    Started,
    WindowCreated,
    MainClose,
    MainDestroyed,
    TrayExit,
    ModeRelaunched,
    FrameWaitDegraded,
    GetMessageFailed,
    StorageWorkerStopped,
    RustPanic,
    Finished,
    Failed,
}
impl Event {
    fn code(self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::WindowCreated => "window_created",
            Self::MainClose => "main_close",
            Self::MainDestroyed => "main_destroyed",
            Self::TrayExit => "tray_exit",
            Self::ModeRelaunched => "mode_relaunched",
            Self::FrameWaitDegraded => "frame_wait_degraded",
            Self::GetMessageFailed => "get_message_failed",
            Self::StorageWorkerStopped => "storage_worker_stopped",
            Self::RustPanic => "rust_panic",
            Self::Finished => "finished",
            Self::Failed => "failed",
        }
    }
}

struct Report {
    file: File,
    started: Instant,
    written: u8,
}

impl Report {
    fn create(target: &Path) -> io::Result<Self> {
        Ok(Self {
            file: OpenOptions::new().write(true).create_new(true).open(target)?,
            started: Instant::now(),
            written: 0,
        })
    }
    fn record(&mut self, event: Event) -> io::Result<()> {
        if self.written >= 48 {
            return Ok(());
        }
        self.written += 1;
        writeln!(
            self.file,
            r#"{{"schema":1,"elapsed_ms":{},"event":"{}"}}"#,
            self.started.elapsed().as_millis(),
            event.code(),
        )?;
        // Not buffered in Rust: a process abort cannot lose an earlier write
        // still held by a process-owned BufWriter. No synchronous disk flush.
        Ok(())
    }
}

static REPORT: OnceLock<Mutex<Report>> = OnceLock::new();

pub(crate) fn enable(target: &Path) -> io::Result<()> {
    REPORT
        .set(Mutex::new(Report::create(target)?))
        .map_err(|_| io::Error::new(io::ErrorKind::AlreadyExists, "report already active"))?;
    record(Event::Started);
    let existing = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A panic could occur during a report write. Never wait on its lock
        // and never copy a panic message, thread name, stack or location.
        record(Event::RustPanic);
        existing(info);
    }));
    Ok(())
}

pub(crate) fn record(event: Event) {
    if let Some(report) = REPORT.get()
        && let Ok(mut report) = report.try_lock()
    {
        let _ = report.record(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lifecycle_report_is_create_new_fixed_schema_and_bounded() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("private-label-not-in-content.json");
        let mut r = Report::create(&p).unwrap();
        assert!(Report::create(&p).is_err());
        r.record(Event::Started).unwrap();
        r.record(Event::FrameWaitDegraded).unwrap();
        r.record(Event::MainClose).unwrap();
        for _ in 0..64 {
            r.record(Event::Finished).unwrap();
        }
        let text = std::fs::read_to_string(p).unwrap();
        assert!(!text.contains("private-label"));
        assert_eq!(text.lines().count(), 48);
        for (i, line) in text.lines().enumerate() {
            let value: serde_json::Value = serde_json::from_str(line).unwrap();
            let wanted = match i {
                0 => "started",
                1 => "frame_wait_degraded",
                2 => "main_close",
                _ => "finished",
            };
            assert_eq!(value["schema"], 1);
            assert_eq!(value["event"], wanted);
            assert!(value["elapsed_ms"].is_u64());
            assert_eq!(value.as_object().unwrap().len(), 3);
        }
    }
}
