// SPDX-License-Identifier: GPL-3.0-only
//! Explicit Telegram storage consent and passive notices. The standard native
//! modal owns focus and cancellation; this module renders only the value
//! already verified by the caller. It does not verify, grant or store access.
use super::window_modal_dialog_shell as shell;
use crate::{
    dialog_backdrop::Backdrop,
    icons::{self, Icon},
    motion::Policy,
    paint::{self, Rect},
    state::Language,
    theme::{self, Palette},
};
use std::{cell::Cell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, SIZE},
    Graphics::Gdi::*,
};

#[derive(Clone, Copy)]
pub(super) enum ConsentContent<'a> {
    Grant {
        channel_label: &'a str,
        channel_id: i64,
        folders_only: bool,
    },
    Notice {
        title: &'a str,
        body: &'a str,
        next: &'a str,
    },
}

struct Display {
    title: String,
    lead: String,
    verified: Option<VerifiedDestination>,
    scope: String,
    no_change: String,
    grant: bool,
    icon: Icon,
}

struct VerifiedDestination {
    caption: &'static str,
    name: String,
    id: String,
}

impl Display {
    fn for_content(lang: Language, content: ConsentContent<'_>) -> Option<Self> {
        let t = |en, ru| lang.text(en, ru);
        match content {
            ConsentContent::Grant {
                channel_label,
                channel_id,
                folders_only,
            } if channel_id != 0 => {
                let clean = single_line(channel_label, 96);
                Some(Self {
                    title: if folders_only {
                        t("Allow folder creation?", "Разрешить создание папок?")
                    } else {
                        t("Allow storage changes?", "Разрешить изменения в хранилище?")
                    }.into(),
                    lead: if folders_only {
                        t(
                            "Allow RE-TeleDrive to create folders in this verified private Telegram storage.",
                            "Разрешите RE-TeleDrive создавать папки в этом проверенном приватном хранилище Telegram.",
                        )
                    } else {
                        t(
                            "Allow RE-TeleDrive to make changes in this verified private Telegram storage.",
                            "Разрешите RE-TeleDrive вносить изменения в это проверенное приватное хранилище Telegram.",
                        )
                    }.into(),
                    verified: Some(VerifiedDestination {
                        caption: t("Verified private storage", "Проверенное приватное хранилище"),
                        name: if clean.is_empty() { t("Private Telegram channel", "Приватный канал Telegram").into() } else { clean },
                        id: format!("{} {channel_id}", t("Channel ID:", "ID канала:")),
                    }),
                    scope: if folders_only {
                        t(
                            "This session only. This permission does not allow changes to existing files or encryption settings.",
                            "Только на этот сеанс. Это разрешение не позволяет менять существующие файлы или настройки шифрования.",
                        )
                    } else {
                        t(
                            "This storage only, until you close RE-TeleDrive.",
                            "Только для этого хранилища и до закрытия RE-TeleDrive.",
                        )
                    }.into(),
                    no_change: if folders_only {
                        t(
                            "No folder will be created yet. You’ll confirm its name separately.",
                            "Папка пока не будет создана. Её имя вы подтвердите отдельно.",
                        )
                    } else {
                        t(
                            "Nothing changes just by granting permission. No folder will be created yet.",
                            "Само разрешение ничего не меняет. Папка пока не будет создана.",
                        )
                    }.into(),
                    grant: true,
                    icon: if folders_only { Icon::FolderPlus } else { Icon::ShieldCheck },
                })
            }
            ConsentContent::Grant { .. } => None,
            ConsentContent::Notice { title, body, next } => {
                let name = single_line(title, 84);
                let body = single_line(body, 1200);
                let next = single_line(next, 440);
                if body.is_empty() && next.is_empty() {
                    return None;
                }
                Some(Self {
                    title: if name.is_empty() {
                        t("Telegram storage", "Хранилище Telegram").into()
                    } else {
                        name
                    },
                    lead: body,
                    verified: None,
                    scope: next,
                    no_change: String::new(),
                    grant: false,
                    icon: Icon::Info,
                })
            }
        }
    }
}

fn single_line(raw: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let mut result = String::with_capacity(raw.len().min(max));
    let mut written = 0;
    let mut space = false;
    for c in raw.chars().take(max.saturating_mul(4)) {
        if c.is_whitespace() {
            space = written > 0;
            continue;
        }
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if written + usize::from(space) >= max {
            // Truncation is always visibly marked, never a misleading match
            // between a remote channel title and its authoritative numeric ID.
            result.pop();
            result.push('…');
            break;
        }
        if space {
            result.push(' ');
            written += 1;
            space = false;
        }
        result.push(c);
        written += 1;
    }
    result
}

#[derive(Clone, Copy)]
enum Kind {
    Title,
    Text,
    Meta,
    Name,
}

impl Kind {
    const fn font(self) -> (i32, i32) {
        match self {
            Self::Title => (16, 600),
            Self::Text => (13, 400),
            Self::Meta => (12, 400),
            Self::Name => (14, 600),
        }
    }

    fn ink(self, c: shell::Colors) -> u32 {
        match self {
            Self::Title | Self::Name => c.title,
            Self::Text => c.description,
            Self::Meta => c.muted,
        }
    }
}

struct Measure {
    dc: HDC,
    fonts: [HFONT; 4],
}

impl Measure {
    fn new(dpi: u32) -> Option<Self> {
        let dc = unsafe { CreateCompatibleDC(null_mut()) };
        if dc.is_null() {
            return None;
        }
        let fonts = [Kind::Title, Kind::Text, Kind::Meta, Kind::Name].map(|k| {
            let (size, weight) = k.font();
            paint::font(dpi, size, weight)
        });
        Some(Self { dc, fonts })
    }

    fn width(&self, kind: Kind, text: &str) -> i32 {
        let w = theme::wide(text);
        let mut size = SIZE::default();
        unsafe {
            let font = self.fonts[kind as usize];
            let selected = SelectObject(
                self.dc,
                if font.is_null() {
                    GetStockObject(DEFAULT_GUI_FONT)
                } else {
                    font
                },
            );
            if selected.is_null() || selected as isize == -1 {
                return i32::MAX;
            }
            let okay = GetTextExtentPoint32W(self.dc, w.as_ptr(), (w.len() - 1) as i32, &mut size);
            SelectObject(self.dc, selected);
            if okay == 0 { i32::MAX } else { size.cx }
        }
    }
}

impl Drop for Measure {
    fn drop(&mut self) {
        unsafe {
            DeleteDC(self.dc);
            for f in self.fonts {
                if !f.is_null() {
                    DeleteObject(f);
                }
            }
        }
    }
}

fn wrapped(text: &str, width: i32, measure: impl Fn(&str) -> i32) -> Option<Vec<String>> {
    if width <= 0 {
        return None;
    }
    let mut lines = Vec::with_capacity(6);
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.into()
        } else {
            format!("{line} {word}")
        };
        if measure(&candidate) <= width {
            line = candidate;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        if measure(word) <= width {
            line.push_str(word);
        } else {
            for c in word.chars() {
                line.push(c);
                if measure(&line) > width {
                    line.pop();
                    if line.is_empty() {
                        return None;
                    }
                    lines.push(std::mem::take(&mut line));
                    line.push(c);
                    if measure(&line) > width {
                        return None;
                    }
                }
            }
        }
        if lines.len() > 256 {
            return None;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    Some(lines)
}

struct TextLine {
    text: String,
    kind: Kind,
    box_: Rect,
}
impl TextLine {
    fn draw(&self, dc: HDC, pose: shell::Pose, y_shift: i32, fonts: &[HFONT; 4]) {
        let mut bounds = self.box_;
        bounds.y += y_shift;
        shell::native_label(
            dc,
            pose.rect(bounds),
            &self.text,
            fonts[self.kind as usize],
            self.kind.ink(shell::Colors::new(pose.palette)),
            shell::SINGLE,
        );
    }
}
struct Document {
    lines: Vec<TextLine>,
    destination: Option<Rect>,
    height: i32,
}

impl Document {
    fn new(display: &Display, body: Rect, dpi: u32, m: &Measure) -> Option<Self> {
        let p = |n| paint::px(dpi, n);
        let mut doc = Self {
            lines: Vec::with_capacity(12),
            destination: None,
            height: 0,
        };
        let mut y = body.y;
        if !display.lead.is_empty() {
            y = collect(
                &mut doc.lines,
                body.x,
                y,
                body.w,
                p(21),
                Kind::Text,
                &display.lead,
                m,
            )?;
        }
        if let Some(dest) = &display.verified {
            y += p(14);
            let top = y;
            y += p(11);
            let x = body.x + p(13);
            let w = body.w - p(26);
            y = collect(&mut doc.lines, x, y, w, p(18), Kind::Meta, dest.caption, m)?;
            y = collect(
                &mut doc.lines,
                x,
                y + p(2),
                w,
                p(20),
                Kind::Name,
                &dest.name,
                m,
            )?;
            y = collect(
                &mut doc.lines,
                x,
                y + p(2),
                w,
                p(19),
                Kind::Meta,
                &dest.id,
                m,
            )?;
            y += p(11);
            doc.destination = Some(Rect::new(body.x, top, body.w, y - top));
        }
        for text in [&display.scope, &display.no_change] {
            if text.is_empty() {
                continue;
            }
            if y > body.y {
                y += p(12);
            }
            y = collect(
                &mut doc.lines,
                body.x,
                y,
                body.w,
                p(21),
                Kind::Text,
                text,
                m,
            )?;
        }
        doc.height = y - body.y;
        Some(doc)
    }
}

fn collect(
    lines: &mut Vec<TextLine>,
    x: i32,
    mut y: i32,
    width: i32,
    line_h: i32,
    kind: Kind,
    text: &str,
    m: &Measure,
) -> Option<i32> {
    for text in wrapped(text, width, |text| m.width(kind, text))? {
        lines.push(TextLine {
            text,
            kind,
            box_: Rect::new(x, y, width, line_h),
        });
        y += line_h;
    }
    Some(y)
}

struct Sheet {
    display: Display,
    panel: Rect,
    badge: Rect,
    header: Vec<TextLine>,
    viewport: Rect,
    body: Document,
    actions: Vec<shell::Button>,
    scroll: Cell<i32>,
    line_height: i32,
}

impl Sheet {
    fn new(client: Rect, dpi: u32, lang: Language, display: Display) -> Option<Self> {
        use shell::ButtonKind::*;
        let p = |n| paint::px(dpi, n);
        let w = (client.w - p(28)).min(p(448));
        let max_h = client.h - p(24);
        if w < p(215) || max_h < p(180) {
            return None;
        }
        let m = Measure::new(dpi)?;
        let pad = p(if w < p(380) { 18 } else { 24 });
        let body_w = w - 2 * pad;
        let badge_side = p(36);
        let headline_x = pad + badge_side + p(11);
        let headline_w = w - headline_x - pad - p(27);
        let mut header = Vec::with_capacity(3);
        let header_end = collect(
            &mut header,
            headline_x,
            pad + p(2),
            headline_w,
            p(21),
            Kind::Title,
            &display.title,
            &m,
        )?;
        let top = header_end.max(pad + badge_side) + p(16);
        let action_height = p(36);
        let footer = p(16) + action_height + pad;
        let room = max_h - top - footer;
        if room < p(38) {
            return None;
        }
        let mut viewport = Rect::new(pad, top, body_w, room);
        let mut body = Document::new(&display, viewport, dpi, &m)?;
        if body.height > room {
            viewport.w -= p(13);
            body = Document::new(&display, viewport, dpi, &m)?;
        }
        viewport.h = body.height.min(room);
        let h = top + viewport.h + footer;
        let x = client.x + (client.w - w) / 2;
        let y = client.y + (client.h - h) / 2;
        let panel = Rect::new(x, y, w, h);
        let offset = |r: &mut Rect| {
            r.x += x;
            r.y += y;
        };
        offset(&mut viewport);
        for line in header.iter_mut().chain(body.lines.iter_mut()) {
            offset(&mut line.box_);
        }
        if let Some(card) = body.destination.as_mut() {
            offset(card);
        }

        let at = viewport.bottom() + p(16);
        let btn = if display.grant {
            (body_w - p(8)) / 2
        } else {
            p(112).min(body_w)
        };
        let right = panel.right() - pad;
        let mut actions = Vec::with_capacity(3);
        if display.grant {
            actions.push(shell::Button {
                kind: Cancel,
                rect: Rect::new(right - body_w, at, btn, action_height),
                label: lang.text("Cancel", "Отмена"),
            });
            actions.push(shell::Button {
                kind: Confirm,
                rect: Rect::new(right - btn, at, btn, action_height),
                label: lang.text("Allow", "Разрешить"),
            });
        } else {
            // This is an acknowledge/close button, not IDOK. The native
            // shell cannot report write consent from a Notice.
            actions.push(shell::Button {
                kind: Cancel,
                rect: Rect::new(right - btn, at, btn, action_height),
                label: lang.text("OK", "ОК"),
            });
        }
        actions.push(shell::Button {
            kind: Close,
            rect: Rect::new(panel.right() - p(39), panel.y + p(10), p(29), p(29)),
            label: shell::close_label(lang),
        });
        Some(Self {
            display,
            panel,
            badge: Rect::new(x + pad, y + pad, badge_side, badge_side),
            header,
            viewport,
            body,
            actions,
            scroll: Cell::new(0),
            line_height: p(21),
        })
    }

    fn scroll_limit(&self) -> i32 {
        (self.body.height - self.viewport.h).max(0)
    }

    fn scroll_to(&self, value: i32) -> bool {
        let value = value.clamp(0, self.scroll_limit());
        value != self.scroll.replace(value)
    }
}

impl shell::Content for Sheet {
    fn title(&self) -> &str {
        &self.display.title
    }
    fn panel(&self) -> Rect {
        self.panel
    }
    fn buttons(&self) -> &[shell::Button] {
        &self.actions
    }
    fn primary_confirm(&self) -> bool {
        self.display.grant
    }
    fn scrollable(&self) -> bool {
        self.scroll_limit() > 0
    }
    fn scroll(&self, step: shell::Scroll) -> bool {
        if !self.scrollable() {
            return false;
        }
        let page = (self.viewport.h - self.line_height).max(self.line_height);
        let target = match step {
            shell::Scroll::Lines(n) => self
                .scroll
                .get()
                .saturating_add(n.saturating_mul(self.line_height)),
            shell::Scroll::Page(n) => self.scroll.get().saturating_add(n.saturating_mul(page)),
            shell::Scroll::Home => 0,
            shell::Scroll::End => self.scroll_limit(),
        };
        self.scroll_to(target)
    }

    fn draw(&self, dc: HDC, pose: shell::Pose) {
        let pal = pose.palette;
        let c = shell::Colors::new(pal);
        let (well, line, icon) = if pal.high_contrast {
            (pal.surface, pal.border, pal.text)
        } else {
            (pal.by_theme(0xf2f4f7, 0x171a20), c.border, pal.primary)
        };
        let badge = pose.rect(self.badge);
        shell::box_fill(dc, badge, badge.h / 2, well, Some(line));
        icons::draw(dc, self.display.icon, badge.win(), 18, pose.dpi, icon);

        let fonts = [Kind::Title, Kind::Text, Kind::Meta, Kind::Name].map(|kind| {
            let (size, weight) = kind.font();
            paint::font(pose.dpi, size, weight)
        });
        for line in &self.header {
            line.draw(dc, pose, 0, &fonts);
        }
        let view = pose.rect(self.viewport);
        let scroll = self.scroll.get();
        let saved = unsafe { SaveDC(dc) };
        if saved != 0 {
            if unsafe { IntersectClipRect(dc, view.x, view.y, view.right(), view.bottom()) } > 1 {
                if let Some(mut r) = self.body.destination {
                    r.y -= scroll;
                    shell::box_fill(dc, pose.rect(r), pose.p(14), well, Some(line));
                }
                for line in &self.body.lines {
                    if line.box_.bottom() - scroll > self.viewport.y
                        && line.box_.y - scroll < self.viewport.bottom()
                    {
                        line.draw(dc, pose, -scroll, &fonts);
                    }
                }
            }
            unsafe { RestoreDC(dc, saved) };
        }
        if self.scroll_limit() > 0 {
            let thumb_h = (self.viewport.h * self.viewport.h / self.body.height)
                .max(pose.p(20))
                .min(self.viewport.h);
            let slide = (self.viewport.h - thumb_h) * scroll / self.scroll_limit();
            let rail = Rect::new(
                self.viewport.right() + pose.p(6),
                self.viewport.y,
                pose.p(3),
                self.viewport.h,
            );
            let thumb = Rect::new(rail.x, rail.y + slide, rail.w, thumb_h);
            shell::box_fill(dc, pose.rect(rail), pose.p(2), c.border, None);
            shell::box_fill(dc, pose.rect(thumb), pose.p(2), pal.secondary_text, None);
        }
        for f in fonts {
            if !f.is_null() {
                unsafe { DeleteObject(f) };
            }
        }
    }
}

/// Return true only for the native explicit Grant button. An absent owner,
/// invalid destination, Notice, or any cancel/dismiss path is always false.
/// No channel title/ID or notice text is logged or persisted.
pub(super) unsafe fn show(
    owner: HWND,
    dpi: u32,
    palette: Palette,
    language: Language,
    content: ConsentContent<'_>,
    backdrop: Option<Backdrop>,
    motion: bool,
) -> bool {
    let dpi = dpi.clamp(72, 768);
    let layout = Display::for_content(language, content).and_then(|copy| {
        shell::client(owner).and_then(|client| Sheet::new(client, dpi, language, copy))
    });
    let Some(layout) = layout else {
        return false;
    };
    let result = unsafe {
        shell::run(
            owner,
            dpi,
            palette,
            Policy::from_client_animations(motion),
            backdrop,
            &layout,
        )
    };
    layout.display.grant && result
}

#[cfg(test)]
mod tests {
    use super::*;
    use shell::ButtonKind::*;

    fn folder_grant<'a>(channel_label: &'a str) -> ConsentContent<'a> {
        ConsentContent::Grant {
            channel_label,
            channel_id: -100_001_234,
            folders_only: true,
        }
    }

    #[test]
    fn consent_says_what_is_allowed_before_any_change_and_binds_exact_display_id() {
        let model = Display::for_content(
            Language::English,
            folder_grant("   Test\u{202e}   storage\0\n channel  "),
        )
        .unwrap();
        let dest = model.verified.as_ref().unwrap();
        assert_eq!(dest.name, "Test storage channel");
        assert_eq!(dest.id, "Channel ID: -100001234");
        assert!(model.grant);
        assert!(model.scope.contains("This session only"));
        assert!(
            model
                .scope
                .contains("existing files or encryption settings")
        );
        assert!(model.no_change.contains("No folder will be created yet"));
        assert!(
            Display::for_content(
                Language::English,
                ConsentContent::Grant {
                    channel_label: "",
                    channel_id: 0,
                    folders_only: true
                },
            )
            .is_none()
        );
        let full = Display::for_content(
            Language::English,
            ConsentContent::Grant {
                channel_label: "Synthetic",
                channel_id: 881,
                folders_only: false,
            },
        )
        .unwrap();
        assert!(full.scope.contains("until you close RE-TeleDrive"));
        assert!(full.no_change.contains("No folder will be created yet"));
        assert!(!full.scope.contains("encryption"));
    }

    #[test]
    fn wrapping_and_cleanup_preserve_safe_unicode_and_bound_oversized_labels() {
        let len = |s: &str| s.chars().count() as i32;
        assert_eq!(
            wrapped("plain длинноеслово 😀", 6, len).unwrap(),
            ["plain", "длинно", "еслово", "😀"],
        );
        assert_eq!(single_line("  安\t全\u{2067}  ", 10), "安 全");
        assert_eq!(single_line("abcde", 3), "ab…");
        assert_eq!(single_line("abcde", 0), "");
        assert!(wrapped("unsafe width", 0, len).is_none());
    }

    #[test]
    fn notice_model_has_no_grant_or_destination_even_if_its_prose_mentions_them() {
        let model = Display::for_content(
            Language::English,
            ConsentContent::Notice {
                title: "Write access is not available",
                body: "The selected storage could not be verified.",
                next: "You can keep browsing it read-only.",
            },
        )
        .unwrap();
        assert!(!model.grant);
        assert!(model.verified.is_none());
        assert!(model.scope.contains("read-only"));
    }

    #[test]
    fn real_win32_measurement_keeps_the_sticky_safe_button_and_long_notice_readable() {
        for (dpi, lang, w, h) in [
            (96, Language::English, 750, 510),
            (120, Language::Russian, 620, 420),
            (144, Language::Russian, 358, 327),
        ] {
            let client = Rect::new(0, 0, paint::px(dpi, w), paint::px(dpi, h));
            let grant = Display::for_content(lang, folder_grant("A synthetic channel title with an unusually long unbroken reference label: abcdefghijklmnopqrstuvwxyz"))
                .unwrap();
            let grant = Sheet::new(client, dpi, lang, grant).unwrap();
            let bottom = grant.body.lines.last().unwrap().box_.bottom();
            assert!(shell::Content::primary_confirm(&grant));
            assert_eq!(grant.actions[0].kind, Cancel);
            assert_eq!(grant.actions[1].kind, Confirm);
            assert_eq!(grant.actions[2].kind, Close);
            assert!(grant.actions[0].rect.y > grant.viewport.bottom());
            for (i, button) in grant.actions.iter().enumerate() {
                assert_eq!(button.rect.overlap(grant.panel), Some(button.rect));
                assert!(
                    grant.actions[..i]
                        .iter()
                        .all(|b| b.rect.overlap(button.rect).is_none())
                );
            }
            grant.scroll_to(i32::MAX);
            assert!(bottom.saturating_sub(grant.scroll.get()) <= grant.viewport.bottom());
            let notice_body = "Synthetic dialog wide wrapping WWWWWWWWWWWWWWWWWWWW. No writes or access are granted. ".repeat(14);
            let notice = Display::for_content(
                lang,
                ConsentContent::Notice {
                    title: "Synthetic notice",
                    body: &notice_body,
                    next: "Read-only remains available.",
                },
            )
            .unwrap();
            let notice = Sheet::new(client, dpi, lang, notice).unwrap();
            assert!(!shell::Content::primary_confirm(&notice));
            assert!(shell::Content::scrollable(&notice));
            assert_eq!(
                notice.actions.iter().map(|b| b.kind).collect::<Vec<_>>(),
                [Cancel, Close]
            );
            assert!(notice.scroll_limit() > 0);
            assert!(shell::Content::scroll(&notice, shell::Scroll::End));
            assert_eq!(notice.scroll.get(), notice.scroll_limit());
            assert!(!shell::Content::scroll(&notice, shell::Scroll::End));
            assert!(shell::Content::scroll(&notice, shell::Scroll::Home));
            assert_eq!(notice.scroll.get(), 0);
            assert!(shell::Content::scroll(&notice, shell::Scroll::Lines(1)));
            assert!(notice.scroll.get() > 0);
            assert!(shell::Content::scroll(&notice, shell::Scroll::Home));
            assert!(shell::Content::scroll(&notice, shell::Scroll::Page(1)));
        }
        assert!(!unsafe {
            show(
                null_mut(),
                96,
                Palette::standard(true),
                Language::English,
                folder_grant("Synthetic"),
                None,
                false,
            )
        });
    }
}
