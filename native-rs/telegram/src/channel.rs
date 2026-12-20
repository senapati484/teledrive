use crate::{Error, RemoteFile, Result, Telegram};
use grammers_client::{
    PeerMap, grammers_tl_types as tl,
    types::{Message, Peer},
};
use grammers_session::defs::{PeerId, PeerRef};
use std::collections::{HashMap, HashSet};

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
    /// Explicit user-authorized ensure/create: never creates following an incomplete scan.
    pub async fn create_storage(&self) -> Result<StorageChannel> {
        let _lock = self.create_guard.lock().await;
        if let Some(channel) = self.find_storage(None).await? {
            return Ok(channel);
        }
        let res=self.client.invoke(&tl::functions::channels::CreateChannel{
            broadcast:true,megagroup:false,for_import:false,forum:false,title:"TeleDrive Storage".into(),
            about:"Private storage channel managed by TeleDrive. Do not delete or modify pinned messages.".into(),
            geo_point:None,address:None,ttl_period:None,
        }).await?;
        let peers = match res {
            tl::enums::Updates::Updates(v) => PeerMap::new(v.users, v.chats),
            tl::enums::Updates::Combined(v) => PeerMap::new(v.users, v.chats),
            _ => {
                return Err(Error::Invalid(
                    "creation returned no channel; rediscover it before retrying",
                ));
            }
        };
        peers
            .iter_peers()
            .find_map(|p| candidate(p, None, false))
            .ok_or(Error::Invalid("created channel not found in response"))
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
