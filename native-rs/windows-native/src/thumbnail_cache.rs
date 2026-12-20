//! Small in-memory UI cache. Visible candidates replace the work list when the
//! viewport moves, and a foreground action always outranks the next decode.
use re_teledrive::native_session::Thumbnail;
use std::{
    collections::{BTreeMap, VecDeque},
    fmt,
    sync::Arc,
};

const REQUEST_CAP: usize = 12;
const CACHE_CAP: usize = 32;
const ATTEMPT_CAP: usize = 64;

#[derive(Clone, Default)]
pub(crate) struct ThumbnailCatalog(Arc<BTreeMap<String, Arc<Thumbnail>>>);
impl fmt::Debug for ThumbnailCatalog {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ThumbnailCatalog")
            .field("cached_images", &self.0.len())
            .finish()
    }
}
impl ThumbnailCatalog {
    pub fn get(&self, id: &str) -> Option<&Thumbnail> {
        self.0.get(id).map(Arc::as_ref)
    }
    pub fn retained(&self, id: &str) -> Option<Arc<Thumbnail>> {
        self.0.get(id).cloned()
    }
}

#[derive(Default)]
pub(crate) struct ThumbnailQueue {
    pending: VecDeque<String>,
    entries: BTreeMap<String, Arc<Thumbnail>>,
    order: VecDeque<String>,
    attempts: VecDeque<String>,
}
impl ThumbnailQueue {
    pub fn visible(&mut self, ids: Vec<String>) {
        self.pending.clear();
        for id in ids.into_iter().take(REQUEST_CAP) {
            if !id.is_empty()
                && id.len() <= 4096
                && !self.entries.contains_key(&id)
                && !self.attempts.contains(&id)
                && !self.pending.contains(&id)
            {
                self.pending.push_back(id);
            }
        }
    }
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }
    pub fn next(&mut self) -> Option<String> {
        self.pending.pop_front()
    }
    pub fn insert(&mut self, id: String, value: Option<Thumbnail>) -> Option<ThumbnailCatalog> {
        if self.attempts.len() >= ATTEMPT_CAP {
            self.attempts.pop_front();
        }
        self.attempts.push_back(id.clone());
        let thumb = value?;
        let valid = (1..=128).contains(&thumb.width)
            && (1..=128).contains(&thumb.height)
            && (thumb.width as usize) * (thumb.height as usize) * 4 == thumb.bgra.len();
        if !valid {
            return None;
        }
        if self.order.len() >= CACHE_CAP
            && let Some(evict) = self.order.pop_front()
        {
            self.entries.remove(&evict);
        }
        self.order.push_back(id.clone());
        self.entries.insert(id, Arc::new(thumb));
        Some(ThumbnailCatalog(Arc::new(self.entries.clone())))
    }
}
