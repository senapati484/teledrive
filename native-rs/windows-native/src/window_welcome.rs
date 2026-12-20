//! Native visual/hit-test projection of the pinned TeleDrive sign-in (`AuthPage.tsx`).
//! No transport, UI automation, session storage, raw errors, or editable text in this module.
use crate::{
    icons::{self, Icon},
    paint::{Rect, font, px},
    state::{Action, Auth, Language, QrCode},
    theme::{Palette, color, wide},
};
use std::{
    cell::RefCell,
    ptr::null_mut,
    sync::OnceLock,
    time::{Duration, Instant},
};
use windows_sys::Win32::Graphics::Gdi::*;

/// Original Form enters over 200ms; StepDots transition over 300ms.
/// The owning HWND supplies one monotonic sample for each real native paint.
pub(super) const PANEL_FADE_MS: u32 = 200;
pub(super) const STEP_DOTS_MS: u32 = 300;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Page {
    Welcome,
    Connecting,
    Phone,
    Qr,
    Code,
    Password,
    Setup,
    Unavailable,
}

impl Page {
    pub(super) fn for_auth(auth: Auth, catalog_loaded: bool, qr_selected: bool) -> Option<Self> {
        Some(match auth {
            Auth::Starting => Self::Connecting,
            Auth::Phone if qr_selected => Self::Qr,
            Auth::Phone => Self::Phone,
            Auth::Code => Self::Code,
            Auth::Password => Self::Password,
            Auth::Ready if !catalog_loaded => Self::Setup,
            Auth::Ready => return None,
            Auth::Unavailable => Self::Unavailable,
        })
    }
    fn step(self) -> Option<usize> {
        match self {
            Self::Phone | Self::Qr => Some(0),
            Self::Code => Some(1),
            Self::Password => Some(2),
            _ => None,
        }
    }
}

// The pinned Phone/QR branches share one mounted fade-in wrapper. Switching
// the selector does not remount it; the actual next auth forms do mount.
fn form_group(page: Option<Page>) -> Option<u8> {
    match page? {
        Page::Phone | Page::Qr => Some(1),
        Page::Code => Some(2),
        Page::Password => Some(3),
        Page::Setup => Some(4),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug)]
struct Dot {
    width_dip: f32,
    current: f32,
    complete: f32,
}
impl Dot {
    fn for_step(index: usize, step: usize) -> Self {
        Self {
            width_dip: if index == step { 18.0 } else { 6.0 },
            current: if index == step { 1.0 } else { 0.0 },
            complete: if index < step { 1.0 } else { 0.0 },
        }
    }
    fn lerp(self, next: Self, t: f32) -> Self {
        let blend = |a, b| a + (b - a) * t;
        Self {
            width_dip: blend(self.width_dip, next.width_dip),
            current: blend(self.current, next.current),
            complete: blend(self.complete, next.complete),
        }
    }
    fn color(self, palette: Palette) -> u32 {
        let complete = crate::theme::mix(palette.background, palette.primary, 60);
        let pending = if palette.high_contrast {
            palette.border
        } else if palette.dark {
            crate::theme::mix(palette.background, color(0xffffff), 15)
        } else {
            color(0xe2e8f0)
        };
        let channel = |shift: u32| {
            let r = |c: u32| ((c >> shift) & 255) as f32;
            (r(pending) * (1.0 - self.current - self.complete).max(0.0)
                + r(complete) * self.complete
                + r(palette.primary) * self.current)
                .round()
                .clamp(0.0, 255.0) as u32
        };
        channel(0) | (channel(8) << 8) | (channel(16) << 16)
    }
}

#[derive(Clone, Copy, Debug)]
struct DotTween {
    since: Instant,
    from: [Dot; 3],
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Visual {
    alpha: u32,
    dots: Option<[Dot; 3]>,
}
impl Visual {
    fn settled(page: Option<Page>) -> Self {
        Self {
            alpha: 100,
            dots: page
                .and_then(Page::step)
                .map(|step| std::array::from_fn(|i| Dot::for_step(i, step))),
        }
    }
}

#[derive(Default)]
pub(super) struct AuthMotion {
    form_since: Option<Instant>,
    dots: Option<DotTween>,
}
impl AuthMotion {
    pub(super) fn observe(
        &mut self,
        old: Option<Page>,
        new: Option<Page>,
        now: Instant,
        enabled: bool,
    ) {
        if !enabled {
            *self = Self::default();
            return;
        }
        if old == new {
            return;
        }
        let old_form = form_group(old);
        let new_form = form_group(new);
        if old_form != new_form {
            self.form_since = new_form.map(|_| now);
        }
        let before = old.and_then(Page::step);
        let after = new.and_then(Page::step);
        if before != after {
            let from = self.sample(old, now, true).dots;
            self.dots = from
                .zip(after)
                .map(|(from, _)| DotTween { since: now, from });
        }
    }

    pub(super) fn active(&self) -> bool {
        self.form_since.is_some() || self.dots.is_some()
    }

    /// Return parts requiring a paint including their first exact settled
    /// frame; no repeating animation wakes after the endpoint.
    pub(super) fn tick(&mut self, now: Instant, enabled: bool) -> (bool, bool) {
        let damaged = (self.form_since.is_some(), self.dots.is_some());
        if !enabled
            || self
                .form_since
                .is_some_and(|t| progress(t, now, PANEL_FADE_MS) >= 1.0)
        {
            self.form_since = None;
        }
        if !enabled
            || self
                .dots
                .is_some_and(|t| progress(t.since, now, STEP_DOTS_MS) >= 1.0)
        {
            self.dots = None;
        }
        damaged
    }

    pub(super) fn sample(&self, page: Option<Page>, now: Instant, enabled: bool) -> Visual {
        let mut out = Visual::settled(page);
        if !enabled {
            return out;
        }
        if let Some(since) = self.form_since {
            out.alpha = (eased(progress(since, now, PANEL_FADE_MS), 0.25, 0.1, 0.25, 1.0) * 100.0)
                .round() as u32;
        }
        if let (Some(to), Some(tween)) = (out.dots, self.dots) {
            // Tailwind v4 ease-out: cubic-bezier(0,0,.2,1).
            let t = eased(progress(tween.since, now, STEP_DOTS_MS), 0.0, 0.0, 0.2, 1.0);
            out.dots = Some(std::array::from_fn(|i| tween.from[i].lerp(to[i], t)));
        }
        out
    }
}

fn progress(since: Instant, now: Instant, duration_ms: u32) -> f32 {
    (now.saturating_duration_since(since).as_secs_f32()
        / Duration::from_millis(u64::from(duration_ms)).as_secs_f32())
    .clamp(0.0, 1.0)
}
fn eased(p: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    if !(0.0..1.0).contains(&p) || p == 0.0 {
        return p;
    }
    let cubic = |t: f32, a: f32, b: f32| {
        let mt = 1.0 - t;
        3.0 * mt * mt * t * a + 3.0 * mt * t * t * b + t * t * t
    };
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..13 {
        let t = (lo + hi) * 0.5;
        if cubic(t, x1, x2) < p {
            lo = t;
        } else {
            hi = t;
        }
    }
    cubic((lo + hi) * 0.5, y1, y2)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Feedback {
    MissingConfiguration,
    ConnectionUnavailable,
    SignInFailed,
    StorageUnavailable,
    InvalidPhone,
    InvalidCode,
    InvalidPassword,
}
impl Feedback {
    fn text(self, l: Language) -> &'static str {
        match self {
            Self::MissingConfiguration => l.text("Set your Telegram API ID and API hash before signing in.", "Перед входом настройте свой Telegram API ID и API hash."),
            Self::ConnectionUnavailable => l.text("Can't reach Telegram. Check your connection or proxy.", "Не удалось подключиться к Telegram. Проверьте сеть или прокси."),
            Self::SignInFailed => l.text("Telegram could not complete this sign-in step.", "Telegram не смог завершить этот шаг входа."),
            Self::StorageUnavailable => l.text("No single storage channel is available. Check your Telegram storage configuration.", "Канал хранилища не определён. Проверьте настройки хранилища Telegram."),
            Self::InvalidPhone => l.text("Enter a phone number with its country code.", "Введите номер телефона с кодом страны."),
            Self::InvalidCode => l.text("Enter the digits from Telegram's login code.", "Введите цифры из кода входа Telegram."),
            Self::InvalidPassword => l.text("Enter your Telegram cloud password.", "Введите облачный пароль Telegram."),
        }
    }
}

pub(super) struct Model<'a> {
    pub page: Page,
    pub language: Language,
    pub busy: bool,
    pub can_proxy: bool,
    pub can_qr: bool,
    pub can_retry_setup: bool,
    pub can_open_offline: bool,
    pub qr: Option<&'a QrCode>,
    /// Unix seconds, matching the existing Telegram matrix expiry contract.
    pub now_unix: u64,
    pub feedback: Option<Feedback>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InputKind {
    Phone,
    Code,
    Password,
}
impl InputKind {
    pub(super) fn secure(self) -> bool {
        self == Self::Password
    }
    pub(super) fn cue(self, l: Language) -> &'static str {
        match self {
            Self::Phone => "+1 234 567 8900",
            Self::Code => l.text("Code from Telegram", "Код из Telegram"),
            Self::Password => l.text("Enter your 2FA password", "Введите пароль 2FA"),
        }
    }
    fn label(self, l: Language) -> &'static str {
        match self {
            Self::Phone => l.text(
                "Phone number (+country code)",
                "Номер телефона (+код страны)",
            ),
            Self::Code => l.text("Verification code", "Код подтверждения"),
            Self::Password => l.text("Cloud password", "Облачный пароль"),
        }
    }
}

/// Build the existing real controller action. The input is never retained by
/// the view. Password input is transferred exactly, not trimmed or logged.
pub(super) fn submit(kind: InputKind, value: String) -> Result<Action, Feedback> {
    match kind {
        InputKind::Phone => {
            if value.len() > 96
                || value
                    .chars()
                    .any(|c| !(c.is_ascii_digit() || matches!(c, '+' | ' ' | '-' | '(' | ')')))
            {
                return Err(Feedback::InvalidPhone);
            }
            let phone: String = value
                .chars()
                .filter(|c| *c == '+' || c.is_ascii_digit())
                .collect();
            let number = phone.strip_prefix('+').ok_or(Feedback::InvalidPhone)?;
            if !(6..=15).contains(&number.len())
                || number.starts_with('0')
                || !number.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(Feedback::InvalidPhone);
            }
            Ok(Action::LoginPhone(phone))
        }
        InputKind::Code => {
            let code = value.trim_matches(' ');
            if !(1..=12).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Feedback::InvalidCode);
            }
            Ok(Action::LoginCode(code.to_owned()))
        }
        InputKind::Password => {
            if value.is_empty() || value.len() > 512 || value.chars().any(char::is_control) {
                return Err(Feedback::InvalidPassword);
            }
            Ok(Action::LoginPassword(value))
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Hit {
    OpenTelegram,
    OpenOffline,
    Phone,
    Qr,
    Submit,
    RefreshQr,
    Proxy,
    Language,
    RetrySetup,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Target {
    pub hit: Hit,
    pub rect: Rect,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) struct Input {
    pub rect: Rect,
    pub kind: InputKind,
}

pub(super) struct Layout {
    client: Rect,
    dpi: u32,
    compact: bool,
    brand: Rect,
    card: Rect,
    title: Rect,
    subtitle: Rect,
    tabs: Option<(Rect, Rect, Rect)>,
    feedback: Option<Rect>,
    label: Option<Rect>,
    field: Option<Rect>,
    native_input: Option<Input>,
    qr: Option<Rect>,
    hint: Option<Rect>,
    primary: Option<(Hit, Rect)>,
    offline: Option<Rect>,
    step: Option<Rect>,
    footer: Rect,
    proxy: Option<Rect>,
    language: Rect,
    targets: Vec<Target>,
}

impl Layout {
    pub(super) fn new(client: Rect, dpi: u32, model: &Model<'_>) -> Self {
        let dpi = dpi.clamp(48, 768);
        let p = |n| px(dpi, n);
        let compact = client.h < p(550) || client.w < p(440);
        let pad = p(if compact { 16 } else { 20 });
        let max_w = p(if client.w < p(420) { 340 } else { 390 });
        let w = (client.w - p(24)).clamp(0, max_w);
        let mut card_h = p(match model.page {
            Page::Qr if compact => 305,
            Page::Qr => 362,
            Page::Phone => 282,
            Page::Code | Page::Password => 215,
            Page::Welcome => 183,
            Page::Connecting => 116,
            Page::Setup | Page::Unavailable => 165,
        });
        if model.feedback.is_some() {
            card_h += p(43);
        }
        let brand_h = p(if compact { 42 } else { 49 });
        let step_h = p(if model.page.step().is_some() {
            if compact { 18 } else { 24 }
        } else {
            0
        });
        let top = client.y + p(if compact { 47 } else { 62 });
        let bottom = client.bottom() - p(if compact { 23 } else { 30 });
        let available = (bottom - top).max(0);
        let group_h = brand_h + card_h + step_h;
        let group_top = top + ((available - group_h) / 2).max(0);
        let x = client.x + (client.w - w) / 2;
        let card = Rect::new(x, group_top + brand_h, w, card_h);
        let center = |width: i32, y: i32, h: i32| Rect::new(x + (w - width) / 2, y, width, h);
        let inner_x = card.x + pad;
        let inner_w = (card.w - 2 * pad).max(0);
        let mut y = card.y + pad;
        let mut targets = Vec::with_capacity(6);
        let mut add = |hit, rect: Rect, enabled| {
            if enabled && rect.w > 0 && rect.h > 0 && covers(client, rect) {
                targets.push(Target { hit, rect });
            }
        };
        let proxy = if model.can_proxy && client.w >= p(330) {
            Some(Rect::new(
                client.x + client.w - p(257),
                client.y + p(12),
                p(100),
                p(34),
            ))
        } else {
            None
        };
        let language = Rect::new(client.right() - p(144), client.y + p(12), p(132), p(34));
        if let Some(r) = proxy {
            add(Hit::Proxy, r, !model.busy);
        }
        add(Hit::Language, language, !model.busy);
        let feedback = model.feedback.map(|_| {
            let r = Rect::new(inner_x, y, inner_w, p(34));
            y += p(43);
            r
        });
        let mut tabs = None;
        if matches!(model.page, Page::Phone | Page::Qr) {
            let rail = Rect::new(inner_x, y, inner_w, p(35));
            let half = ((rail.w - p(8)) / 2).max(0);
            let phone = Rect::new(rail.x + p(4), rail.y + p(4), half, p(27));
            let qr = Rect::new(phone.right(), phone.y, half, phone.h);
            tabs = Some((rail, phone, qr));
            add(Hit::Phone, phone, !model.busy && model.page != Page::Phone);
            add(
                Hit::Qr,
                qr,
                !model.busy && model.can_qr && model.page != Page::Qr,
            );
            y += p(if compact { 41 } else { 46 });
        }
        let title = Rect::new(inner_x, y, inner_w, p(25));
        y += p(if compact { 24 } else { 27 });
        let subtitle = Rect::new(inner_x, y, inner_w, p(28));
        y += p(if compact { 26 } else { 31 });
        let mut label = None;
        let mut field = None;
        let mut native_input = None;
        let mut qr = None;
        let mut hint = None;
        let mut primary = None;
        let mut offline = None;
        let kind = match model.page {
            Page::Phone => Some(InputKind::Phone),
            Page::Code => Some(InputKind::Code),
            Page::Password => Some(InputKind::Password),
            _ => None,
        };
        if let Some(kind) = kind {
            label = Some(Rect::new(inner_x, y, inner_w, p(20)));
            y += p(22);
            let outer = Rect::new(inner_x, y, inner_w, p(42));
            field = Some(outer);
            let editable = outer.inset(p(12), p(10));
            if covers(client, editable) {
                native_input = Some(Input {
                    rect: editable,
                    kind,
                });
            }
            y += p(49);
            primary = Some((Hit::Submit, Rect::new(inner_x, y, inner_w, p(39))));
            y += p(44);
            if kind == InputKind::Phone {
                hint = Some(Rect::new(inner_x, y, inner_w, p(27)));
            }
        } else if model.page == Page::Qr {
            let side = p(if compact { 112 } else { 150 }).min(inner_w).max(0);
            qr = Some(center(side, y, side));
            y += side + p(6);
            hint = Some(Rect::new(inner_x, y, inner_w, p(23)));
            y += p(27);
            primary = Some((Hit::RefreshQr, Rect::new(inner_x, y, inner_w, p(36))));
        } else {
            let action = match model.page {
                Page::Welcome => Some(Hit::OpenTelegram),
                Page::Setup if model.can_retry_setup => Some(Hit::RetrySetup),
                _ => None,
            };
            if let Some(which) = action {
                primary = Some((which, Rect::new(inner_x, y, inner_w, p(39))));
                y += p(46);
            }
            if model.can_open_offline && matches!(model.page, Page::Welcome | Page::Unavailable) {
                offline = Some(Rect::new(inner_x, y, inner_w, p(30)));
            }
        }
        if let Some((hit, r)) = primary {
            add(
                hit,
                r,
                !model.busy && (hit != Hit::RefreshQr || model.can_qr),
            );
        }
        if let Some(r) = offline {
            add(Hit::OpenOffline, r, !model.busy);
        }
        let shown = |r: Rect| covers(client, r).then_some(r);
        Self {
            client,
            dpi,
            compact,
            brand: center(p(144).min(w), group_top, p(37)),
            card,
            title,
            subtitle,
            tabs,
            feedback,
            label,
            field,
            native_input,
            qr,
            hint,
            primary,
            offline,
            step: model
                .page
                .step()
                .and_then(|_| shown(center(p(64), card.bottom() + p(8), p(9)))),
            footer: Rect::new(
                client.x + p(12),
                client.bottom() - p(23),
                (client.w - p(24)).max(0),
                p(16),
            ),
            proxy,
            language,
            targets,
        }
    }
    pub(super) fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.targets
            .iter()
            .find(|t| t.rect.contains(x, y))
            .map(|t| t.hit)
    }
    pub(super) fn input(&self) -> Option<Input> {
        self.native_input
    }
    pub(super) fn targets(&self) -> &[Target] {
        &self.targets
    }
    pub(super) fn motion_damage(&self) -> (Rect, Option<Rect>) {
        // Outer sheet, logo, language toolbar and footer never need animated damage.
        (self.card.inset(px(self.dpi, 6), px(self.dpi, 6)), self.step)
    }
}

fn covers(parent: Rect, child: Rect) -> bool {
    child.w > 0
        && child.h > 0
        && child.x >= parent.x
        && child.y >= parent.y
        && child.right() <= parent.right()
        && child.bottom() <= parent.bottom()
}

fn page_copy(page: Page, l: Language) -> (&'static str, &'static str) {
    match page {
        Page::Welcome => (
            l.text("Sign in", "Вход"),
            l.text(
                "An unofficial app for your Telegram storage",
                "Неофициальное приложение для вашего хранилища Telegram",
            ),
        ),
        Page::Connecting => (
            l.text("Loading TeleDrive…", "Загрузка TeleDrive…"),
            l.text("Connecting to Telegram…", "Подключение к Telegram…"),
        ),
        Page::Phone => (
            l.text("Sign in", "Вход"),
            l.text(
                "Use your Telegram account to continue",
                "Войдите через аккаунт Telegram",
            ),
        ),
        Page::Qr => (
            l.text("Quick Sign in with QR", "Быстрый вход по QR-коду"),
            l.text(
                "Scan the QR code with your phone",
                "Отсканируйте QR-код телефоном",
            ),
        ),
        Page::Code => (
            l.text("Verify your number", "Подтвердите номер"),
            l.text(
                "Enter the login code sent by Telegram",
                "Введите код входа, который прислал Telegram",
            ),
        ),
        Page::Password => (
            l.text("Two-Step Verification", "Двухэтапная проверка"),
            l.text(
                "Your account has an additional cloud password",
                "Для вашего аккаунта нужен облачный пароль",
            ),
        ),
        Page::Setup => (
            l.text("Setting up your Drive", "Настройка вашего диска"),
            l.text(
                "Preparing your personal Telegram storage…",
                "Подготовка вашего хранилища Telegram…",
            ),
        ),
        Page::Unavailable => (
            l.text("Telegram unavailable", "Telegram недоступен"),
            l.text(
                "Check the connection and Telegram API settings, then reopen.",
                "Проверьте подключение и настройки Telegram API, затем откройте снова.",
            ),
        ),
    }
}

fn qr_matrix<'a>(model: &Model<'a>, slot: Rect) -> Option<&'a [Vec<bool>]> {
    if model.page != Page::Qr || !model.can_qr || model.now_unix == 0 {
        return None;
    }
    let code = model.qr?;
    let side = code.matrix.len();
    (code.expires_at > model.now_unix
        && (21..=177).contains(&side)
        && side <= slot.w.min(slot.h).max(0) as usize
        && code.matrix.iter().all(|r| r.len() == side))
    .then_some(code.matrix.as_slice())
}

fn button_text(hit: Hit, model: &Model<'_>, has_qr: bool) -> &'static str {
    let l = model.language;
    if model.busy {
        return match (hit, model.page) {
            (Hit::Submit, Page::Phone) => l.text("Sending code…", "Отправка кода…"),
            (Hit::Submit, Page::Code) => l.text("Verifying…", "Проверка…"),
            (Hit::RefreshQr, _) => l.text("Checking Telegram…", "Проверка Telegram…"),
            _ => l.text("Please wait…", "Подождите…"),
        };
    }
    match hit {
        Hit::OpenTelegram => l.text("Continue with Telegram", "Продолжить с Telegram"),
        Hit::OpenOffline => l.text("Open local Drive instead", "Открыть локальный диск"),
        Hit::Submit if model.page == Page::Phone => l.text("Next", "Далее"),
        Hit::Submit if model.page == Page::Code => l.text("Verify", "Подтвердить"),
        Hit::Submit => l.text("Sign in", "Войти"),
        Hit::RefreshQr if has_qr => l.text(
            "I scanned it — check sign-in",
            "Код отсканирован — проверить вход",
        ),
        Hit::RefreshQr => l.text("Refresh QR Code", "Обновить QR-код"),
        Hit::RetrySetup => l.text("Retry Setup", "Повторить настройку"),
        _ => "",
    }
}

unsafe fn fill(dc: HDC, r: Rect, c: u32) -> bool {
    if r.w <= 0 || r.h <= 0 {
        return false;
    }
    let brush = unsafe { CreateSolidBrush(c) };
    if brush.is_null() {
        return false;
    }
    let drawn = unsafe { FillRect(dc, &r.win(), brush) } != 0;
    unsafe { DeleteObject(brush) };
    drawn
}

unsafe fn box_fill(
    dc: HDC,
    r: Rect,
    rad: i32,
    background: u32,
    stroke: Option<u32>,
    contrast: bool,
) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    if !contrast
        && rad > 0
        && unsafe { crate::native_aa::rounded_box(dc, r.win(), rad, background, stroke) }
    {
        return;
    }
    if let Some(border) = stroke {
        unsafe {
            fill(dc, r, border);
            fill(dc, r.inset(1, 1), background);
        }
    } else {
        unsafe {
            fill(dc, r, background);
        }
    }
}

struct Fonts([HFONT; 4]);
impl Fonts {
    fn new(dpi: u32) -> Self {
        Self([
            font(dpi, 24, 600),
            font(dpi, 18, 600),
            font(dpi, 12, 600),
            font(dpi, 12, 400),
        ])
    }
}
impl Drop for Fonts {
    fn drop(&mut self) {
        for f in self.0 {
            if !f.is_null() {
                unsafe {
                    DeleteObject(f);
                }
            }
        }
    }
}

unsafe fn label(dc: HDC, r: Rect, s: &str, font: HFONT, ink: u32, center: bool, multiline: bool) {
    if r.w <= 0 || r.h <= 0 || s.is_empty() {
        return;
    }
    let s = wide(s);
    let stock = unsafe { GetStockObject(DEFAULT_GUI_FONT) };
    let old = unsafe { SelectObject(dc, if font.is_null() { stock } else { font }) };
    unsafe {
        SetBkMode(dc, TRANSPARENT as i32);
        SetTextColor(dc, ink);
    }
    let mut bounds = r.win();
    let flags = DT_NOPREFIX
        | (if center { DT_CENTER } else { DT_LEFT })
        | if multiline {
            DT_WORDBREAK | DT_EDITCONTROL
        } else {
            DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
        };
    unsafe {
        DrawTextW(
            dc,
            s.as_ptr(),
            i32::try_from(s.len().saturating_sub(1)).unwrap_or(0),
            &mut bounds,
            flags,
        );
    }
    if !old.is_null() {
        unsafe {
            SelectObject(dc, old);
        }
    }
}

unsafe fn draw_qr(dc: HDC, slot: Rect, qr: &[Vec<bool>]) {
    let n = qr.len() as i32;
    let unit = (slot.w.min(slot.h) / n).max(1);
    let side = n * unit;
    let x = slot.x + (slot.w - side) / 2;
    let y = slot.y + (slot.h - side) / 2;
    unsafe {
        fill(dc, slot, color(0xffffff));
    }
    let brush = unsafe { CreateSolidBrush(color(0x000000)) };
    if brush.is_null() {
        return;
    }
    for (row, bits) in qr.iter().enumerate() {
        let mut start = 0;
        while start < n {
            if !bits[start as usize] {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < n && bits[end as usize] {
                end += 1;
            }
            let span = Rect::new(
                x + start * unit,
                y + row as i32 * unit,
                (end - start) * unit,
                unit,
            );
            unsafe {
                FillRect(dc, &span.win(), brush);
            }
            start = end;
        }
    }
    unsafe {
        DeleteObject(brush);
    }
}

/// Paint in client coordinates using only app-owned GDI resources. The host
/// positions any native EDIT above the inset input rectangle; no text is drawn here.
pub(super) unsafe fn render(
    dc: HDC,
    l: &Layout,
    model: &Model<'_>,
    pal: Palette,
    focused: Option<Hit>,
    visual: Visual,
) -> bool {
    if dc.is_null() {
        return false;
    }
    let saved = unsafe { SaveDC(dc) };
    if saved == 0 {
        return false;
    }
    let p = |n| px(l.dpi, n);
    let lang = model.language;
    let f = Fonts::new(l.dpi);
    let fg = pal.text;
    let secondary = pal.secondary_text;
    let original_card = if pal.dark && !pal.high_contrast {
        color(0x141517)
    } else {
        pal.surface
    };
    let rail = if pal.high_contrast {
        pal.secondary
    } else if pal.dark {
        color(0x1e1f22)
    } else {
        color(0xf0f4f9)
    };
    let selected = if pal.high_contrast {
        pal.active
    } else if pal.dark {
        color(0x2c2d30)
    } else {
        color(0xffffff)
    };
    let fade = |ink| crate::theme::mix(original_card, ink, visual.alpha);
    let drawn = unsafe { fill(dc, l.client, pal.background) };
    unsafe {
        box_fill(
            dc,
            l.card,
            p(if l.compact { 16 } else { 24 }),
            original_card,
            Some(pal.border),
            pal.high_contrast,
        );
        let logo = Rect::new(l.brand.x, l.brand.y, p(36), p(36));
        if !logo_tile(dc, logo) {
            icons::draw(dc, Icon::Send, logo.win(), 24, l.dpi, pal.primary);
        }
        label(
            dc,
            Rect::new(
                logo.right() + p(8),
                l.brand.y,
                (l.brand.right() - logo.right() - p(8)).max(0),
                l.brand.h,
            ),
            "TeleDrive",
            f.0[0],
            fg,
            false,
            false,
        );
        let icon_rect = |r: Rect| Rect::new(r.x + p(6), r.y, p(24), r.h);
        let after_icon = |r: Rect| Rect::new(r.x + p(29), r.y, (r.w - p(34)).max(0), r.h);
        if let Some(proxy) = l.proxy {
            box_fill(
                dc,
                proxy,
                p(20),
                pal.secondary,
                Some(pal.border),
                pal.high_contrast,
            );
            icons::draw(
                dc,
                Icon::Globe,
                icon_rect(proxy).win(),
                14,
                l.dpi,
                pal.primary,
            );
            label(
                dc,
                after_icon(proxy),
                lang.text("Proxy", "Прокси"),
                f.0[2],
                secondary,
                false,
                false,
            );
        }
        box_fill(
            dc,
            l.language,
            p(20),
            pal.secondary,
            Some(pal.border),
            pal.high_contrast,
        );
        icons::draw(
            dc,
            Icon::Languages,
            icon_rect(l.language).win(),
            14,
            l.dpi,
            pal.primary,
        );
        label(
            dc,
            after_icon(l.language),
            lang.endonym(),
            f.0[2],
            secondary,
            false,
            false,
        );
        if let Some((bar, phone, qr)) = l.tabs {
            box_fill(dc, bar, p(20), fade(rail), None, pal.high_contrast);
            let phone_active = model.page == Page::Phone || !model.can_qr;
            let active = if phone_active { phone } else { qr };
            box_fill(dc, active, p(16), fade(selected), None, pal.high_contrast);
            for (slot, is_active, icon, name) in [
                (
                    phone,
                    phone_active,
                    Icon::Smartphone,
                    lang.text("Phone", "Телефон"),
                ),
                (
                    qr,
                    !phone_active,
                    Icon::Grid,
                    lang.text("QR Code", "QR-код"),
                ),
            ] {
                let start = slot.x + (slot.w - p(96)).max(0) / 2;
                let glyph = Rect::new(start, slot.y, p(23), slot.h);
                let ink = if is_active && pal.high_contrast {
                    pal.active_text
                } else if is_active {
                    fg
                } else {
                    secondary
                };
                icons::draw(dc, icon, glyph.win(), 14, l.dpi, fade(ink));
                label(
                    dc,
                    Rect::new(
                        glyph.right(),
                        slot.y,
                        (slot.right() - glyph.right()).max(0),
                        slot.h,
                    ),
                    name,
                    f.0[2],
                    fade(ink),
                    false,
                    false,
                );
            }
        }
        let (title, sub) = page_copy(model.page, lang);
        label(dc, l.title, title, f.0[1], fade(fg), true, false);
        label(dc, l.subtitle, sub, f.0[3], fade(secondary), true, true);
        if let (Some(r), Some(message)) = (l.feedback, model.feedback) {
            box_fill(
                dc,
                r,
                p(10),
                original_card,
                Some(pal.danger),
                pal.high_contrast,
            );
            label(
                dc,
                r.inset(p(6), p(3)),
                message.text(lang),
                f.0[3],
                pal.danger,
                false,
                true,
            );
        }
        if let (Some(r), Some(input)) = (l.label, l.native_input) {
            label(dc, r, input.kind.label(lang), f.0[2], fg, false, false);
        }
        if let Some(field) = l.field {
            box_fill(
                dc,
                field,
                p(12),
                pal.background,
                Some(pal.border),
                pal.high_contrast,
            );
        }
        let qr = l.qr.and_then(|slot| qr_matrix(model, slot));
        if let Some(slot) = l.qr {
            if let Some(matrix) = qr {
                draw_qr(dc, slot, matrix);
            } else {
                box_fill(
                    dc,
                    slot,
                    p(14),
                    pal.secondary,
                    Some(pal.border),
                    pal.high_contrast,
                );
                let glyph = Rect::new(slot.x, slot.y + p(24), slot.w, p(38));
                icons::draw(
                    dc,
                    if model.busy {
                        Icon::Loader2
                    } else {
                        Icon::Grid
                    },
                    glyph.win(),
                    24,
                    l.dpi,
                    pal.primary,
                );
                let note = if model.busy {
                    lang.text("Generating QR code…", "Создание QR-кода…")
                } else if model.qr.is_some() {
                    lang.text(
                        "QR code unavailable or expired",
                        "QR-код недоступен или истёк",
                    )
                } else {
                    lang.text("No QR code yet", "QR-код ещё не создан")
                };
                label(
                    dc,
                    Rect::new(
                        slot.x + p(5),
                        slot.y + p(67),
                        (slot.w - p(10)).max(0),
                        p(52),
                    ),
                    note,
                    f.0[3],
                    secondary,
                    true,
                    true,
                );
            }
        }
        if let Some(r) = l.hint {
            let hint = if model.page == Page::Qr {
                lang.text(
                    "Telegram → Settings → Devices → Link Desktop Device",
                    "Telegram → Настройки → Устройства → Подключить устройство",
                )
            } else {
                lang.text(
                    "Telegram delivers the code in its app first.",
                    "Сначала Telegram отправляет код в своё приложение.",
                )
            };
            label(dc, r, hint, f.0[3], fade(secondary), true, true);
        }
        if let Some((action, r)) = l.primary {
            let disabled = model.busy || (action == Hit::RefreshQr && !model.can_qr);
            box_fill(
                dc,
                r,
                p(22),
                if disabled { pal.secondary } else { pal.primary },
                None,
                pal.high_contrast,
            );
            label(
                dc,
                r.inset(p(7), 0),
                button_text(action, model, qr.is_some()),
                f.0[2],
                fade(if disabled {
                    secondary
                } else {
                    pal.primary_text
                }),
                true,
                false,
            );
        }
        if let Some(r) = l.offline {
            label(
                dc,
                r,
                button_text(Hit::OpenOffline, model, false),
                f.0[3],
                if model.busy { secondary } else { pal.primary },
                true,
                false,
            );
        }
        if let (Some(r), Some(dots)) = (l.step, visual.dots) {
            let widths =
                dots.map(|d| ((d.width_dip * l.dpi as f32) / 96.0).round().max(1.0) as i32);
            let total = widths.iter().sum::<i32>() + 2 * p(6);
            let h = p(4).max(1);
            let mut x = r.x + (r.w - total) / 2;
            for (dot, w) in dots.into_iter().zip(widths) {
                box_fill(
                    dc,
                    Rect::new(x, r.y + (r.h - h) / 2, w, h),
                    p(2).max(1),
                    dot.color(pal),
                    None,
                    pal.high_contrast,
                );
                x += w + p(6);
            }
        }
        label(
            dc,
            l.footer,
            lang.text(
                "Telegram sign-in · RE-TeleDrive",
                "Вход через Telegram · RE-TeleDrive",
            ),
            f.0[3],
            secondary,
            true,
            false,
        );
        if let Some(target) = l.targets.iter().find(|t| Some(t.hit) == focused) {
            DrawFocusRect(dc, &target.rect.inset(p(2), p(2)).win());
        }
    }
    let restored = unsafe { RestoreDC(dc, saved) } != 0;
    drawn && restored
}

// Byte-for-byte source used by upstream AuthPage at 4b381a309d4921ea194fd48a2f25a483f0f2984c:
// public/teledrive.png, blob aa3f5c5a99c28576607f54eb3e622c65737d4bc4 (repository GPL-3.0).
// This decoder accepts only the known fixed, embedded 512×512 RGBA PNG; no file path or network API.
const SOURCE_LOGO: &[u8] = include_bytes!("../../../public/teledrive.png");
const SOURCE_SIDE: usize = 512;
static LOGO: OnceLock<Option<Vec<u8>>> = OnceLock::new();
thread_local! { static TILES: RefCell<Option<(i32,Vec<u8>)>> = const { RefCell::new(None) }; }

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (a, b, c) = (i16::from(a), i16::from(b), i16::from(c));
    let p = a + b - c;
    let (da, db, dc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
    if da <= db && da <= dc {
        a as u8
    } else if db <= dc {
        b as u8
    } else {
        c as u8
    }
}
fn decode_logo() -> Option<Vec<u8>> {
    let mut bytes = SOURCE_LOGO.strip_prefix(b"\x89PNG\r\n\x1a\n")?;
    let mut idat = Vec::with_capacity(SOURCE_LOGO.len());
    let mut header = false;
    let mut ended = false;
    while bytes.len() >= 12 {
        let len = u32::from_be_bytes(bytes[..4].try_into().ok()?) as usize;
        let tag = &bytes[4..8];
        let end = 8usize.checked_add(len)?;
        let payload = bytes.get(8..end)?;
        bytes = bytes.get(end.checked_add(4)?..)?;
        match tag {
            b"IHDR" if !header => {
                if payload != [0, 0, 2, 0, 0, 0, 2, 0, 8, 6, 0, 0, 0] {
                    return None;
                }
                header = true;
            }
            b"IDAT" if header => idat.extend_from_slice(payload),
            b"IEND" if header && payload.is_empty() => {
                ended = true;
                break;
            }
            _ => {}
        }
    }
    if !ended || idat.is_empty() {
        return None;
    }
    let stride = SOURCE_SIDE * 4;
    let required = (stride + 1) * SOURCE_SIDE;
    let inflated = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(&idat, required).ok()?;
    if inflated.len() != required {
        return None;
    }
    let mut rgba = vec![0u8; stride * SOURCE_SIDE];
    for (y, line) in inflated.chunks_exact(stride + 1).enumerate() {
        let (filter, payload) = line.split_first()?;
        if *filter > 4 {
            return None;
        }
        for (x, &raw) in payload.iter().enumerate() {
            let i = y * stride + x;
            let a = if x >= 4 { rgba[i - 4] } else { 0 };
            let b = if y > 0 { rgba[i - stride] } else { 0 };
            let c = if y > 0 && x >= 4 {
                rgba[i - stride - 4]
            } else {
                0
            };
            let predict = match filter {
                0 => 0,
                1 => a,
                2 => b,
                3 => (u16::from(a) + u16::from(b)).div_euclid(2) as u8,
                4 => paeth(a, b, c),
                _ => return None,
            };
            rgba[i] = raw.wrapping_add(predict);
        }
    }
    Some(rgba)
}
fn logo_scaled(side: usize) -> Option<Vec<u8>> {
    if !(1..=256).contains(&side) {
        return None;
    }
    let rgba = LOGO.get_or_init(decode_logo).as_deref()?;
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        for x in 0..side {
            let (first_x, last_x) = (x * SOURCE_SIDE / side, (x + 1) * SOURCE_SIDE / side);
            let (first_y, last_y) = (y * SOURCE_SIDE / side, (y + 1) * SOURCE_SIDE / side);
            let n = ((last_x - first_x) * (last_y - first_y)) as u32;
            let mut sum = [0u32; 4];
            for row in first_y..last_y {
                for col in first_x..last_x {
                    let i = (row * SOURCE_SIDE + col) * 4;
                    let a = u32::from(rgba[i + 3]);
                    sum[0] += u32::from(rgba[i + 2]) * a;
                    sum[1] += u32::from(rgba[i + 1]) * a;
                    sum[2] += u32::from(rgba[i]) * a;
                    sum[3] += a;
                }
            }
            out.extend(
                sum[..3]
                    .iter()
                    .map(|&c| ((c + (255 * n) / 2) / (255 * n)) as u8),
            );
            out.push(((sum[3] + n / 2) / n) as u8);
        }
    }
    Some(out)
}

unsafe fn logo_tile(dc: HDC, r: Rect) -> bool {
    let side = r.w.min(r.h);
    if !(1..=256).contains(&side) {
        return false;
    }
    TILES.with(|cache| {
        let Ok(mut cache) = cache.try_borrow_mut() else {
            return false;
        };
        if cache.as_ref().is_none_or(|(w, _)| *w != side) {
            *cache = logo_scaled(side as usize).map(|pixels| (side, pixels));
        }
        let Some((_, tile)) = cache.as_ref() else {
            return false;
        };
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: side,
                biHeight: -side,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        unsafe {
            let src = CreateCompatibleDC(dc);
            if src.is_null() {
                return false;
            }
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(src, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            if bitmap.is_null() || bits.is_null() {
                if !bitmap.is_null() {
                    DeleteObject(bitmap);
                }
                DeleteDC(src);
                return false;
            }
            let old = SelectObject(src, bitmap);
            let success = if old.is_null() || old as isize == -1 {
                false
            } else {
                std::ptr::copy_nonoverlapping(tile.as_ptr(), bits.cast::<u8>(), tile.len());
                let mix = BLENDFUNCTION {
                    BlendOp: AC_SRC_OVER as u8,
                    BlendFlags: 0,
                    SourceConstantAlpha: 255,
                    AlphaFormat: AC_SRC_ALPHA as u8,
                };
                let result =
                    GdiAlphaBlend(dc, r.x, r.y, side, side, src, 0, 0, side, side, mix) != 0;
                SelectObject(src, old);
                result
            };
            DeleteObject(bitmap);
            DeleteDC(src);
            success
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(page: Page) -> Model<'static> {
        Model {
            page,
            language: Language::Russian,
            busy: false,
            can_proxy: true,
            can_qr: true,
            can_retry_setup: true,
            can_open_offline: false,
            qr: None,
            now_unix: 50,
            feedback: None,
        }
    }

    #[test]
    fn original_order_with_explicit_offline_extension_and_true_capability_gates() {
        assert_eq!(
            Page::for_auth(Auth::Starting, false, false),
            Some(Page::Connecting)
        );
        assert_eq!(Page::for_auth(Auth::Phone, false, false), Some(Page::Phone));
        assert_eq!(Page::for_auth(Auth::Phone, false, true), Some(Page::Qr));
        assert_eq!(Page::for_auth(Auth::Code, false, true), Some(Page::Code));
        assert_eq!(
            Page::for_auth(Auth::Password, false, true),
            Some(Page::Password)
        );
        assert_eq!(Page::for_auth(Auth::Ready, false, false), Some(Page::Setup));
        assert_eq!(Page::for_auth(Auth::Ready, true, false), None);
        let hit = |layout: &Layout, which| layout.targets().iter().any(|t| t.hit == which);
        for dpi in [96, 144, 192] {
            let client = Rect::new(0, 0, px(dpi, 756), px(dpi, 480));
            for page in [
                Page::Welcome,
                Page::Phone,
                Page::Qr,
                Page::Code,
                Page::Password,
                Page::Setup,
                Page::Unavailable,
            ] {
                let mut vm = view(page);
                vm.feedback = Some(Feedback::SignInFailed);
                let layout = Layout::new(client, dpi, &vm);
                assert!(covers(client, layout.card), "{page:?} at {dpi}");
                assert!(layout.card.bottom() <= layout.footer.y, "{page:?} at {dpi}");
                assert!(layout.targets().iter().all(|t| covers(client, t.rect)
                    && layout.hit(t.rect.x + t.rect.w / 2, t.rect.y + t.rect.h / 2)
                        == Some(t.hit)));
                assert!(!hit(&layout, Hit::OpenOffline));
                if page == Page::Password {
                    assert!(layout.input().unwrap().kind.secure());
                }
                if page == Page::Qr {
                    assert!(hit(&layout, Hit::RefreshQr));
                    assert!(layout.input().is_none());
                }
                if matches!(page, Page::Welcome | Page::Unavailable) {
                    vm.can_open_offline = true;
                    if page == Page::Unavailable {
                        assert!(!hit(&layout, Hit::OpenTelegram));
                    }
                    assert!(hit(&Layout::new(client, dpi, &vm), Hit::OpenOffline));
                }
                vm.busy = true;
                assert!(Layout::new(client, dpi, &vm).targets().is_empty());
            }
            let mut vm = view(Page::Setup);
            vm.can_retry_setup = false;
            assert!(!hit(&Layout::new(client, dpi, &vm), Hit::RetrySetup));
            let mut vm = view(Page::Phone);
            vm.can_qr = false;
            assert!(!hit(&Layout::new(client, dpi, &vm), Hit::Qr));
        }
    }

    #[test]
    fn motion_runs_only_for_new_form_subtrees_with_exact_independent_endpoints() {
        let now = Instant::now();
        let t = |ms| now + Duration::from_millis(ms);
        let mut a = AuthMotion::default();
        a.observe(Some(Page::Connecting), Some(Page::Phone), t(0), true);
        assert_eq!(a.sample(Some(Page::Phone), t(0), true).alpha, 0);
        let before = a.sample(Some(Page::Phone), t(70), true).alpha;
        a.observe(Some(Page::Phone), Some(Page::Qr), t(70), true);
        assert_eq!(a.sample(Some(Page::Qr), t(70), true).alpha, before);
        assert!(a.dots.is_none());
        let samples =
            [0, 30, 50, 100, 140, 180, 200].map(|ms| a.sample(Some(Page::Qr), t(ms), true).alpha);
        assert!(samples.windows(2).all(|p| p[0] <= p[1]));
        assert!(samples[2] > 0 && samples[2] < 100);
        assert_eq!(samples[6], 100);
        assert_eq!(a.tick(t(200), true), (true, false));
        assert!(!a.active());
        a.observe(Some(Page::Qr), Some(Page::Code), t(300), true);
        assert_eq!(a.sample(Some(Page::Code), t(300), true).alpha, 0);
        let halfway = a.sample(Some(Page::Code), t(450), true).dots.unwrap();
        assert!(halfway[1].width_dip > 6.0 && halfway[1].width_dip < 18.0);
        assert_eq!(a.sample(Some(Page::Code), t(500), true).alpha, 100);
        assert_eq!(a.tick(t(500), true), (true, true));
        assert!(a.active());
        assert_eq!(a.tick(t(600), true), (false, true));
        assert!(!a.active());
    }

    #[test]
    fn interrupted_step_uses_current_dot_geometry_and_reduced_motion_is_immediate() {
        let now = Instant::now();
        let t = |ms| now + Duration::from_millis(ms);
        let mut a = AuthMotion::default();
        a.observe(Some(Page::Phone), Some(Page::Code), t(0), true);
        let old = a.sample(Some(Page::Code), t(90), true).dots.unwrap();
        a.observe(Some(Page::Code), Some(Page::Password), t(90), true);
        let first = a.sample(Some(Page::Password), t(90), true);
        assert_eq!(first.alpha, 0);
        for (old, new) in old.into_iter().zip(first.dots.unwrap()) {
            assert!((old.width_dip - new.width_dip).abs() < 0.001);
            assert!((old.current - new.current).abs() < 0.001);
        }
        let reduced = a.sample(Some(Page::Password), t(90), false);
        assert_eq!(reduced.alpha, 100);
        assert_eq!(reduced.dots.unwrap()[2].width_dip, 18.0);
        assert_eq!(a.tick(t(91), false), (true, true));
        assert!(!a.active());
    }

    #[test]
    fn inline_submission_supports_only_existing_auth_actions() {
        assert!(
            matches!(submit(InputKind::Phone,"+998 (99) 123-45-67".into()),Ok(Action::LoginPhone(n)) if n=="+998991234567")
        );
        assert!(matches!(
            submit(InputKind::Phone, "+998 +991234567".into()),
            Err(Feedback::InvalidPhone)
        ));
        assert!(
            matches!(submit(InputKind::Code," 012345 ".into()),Ok(Action::LoginCode(n)) if n=="012345")
        );
        assert!(matches!(
            submit(InputKind::Code, "012\u{200b}34".into()),
            Err(Feedback::InvalidCode)
        ));
        assert!(
            matches!(submit(InputKind::Password,"  пароль! ".into()),Ok(Action::LoginPassword(n)) if n=="  пароль! ")
        );
        assert!(matches!(
            submit(InputKind::Password, "line\nsecret".into()),
            Err(Feedback::InvalidPassword)
        ));
    }

    #[test]
    fn expiry_modes_and_shape_hide_the_local_qr() {
        let local_stub = QrCode {
            matrix: vec![vec![false; 105]; 105],
            expires_at: 60,
        };
        let ragged = QrCode {
            matrix: vec![vec![false; 30]; 21],
            expires_at: 65,
        };
        let mut vm = view(Page::Qr);
        vm.qr = Some(&local_stub);
        let slot = Rect::new(0, 0, 112, 112);
        assert!(qr_matrix(&vm, slot).is_some());
        assert!(qr_matrix(&vm, Rect::new(0, 0, 100, 100)).is_none());
        vm.now_unix = 60;
        assert!(qr_matrix(&vm, slot).is_none());
        vm.now_unix = 0;
        assert!(qr_matrix(&vm, slot).is_none());
        vm.now_unix = 52;
        vm.page = Page::Phone;
        assert!(qr_matrix(&vm, slot).is_none());
        vm.page = Page::Qr;
        vm.qr = Some(&ragged);
        assert!(qr_matrix(&vm, slot).is_none());
    }

    #[test]
    fn byte_exact_upstream_logo_decodes_and_retains_transparency() {
        let rgba = decode_logo().expect("exact upstream PNG");
        assert_eq!(rgba.len(), 512 * 512 * 4);
        assert_eq!(rgba[3], 0);
        for s in [32usize, 36, 54, 72] {
            let tile = logo_scaled(s).unwrap();
            assert_eq!(tile.len(), s * s * 4);
            assert!(tile.chunks_exact(4).any(|px| px[3] == 0));
            assert!(tile.chunks_exact(4).any(|px| px[3] == 255));
            assert!(
                tile.chunks_exact(4)
                    .all(|px| px[..3].iter().all(|&v| v <= px[3]))
            );
        }
    }
}
