//! The title, breadcrumb paint and pointer targets share one measured path.
use super::*;

pub(super) fn has_path(s: &Snapshot) -> bool {
    matches!(s.scope, Scope::Drive | Scope::Backups) && s.breadcrumbs.len() > 1
}

impl Layout {
    pub(super) fn path_band(self) -> Rect {
        Rect::new(
            self.list.x,
            self.content_top + self.p(34),
            (self.drive_tools.first_x() - self.list.x - self.p(12)).max(0),
            self.p(20),
        )
    }

    pub(super) fn crumbs(self, s: &Snapshot) -> Vec<(usize, Rect)> {
        let band = self.path_band();
        if !has_path(s) || band.w < self.p(66) {
            return Vec::new();
        }
        let f = Fonts::cached(self.dpi, font_quality());
        // SAFETY: Use a private memory DC on the UI thread. text_advance restores
        // the selected font before the DC is released.
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        let width = |i: usize, font| {
            let name = &s.breadcrumbs[i].name;
            if dc.is_null() {
                return self.p(12) * name.chars().count().min(256) as i32;
            }
            // SAFETY: The measurement DC and cached fonts are live for this call.
            unsafe { text_advance(dc, font, name) + 1 }
        };
        let last = s.breadcrumbs.len() - 1;
        let gap = self.p(24);
        let space = band.w - gap;
        let root = (width(0, f.chip) + self.p(30))
            .min(space / 2)
            .max(self.p(24));
        let current = (width(last, f.label) + self.p(16)).min(space - root);
        let mut spare = space - root - current;
        // Keep the root and the nearest ancestors when the whole path won't fit.
        let mut parents = Vec::new();
        for i in (1..last).rev() {
            let w = width(i, f.chip) + self.p(12);
            if w + gap > spare {
                break;
            }
            parents.push((i, w));
            spare -= w + gap;
        }
        if !dc.is_null() {
            // SAFETY: This function owns the unselected measurement DC.
            unsafe {
                DeleteDC(dc);
            }
        }
        let mut result = vec![(0, Rect::new(band.x, band.y, root, band.h))];
        let mut x = band.x + root;
        for (i, w) in parents.into_iter().rev().chain([(last, current)]) {
            x += gap;
            result.push((i, Rect::new(x, band.y, w, band.h)));
            x += w;
        }
        result
    }
}

/// # Safety
/// The caller owns the live paint DC and font bank for this frame.
pub(super) unsafe fn paint(dc: HDC, l: Layout, s: &Snapshot, hover: Hit, f: &Fonts, p: Palette) {
    let band = l.path_band();
    let title = s
        .breadcrumbs
        .last()
        .map_or_else(|| label(s.language, s.scope), |c| c.name.as_str());
    // SAFETY: All drawing uses the caller's DC and the shared layout bounds.
    unsafe {
        text(
            dc,
            Rect::new(band.x, l.content_top, band.w, l.p(28)),
            title,
            f.headline,
            p.text,
            false,
        );
        for (i, r) in l.crumbs(s) {
            let current = i + 1 == s.breadcrumbs.len();
            let hot = !current && hover == Hit::Bread(i);
            let ink = if current {
                p.text
            } else if hot {
                p.primary
            } else {
                p.secondary_text
            };
            if current {
                let bg = if p.high_contrast {
                    p.muted
                } else {
                    color(if p.dark { 0x161719 } else { 0xf0f4f9 })
                };
                round(dc, r, r.h, bg);
            }
            let mut label_box = r.inset(l.p(if current { 8 } else { 6 }), 0);
            if i == 0 {
                let icon = if s.scope == Scope::Backups {
                    Icon::Shield
                } else {
                    Icon::Home
                };
                draw_original_stroke(
                    dc,
                    icon,
                    Rect::new(label_box.x, r.y, l.p(14), r.h).win(),
                    14,
                    l.dpi,
                    ink,
                );
                label_box.x += l.p(18);
                label_box.w -= l.p(18);
            } else {
                let arrow = Rect::new(r.x - l.p(18), r.y, l.p(14), r.h);
                draw_original_stroke(
                    dc,
                    Icon::ChevronRight,
                    arrow.win(),
                    14,
                    l.dpi,
                    p.muted_label(),
                );
            }
            text(
                dc,
                label_box,
                &s.breadcrumbs[i].name,
                if current { f.label } else { f.chip },
                ink,
                current,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Crumb, Mode};

    #[test]
    fn folder_path_has_equal_insets_and_measured_clickable_ancestors() {
        let mut s = Snapshot::starting(Mode::TelegramWritable);
        s.ready = true;
        s.breadcrumbs = ["Мой диск", "Работа", "вв"]
            .map(|name| Crumb {
                name: name.into(),
                path: name.into(),
            })
            .to_vec();
        for dpi in [96, 120, 144, 192] {
            let l = Layout::new(Rect::new(0, 0, px(dpi, 1100), px(dpi, 700)), dpi, &s, 0);
            assert_eq!(l.content_top - l.sheet.y, l.list.x - l.sheet.x);
            let path = l.crumbs(&s);
            assert_eq!(path.len(), 3);
            for (i, r) in path {
                let hit = l.hit(r.x + r.w / 2, r.y + r.h / 2, &s);
                assert_eq!(hit, if i == 2 { Hit::Nothing } else { Hit::Bread(i) });
                assert!(r.right() < l.drive_tools.first_x() && r.bottom() < l.category(0).y);
            }
        }
    }
}
