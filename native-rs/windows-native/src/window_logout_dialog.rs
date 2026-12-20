// SPDX-License-Identifier: GPL-3.0-only
//! Pinned Settings sign-out confirmation. Rendering never signs anyone out:
//! return true only for the actual user-activated confirmation button.
use super::window_modal_dialog_shell as shell;
use crate::{
    dialog_backdrop::Backdrop,
    motion::Policy,
    paint::{self, Rect},
    state::Language,
    theme::{self, Palette, color},
};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{Foundation::HWND, Graphics::Gdi::*};

struct Logout {
    panel: Rect,
    badge: Rect,
    title_box: Rect,
    desc: Rect,
    lines: Vec<String>,
    title: &'static str,
    actions: [shell::Button; 3],
}
impl Logout {
    fn new(owner: HWND, client: Rect, dpi: u32, l: Language) -> Option<Self> {
        use shell::ButtonKind::*;
        let t = |key, en, ru| l.settings_key(key).unwrap_or_else(|| l.text(en, ru));
        let title = t("logout.title", "Log Out", "Выход из аккаунта");
        let copy = t(
            "logout.description",
            "You will be signed out of your Telegram account. Your files will remain safe in your storage channel.",
            "Вы выйдете из своего аккаунта Telegram. Ваши файлы останутся в безопасности в вашем приватном канале хранилища.",
        );
        let p = |n| paint::px(dpi, n);
        let width = (client.w - p(32)).min(p(384));
        if width < p(220) {
            return None;
        }
        let padding = if client.w >= p(640) { p(24) } else { p(20) };
        let body = width - 2 * padding;
        let lines = wrapped(owner, copy, body, dpi)?;
        let line_h = p(21);
        let desc_y = p(86) + padding;
        let desc_h = (lines.len() as i32).checked_mul(line_h)?;
        let button_y = desc_y + desc_h + p(18);
        let h = button_y + p(36) + padding;
        if h > client.h - p(24) || lines.is_empty() {
            return None;
        }
        let x = client.x + (client.w - width) / 2;
        let y = client.y + (client.h - h) / 2;
        let panel = Rect::new(x, y, width, h);
        let action_w = (body - p(8)) / 2;
        let buttons_y = y + button_y;
        Some(Self {
            panel,
            badge: Rect::new(x + (width - p(44)) / 2, y + padding, p(44), p(44)),
            title_box: Rect::new(x + padding, y + padding + p(56), body, p(22)),
            desc: Rect::new(x + padding, y + desc_y, body, desc_h),
            title,
            lines,
            actions: [
                shell::Button {
                    kind: Cancel,
                    rect: Rect::new(x + padding, buttons_y, action_w, p(36)),
                    label: t("logout.cancel", "Cancel", "Отмена"),
                },
                shell::Button {
                    kind: Confirm,
                    rect: Rect::new(
                        x + padding + action_w + p(8),
                        buttons_y,
                        body - action_w - p(8),
                        p(36),
                    ),
                    label: t("logout.confirm", "Log Out", "Выйти"),
                },
                shell::Button {
                    kind: Close,
                    rect: Rect::new(panel.right() - p(48), y + p(16), p(32), p(32)),
                    label: shell::close_label(l),
                },
            ],
        })
    }
}
impl shell::Content for Logout {
    fn title(&self) -> &str {
        self.title
    }
    fn panel(&self) -> Rect {
        self.panel
    }
    fn buttons(&self) -> &[shell::Button] {
        &self.actions
    }
    fn draw(&self, dc: HDC, pose: shell::Pose) {
        let p = pose.palette;
        let c = shell::Colors::new(p);
        let (badge, border, ink) = if p.high_contrast {
            (p.surface, p.border, p.danger)
        } else {
            // Verified against the supplied Windows crop (#270b17/#530f23)
            // and the pinned rose light variant.
            (
                p.by_theme(0xfff1f2, 0x270b17),
                p.by_theme(0xfde0e6, 0x530f23),
                p.by_theme(0xe11d48, 0xff637e),
            )
        };
        let badge_rect = pose.rect(self.badge);
        shell::box_fill(dc, badge_rect, pose.p(22), badge, Some(border));
        let side = pose.p(20);
        let g = Rect::new(
            badge_rect.x + (badge_rect.w - side) / 2,
            badge_rect.y + (badge_rect.h - side) / 2,
            side,
            side,
        );
        logout_icon(dc, g, ink);
        shell::label(
            dc,
            pose.rect(self.title_box),
            self.title,
            pose.dpi,
            16,
            600,
            c.title,
            shell::SINGLE | DT_CENTER,
        );
        let line_h = self.desc.h / self.lines.len().max(1) as i32;
        for (i, text) in self.lines.iter().enumerate() {
            let line = Rect::new(
                self.desc.x,
                self.desc.y + i as i32 * line_h,
                self.desc.w,
                line_h,
            );
            shell::label(
                dc,
                pose.rect(line),
                text,
                pose.dpi,
                13,
                400,
                c.description,
                shell::SINGLE | DT_CENTER,
            );
        }
    }
}

fn wrapped(owner: HWND, text: &str, width: i32, dpi: u32) -> Option<Vec<String>> {
    // DC is used only to measure the font; never read its pixels.
    let dc = unsafe { GetDC(owner) };
    if dc.is_null() {
        return None;
    }
    let font = paint::font(dpi, 13, 400);
    let prev = if font.is_null() {
        null_mut()
    } else {
        unsafe { SelectObject(dc, font) }
    };
    if prev.is_null() || prev as isize == -1 {
        unsafe {
            if !font.is_null() {
                DeleteObject(font);
            }
            ReleaseDC(owner, dc);
        }
        return None;
    }
    let measure = |value: &str| {
        let s = theme::wide(value);
        let mut size = windows_sys::Win32::Foundation::SIZE::default();
        if unsafe { GetTextExtentPoint32W(dc, s.as_ptr(), (s.len() - 1) as i32, &mut size) } != 0 {
            size.cx
        } else {
            i32::MAX
        }
    };
    let lines = wrap_lines(text, width, measure);
    unsafe {
        SelectObject(dc, prev);
        DeleteObject(font);
        ReleaseDC(owner, dc);
    }
    lines
}
fn wrap_lines(text: &str, width: i32, measure: impl Fn(&str) -> i32) -> Option<Vec<String>> {
    if width <= 0 || text.chars().count() > 600 {
        return None;
    }
    let mut lines = Vec::with_capacity(4);
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_owned()
        } else {
            format!("{line} {word}")
        };
        if measure(&candidate) <= width {
            line = candidate;
        } else if measure(word) <= width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.push_str(word);
        } else {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            for ch in word.chars() {
                line.push(ch);
                if measure(&line) > width {
                    line.pop();
                    if line.is_empty() {
                        return None;
                    }
                    lines.push(std::mem::take(&mut line));
                    line.push(ch);
                }
            }
        }
        if lines.len() > 8 {
            return None;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    Some(lines)
}

/// Render the inline SettingsPage SVG exactly (two-unit joined stroke),
/// rather than substituting the differently shaped sidebar LogOut icon.
fn logout_icon(dc: HDC, r: Rect, ink: u32) {
    let draw = |mask: HDC| unsafe {
        let unit = r.w as f64 * 4.0 / 24.0;
        let v = |f: f64| (unit * f).round() as i32;
        let brush = LOGBRUSH {
            lbStyle: BS_SOLID,
            lbColor: 0x00ffffff,
            lbHatch: 0,
        };
        let pen = ExtCreatePen(
            (PS_GEOMETRIC | PS_SOLID | PS_ENDCAP_ROUND | PS_JOIN_ROUND) as u32,
            v(2.0).max(1) as u32,
            &brush,
            0,
            null(),
        );
        if pen.is_null() {
            return false;
        }
        let old = SelectObject(mask, pen);
        let line = |x, y| LineTo(mask, v(x), v(y));
        let point = |x, y| MoveToEx(mask, v(x), v(y), null_mut());
        let bezier = |seq: [(f64, f64); 3]| {
            let points =
                seq.map(|(x, y)| windows_sys::Win32::Foundation::POINT { x: v(x), y: v(y) });
            PolyBezierTo(mask, points.as_ptr(), 3)
        };
        BeginPath(mask);
        point(17.0, 16.0);
        line(21.0, 12.0);
        line(17.0, 8.0);
        point(21.0, 12.0);
        line(7.0, 12.0);
        point(13.0, 16.0);
        line(13.0, 17.0);
        bezier([(13.0, 18.657), (11.657, 20.0), (10.0, 20.0)]);
        line(6.0, 20.0);
        bezier([(4.343, 20.0), (3.0, 18.657), (3.0, 17.0)]);
        line(3.0, 7.0);
        bezier([(3.0, 5.343), (4.343, 4.0), (6.0, 4.0)]);
        line(10.0, 4.0);
        bezier([(11.657, 4.0), (13.0, 5.343), (13.0, 7.0)]);
        line(13.0, 8.0);
        let done = EndPath(mask) != 0 && StrokePath(mask) != 0;
        SelectObject(mask, old);
        DeleteObject(pen);
        done
    };
    let completed = std::cell::Cell::new(true);
    if !unsafe {
        crate::native_aa::icon_mask(dc, 0x5444_4c4f_5554, r.x, r.y, r.w, r.h, ink, |mask| {
            completed.set(draw(mask))
        })
    } || !completed.get()
    {
        crate::icons::draw(
            dc,
            crate::icons::Icon::LogOut,
            r.win(),
            20,
            (r.w as u32 * 96 / 20).max(72),
            ink,
        );
    }
}

pub(super) unsafe fn prompt(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    policy: Policy,
    backdrop: Option<Backdrop>,
) -> bool {
    let dpi = dpi.clamp(72, 768);
    let Some(layout) = shell::client(owner).and_then(|c| Logout::new(owner, c, dpi, language))
    else {
        return false;
    };
    unsafe { shell::run(owner, dpi, palette, policy, backdrop, &layout) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn description_wraps_without_truncating_either_word_or_following_line() {
        let m = |s: &str| s.chars().count() as i32;
        assert_eq!(
            wrap_lines("small and then longword", 6, m).unwrap(),
            ["small", "and", "then", "longwo", "rd"]
        );
        assert!(wrap_lines("any text", 0, m).is_none());
    }
}
