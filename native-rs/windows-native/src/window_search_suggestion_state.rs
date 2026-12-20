// SPDX-License-Identifier: GPL-3.0-only
//! UI-thread reducer for quick search. No HWNDs, catalog traversal, tasks or I/O.
use crate::state::Row;
use std::time::{Duration, Instant};

pub(crate) const SEARCH_QUERY_LIMIT: usize = 256; // Native EDIT UTF-16 units.
const RESULTS_LIMIT: usize = 5;
const DEBOUNCE: Duration = Duration::from_millis(85);
const BLUR_GRACE: Duration = Duration::from_millis(200);
const RETRY_DELAY: Duration = Duration::from_millis(35);
const RETRY_LIMIT: u8 = 4;

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct SuggestionRequest {
    pub serial: u64,
    pub query: Option<String>,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct SuggestionPick {
    pub serial: u64,
    pub id: String,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct SuggestionView<'a> {
    /// The live input generation; stale rows may belong to an older one.
    pub serial: u64,
    pub rows: &'a [Row],
    pub stale: bool,
    /// Genuine current results are hit-testable only while the edit has focus.
    pub interactive: bool,
    /// Starts exactly once when the visible suggestion surface appears.
    pub since: Instant,
}

struct Published {
    serial: u64,
    rows: Vec<Row>,
}

struct Arm {
    serial: u64,
    index: usize,
    id: String,
}

#[derive(Default)]
pub(crate) struct SuggestionState {
    serial: u64,
    query: Option<String>,
    focused: bool,
    suppressed: bool,
    blur_until: Option<Instant>,
    since: Option<Instant>,
    pending: Option<(Instant, SuggestionRequest)>,
    in_flight: Option<u64>,
    failures: u8,
    published: Option<Published>,
    armed: Option<Arm>,
}

fn bounded_query(input: &str) -> Option<String> {
    // A BMP scalar needs at most 3 UTF-8 bytes per UTF-16 unit. Reject an
    // oversized value instead of silently requesting a different substring.
    if input.len() > SEARCH_QUERY_LIMIT * 3 || input.encode_utf16().count() > SEARCH_QUERY_LIMIT {
        return None;
    }
    let trimmed = input.trim();
    (!trimmed.is_empty() && !trimmed.chars().any(char::is_control)).then(|| trimmed.to_owned())
}

impl SuggestionState {
    fn queue(&mut self, now: Instant, query: Option<String>) {
        self.in_flight = None;
        self.armed = None;
        self.failures = 0;
        let Some(serial) = self.serial.checked_add(1) else {
            // Exhausted generations cannot safely identify an asynchronous row.
            self.pending = None;
            self.published = None;
            self.since = None;
            self.suppressed = true;
            return;
        };
        self.serial = serial;
        let due = if query.is_some() { now + DEBOUNCE } else { now };
        self.pending = Some((due, SuggestionRequest { serial, query }));
    }

    fn show(&mut self, now: Instant) {
        if let Some(query) = self.query.clone() {
            self.since.get_or_insert(now);
            self.queue(now, Some(query));
        }
    }

    fn hide(&mut self, now: Instant) -> bool {
        let changed = self.since.take().is_some();
        let had_search = changed
            || self.published.is_some()
            || self.in_flight.is_some()
            || self
                .pending
                .as_ref()
                .is_some_and(|(_, p)| p.query.is_some());
        self.blur_until = None;
        self.published = None;
        self.armed = None;
        if had_search {
            self.queue(now, None);
        }
        changed
    }

    pub(crate) fn edit(&mut self, text: &str, now: Instant) -> bool {
        let expired = self.tick(now);
        let query = bounded_query(text);
        if self.query == query {
            return expired;
        }
        self.query = query;
        if self.query.is_none() || !self.focused {
            return self.hide(now) || expired;
        }
        self.suppressed = false;
        self.show(now);
        true
    }

    pub(crate) fn focus(&mut self, focused: bool, now: Instant) -> bool {
        let expired = self.tick(now);
        if self.focused == focused {
            return expired;
        }
        self.focused = focused;
        if focused {
            self.blur_until = None;
            self.suppressed = false;
            if self.since.is_none() && self.query.is_some() {
                self.show(now);
            }
        } else {
            // The real click path preserves EDIT focus. If focus actually
            // leaves, a previously held pointer is not allowed to commit.
            self.armed = None;
            self.blur_until = self.since.map(|_| now + BLUR_GRACE);
        }
        self.since.is_some() || expired
    }

    /// Enter, Escape, menu/navigation or a committed suggestion closes
    /// immediately, even if the native edit does not lose focus until later.
    pub(crate) fn dismiss(&mut self, now: Instant) -> bool {
        self.suppressed = true;
        self.hide(now)
    }

    pub(crate) fn tick(&mut self, now: Instant) -> bool {
        if self.blur_until.is_some_and(|deadline| now >= deadline) {
            return self.hide(now);
        }
        false
    }

    pub(crate) fn next_deadline(&self) -> Option<Instant> {
        self.pending
            .as_ref()
            .map(|(due, _)| *due)
            .into_iter()
            .chain(self.blur_until)
            .min()
    }

    pub(crate) fn take_due(&mut self, now: Instant) -> Option<SuggestionRequest> {
        self.tick(now);
        if self.pending.as_ref().is_some_and(|(due, _)| now < *due) {
            return None;
        }
        let (_, request) = self.pending.take()?;
        self.in_flight = request.query.as_ref().map(|_| request.serial);
        Some(request)
    }

    /// A bounded fallback for a busy controller mailbox, never an endless
    /// polling task. A newer edit/dismissal cannot have its request replaced.
    pub(crate) fn retry(&mut self, request: SuggestionRequest, now: Instant) {
        self.tick(now);
        if request.serial != self.serial || self.pending.is_some() {
            return;
        }
        self.in_flight = None;
        if self.failures < RETRY_LIMIT {
            self.failures += 1;
            self.pending = Some((now + RETRY_DELAY, request));
        }
    }

    pub(crate) fn accept(&mut self, serial: u64, mut rows: Vec<Row>, now: Instant) -> bool {
        let expired = self.tick(now);
        if self.serial != serial || self.in_flight != Some(serial) || self.view(now).is_none() {
            return expired;
        }
        self.in_flight = None;
        rows.truncate(RESULTS_LIMIT);
        self.published = Some(Published { serial, rows });
        self.armed = None;
        true
    }

    pub(crate) fn view(&self, now: Instant) -> Option<SuggestionView<'_>> {
        let since = self.since?;
        if self.suppressed
            || self.query.is_none()
            || (!self.focused && !self.blur_until.is_some_and(|deadline| now < deadline))
        {
            return None;
        }
        let stale = self
            .published
            .as_ref()
            .is_none_or(|p| p.serial != self.serial);
        let rows = self
            .published
            .as_ref()
            .map_or(&[][..], |p| p.rows.as_slice());
        Some(SuggestionView {
            serial: self.serial,
            rows,
            stale,
            interactive: self.focused && !stale,
            since,
        })
    }

    pub(crate) fn press(&mut self, index: usize, now: Instant) -> bool {
        if self.armed.is_some() {
            return false;
        }
        self.armed = self
            .view(now)
            .filter(|view| view.interactive)
            .and_then(|view| {
                let id = &view.rows.get(index)?.id;
                (!id.is_empty() && id.len() <= 4096).then(|| Arm {
                    serial: view.serial,
                    index,
                    id: id.clone(),
                })
            });
        self.armed.is_some()
    }

    /// Require a fresh matching down/up pair. The caller dispatches this
    /// generation to the controller before clearing the EDIT/dismissing.
    pub(crate) fn release(&mut self, index: Option<usize>, now: Instant) -> Option<SuggestionPick> {
        let arm = self.armed.take()?;
        let view = self.view(now).filter(|view| view.interactive)?;
        if Some(arm.index) != index
            || arm.serial != view.serial
            || view.rows.get(arm.index)?.id != arm.id
        {
            return None;
        }
        Some(SuggestionPick {
            serial: arm.serial,
            id: arm.id,
        })
    }

    pub(crate) fn cancel_press(&mut self) {
        self.armed = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(id: &str) -> Row {
        Row {
            id: id.into(),
            name: id.into(),
            path: "/".into(),
            is_dir: false,
            size: 2,
            modified: 0,
            mime: "text/plain".into(),
            starred: false,
            archived: false,
            trashed: false,
        }
    }

    #[test]
    fn rapid_typed_queries_debounce_and_old_completion_is_inert() {
        let mut s = SuggestionState::default();
        let t = Instant::now();
        assert!(!s.focus(true, t));
        assert!(s.edit("a", t));
        assert_eq!(s.view(t).unwrap().since, t);
        assert!(s.edit("abc", t + Duration::from_millis(20)));
        assert!(s.take_due(t + Duration::from_millis(104)).is_none());
        let sent = t + Duration::from_millis(105);
        let a = s.take_due(sent).unwrap();
        assert_eq!(a.query.as_deref(), Some("abc"));
        assert!(!s.accept(a.serial - 1, vec![row("old")], sent));
        assert!(s.accept(a.serial, vec![row("old-a")], sent));
        assert!(s.press(0, sent));
        assert!(s.edit("abcd", sent));
        let stale = s.view(sent).unwrap();
        assert_eq!(stale.since, t);
        assert_eq!(stale.rows[0].id, "old-a");
        assert!(stale.stale && !stale.interactive);
        assert!(s.release(Some(0), sent).is_none());
        assert!(!s.press(0, sent));
        let b = s.take_due(sent + DEBOUNCE).unwrap();
        assert!(b.serial > a.serial);
        assert!(!s.accept(a.serial, vec![row("late")], sent + DEBOUNCE));
        assert!(s.accept(b.serial, vec![row("new-b")], sent + DEBOUNCE));
        assert!(!s.accept(b.serial, vec![row("duplicate")], sent + DEBOUNCE));
        assert_eq!(s.view(sent + DEBOUNCE).unwrap().rows[0].id, "new-b");
    }

    #[test]
    fn genuine_blur_grace_preserves_view_but_refocus_controls_animation_lifetime() {
        let mut s = SuggestionState::default();
        let t = Instant::now();
        assert!(!s.edit("test", t));
        assert!(s.focus(true, t));
        let start = t + DEBOUNCE;
        let a = s.take_due(start).unwrap();
        assert!(s.accept(a.serial, vec![row("one")], start));
        assert!(s.press(0, start));
        assert!(s.focus(false, start));
        assert!(!s.view(start).unwrap().interactive);
        assert!(s.release(Some(0), start).is_none());
        assert!(!s.press(0, start));
        let almost = start + Duration::from_millis(199);
        assert!(s.focus(true, almost));
        assert_eq!(s.view(almost).unwrap().since, t);
        assert!(s.next_deadline().is_none());
        assert!(s.focus(false, almost));
        let goal = almost + BLUR_GRACE;
        assert!(s.view(goal).is_none());
        assert!(s.tick(goal));
        assert_eq!(s.take_due(goal).unwrap().query, None);
        assert!(s.focus(true, goal));
        assert_eq!(s.view(goal).unwrap().since, goal);
    }

    #[test]
    fn press_pair_requires_current_id_and_suppression_cannot_be_revived_by_late_reply() {
        let mut s = SuggestionState::default();
        let t = Instant::now();
        s.focus(true, t);
        s.edit("example", t);
        let ready = t + DEBOUNCE;
        let a = s.take_due(ready).unwrap();
        s.accept(
            a.serial,
            (0..7).map(|i| row(&i.to_string())).collect(),
            ready,
        );
        assert_eq!(s.view(ready).unwrap().rows.len(), 5);
        assert!(s.release(Some(0), ready).is_none());
        assert!(s.press(0, ready));
        assert!(!s.press(1, ready));
        assert!(s.release(Some(1), ready).is_none());
        assert!(s.press(1, ready));
        s.cancel_press();
        assert!(s.release(Some(1), ready).is_none());
        assert!(s.press(1, ready));
        assert_eq!(
            s.release(Some(1), ready),
            Some(SuggestionPick {
                serial: a.serial,
                id: "1".into()
            })
        );
        assert!(s.dismiss(ready));
        assert!(!s.focus(true, ready));
        assert!(!s.edit("example", ready));
        assert!(!s.accept(a.serial, vec![row("wrong")], ready));
        assert!(s.view(ready).is_none());
        assert_eq!(s.take_due(ready).unwrap().query, None);
        assert!(s.edit("other", ready));
        assert_eq!(s.view(ready).unwrap().since, ready);
        assert!(s.edit("    ", ready));
        assert!(s.view(ready).is_none());
        assert_eq!(s.take_due(ready).unwrap().query, None);
    }

    #[test]
    fn expired_blur_and_newer_generations_win_over_unprocessed_worker_replies() {
        let mut s = SuggestionState::default();
        let t = Instant::now();
        s.focus(true, t);
        s.edit("original", t);
        let fired = t + DEBOUNCE;
        let old = s.take_due(fired).unwrap();
        s.focus(false, fired);
        let expired = fired + BLUR_GRACE;
        // Actor arrives at the exact blur deadline before the UI timer has
        // run. Acceptance reports a visual change (hide), not a published row.
        assert!(s.accept(old.serial, vec![row("original")], expired));
        assert!(s.view(expired).is_none());
        assert_eq!(s.take_due(expired).unwrap().query, None);
        s.focus(true, expired);
        s.edit("newer", expired);
        s.retry(old.clone(), expired);
        let sent = s.take_due(expired + DEBOUNCE).unwrap();
        assert_eq!(sent.query.as_deref(), Some("newer"));
        assert!(sent.serial > old.serial);
        assert!(!s.accept(old.serial, vec![row("late")], expired + DEBOUNCE));
        assert!(s.view(expired + DEBOUNCE).unwrap().stale);
    }

    #[test]
    fn fresh_empty_is_distinct_from_pending_and_retry_is_bounded() {
        let mut s = SuggestionState::default();
        let t = Instant::now();
        s.focus(true, t);
        let exact = "😀".repeat(128);
        assert!(s.edit(&exact, t));
        assert!(s.view(t).unwrap().stale);
        assert!(s.edit(&format!("{exact}x"), t));
        assert!(s.view(t).is_none());
        assert!(s.edit("  query  ", t));
        let mut now = t + DEBOUNCE;
        for _ in 0..=RETRY_LIMIT {
            let pending = s.take_due(now).unwrap();
            assert_eq!(pending.query.as_deref(), Some("query"));
            s.retry(pending, now);
            now += RETRY_DELAY;
        }
        assert!(s.take_due(now).is_none());
        assert!(s.view(now).unwrap().stale);
        s.edit("fresh", now);
        now += DEBOUNCE;
        let pending = s.take_due(now).unwrap();
        assert!(s.accept(pending.serial, vec![], now));
        let view = s.view(now).unwrap();
        assert!(!view.stale && view.rows.is_empty());
        assert!(!s.press(0, now));
    }
}
