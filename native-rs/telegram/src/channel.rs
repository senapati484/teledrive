use crate::{AccountIdentity, Error, RemoteFile, Result, Telegram};
use grammers_client::{
    PeerMap, grammers_tl_types as tl,
    types::{Message, Peer},
};
use grammers_session::defs::{PeerId, PeerRef};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

const DRIVE_TITLE: &str = "TeleDrive Storage";
const DRIVE_DESCRIPTION: &str =
    "Private storage channel managed by TeleDrive. Do not delete or modify pinned messages.";
const CREATION_TTL: Duration = Duration::from_secs(120);

/// Read-only confirmation material, scoped to this live session, single-use and expiring.
/// Do not serialize it to a UI. Store it server-side until the human clicks Confirm.
pub struct DriveCreation {
    account: AccountIdentity,
    existing: Option<StorageChannel>,
    scope: Arc<()>,
    issued: Instant,
}
impl DriveCreation {
    pub fn account(&self) -> &AccountIdentity {
        &self.account
    }
    pub fn channel_title(&self) -> &'static str {
        DRIVE_TITLE
    }
    pub fn existing(&self) -> Option<&StorageChannel> {
        self.existing.as_ref()
    }
    pub fn expires_in(&self) -> Duration {
        self.expires_in_at(Instant::now())
    }
    fn expires_in_at(&self, now: Instant) -> Duration {
        CREATION_TTL.saturating_sub(now.saturating_duration_since(self.issued))
    }
    fn validate(&self, scope: &Arc<()>) -> Result<()> {
        self.validate_at(scope, Instant::now())
    }
    fn validate_at(&self, scope: &Arc<()>, now: Instant) -> Result<()> {
        if !Arc::ptr_eq(&self.scope, scope) {
            return Err(Error::Invalid("Telegram sign-in changed; preview again"));
        }
        if self.expires_in_at(now).is_zero() {
            return Err(Error::Invalid(
                "channel creation confirmation expired; preview again",
            ));
        }
        Ok(())
    }
}
pub enum DriveCreateOutcome {
    Created(StorageChannel),
    /// Never automatically bind or write to this existing channel. The user can
    /// explicitly select it after seeing its title, audience and ID.
    AlreadyExists(StorageChannel),
}
#[derive(Clone)]
pub struct StorageChannel {
    pub id: i64,
    pub title: String,
    pub(crate) peer: PeerRef,
    creator: bool,
    is_public: bool,
    is_group: bool,
}
impl StorageChannel {
    pub fn is_creator(&self) -> bool {
        self.creator
    }
    pub fn is_public(&self) -> bool {
        self.is_public
    }
    pub fn is_group(&self) -> bool {
        self.is_group
    }
    pub fn is_private_broadcast(&self) -> bool {
        !self.is_public && !self.is_group
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageMessage {
    pub id: i32,
    pub date_unix: i64,
    pub text: String,
    pub file: Option<RemoteFile>,
}
impl StorageMessage {
    fn wrap(msg: Message) -> Self {
        Self {
            id: msg.id(),
            date_unix: msg.date().timestamp(),
            text: msg.text().to_owned(),
            file: RemoteFile::from_message(&msg),
        }
    }
}
pub fn matches_storage_title(title: &str) -> bool {
    matches!(
        title.trim().to_ascii_lowercase().as_str(),
        "teledrive" | "teledrive storage" | "teledrive-storage" | "teledrive_storage"
    )
}

/// A text target is resolved only by an explicit custom-channel selection; ordinary
/// automatic discovery must never infer that a public or unrelated chat is private storage.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChannelTarget {
    Id(i64),
    Username(String),
}
pub fn parse_channel_target(s: &str) -> Result<ChannelTarget> {
    let s = s.trim();
    let s = s
        .strip_prefix("https://t.me/")
        .or_else(|| s.strip_prefix("http://t.me/"))
        .or_else(|| s.strip_prefix("t.me/"))
        .unwrap_or(s);
    if let Some(raw) = s.strip_prefix("c/") {
        let id = raw.split('/').next().unwrap_or_default();
        let id = id
            .parse::<i64>()
            .ok()
            .filter(|v| *v > 0 && *v < 1_000_000_000_000)
            .ok_or(Error::Invalid("invalid private channel link"))?;
        return Ok(ChannelTarget::Id(-1_000_000_000_000 - i64::from(id)));
    }
    if let Ok(v) = s.parse::<i64>() {
        if v == 0 || v == i64::MIN {
            return Err(Error::Invalid("invalid channel id"));
        }
        return Ok(ChannelTarget::Id(if v > 0 {
            (-1_000_000_000_000i64)
                .checked_sub(v)
                .ok_or(Error::Invalid("invalid channel id"))?
        } else {
            v
        }));
    }
    let name = s.strip_prefix('@').unwrap_or(s).trim_end_matches('/');
    if !(1..=32).contains(&name.len())
        || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return Err(Error::Invalid("invalid channel username"));
    }
    Ok(ChannelTarget::Username(name.to_owned()))
}
fn barred(rights: Option<&tl::enums::ChatBannedRights>) -> bool {
    rights.is_some_and(|r| match r {
        tl::enums::ChatBannedRights::Rights(v) => {
            v.view_messages || v.send_messages || v.send_docs || v.send_plain || v.send_media
        }
    })
}
fn candidate(peer: &Peer, known: Option<i64>, custom: bool) -> Option<StorageChannel> {
    let (title, creator, permitted, is_public, is_group) = match peer {
        Peer::Channel(c) if !c.raw.left => (
            c.title(),
            c.raw.creator,
            c.raw.creator || c.admin_rights().is_some_and(|r| r.post_messages),
            c.username().is_some() || !c.usernames().is_empty(),
            false,
        ),
        Peer::Group(g) => {
            let (owner, can) = match &g.raw {
                tl::enums::Chat::Channel(c) if !c.left => (
                    c.creator,
                    c.creator
                        || c.admin_rights.is_some()
                        || (!barred(c.banned_rights.as_ref())
                            && !barred(c.default_banned_rights.as_ref())),
                ),
                tl::enums::Chat::Chat(c)
                    if !c.left && !c.deactivated && c.migrated_to.is_none() =>
                {
                    (
                        c.creator,
                        c.creator
                            || c.admin_rights.is_some()
                            || !barred(c.default_banned_rights.as_ref()),
                    )
                }
                _ => return None,
            };
            (
                g.title()?,
                owner,
                can,
                g.username().is_some() || !g.usernames().is_empty(),
                true,
            )
        }
        _ => return None,
    };
    let id = peer.id().bot_api_dialog_id();
    if !permitted
        || (!custom
            && (is_public
                || (is_group && !creator)
                || !(matches_storage_title(title) || known == Some(id))))
    {
        return None;
    }
    Some(StorageChannel {
        id,
        title: title.to_owned(),
        peer: peer.into(),
        creator,
        is_public,
        is_group,
    })
}
fn message_cursor(m: &tl::enums::Message) -> Option<(PeerId, i32, i32)> {
    match m {
        tl::enums::Message::Message(v) => Some((v.peer_id.clone().into(), v.id, v.date)),
        tl::enums::Message::Service(v) => Some((v.peer_id.clone().into(), v.id, v.date)),
        _ => None,
    }
}
fn private_drive_request() -> tl::functions::channels::CreateChannel {
    tl::functions::channels::CreateChannel {
        broadcast: true,
        megagroup: false,
        for_import: false,
        forum: false,
        title: DRIVE_TITLE.into(),
        about: DRIVE_DESCRIPTION.into(),
        geo_point: None,
        address: None,
        ttl_period: None,
    }
}
fn definitely_rejected(err: &grammers_client::InvocationError) -> bool {
    matches!(err,grammers_client::InvocationError::Rpc(e) if matches!(e.code,400|401|403|420))
}

impl Telegram {
    async fn scan_channels(&self, known: Option<i64>, custom: bool) -> Result<Vec<StorageChannel>> {
        let mut found = HashMap::new();
        for folder_id in [0, 1] {
            let mut request = tl::functions::messages::GetDialogs {
                exclude_pinned: false,
                folder_id: Some(folder_id),
                offset_date: 0,
                offset_id: 0,
                offset_peer: tl::enums::InputPeer::Empty,
                limit: 100,
                hash: 0,
            };
            let mut cursors = HashSet::new();
            loop {
                let (complete, dialogs, messages, peers) =
                    match self.client.invoke(&request).await? {
                        tl::enums::messages::Dialogs::Dialogs(v) => {
                            (true, v.dialogs, v.messages, PeerMap::new(v.users, v.chats))
                        }
                        tl::enums::messages::Dialogs::Slice(v) => (
                            v.dialogs.is_empty(),
                            v.dialogs,
                            v.messages,
                            PeerMap::new(v.users, v.chats),
                        ),
                        _ => return Err(Error::Invalid("incomplete dialog scan")),
                    };
                let mut last = None;
                for dialog in &dialogs {
                    let tl::enums::Dialog::Dialog(d) = dialog else {
                        continue;
                    };
                    let id = PeerId::from(d.peer.clone());
                    let peer = peers
                        .get(id)
                        .ok_or(Error::Invalid("missing dialog identity"))?;
                    if let Some(channel) = candidate(peer, known, custom) {
                        found.insert(channel.id, channel);
                    }
                    if !d.pinned {
                        if let Some((_, mid, date)) = messages
                            .iter()
                            .filter_map(message_cursor)
                            .find(|(p, m, _)| *p == id && *m == d.top_message)
                        {
                            last = Some((PeerRef::from(peer), mid, date));
                        }
                    }
                }
                if complete {
                    break;
                }
                if last.is_none() && !request.exclude_pinned {
                    request.exclude_pinned = true;
                    continue;
                }
                let (p, mid, date) =
                    last.ok_or(Error::Invalid("cannot safely continue dialog scan"))?;
                if !cursors.insert((p.id.bot_api_dialog_id(), mid, date)) {
                    return Err(Error::Invalid("dialog scan made no progress"));
                }
                request.exclude_pinned = true;
                request.offset_peer = p.into();
                request.offset_id = mid;
                request.offset_date = date;
            }
        }
        let mut channels: Vec<_> = found.into_values().collect();
        channels.sort_by_key(|c| c.id);
        Ok(channels)
    }
    pub async fn channels(&self) -> Result<Vec<StorageChannel>> {
        self.scan_channels(None, false).await
    }
    /// Explicit picker only. Show the chosen chat's title and audience before binding it.
    pub async fn eligible_channels(&self) -> Result<Vec<StorageChannel>> {
        self.scan_channels(None, true).await
    }
    /// Resolve an explicitly selected existing channel. This never joins, creates or posts.
    pub async fn select_channel(&self, input: &str) -> Result<StorageChannel> {
        match parse_channel_target(input)? {
            ChannelTarget::Id(id) => self
                .eligible_channels()
                .await?
                .into_iter()
                .find(|c| c.id == id)
                .ok_or(Error::Invalid("no writable joined channel with this id")),
            ChannelTarget::Username(name) => {
                let peer = self
                    .client
                    .resolve_username(&name)
                    .await?
                    .ok_or(Error::Invalid("channel username not found"))?;
                candidate(&peer, None, true).ok_or(Error::Invalid("not a writable joined channel"))
            }
        }
    }
    pub async fn find_storage(&self, known: Option<i64>) -> Result<Option<StorageChannel>> {
        let mut all = self.scan_channels(known, false).await?;
        if let Some(i) = all.iter().position(|c| Some(c.id) == known) {
            return Ok(Some(all.remove(i)));
        }
        if all.len() < 2 {
            return Ok(all.pop());
        }
        let mut best = None;
        for channel in all {
            let mut rank = if channel.creator { 1 } else { 0 };
            let recent = self.history(&channel, None, 20).await?;
            if !recent.is_empty() {
                rank += 5
            }
            let mut index = false;
            for m in recent {
                if m.text.contains("teledrive_index") {
                    index = true;
                    break;
                }
                if m.text.starts_with("teledrive_file:") {
                    rank += 20;
                }
            }
            if !index {
                let mut search = self
                    .client
                    .search_messages(channel.peer)
                    .query("teledrive_index")
                    .limit(5);
                while let Some(msg) = search.next().await? {
                    if msg.text().contains("teledrive_index") {
                        index = true;
                        break;
                    }
                }
            }
            if !index {
                let mut pins = self
                    .client
                    .search_messages(channel.peer)
                    .filter(tl::enums::MessagesFilter::InputMessagesFilterPinned)
                    .limit(10);
                while let Some(msg) = pins.next().await? {
                    if msg.text().contains("teledrive_index") {
                        index = true;
                        break;
                    }
                }
            }
            if index {
                rank += 100
            }
            if best.as_ref().is_none_or(|(r, _)| rank > *r) {
                best = Some((rank, channel))
            }
        }
        Ok(best.map(|(_, c)| c))
    }
    async fn existing_owned_drive(&self) -> Result<Option<StorageChannel>> {
        Ok(self
            .channels()
            .await?
            .into_iter()
            .filter(|c| c.is_creator() && c.is_private_broadcast())
            .min_by_key(|c| (c.title != DRIVE_TITLE, c.id)))
    }

    /// Read-only preview. Inspect this result and show the account and title with
    /// an explicit, separate confirmation. Does not create, pin, invite or upload.
    pub async fn prepare_private_drive(&self) -> Result<DriveCreation> {
        let gate = self.create_guard.lock().await;
        let account = self.account_identity().await?;
        let existing = self.existing_owned_drive().await?;
        if existing.is_none() && gate.attempted.contains(&account.id) {
            return Err(Error::Invalid(
                "previous channel creation is not visible; check Telegram before restarting and retrying",
            ));
        }
        Ok(DriveCreation {
            account,
            existing,
            scope: Arc::clone(&gate.scope),
            issued: Instant::now(),
        })
    }

    /// Create only after explicit user confirmation of this exact preview.
    /// A complete, fresh scan and a matching account are required; no automatic
    /// retry after a lost/ambiguous result. This does not send any messages.
    pub async fn create_private_drive(&self, plan: DriveCreation) -> Result<DriveCreateOutcome> {
        let mut gate = self.create_guard.lock().await;
        plan.validate(&gate.scope)?;
        if self.account_identity().await?.id != plan.account.id {
            return Err(Error::Invalid("Telegram account changed; preview again"));
        }
        if let Some(seen) = self.existing_owned_drive().await? {
            return Ok(DriveCreateOutcome::AlreadyExists(seen));
        }
        if plan.existing.is_some() {
            return Err(Error::Invalid(
                "existing channel is no longer visible; preview again",
            ));
        }
        // Re-check expiration after the network scan. Persist the in-process
        // guard BEFORE await, including cancellations and timeout ambiguity.
        plan.validate(&gate.scope)?;
        self.start_transfer()?;
        if !gate.attempted.insert(plan.account.id) {
            return Err(Error::Invalid(
                "previous channel creation is not visible; check Telegram before restarting and retrying",
            ));
        }
        // Standard Telegram SDK handle with automatic flood retries disabled.
        // CreateChannel has no username, invite, location, or message action.
        let request = private_drive_request();
        let res = match self.download_client.invoke(&request).await {
            Ok(res) => res,
            Err(err) => {
                self.record_wait(&err);
                if definitely_rejected(&err) {
                    gate.attempted.remove(&plan.account.id);
                }
                return Err(err.into());
            }
        };
        let peers = match res {
            tl::enums::Updates::Updates(v) => PeerMap::new(v.users, v.chats),
            tl::enums::Updates::Combined(v) => PeerMap::new(v.users, v.chats),
            _ => {
                return Err(Error::Invalid(
                    "creation result needs checking in Telegram; do not retry",
                ));
            }
        };
        let mut matches = peers
            .iter_peers()
            .filter_map(|p| candidate(p, None, false))
            .filter(|c| c.title == DRIVE_TITLE && c.is_creator() && c.is_private_broadcast());
        let new = matches
            .next()
            .filter(|_| matches.next().is_none())
            .ok_or(Error::Invalid(
                "creation result needs checking in Telegram; do not retry",
            ))?;
        Ok(DriveCreateOutcome::Created(new))
    }
    pub async fn publish_text(&self, c: &StorageChannel, text: &str) -> Result<i32> {
        Ok(self.client.send_message(c.peer, text).await?.id())
    }
    pub async fn edit_text(&self, c: &StorageChannel, id: i32, text: &str) -> Result<()> {
        Ok(self.client.edit_message(c.peer, id, text).await?)
    }
    pub async fn pin(&self, c: &StorageChannel, id: i32) -> Result<()> {
        Ok(self.client.pin_message(c.peer, id).await?)
    }
    pub async fn pinned(&self, c: &StorageChannel) -> Result<Option<StorageMessage>> {
        Ok(self
            .client
            .get_pinned_message(c.peer)
            .await?
            .map(StorageMessage::wrap))
    }
    pub async fn pins(&self, c: &StorageChannel, limit: usize) -> Result<Vec<StorageMessage>> {
        let mut it = self
            .client
            .search_messages(c.peer)
            .filter(tl::enums::MessagesFilter::InputMessagesFilterPinned)
            .limit(limit.min(100));
        let mut out = Vec::new();
        while let Some(m) = it.next().await? {
            out.push(StorageMessage::wrap(m))
        }
        Ok(out)
    }
    pub async fn delete_messages(&self, c: &StorageChannel, ids: &[i32]) -> Result<usize> {
        if ids.iter().any(|&id| id <= 0) {
            return Err(Error::Invalid("invalid message id"));
        }
        let mut count = 0;
        for part in ids.chunks(100) {
            count += self.client.delete_messages(c.peer, part).await?;
        }
        Ok(count)
    }
    pub async fn history(
        &self,
        c: &StorageChannel,
        before: Option<i32>,
        limit: usize,
    ) -> Result<Vec<StorageMessage>> {
        if limit > 100 {
            return Err(Error::Invalid("history pages have at most 100 entries"));
        }
        let mut it = self
            .client
            .iter_messages(c.peer)
            .offset_id(before.unwrap_or_default())
            .limit(limit);
        let mut out = Vec::new();
        while let Some(m) = it.next().await? {
            out.push(StorageMessage::wrap(m))
        }
        Ok(out)
    }
    pub async fn message(&self, c: &StorageChannel, id: i32) -> Result<Option<StorageMessage>> {
        Ok(self
            .client
            .get_messages_by_id(c.peer, &[id])
            .await?
            .into_iter()
            .flatten()
            .next()
            .map(StorageMessage::wrap))
    }
}

#[cfg(test)]
mod creation_tests {
    use super::*;
    fn draft(scope: &Arc<()>, issued: Instant) -> DriveCreation {
        DriveCreation {
            account: AccountIdentity {
                id: 42,
                display_name: "Synthetic".into(),
                username: None,
            },
            existing: None,
            scope: Arc::clone(scope),
            issued,
        }
    }
    #[test]
    fn confirmation_is_bound_to_session_and_expires() {
        let a = Arc::new(());
        let b = Arc::new(());
        let now = Instant::now();
        let c = draft(&a, now);
        assert_eq!(c.account().id, 42);
        assert_eq!(c.channel_title(), "TeleDrive Storage");
        assert!(c.existing().is_none());
        assert!(c.validate(&a).is_ok());
        assert!(c.validate(&b).is_err());
        assert!(c.expires_in_at(now + CREATION_TTL).is_zero());
        assert!(c.validate_at(&a, now + CREATION_TTL).is_err());
    }
    #[test]
    fn creation_only_requests_one_private_broadcast() {
        let q = private_drive_request();
        assert_eq!(q.title, DRIVE_TITLE);
        assert!(q.broadcast);
        assert!(!q.megagroup && !q.for_import && !q.forum);
        assert!(q.address.is_none() && q.geo_point.is_none() && q.ttl_period.is_none());
    }
    #[test]
    fn only_definitive_telegram_rejections_permit_another_confirmation() {
        use grammers_client::InvocationError as E;
        let rpc = |code, name: &str| {
            E::Rpc(grammers_mtsender::RpcError {
                code,
                name: name.into(),
                value: None,
                caused_by: None,
            })
        };
        assert!(definitely_rejected(&rpc(400, "CHANNELS_TOO_MUCH")));
        assert!(definitely_rejected(&rpc(420, "FLOOD_WAIT")));
        assert!(!definitely_rejected(&rpc(500, "INTERNAL")));
        assert!(!definitely_rejected(&E::Io(
            std::io::ErrorKind::TimedOut.into()
        )));
    }
}
