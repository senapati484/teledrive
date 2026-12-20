//! Deterministic synthetic per-part latency. No actual network or credentials.
use re_teledrive_transfer::{download, Config, Control, DownloadSource, PartError};
use std::{io, thread, time::Duration};
struct Fixture {
    size: u64,
    delay: Duration,
}
impl DownloadSource for Fixture {
    fn fetch(&self, offset: u64, limit: usize) -> Result<Vec<u8>, PartError> {
        thread::sleep(self.delay);
        Ok(vec![
            (offset / 524288 % 251) as u8;
            (self.size - offset).min(limit as u64) as usize
        ])
    }
}
#[derive(Default)]
struct Verify {
    n: u64,
    sum: u64,
}
impl io::Write for Verify {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.sum += b.iter().map(|&v| u64::from(v)).sum::<u64>();
        self.n += b.len() as u64;
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn main() {
    let mut args = std::env::args().skip(1);
    let widths: Vec<usize> = match args.next() {
        Some(x) => vec![x.parse().expect("width 1..6")],
        None => vec![1, 4],
    };
    let size = 64 * 1024 * 1024u64;
    for width in widths {
        let mut out = Verify::default();
        let src = Fixture {
            size,
            delay: Duration::from_millis(3),
        };
        let cfg = Config {
            parallelism: width,
            ..Default::default()
        };
        let stats =
            download(&src, size, 0..size, &mut out, &cfg, &Control::default()).expect("fixture");
        let chunks = size / cfg.chunk_size as u64;
        let sum = (0..chunks)
            .map(|i| (i % 251) * cfg.chunk_size as u64)
            .sum::<u64>();
        assert_eq!((out.n, out.sum), (size, sum));
        let rss = std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|line| line.starts_with("VmHWM:"))
                    .and_then(|line| line.split_whitespace().nth(1))
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "unknown".into());
        println!("synthetic-download width={} size_mib={} rpc_delay_ms=3 elapsed_ms={:.2} throughput_mib_s={:.2} bytes={} checksum={} retries={} peak_rss_kib={}",width,size/1024/1024,stats.elapsed.as_secs_f64()*1000.0,(size as f64/1_048_576.0)/stats.elapsed.as_secs_f64(),out.n,out.sum,stats.retries,rss);
    }
}
