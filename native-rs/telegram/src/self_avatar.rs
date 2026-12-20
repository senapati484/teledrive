//! A bounded, read-only profile photo lookup for the currently authorized user.
//! Uses the same stock SDK session and route; no peer lookup, URL or local file.

use crate::{Error, Result, Telegram};
use grammers_client::{
    grammers_tl_types as tl,
    types::{Peer, User},
};
use std::time::Duration;

pub const MAX_SELF_AVATAR_ENCODED: usize = 256 * 1024;
const CHUNK: usize = 16 * 1024;
// One empty file response can mark the SDK iterator done, followed by None.
// Retain that last local EOF call even for an exact multiple of CHUNK.
const MAX_CHUNKS: usize = MAX_SELF_AVATAR_ENCODED / CHUNK + 2;
const DEADLINE: Duration = Duration::from_secs(4);

/// The exact self/photo pair from the authenticated response and a complete
/// bounded image body. It deliberately does not implement Debug or Serialize.
pub struct SelfAvatarBytes {
    owner_id: i64,
    photo_id: i64,
    encoded: Vec<u8>,
}

impl SelfAvatarBytes {
    pub fn owner_id(&self) -> i64 {
        self.owner_id
    }

    pub fn photo_id(&self) -> i64 {
        self.photo_id
    }

    pub fn encoded(&self) -> &[u8] {
        &self.encoded
    }
}

fn own_human(expected: i64, actual: i64, is_self: bool, bot: bool, deleted: bool) -> bool {
    expected > 0 && actual == expected && is_self && !bot && !deleted
}

#[derive(Default)]
struct Body(Vec<u8>);

impl Body {
    fn push(&mut self, chunk: &[u8]) -> Result<()> {
        if chunk.len() > CHUNK || chunk.len() > MAX_SELF_AVATAR_ENCODED.saturating_sub(self.0.len())
        {
            return Err(Error::Invalid("the Telegram profile photo is too large"));
        }
        self.0
            .try_reserve_exact(chunk.len())
            .map_err(|_| Error::Invalid("could not reserve profile photo memory"))?;
        self.0.extend_from_slice(chunk);
        Ok(())
    }

    /// This is called only on SDK EOF. A partial file is not a photo.
    fn finish(self, owner_id: i64, photo_id: i64) -> Result<SelfAvatarBytes> {
        if owner_id <= 0 || photo_id == 0 || self.0.is_empty() {
            return Err(Error::Invalid("missing Telegram profile photo"));
        }
        Ok(SelfAvatarBytes {
            owner_id,
            photo_id,
            encoded: self.0,
        })
    }
}

impl Telegram {
    /// Fetch the small current *self* picture for a UI which has already
    /// verified this session's account. The argument is an equality check
    /// only; it is never used to address another Telegram user. The caller
    /// must also drop results from a revoked/replaced local account generation.
    pub async fn read_self_avatar(&self, expected_uid: i64) -> Result<Option<SelfAvatarBytes>> {
        if expected_uid <= 0 {
            return Err(Error::Invalid("a verified Telegram account is required"));
        }

        let query = async {
            // Use the existing no-flood-sleep SDK client from the same pool.
            let client = &self.download_client;
            let reply = client
                .invoke(&tl::functions::users::GetUsers {
                    id: vec![tl::enums::InputUser::UserSelf],
                })
                .await?;
            let [raw_user]: [tl::enums::User; 1] = reply
                .try_into()
                .map_err(|_| Error::Invalid("missing Telegram self identity"))?;
            let tl::enums::User::User(raw) = &raw_user else {
                return Err(Error::Invalid("missing Telegram self identity"));
            };
            if !own_human(expected_uid, raw.id, raw.is_self, raw.bot, raw.deleted) {
                return Err(Error::Invalid("the Telegram account changed"));
            }

            // Compare against the just-verified object's photo id. The location
            // is derived by the stock SDK; there is no caller-supplied photo id.
            let user = User::from_raw(raw_user);
            let Some(photo_id) = user.photo().map(|p| p.photo_id).filter(|id| *id != 0) else {
                return Ok(None);
            };
            let Some(photo) = Peer::User(user).photo(false) else {
                return Ok(None);
            };

            let mut chunks = client.iter_download(&photo).chunk_size(CHUNK as i32);
            let mut body = Body::default();
            for _ in 0..MAX_CHUNKS {
                match chunks.next().await? {
                    Some(chunk) => body.push(&chunk)?,
                    None => return body.finish(expected_uid, photo_id).map(Some),
                }
            }
            Err(Error::Invalid("the Telegram profile photo is too large"))
        };

        tokio::time::timeout(DEADLINE, query)
            .await
            .map_err(|_| Error::Invalid("the Telegram profile photo timed out"))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_positive_human_self_is_eligible() {
        assert!(own_human(42, 42, true, false, false));
        for candidate in [
            (42, 43, true, false, false),
            (42, 42, false, false, false),
            (42, 42, true, true, false),
            (42, 42, true, false, true),
            (0, 0, true, false, false),
            (-1, -1, true, false, false),
        ] {
            assert!(!own_human(
                candidate.0,
                candidate.1,
                candidate.2,
                candidate.3,
                candidate.4
            ));
        }
    }

    #[test]
    fn transport_body_counters_are_strictly_bounded() {
        let segment = vec![42; CHUNK];
        let mut body = Body::default();
        assert!(body.push(&vec![0; CHUNK + 1]).is_err());
        assert!(body.0.is_empty());
        for _ in 0..MAX_SELF_AVATAR_ENCODED / CHUNK {
            body.push(&segment).unwrap();
        }
        body.push(&[]).unwrap(); // permitted terminal SDK response at exact limit
        assert!(body.push(&[1]).is_err());
        // The intentionally opaque synthetic payload is accepted here only as
        // the capped transport body; the application still has to decode it.
        let complete = body.finish(42, -99).unwrap();
        assert_eq!(complete.encoded().len(), MAX_SELF_AVATAR_ENCODED);
        assert_eq!(complete.owner_id(), 42);
        assert_eq!(complete.photo_id(), -99);
        assert!(Body::default().finish(42, 3).is_err());
    }
}
