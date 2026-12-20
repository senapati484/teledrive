//! Floating FileBrowser actions. Geometry is shared by paint, hover and clicks.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bulk {
    Download,
    Move,
    Trash,
    Restore,
    Delete,
    Clear,
}

impl Bulk {
    pub fn enabled(self, s: &Snapshot) -> bool {
        if self == Self::Clear {
            return true;
        }
        if s.busy || !s.ready || !s.catalog_loaded {
            return false;
        }
        match self {
            Self::Download => s.permits("download"),
            Self::Move => s.mode.can_write() && s.permits("move"),
            Self::Trash => s.mode.can_write() && s.permits("trash"),
            Self::Restore => s.mode.can_write() && s.permits("restore"),
            Self::Delete => !s.mode.is_telegram() && s.permits("delete"),
            Self::Clear => true,
        }
    }

    fn icon(self) -> Icon {
        match self {
            Self::Download => Icon::Download,
            Self::Move => Icon::FolderInput,
            Self::Trash | Self::Delete => Icon::Trash2,
            Self::Restore => Icon::RotateCcw,
            Self::Clear => Icon::X,
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Bar {
    pub bounds: Rect,
    badge: Rect,
    divider: Rect,
    actions: &'static [Bulk],
    dpi: u32,
}

impl Bar {
    pub(super) fn new(client: Rect, dpi: u32, s: &Snapshot) -> Option<Self> {
        use Bulk::*;
        if !s.ready || s.selected.is_empty() || s.scope == Scope::Settings {
            return None;
        }
        let actions: &[Bulk] = match s.scope {
            Scope::Trash => &[Restore, Delete, Clear],
            Scope::Archived | Scope::Backups => &[Download, Clear],
            _ => &[Download, Move, Trash, Clear],
        };
        let p = |n| px(dpi, n);
        let badge_width = 27 + 7 * s.selected.len().ilog10() as i32;
        let caption = if client.w >= p(380) { 58 } else { 0 };
        let divider_x = 21 + badge_width + caption + 16;
        let w = p(divider_x + 1 + 16 + actions.len() as i32 * 40 - 6 + 21);
        let h = p(56);
        let x = client.x + (client.w - w) / 2;
        let y = client.bottom() - p(24) - h;
        if w > client.w || y < client.y + p(64) {
            return None;
        }
        Some(Self {
            bounds: Rect::new(x, y, w, h),
            badge: Rect::new(x + p(21), y + p(18), p(badge_width), p(20)),
            divider: Rect::new(x + p(divider_x), y + p(20), p(1), p(16)),
            actions,
            dpi,
        })
    }

    fn buttons(self) -> impl Iterator<Item = (Bulk, Rect)> {
        self.actions
            .iter()
            .copied()
            .enumerate()
            .map(move |(i, action)| {
                let p = |n| px(self.dpi, n);
                let x = self.divider.right() + p(16 + i as i32 * 40);
                (action, Rect::new(x, self.bounds.y + p(11), p(34), p(34)))
            })
    }

    pub(super) fn button(self, action: Bulk) -> Option<Rect> {
        self.buttons().find(|(a, _)| *a == action).map(|(_, r)| r)
    }

    pub(super) fn hit(self, x: i32, y: i32, s: &Snapshot) -> Hit {
        self.buttons()
            .find(|(a, r)| r.contains(x, y) && a.enabled(s))
            .map_or(Hit::SelectionBar, |(a, _)| Hit::Bulk(a))
    }

    /// # Safety
    /// The caller supplies the current UI thread's live paint DC and fonts.
    pub(super) unsafe fn paint(
        self,
        dc: HDC,
        l: Layout,
        dirty: Rect,
        s: &Snapshot,
        hover: Hit,
        f: &Fonts,
        p: Palette,
    ) {
        let r = self.bounds;
        if r.inset(-l.p(24), -l.p(32)).overlap(dirty).is_none() {
            return;
        }
        let (face, edge, divider, hot) = if p.high_contrast {
            (p.surface, p.border, p.border, p.muted)
        } else if p.dark {
            (
                color(0x141518),
                color(0x27282a),
                color(0x222326),
                color(0x1f2124),
            )
        } else {
            (
                color(0xffffff),
                color(0xd5dde6),
                color(0xd5dde6),
                color(0xf0f4f9),
            )
        };
        // SAFETY: The layout and palette are for the same clipped DC as the list.
        unsafe {
            if !p.high_contrast {
                crate::native_aa::pill_shadow(dc, r.win(), l.p(16), l.p(10));
            }
            round(dc, r, r.h, edge);
            let inner = r.inset(l.p(1), l.p(1));
            round(dc, inner, inner.h, face);
            round(dc, self.badge, self.badge.h, p.primary);
            text(
                dc,
                self.badge,
                &s.selected.len().to_string(),
                f.label,
                p.primary_text,
                true,
            );
            let start = self.badge.right() + l.p(8);
            text(
                dc,
                Rect::new(start, r.y, self.divider.x - l.p(8) - start, r.h),
                s.language.text("selected", "выбрано"),
                f.chip,
                p.text,
                false,
            );
            fill(dc, self.divider, divider);
            for (action, slot) in self.buttons() {
                let enabled = action.enabled(s);
                let over = enabled && hover == Hit::Bulk(action);
                if over {
                    round(dc, slot, slot.h, hot);
                }
                let ink = match action {
                    _ if !enabled => mix(face, p.secondary_text, 44),
                    Bulk::Clear if over => p.text,
                    Bulk::Clear => p.muted_label(),
                    Bulk::Delete => p.danger,
                    Bulk::Trash if over => p.danger,
                    _ if over => p.primary,
                    _ => p.secondary_text,
                };
                draw_original_stroke(dc, action.icon(), slot.win(), 18, l.dpi, ink);
            }
        }
    }
}
