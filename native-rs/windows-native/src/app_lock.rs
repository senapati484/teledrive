//! Profile-scoped UI lock. Does not encrypt the catalog or Telegram data.
use ring::{
    pbkdf2,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Write},
    num::NonZeroU32,
    path::Path,
    time::Duration,
};

const ROUNDS: NonZeroU32 = NonZeroU32::new(600_000).expect("nonzero constant");
const FILE: &str = "app-lock.json";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub(crate) enum Method {
    Device,
    Pin,
    Password,
}

#[derive(Clone, Serialize, Deserialize)]
enum Access {
    Off,
    Device,
    Custom {
        pin: bool,
        salt: [u8; 16],
        verifier: [u8; 32],
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Policy {
    access: Access,
    pub(crate) minutes: i32,
    pub(crate) minimize: bool,
    pub(crate) shield: bool,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            access: Access::Off,
            minutes: 5,
            minimize: false,
            shield: true,
        }
    }
}

impl Policy {
    pub(crate) fn load(profile: &Path) -> io::Result<Self> {
        let path = profile.join(FILE);
        let meta = match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            other => other?,
        };
        if !meta.is_file() || meta.len() > 4096 {
            return Err(io::Error::other("invalid lock file"));
        }
        let policy: Self = serde_json::from_reader(fs::File::open(path)?)?;
        if !matches!(policy.minutes, -1 | 0 | 1 | 5 | 15 | 60) {
            return Err(io::Error::other("invalid lock timeout"));
        }
        Ok(policy)
    }

    pub(crate) fn save(&self, profile: &Path) -> io::Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(profile)?;
        serde_json::to_writer(&mut tmp, self)?;
        tmp.flush()?;
        tmp.as_file().sync_all()?;
        tmp.persist(profile.join(FILE)).map_err(|e| e.error)?;
        Ok(())
    }

    pub(crate) fn method(&self) -> Option<Method> {
        match self.access {
            Access::Off => None,
            Access::Device => Some(Method::Device),
            Access::Custom { pin, .. } => Some(if pin { Method::Pin } else { Method::Password }),
        }
    }

    pub(crate) fn disable(&mut self) {
        self.access = Access::Off;
    }
    pub(crate) fn device(&mut self) {
        self.access = Access::Device;
    }

    pub(crate) fn set_code(&mut self, pin: bool, code: &str) -> io::Result<()> {
        if if pin {
            !(4..=6).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_digit())
        } else {
            code.chars().count() < 6 || code.trim().is_empty()
        } {
            return Err(io::Error::other("invalid passcode format"));
        }
        let mut salt = [0; 16];
        SystemRandom::new()
            .fill(&mut salt)
            .map_err(|_| io::Error::other("randomness failed"))?;
        let mut verifier = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            &salt,
            code.as_bytes(),
            &mut verifier,
        );
        self.access = Access::Custom {
            pin,
            salt,
            verifier,
        };
        Ok(())
    }

    pub(crate) fn accepts(&self, code: &str) -> bool {
        let Access::Custom { salt, verifier, .. } = &self.access else {
            return false;
        };
        pbkdf2::verify(
            pbkdf2::PBKDF2_HMAC_SHA256,
            ROUNDS,
            salt,
            code.as_bytes(),
            verifier,
        )
        .is_ok()
    }

    pub(crate) fn is_due(&self, idle: Duration, minimized: bool) -> bool {
        self.method().is_some()
            && ((minimized && (self.minimize || self.minutes == 0))
                || u64::try_from(self.minutes)
                    .is_ok_and(|m| m > 0 && idle >= Duration::from_secs(m * 60)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn custom_lock_reopens_without_storing_plaintext_and_rejects_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut policy = Policy::load(dir.path()).unwrap();
        assert!(!policy.is_due(Duration::MAX, true));
        assert!(policy.set_code(true, "abc4").is_err());
        policy.set_code(false, "sample passphrase").unwrap();
        policy.save(dir.path()).unwrap();
        let path = dir.path().join(FILE);
        assert!(
            !fs::read_to_string(&path)
                .unwrap()
                .contains("sample passphrase")
        );
        let loaded = Policy::load(dir.path()).unwrap();
        assert!(loaded.accepts("sample passphrase"));
        assert!(!loaded.accepts("wrong"));
        fs::write(path, b"{").unwrap();
        assert!(Policy::load(dir.path()).is_err());
    }

    #[test]
    fn manual_minimize_and_idle_are_distinct() {
        let mut p = Policy::default();
        p.device();
        assert!(!p.is_due(Duration::from_secs(299), true));
        assert!(p.is_due(Duration::from_secs(300), false));
        p.minutes = -1;
        assert!(!p.is_due(Duration::MAX, true));
        p.minutes = 0;
        assert!(!p.is_due(Duration::MAX, false));
        assert!(p.is_due(Duration::ZERO, true));
        p.disable();
        assert!(!p.is_due(Duration::MAX, true));
    }
}
