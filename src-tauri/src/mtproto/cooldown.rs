//! Centralized `FLOOD_WAIT` cooldown gate and adaptive upload concurrency
//! matching `src/lib/telegram/rateLimit.ts` and `uploadWorkerPool.ts` (PR #309/#310).

use std::sync::Mutex;
use std::time::{Duration, Instant};

use grammers_mtsender::InvocationError;
use tokio::sync::watch;

pub const FLOOD_WAIT_CAP_SECONDS: u64 = 300;
pub const DEFAULT_BIG_PART_CONCURRENCY: usize = 4;
pub const CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY: usize = 12;

/// Parses a `FLOOD_WAIT_X` duration in seconds from a `grammers` `InvocationError`.
pub fn parse_flood_wait_error(err: &InvocationError) -> Option<u64> {
    if let InvocationError::Rpc(rpc) = err {
        if rpc.code == 420 || rpc.name.contains("FLOOD") {
            if let Some(secs) = rpc.value {
                return Some((secs as u64).max(1));
            }
        }
        return parse_flood_wait_message(&rpc.name);
    }
    None
}

/// Parses a `FLOOD_WAIT_X` delay (seconds) from a human or RPC error message string.
pub fn parse_flood_wait_message(msg: &str) -> Option<u64> {
    let upper = msg.to_ascii_uppercase();
    if let Some(idx) = upper.find("FLOOD_WAIT") {
        let rest = &upper[idx + "FLOOD_WAIT".len()..];
        // Pattern 1: "FLOOD_WAIT_30", "FLOOD_WAIT 30", "FLOOD_WAIT (30)"
        let trimmed = rest.trim_start_matches(['_', ' ', '(']);
        let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(secs) = digits.parse::<u64>() {
            return Some(secs.max(1));
        }
        // Pattern 1b: grammers Display format "FLOOD_WAIT caused by ... (value: 30)"
        if let Some(v_idx) = rest.find("(VALUE:") {
            let v_rest = rest[v_idx + "(VALUE:".len()..].trim_start();
            let v_digits: String = v_rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(secs) = v_digits.parse::<u64>() {
                return Some(secs.max(1));
            }
        }
    }
    // Pattern 2: "A wait of 30 seconds is required"
    if let Some(idx) = upper.find("A WAIT OF ") {
        let rest = &upper[idx + "A WAIT OF ".len()..];
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        if let Ok(secs) = digits.parse::<u64>() {
            return Some(secs.max(1));
        }
    }
    None
}

pub fn clamp_flood_wait(seconds: u64) -> u64 {
    seconds.clamp(1, FLOOD_WAIT_CAP_SECONDS)
}

pub fn next_concurrency_after_flood(current: usize) -> usize {
    (current / 2).max(1)
}

pub fn next_concurrency_after_clean_ack(
    current: usize,
    target: usize,
    clean_acks_since_drop: usize,
) -> (usize, usize) {
    if current >= target {
        return (current, 0);
    }
    let next_clean = clean_acks_since_drop + 1;
    if next_clean >= CLEAN_ACKS_FOR_CONCURRENCY_RECOVERY {
        ((current + 1).min(target), 0)
    } else {
        (current, next_clean)
    }
}

pub fn is_hard_error(msg: &str) -> bool {
    let upper = msg.to_ascii_uppercase();
    [
        "FLOOD_WAIT_ABORT",
        "AUTH_KEY_UNREGISTERED",
        "SESSION_REVOKED",
        "USER_DEACTIVATED",
        "CHANNEL_PRIVATE",
        "CHAT_WRITE_FORBIDDEN",
        "PEER_ID_INVALID",
        "INPUT_PEER_INVALID",
        "MSG_ID_INVALID",
        "FILE_PARTS_INVALID",
        "FILE_ID_INVALID",
    ]
    .iter()
    .any(|pat| upper.contains(pat))
}

pub fn is_transport_retry_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    [
        "disconnect",
        "socket",
        "network",
        "timeout",
        "timed out",
        "reset",
        "econn",
        "broken pipe",
        "connection closed",
        "forcibly closed",
        "10054",
        "rpc_call_fail",
        "eof",
    ]
    .iter()
    .any(|pat| lower.contains(pat))
}

/// Shared non-blocking cooldown gate for native MTProto transfers.
/// Fails fast with `FLOOD_WAIT_ABORT` whenever remaining wait exceeds `max_wait`.
pub struct CooldownGate {
    until: Mutex<Option<Instant>>,
}

impl Default for CooldownGate {
    fn default() -> Self {
        Self::new()
    }
}

impl CooldownGate {
    pub fn new() -> Self {
        Self {
            until: Mutex::new(None),
        }
    }

    pub fn record_flood_wait(&self, seconds: u64) {
        let dur = Duration::from_secs(clamp_flood_wait(seconds));
        let candidate = Instant::now() + dur;
        if let Ok(mut guard) = self.until.lock() {
            let next = match *guard {
                Some(existing) if existing > candidate => existing,
                _ => candidate,
            };
            *guard = Some(next);
        }
    }

    pub fn remaining(&self) -> Duration {
        let guard = match self.until.lock() {
            Ok(g) => g,
            Err(poisoned) => poisoned.into_inner(),
        };
        match *guard {
            Some(deadline) => deadline.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        }
    }

    /// Waits abortably until cooldown expires, or fails fast if `remaining > max_wait`.
    pub async fn wait_abortable(
        &self,
        max_wait: Option<Duration>,
        cancel_rx: Option<&watch::Receiver<bool>>,
    ) -> Result<(), String> {
        loop {
            let rem = self.remaining();
            if rem.is_zero() {
                return Ok(());
            }
            if let Some(cap) = max_wait {
                if rem > cap {
                    let secs = rem.as_secs().max(1);
                    return Err(format!(
                        "FLOOD_WAIT_ABORT: Telegram requested a {secs}s cooldown (exceeds {}s cap)",
                        cap.as_secs()
                    ));
                }
            }
            let Some(rx) = cancel_rx else {
                tokio::time::sleep(rem).await;
                continue;
            };
            let mut rx_clone = rx.clone();
            if *rx_clone.borrow() {
                return Err("Transfer cancelled during cooldown.".to_string());
            }
            tokio::select! {
                biased;
                _ = async {
                    while !*rx_clone.borrow() {
                        if rx_clone.changed().await.is_err() {
                            std::future::pending::<()>().await;
                        }
                    }
                } => return Err("Transfer cancelled during cooldown.".to_string()),
                _ = tokio::time::sleep(rem) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_clamps_flood_wait_patterns() {
        assert_eq!(parse_flood_wait_message("FLOOD_WAIT_42"), Some(42));
        assert_eq!(parse_flood_wait_message("FLOOD_WAIT (15)"), Some(15));
        assert_eq!(
            parse_flood_wait_message("FLOOD_WAIT caused by upload.getFile (value: 30)"),
            Some(30)
        );
        assert_eq!(
            parse_flood_wait_message("A wait of 120 seconds is required"),
            Some(120)
        );
        assert_eq!(parse_flood_wait_message("timeout"), None);
        assert_eq!(clamp_flood_wait(0), 1);
        assert_eq!(clamp_flood_wait(999), FLOOD_WAIT_CAP_SECONDS);
        assert!(is_transport_retry_error("An existing connection was forcibly closed by the remote host (os error 10054)"));
        assert!(is_transport_retry_error("RPC_CALL_FAIL"));
        assert!(is_transport_retry_error("unexpected EOF"));
    }

    #[test]
    fn halves_concurrency_on_flood_and_recovers_after_clean_acks() {
        assert_eq!(next_concurrency_after_flood(4), 2);
        assert_eq!(next_concurrency_after_flood(2), 1);
        assert_eq!(next_concurrency_after_flood(1), 1);

        let mut conc = 2;
        let mut clean = 0;
        for _ in 0..11 {
            (conc, clean) = next_concurrency_after_clean_ack(conc, 4, clean);
            assert_eq!(conc, 2);
        }
        (conc, clean) = next_concurrency_after_clean_ack(conc, 4, clean);
        assert_eq!((conc, clean), (3, 0));
    }

    #[tokio::test]
    async fn cooldown_gate_aborts_fast_when_exceeding_max_wait_or_cancelled() {
        let gate = CooldownGate::new();
        gate.record_flood_wait(30);
        let err = gate
            .wait_abortable(Some(Duration::from_secs(5)), None)
            .await
            .unwrap_err();
        assert!(err.starts_with("FLOOD_WAIT_ABORT"));
        assert!(is_hard_error(&err));

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let _ = cancel_tx.send(true);
        let cancel_err = gate
            .wait_abortable(None, Some(&cancel_rx))
            .await
            .unwrap_err();
        assert!(cancel_err.contains("cancelled"));
    }
}
