//! Native visual/hit-test projection of the pinned TeleDrive sign-in (`AuthPage.tsx`).
//! No transport, UI automation, session storage, raw errors, or editable text in this module.
use crate::{
    app_icon::Icon as AppIcon,
    icons::{self, Icon},
    paint::{Rect, font, px},
    state::{Action, Auth, Language, QrCode},
    theme::{Palette, color, wide},
};
use std::{
    cell::RefCell,
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Graphics::Gdi::*,
    UI::WindowsAndMessaging::{DI_NORMAL, DrawIconEx},
};

pub(super) const PRODUCT_NAME: &str = "RE-TeleDrive";
/// All native sign-in EDITs have a padded single-line viewport at this size.
pub(super) const INPUT_FONT_DIP: i32 = 18;
pub(super) const PHONE_PREFIX: &str = "+";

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
    Unconfigured,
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
    RouteUnavailable,
    ProfileUnavailable,
    SessionUnavailable,
    AppCredentialsRejected,
    InvalidConfiguration,
    ConfigurationSaveFailed,
    SignInFailed,
    StorageUnavailable,
    InvalidPhone,
    InvalidCode,
    InvalidPassword,
}
impl Feedback {
    pub(super) fn text(self, l: Language) -> &'static str {
        match self {
            Self::MissingConfiguration => l.text("Set your Telegram API ID and API hash before signing in.", "Перед входом настройте свой Telegram API ID и API hash."),
            Self::ConnectionUnavailable => l.text("Could not connect to Telegram.", "Не удалось подключиться к Telegram."),
            Self::RouteUnavailable => l.text("Could not open the configured connection route.", "Не удалось использовать настроенный способ подключения."),
            Self::ProfileUnavailable => l.text("Could not open the local Telegram profile.", "Не удалось открыть локальный профиль Telegram."),
            Self::SessionUnavailable => l.text("Could not open the saved Telegram session.", "Не удалось открыть сохранённый сеанс Telegram."),
            Self::AppCredentialsRejected => l.text("Telegram rejected the application's API ID or API hash.", "Telegram отклонил API ID или API hash приложения."),
            Self::InvalidConfiguration => l.text("Enter a numeric API ID and its 32-character API hash in the two fields.", "Введите числовой API ID и API hash из 32 символов в отдельных полях."),
            Self::ConfigurationSaveFailed => l.text("Could not save Telegram settings securely.", "Не удалось безопасно сохранить настройки Telegram."),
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
    pub can_change_phone: bool,
    pub can_retry_setup: bool,
    pub can_open_config: bool,
    pub can_retry_connection: bool,
    pub can_open_offline: bool,
    pub qr: Option<&'a QrCode>,
    /// Unix seconds, matching the existing Telegram matrix expiry contract.
    pub now_unix: u64,
    pub feedback: Option<Feedback>,
}

impl Model<'_> {
    fn visible_feedback(&self) -> Option<Feedback> {
        self.feedback.filter(|feedback| {
            !matches!(
                (self.page, feedback),
                (Page::Unconfigured, Feedback::MissingConfiguration)
                    | (Page::Unavailable, Feedback::ConnectionUnavailable)
            )
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum InputKind {
    Phone,
    Code,
    Password,
    TelegramId,
    TelegramHash,
}
impl InputKind {
    pub(super) fn secure(self) -> bool {
        matches!(self, Self::Password | Self::TelegramHash)
    }
    pub(super) fn numeric(self) -> bool {
        matches!(self, Self::Phone | Self::TelegramId)
    }
    pub(super) fn max_chars(self) -> usize {
        match self {
            Self::Phone => 15,
            Self::Code => 18,
            Self::Password => 512,
            Self::TelegramId => 10,
            Self::TelegramHash => 32,
        }
    }
    pub(super) fn cue(self, l: Language) -> &'static str {
        match self {
            Self::Phone => "1 234 567 8900",
            Self::TelegramId => l.text("Digits only", "Только цифры"),
            Self::TelegramHash => l.text("32 hex characters", "32 символа"),
            Self::Code => l.text("Code from Telegram", "Код из Telegram"),
            Self::Password => l.text("Enter your 2FA password", "Введите пароль 2FA"),
        }
    }
    pub(super) fn label(self, l: Language) -> &'static str {
        match self {
            Self::Phone => l.text(
                "Phone number (+country code)",
                "Номер телефона (+код страны)",
            ),
            Self::Code => l.text("Verification code", "Код подтверждения"),
            Self::Password => l.text("Cloud password", "Облачный пароль"),
            Self::TelegramId => "API ID",
            Self::TelegramHash => l.text("API hash (hidden)", "API hash (скрыто)"),
        }
    }
}

/// Editable international number, without its fixed '+' prefix. Used for
/// explicit paste and for final submission. Accept the usual punctuation from
/// formatted phone numbers but never strip a second or misplaced '+'.
pub(super) fn normalize_phone(value: &str) -> Option<String> {
    let max = InputKind::Phone.max_chars();
    if value.len() > 128 {
        return None;
    }
    let mut digits = String::with_capacity(max);
    let mut plus = false;
    for ch in value.chars() {
        match ch {
            '0'..='9' if digits.len() < max => digits.push(ch),
            '+' if !plus && digits.is_empty() => plus = true,
            ' ' | '\t' | '\u{a0}' | '\u{202f}' | '-' | '(' | ')' => {}
            _ => return None,
        }
    }
    (!digits.is_empty()).then_some(digits)
}

/// Build the existing real controller action. The input is never retained by
/// the view. Password input is transferred exactly, not trimmed or logged.
pub(super) fn submit(kind: InputKind, value: String) -> Result<Action, Feedback> {
    match kind {
        InputKind::Phone => {
            let number = normalize_phone(&value).ok_or(Feedback::InvalidPhone)?;
            if number.len() < 6 || number.starts_with('0') {
                return Err(Feedback::InvalidPhone);
            }
            Ok(Action::LoginPhone(format!("{PHONE_PREFIX}{number}")))
        }
        // Neither setup field may dispatch by itself, even if an old host
        // accidentally invokes the single-input path for that native EDIT.
        InputKind::TelegramId | InputKind::TelegramHash => Err(Feedback::InvalidConfiguration),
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

pub(super) fn valid_api_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= InputKind::TelegramId.max_chars()
        && id.bytes().all(|b| b.is_ascii_digit())
        && id.parse::<i32>().is_ok_and(|id| id > 0)
}

/// Both native fields are validated together. The actor's existing internal
/// format is unchanged and is never rendered or retained by this UI module.
pub(super) fn submit_setup(id: String, hash: String) -> Result<Action, Feedback> {
    if !valid_api_id(&id)
        || hash.len() != InputKind::TelegramHash.max_chars()
        || !hash.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(Feedback::InvalidConfiguration);
    }
    Ok(Action::ConfigureTelegram {
        input: format!("{id}:{hash}"),
    })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Hit {
    OpenTelegram,
    OpenOffline,
    Phone,
    Qr,
    Submit,
    RefreshQr,
    ChangePhone,
    Proxy,
    Language,
    RetrySetup,
    OpenTelegramConfig,
    RetryConnection,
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

#[derive(Clone, Copy)]
struct Field {
    label: Rect,
    border: Rect,
    prefix: Option<Rect>,
    input: Input,
}

pub(super) struct StartupWitness {
    pub brand_icon: Rect,
    pub brand_title: Rect,
    pub title: Rect,
    pub subtitle: Rect,
    pub feedback: Option<Rect>,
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
    fields: Vec<Field>,
    native_inputs: Vec<Input>,
    qr: Option<Rect>,
    hint: Option<Rect>,
    primary: Option<(Hit, Rect)>,
    secondary: Option<(Hit, Rect)>,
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
        let pad = p(if compact { 12 } else { 20 });
        let max_w = p(if client.w < p(420) { 340 } else { 390 });
        let w = (client.w - p(24)).clamp(0, max_w);
        let brand_h = p(if compact { 41 } else { 49 });
        let step_h = p(if model.page.step().is_some() {
            if compact { 17 } else { 24 }
        } else {
            0
        });
        let top = client.y + p(if compact { 48 } else { 62 });
        let bottom = client.bottom() - p(if compact { 25 } else { 30 });
        let available = (bottom - top - brand_h - step_h).max(0);
        let x = client.x + (client.w - w) / 2;
        let center = |width: i32, y: i32, h: i32| Rect::new(x + (w - width) / 2, y, width, h);
        let inner_x = x + pad;
        let inner_w = (w - 2 * pad).max(0);
        let row = |y, h| Rect::new(inner_x, y, inner_w, h);
        let mut y = pad;
        let mut focus_rows = Vec::with_capacity(6);
        let feedback = model.visible_feedback().map(|_| {
            let r = row(y, p(34));
            y += p(if compact { 38 } else { 43 });
            r
        });
        let mut tabs = None;
        if matches!(model.page, Page::Phone | Page::Qr) {
            let rail = row(y, p(35));
            let half = ((rail.w - p(8)) / 2).max(0);
            let phone = Rect::new(rail.x + p(4), rail.y + p(4), half, p(27));
            let qr = Rect::new(phone.right(), phone.y, half, phone.h);
            tabs = Some((rail, phone, qr));
            if model.page != Page::Phone {
                focus_rows.push(Target {
                    hit: Hit::Phone,
                    rect: phone,
                });
            }
            if model.can_qr && model.page != Page::Qr {
                focus_rows.push(Target {
                    hit: Hit::Qr,
                    rect: qr,
                });
            }
            y += p(if compact { 40 } else { 46 });
        }
        let title = row(y, p(25));
        y += title.h + p(2);
        let subtitle = row(
            y,
            p(match model.page {
                Page::Unconfigured => {
                    if compact {
                        39
                    } else {
                        43
                    }
                }
                Page::Unavailable => 33,
                _ => 28,
            }),
        );
        y += subtitle.h + p(if compact { 2 } else { 4 });
        let mut fields = Vec::with_capacity(2);
        let mut qr = None;
        let mut hint = None;
        let (principal, additional) = actions(model);
        let primary_h = p(if model.page == Page::Qr { 36 } else { 39 });
        let secondary_h = p(if compact { 29 } else { 34 });
        // Keep the explicit local escape at least a 30-DIP hit target
        // on short desktops too; the label itself stays the same size.
        let offline_h = p(if compact { 30 } else { 34 });
        let gap = p(if compact { 4 } else { 6 });
        let kinds: &[InputKind] = match model.page {
            Page::Phone => &[InputKind::Phone],
            Page::Code => &[InputKind::Code],
            Page::Password => &[InputKind::Password],
            Page::Unconfigured if model.can_open_config => {
                &[InputKind::TelegramId, InputKind::TelegramHash]
            }
            _ => &[],
        };
        let field_caption_h = p(if compact { 20 } else { 22 });
        // The actual Google Sans GDI line and caret are taller than its em.
        // A 60-DIP frame with safe side/vertical padding gives the intended
        // 18-DIP font room without removing compact secondary actions.
        let field_h = p(60);
        let field_block_h = field_caption_h + field_h;
        let place_field = |x, y, w, kind| {
            let border = Rect::new(x, y + field_caption_h, w, field_h);
            let mut viewport = border.inset(p(11), p(5));
            let prefix = (kind == InputKind::Phone).then(|| {
                let prefix = Rect::new(viewport.x, viewport.y, p(16), viewport.h);
                let reserved = p(23);
                viewport.x += reserved;
                viewport.w = (viewport.w - reserved).max(0);
                prefix
            });
            Field {
                label: Rect::new(x, y, w, p(20)),
                border,
                prefix,
                input: Input {
                    // The EDIT HWND is individually clipped by Win32 and kept
                    // off the rounded corners. Keep enough vertical pixels for
                    // the whole glyph plus its caret instead of a narrow strip.
                    rect: viewport,
                    kind,
                },
            }
        };
        let configuring = kinds.len() == 2;
        if configuring {
            let hint_h = p(24);
            let tail = gap
                + hint_h
                + gap
                + primary_h
                + pad
                + if additional.is_some() {
                    gap + secondary_h
                } else {
                    0
                }
                + if model.can_open_offline {
                    gap + offline_h
                } else {
                    0
                };
            // Stack at full height. On a compact window, show separate columns
            // so both EDITs and all real actions still fit above the footer.
            if y + 2 * field_block_h + gap + tail <= available {
                fields.push(place_field(inner_x, y, inner_w, InputKind::TelegramId));
                y += field_block_h + gap;
                fields.push(place_field(inner_x, y, inner_w, InputKind::TelegramHash));
            } else {
                let gutter = p(9).min(inner_w);
                let id_w = ((inner_w - gutter) / 3).min(p(110));
                fields.push(place_field(inner_x, y, id_w, InputKind::TelegramId));
                fields.push(place_field(
                    inner_x + id_w + gutter,
                    y,
                    inner_w - id_w - gutter,
                    InputKind::TelegramHash,
                ));
            }
            y += field_block_h + gap;
            hint = Some(row(y, hint_h));
            y += hint_h + gap;
        } else if let [kind] = kinds {
            fields.push(place_field(inner_x, y, inner_w, *kind));
            y += field_block_h + gap;
        } else if model.page == Page::Qr {
            // Keep the genuine actions visible at the Win32 minimum. The largest
            // square that fits the complete card is used, never a clipped link.
            let reserved = p(6)
                + p(24)
                + gap
                + primary_h
                + pad
                + if model.can_open_offline {
                    gap + offline_h
                } else {
                    0
                };
            let side = p(if compact { 112 } else { 150 })
                .min((available - y - reserved).max(0))
                .min(inner_w);
            qr = Some(center(side, y, side));
            y += side + p(6);
            hint = Some(row(y, p(24)));
            y += p(24) + gap;
        }
        let primary = principal.map(|hit| {
            let rect = row(y, primary_h);
            y += primary_h;
            if hit != Hit::RefreshQr || model.can_qr {
                focus_rows.push(Target { hit, rect });
            }
            (hit, rect)
        });
        let secondary = additional.map(|hit| {
            y += gap;
            let rect = row(y, secondary_h);
            y += secondary_h;
            focus_rows.push(Target { hit, rect });
            (hit, rect)
        });
        if kinds == [InputKind::Phone] {
            y += gap;
            let h = p(24);
            hint = Some(row(y, h));
            y += h;
        }
        let offline = model.can_open_offline.then(|| {
            y += gap;
            let rect = row(y, offline_h);
            y += offline_h;
            focus_rows.push(Target {
                hit: Hit::OpenOffline,
                rect,
            });
            rect
        });
        let card_h = y + pad;
        let group_top = top + ((available - card_h) / 2).max(0);
        let card = Rect::new(x, group_top + brand_h, w, card_h);
        let positioned = |r: Rect| Rect::new(r.x, r.y + card.y, r.w, r.h);
        let shown = |r: Rect| (covers(client, r) && r.bottom() <= bottom).then_some(r);
        let shown_body = |r| shown(positioned(r));
        let mut fields = fields
            .into_iter()
            .filter_map(|f| {
                Some(Field {
                    label: shown_body(f.label)?,
                    border: shown_body(f.border)?,
                    prefix: match f.prefix {
                        Some(rect) => Some(shown_body(rect)?),
                        None => None,
                    },
                    input: Input {
                        rect: shown_body(f.input.rect)?,
                        ..f.input
                    },
                })
            })
            .collect::<Vec<_>>();
        // Don't show or submit a half form if an externally resized client is
        // ever smaller than the application's supported minimum window.
        let complete_form = fields.len() == kinds.len();
        if !complete_form {
            fields.clear();
        }
        let native_inputs = fields.iter().map(|f| f.input).collect();

        let proxy = if model.can_proxy && client.w >= p(330) {
            Some(Rect::new(
                client.right() - p(257),
                client.y + p(12),
                p(100),
                p(34),
            ))
        } else {
            None
        };
        let language = Rect::new(client.right() - p(144), client.y + p(12), p(132), p(34));
        let mut targets = Vec::with_capacity(8);
        if !model.busy {
            if let Some(rect) = proxy.filter(|r| covers(client, *r)) {
                targets.push(Target {
                    hit: Hit::Proxy,
                    rect,
                });
            }
            if covers(client, language) {
                targets.push(Target {
                    hit: Hit::Language,
                    rect: language,
                });
            }
            targets.extend(focus_rows.into_iter().filter_map(|mut target| {
                target.rect = shown(positioned(target.rect))?;
                (target.hit != Hit::Submit || complete_form).then_some(target)
            }));
        }
        let show_action = |(hit, r)| {
            let rect = shown_body(r)?;
            (hit != Hit::Submit || complete_form).then_some((hit, rect))
        };
        Self {
            client,
            dpi,
            compact,
            brand: center(p(202).min(w), group_top, p(37)),
            card,
            title: positioned(title),
            subtitle: positioned(subtitle),
            tabs: tabs.map(|(r, a, b)| (positioned(r), positioned(a), positioned(b))),
            feedback: feedback.and_then(shown_body),
            fields,
            native_inputs,
            qr: qr.and_then(shown_body),
            hint: hint.and_then(shown_body),
            primary: primary.and_then(show_action),
            secondary: secondary.and_then(show_action),
            offline: offline.and_then(shown_body),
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
    pub(super) fn startup_witness(&self) -> StartupWitness {
        let size = px(self.dpi, 36).clamp(1, 256).min(self.brand.w);
        let logo = Rect::new(
            self.brand.x,
            self.brand.y + (self.brand.h - size).max(0) / 2,
            size,
            size,
        );
        let text_x = logo.right() + px(self.dpi, 8);
        StartupWitness {
            brand_icon: logo,
            brand_title: Rect::new(
                text_x,
                self.brand.y,
                (self.brand.right() - text_x).max(0),
                self.brand.h,
            ),
            title: self.title,
            subtitle: self.subtitle,
            feedback: self.feedback,
        }
    }
    pub(super) fn hit(&self, x: i32, y: i32) -> Option<Hit> {
        self.targets
            .iter()
            .find(|t| t.rect.contains(x, y))
            .map(|t| t.hit)
    }
    pub(super) fn input(&self) -> Option<Input> {
        self.inputs().first().copied()
    }
    pub(super) fn inputs(&self) -> &[Input] {
        &self.native_inputs
    }
    pub(super) fn phone_prefix(&self) -> Option<Rect> {
        self.fields.iter().find_map(|field| field.prefix)
    }
    pub(super) fn field_border(&self, kind: InputKind) -> Option<Rect> {
        self.fields
            .iter()
            .find(|field| field.input.kind == kind)
            .map(|field| field.border)
    }
    pub(super) fn field_hit(&self, x: i32, y: i32) -> Option<InputKind> {
        self.fields
            .iter()
            .find(|field| field.border.contains(x, y))
            .map(|field| field.input.kind)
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

fn actions(model: &Model<'_>) -> (Option<Hit>, Option<Hit>) {
    let retry = model.can_retry_connection.then_some(Hit::RetryConnection);
    let config = model.can_open_config.then_some(Hit::OpenTelegramConfig);
    match model.page {
        Page::Welcome => (Some(Hit::OpenTelegram), None),
        Page::Phone | Page::Password => (Some(Hit::Submit), None),
        Page::Code => (
            Some(Hit::Submit),
            model.can_change_phone.then_some(Hit::ChangePhone),
        ),
        Page::Qr => (Some(Hit::RefreshQr), None),
        Page::Setup => (model.can_retry_setup.then_some(Hit::RetrySetup), None),
        Page::Unconfigured => (config.map(|_| Hit::Submit).or(retry), config.and(retry)),
        Page::Unavailable => (retry.or(config), retry.and(config)),
        Page::Connecting => (None, None),
    }
}

pub(super) fn page_copy(page: Page, l: Language) -> (&'static str, &'static str) {
    match page {
        Page::Welcome => (
            l.text("Sign in", "Вход"),
            l.text(
                "An unofficial app for your Telegram storage",
                "Неофициальное приложение для вашего хранилища Telegram",
            ),
        ),
        Page::Connecting => (
            l.text("Opening RE-TeleDrive…", "Загрузка RE-TeleDrive…"),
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
        Page::Unconfigured => (
            l.text("Set up the Telegram API", "Настройка Telegram API"),
            l.text(
                "Register your own Telegram app at my.telegram.org and enter its API ID and API hash.",
                "Зарегистрируйте своё приложение на my.telegram.org и введите его API ID и API hash.",
            ),
        ),
        Page::Unavailable => (
            l.text(
                "Could not connect to Telegram",
                "Не удалось подключиться к Telegram",
            ),
            l.text(
                "The connection was not opened. You can try again.",
                "Соединение не установлено. Попробуйте подключиться снова.",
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

pub(super) fn button_text(hit: Hit, model: &Model<'_>, has_qr: bool) -> &'static str {
    let l = model.language;
    if model.busy {
        return match (hit, model.page) {
            (Hit::Submit, Page::Phone) => l.text("Sending code…", "Отправка кода…"),
            (Hit::Submit, Page::Code) => l.text("Verifying…", "Проверка…"),
            (Hit::Submit, Page::Unconfigured) => l.text("Saving securely…", "Сохранение…"),
            (Hit::RefreshQr, _) => l.text("Checking Telegram…", "Проверка Telegram…"),
            _ => l.text("Please wait…", "Подождите…"),
        };
    }
    match hit {
        Hit::OpenTelegram => l.text("Continue with Telegram", "Продолжить с Telegram"),
        Hit::OpenOffline => l.text("Open local Drive instead", "Открыть локальный диск"),
        Hit::Submit if model.page == Page::Phone => l.text("Next", "Далее"),
        Hit::Submit if model.page == Page::Code => l.text("Verify", "Подтвердить"),
        Hit::Submit if model.page == Page::Unconfigured => {
            l.text("Save credentials", "Сохранить данные")
        }
        Hit::Submit => l.text("Sign in", "Войти"),
        Hit::RefreshQr if has_qr => l.text(
            "I scanned it — check sign-in",
            "Код отсканирован — проверить вход",
        ),
        Hit::RefreshQr => l.text("Refresh QR Code", "Обновить QR-код"),
        Hit::RetrySetup => l.text("Retry Setup", "Повторить настройку"),
        _ => action_text(hit, l, model.page),
    }
}

fn action_text(hit: Hit, l: Language, page: Page) -> &'static str {
    match hit {
        Hit::OpenTelegramConfig => l.text("Open configuration", "Открыть конфигурацию"),
        Hit::ChangePhone => l.text("Change number", "Изменить номер"),
        Hit::RetryConnection if page == Page::Unconfigured => {
            l.text("Check again", "Проверить снова")
        }
        Hit::RetryConnection => l.text("Retry", "Повторить"),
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
        let branding = l.startup_witness();
        logo_tile(dc, branding.brand_icon);
        label(
            dc,
            branding.brand_title,
            PRODUCT_NAME,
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
        label(dc, branding.title, title, f.0[1], fade(fg), true, false);
        label(
            dc,
            branding.subtitle,
            sub,
            f.0[3],
            fade(secondary),
            true,
            true,
        );
        if let (Some(r), Some(message)) = (branding.feedback, model.visible_feedback()) {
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
        for field in &l.fields {
            label(
                dc,
                field.label,
                field.input.kind.label(lang),
                f.0[2],
                fg,
                false,
                false,
            );
            box_fill(
                dc,
                field.border,
                p(12),
                pal.background,
                Some(pal.border),
                pal.high_contrast,
            );
        }
        if let Some(prefix) = l.phone_prefix() {
            label(
                dc,
                prefix,
                PHONE_PREFIX,
                f.0[1],
                if model.busy { secondary } else { fg },
                true,
                false,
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
                let glyph = Rect::new(slot.x, slot.y + p(8), slot.w, p(38).min(slot.h));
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
                        slot.y + p(49),
                        (slot.w - p(10)).max(0),
                        (slot.h - p(52)).max(0),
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
            } else if model.page == Page::Unconfigured {
                lang.text(
                    "Do not enter a login code or password here.",
                    "Не вводите сюда код входа или пароль.",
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
        if let Some((action, r)) = l.secondary {
            box_fill(
                dc,
                r,
                p(14),
                original_card,
                Some(pal.border),
                pal.high_contrast,
            );
            label(
                dc,
                r.inset(p(7), 0),
                action_text(action, lang, model.page),
                f.0[2],
                if model.busy { secondary } else { fg },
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

// Exactly the Windows application resource installed for the caption/taskbar,
// not the original upstream PNG or any substituted logo. The thread-local
// cache owns one HICON; Windows composites its true alpha with DI_NORMAL.
thread_local! {
    static APP_LOGO: RefCell<Option<(i32, Option<AppIcon>)>> = const { RefCell::new(None) };
}

unsafe fn logo_tile(dc: HDC, slot: Rect) {
    let side = slot.w.min(slot.h);
    if !(1..=256).contains(&side) {
        return;
    }
    APP_LOGO.with(|cache| {
        let Ok(mut cache) = cache.try_borrow_mut() else {
            return;
        };
        if cache.as_ref().is_none_or(|(size, _)| *size != side) {
            *cache = Some((side, AppIcon::load_exact(side)));
        }
        if let Some((_, Some(icon))) = cache.as_ref() {
            unsafe {
                DrawIconEx(
                    dc,
                    slot.x,
                    slot.y,
                    icon.handle(),
                    side,
                    side,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
            }
        }
    });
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
            can_change_phone: true,
            can_retry_setup: true,
            can_open_config: true,
            can_retry_connection: true,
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
                Page::Connecting,
                Page::Phone,
                Page::Qr,
                Page::Code,
                Page::Password,
                Page::Setup,
                Page::Unconfigured,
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
                vm.can_open_offline = true;
                let layout = Layout::new(client, dpi, &vm);
                assert!(layout.card.bottom() <= layout.footer.y, "{page:?} at {dpi}");
                assert!(hit(&layout, Hit::OpenOffline), "{page:?} at {dpi}");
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
    fn fixed_prefix_is_not_in_number_editor_and_change_number_is_code_only() {
        for dpi in [96, 120, 144, 192] {
            let p = |n| px(dpi, n);
            let client = Rect::new(3, 7, p(756), p(480));
            let mut vm = view(Page::Phone);
            vm.can_open_offline = true;
            vm.feedback = Some(Feedback::InvalidPhone);
            let phone = Layout::new(client, dpi, &vm);
            let prefix = phone.phone_prefix().expect("visible fixed leading '+'");
            let editor = phone.input().expect("separate native phone EDIT");
            let border = phone.field_border(InputKind::Phone).unwrap();
            assert!(covers(border.inset(p(9), p(5)), prefix));
            assert!(covers(border.inset(p(9), p(5)), editor.rect));
            assert!(prefix.right() < editor.rect.x);
            assert!(editor.rect.h >= p(INPUT_FONT_DIP + 10));
            assert_eq!(phone.field_hit(prefix.x, prefix.y), Some(InputKind::Phone));
            assert!(editor.kind.numeric() && !editor.kind.secure());
            assert!(!editor.kind.cue(vm.language).contains(PHONE_PREFIX));
            assert!(!phone.targets().iter().any(|t| t.hit == Hit::ChangePhone));

            vm.page = Page::Code;
            vm.feedback = Some(Feedback::InvalidCode);
            let code = Layout::new(client, dpi, &vm);
            assert!(code.phone_prefix().is_none());
            assert_eq!(code.input().unwrap().kind, InputKind::Code);
            let submit = code
                .targets()
                .iter()
                .find(|t| t.hit == Hit::Submit)
                .unwrap();
            let change = code
                .targets()
                .iter()
                .find(|t| t.hit == Hit::ChangePhone)
                .unwrap();
            assert!(submit.rect.bottom() < change.rect.y);
            assert!(covers(client, change.rect) && change.rect.bottom() < code.footer.y);
            assert_eq!(
                code.hit(change.rect.x + p(2), change.rect.y + p(2)),
                Some(Hit::ChangePhone)
            );
            assert_eq!(button_text(Hit::ChangePhone, &vm, false), "Изменить номер");
            vm.busy = true;
            assert!(Layout::new(client, dpi, &vm).targets().is_empty());
            vm.busy = false;
            vm.can_change_phone = false;
            assert!(
                !Layout::new(client, dpi, &vm)
                    .targets()
                    .iter()
                    .any(|t| t.hit == Hit::ChangePhone)
            );
        }
    }

    #[test]
    fn formatted_phone_paste_normalizes_without_changing_validation() {
        for source in [
            "1234567890",
            "+1 (234) 567-890",
            " (+1)\u{a0}234 567\u{202f}890 ",
        ] {
            assert_eq!(normalize_phone(source).as_deref(), Some("1234567890"));
            assert!(
                matches!(submit(InputKind::Phone, source.into()), Ok(Action::LoginPhone(n)) if n == "+1234567890")
            );
        }
        for source in [
            "",
            "+",
            "++123456",
            "12+3456",
            "+123x456",
            "+١٢٣٤٥٦",
            "+1234567890123456",
        ] {
            assert!(normalize_phone(source).is_none());
            assert!(matches!(
                submit(InputKind::Phone, source.into()),
                Err(Feedback::InvalidPhone)
            ));
        }
        for editable_but_incomplete in ["1", "+12345", "0123456"] {
            assert!(normalize_phone(editable_but_incomplete).is_some());
            assert!(matches!(
                submit(InputKind::Phone, editable_but_incomplete.into()),
                Err(Feedback::InvalidPhone)
            ));
        }
        assert!(matches!(
            submit(InputKind::Phone, "123456789012345".into()),
            Ok(Action::LoginPhone(n)) if n == "+123456789012345"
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
    fn api_configuration_only_builds_explicit_action_for_strict_fields() {
        let synthetic_hash = "aB".repeat(16);
        let pair = format!("1234:{synthetic_hash}");
        assert!(matches!(
            submit_setup("1234".into(), synthetic_hash.clone()),
            Ok(Action::ConfigureTelegram { input }) if input == pair
        ));
        assert!(matches!(
            submit_setup(i32::MAX.to_string(), synthetic_hash.clone()),
            Ok(Action::ConfigureTelegram { .. })
        ));
        for id in ["0", "-1", "+7", "2147483648", " 1234", "1234 ", "١٢", ""] {
            assert!(matches!(
                submit_setup(id.into(), synthetic_hash.clone()),
                Err(Feedback::InvalidConfiguration)
            ));
        }
        for hash in [
            format!("{synthetic_hash} "),
            format!("{synthetic_hash}é"),
            "z".repeat(32),
            "a".repeat(31),
            "a".repeat(33),
            String::new(),
        ] {
            assert!(matches!(
                submit_setup("1234".into(), hash),
                Err(Feedback::InvalidConfiguration)
            ));
        }
        assert!(matches!(
            submit(InputKind::TelegramId, "1234".into()),
            Err(Feedback::InvalidConfiguration)
        ));
        assert!(matches!(
            submit(InputKind::TelegramHash, synthetic_hash),
            Err(Feedback::InvalidConfiguration)
        ));
    }

    #[test]
    fn api_fields_never_overlap_and_leave_padded_native_glyph_space_at_each_dpi() {
        let mut vm = view(Page::Unconfigured);
        vm.feedback = Some(Feedback::InvalidConfiguration);
        vm.can_open_offline = true;
        for dpi in [96, 120, 144, 192] {
            for (w, h, stacked) in [(340, 464, false), (756, 480, false), (1024, 720, true)] {
                let p = |n| px(dpi, n);
                let layout = Layout::new(Rect::new(3, 7, p(w), p(h)), dpi, &vm);
                assert_eq!(layout.inputs().len(), 2, "{w}x{h}, {dpi} dpi");
                let [id, hash] = layout.inputs() else {
                    unreachable!()
                };
                assert_eq!(
                    (id.kind, hash.kind),
                    (InputKind::TelegramId, InputKind::TelegramHash)
                );
                assert!(!id.kind.secure() && id.kind.numeric());
                assert!(hash.kind.secure() && !hash.kind.numeric());
                assert_eq!(id.kind.max_chars(), 10);
                assert_eq!(hash.kind.max_chars(), 32);
                assert_eq!(layout.input(), Some(*id));
                if stacked {
                    assert!(layout.fields[0].border.bottom() < layout.fields[1].label.y);
                } else {
                    assert_eq!(id.rect.y, hash.rect.y);
                    assert!(layout.fields[0].border.right() < layout.fields[1].border.x);
                    assert!(hash.rect.w > id.rect.w);
                }
                for field in &layout.fields {
                    assert!(covers(layout.card, field.border));
                    assert!(covers(field.border.inset(p(9), p(5)), field.input.rect));
                    assert!(field.input.rect.h >= p(INPUT_FONT_DIP + 11));
                    assert!(field.label.bottom() <= field.border.y);
                }
                for target in [Hit::Submit, Hit::RetryConnection, Hit::OpenOffline] {
                    assert!(
                        layout.targets().iter().any(|x| x.hit == target),
                        "{target:?}, {w}×{h}, {dpi}"
                    );
                }
                assert!(layout.card.bottom() <= layout.footer.y);
            }
        }
        let tiny = Layout::new(Rect::new(0, 0, 130, 245), 96, &vm);
        assert!(tiny.inputs().is_empty());
        assert!(!tiny.targets().iter().any(|x| x.hit == Hit::Submit));
    }

    #[test]
    fn compact_local_drive_has_thirty_dip_hit_height_in_each_pre_auth_view() {
        for dpi in [96, 144, 192] {
            let client = Rect::new(0, 0, px(dpi, 756), px(dpi, 480));
            for page in [
                Page::Welcome,
                Page::Unconfigured,
                Page::Unavailable,
                Page::Phone,
                Page::Qr,
            ] {
                let mut model = view(page);
                model.can_open_offline = true;
                let layout = Layout::new(client, dpi, &model);
                let target = layout
                    .targets()
                    .iter()
                    .find(|t| t.hit == Hit::OpenOffline)
                    .expect("compact explicit local target");
                assert!(covers(client, target.rect));
                assert!(target.rect.h >= px(dpi, 30));
            }
        }
    }

    #[test]
    fn recovery_distinguishes_unconfigured_from_connection_and_respects_gates() {
        for (page, duplicate, first, second) in [
            (
                Page::Unconfigured,
                Feedback::MissingConfiguration,
                Hit::Submit,
                Hit::RetryConnection,
            ),
            (
                Page::Unavailable,
                Feedback::ConnectionUnavailable,
                Hit::RetryConnection,
                Hit::OpenTelegramConfig,
            ),
        ] {
            for dpi in [96, 144, 192] {
                let client = Rect::new(0, 0, px(dpi, 340), px(dpi, 464));
                let mut vm = view(page);
                vm.feedback = Some(duplicate);
                vm.can_open_offline = true;
                let title = page_copy(page, vm.language).0;
                assert_eq!(
                    title,
                    if page == Page::Unconfigured {
                        "Настройка Telegram API"
                    } else {
                        "Не удалось подключиться к Telegram"
                    }
                );
                let layout = Layout::new(client, dpi, &vm);
                if page == Page::Unconfigured {
                    let [id, hash] = layout.inputs() else {
                        panic!("native credential pair")
                    };
                    assert_eq!(id.kind, InputKind::TelegramId);
                    assert_eq!(hash.kind, InputKind::TelegramHash);
                    assert!(!id.kind.secure());
                    assert!(hash.kind.secure());
                    assert!(
                        !layout
                            .targets()
                            .iter()
                            .any(|target| target.hit == Hit::OpenTelegramConfig)
                    );
                } else {
                    assert!(layout.input().is_none());
                }
                assert!(layout.feedback.is_none());
                assert_eq!(layout.primary.unwrap().0, first);
                assert_eq!(layout.secondary.unwrap().0, second);
                assert!(layout.card.bottom() <= layout.footer.y);
                assert!(layout.targets().ends_with(&[
                    Target {
                        hit: first,
                        rect: layout.primary.unwrap().1
                    },
                    Target {
                        hit: second,
                        rect: layout.secondary.unwrap().1
                    },
                    Target {
                        hit: Hit::OpenOffline,
                        rect: layout.offline.unwrap()
                    },
                ]));
                let source = layout.startup_witness();
                assert!(covers(client, source.brand_icon));
                assert_eq!(source.brand_icon.w, px(dpi, 36));
                assert!(source.brand_title.x > source.brand_icon.right());
                assert!(source.brand_title.w >= px(dpi, 145));
                assert!(covers(layout.card, source.title));
                assert!(covers(layout.card, source.subtitle));

                vm.can_proxy = false;
                vm.can_open_config = false;
                vm.can_retry_connection = false;
                vm.can_open_offline = false;
                vm.feedback = Some(Feedback::SignInFailed);
                let layout = Layout::new(client, dpi, &vm);
                assert!(layout.primary.is_none() && layout.secondary.is_none());
                assert!(layout.input().is_none());
                assert!(layout.feedback.is_some());
                assert_eq!(
                    layout.targets().iter().map(|t| t.hit).collect::<Vec<_>>(),
                    [Hit::Language]
                );
                vm.can_retry_connection = true;
                assert_eq!(
                    Layout::new(client, dpi, &vm).primary.unwrap().0,
                    Hit::RetryConnection
                );
                vm.can_open_config = true;
                vm.busy = true;
                assert!(Layout::new(client, dpi, &vm).targets().is_empty());
            }
        }
        assert_eq!(PRODUCT_NAME, "RE-TeleDrive");
    }
}
