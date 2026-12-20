// SPDX-License-Identifier: GPL-3.0-only
//! Packaged HWND witnesses for the explicit local Drive choice and safe
//! synthetic ordinary Telegram startup. No credentials, paths or images are read
//! or saved by these witnesses; the auth fixture has no real network.
use super::window_welcome::{Hit as WelcomeHit, Page};
use super::*;
use crate::state::{LoginIssue, LoginStartupCase};
use serde_json::{Value, json};
use windows_sys::Win32::Foundation::COLORREF;

const TIMEOUT: Duration = Duration::from_secs(10);
const QUIET_AFTER_DRIVE: Duration = Duration::from_millis(150);
const MAX_PROBE_PIXELS: usize = 512 * 160;

#[derive(Default)]
enum Phase {
    #[default]
    Landing,
    Drive {
        original: HWND,
        landing: Value,
        continued_since: Option<Instant>,
    },
    Done,
}

pub(super) struct WelcomeSmoke {
    started: Instant,
    phase: Phase,
}
impl WelcomeSmoke {
    pub(super) fn new() -> Self {
        Self {
            started: Instant::now(),
            phase: Phase::Landing,
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        landing_endpaint: bool,
        drive_brand_endpaint: bool,
    ) -> Result<Option<Value>, String> {
        use crate::state::Mode;
        let frame = s.ctl.snapshot();
        let live_auth_permitted = frame.mode.is_telegram()
            || matches!(frame.auth, Auth::Phone | Auth::Code | Auth::Password)
            || frame.permits("login_qr")
            || frame.qr.is_some();
        if s.smoke || frame.mode != Mode::Offline || live_auth_permitted || IsWindow(h) == 0 {
            return Err("Welcome proof requires a normal packaged, offline-only HWND.".into());
        }
        if self.started.elapsed() >= TIMEOUT {
            let phase = match self.phase {
                Phase::Landing => "awaiting actual Welcome paint",
                Phase::Drive { .. } => "awaiting actual continued Drive paint",
                Phase::Done => "already complete",
            };
            return Err(format!(
                "Native Welcome proof timed out ({phase}; ready={}, landing EndPaint={landing_endpaint}, Drive brand EndPaint={drive_brand_endpaint}, last landing client/damage/drawn/controls={:?}).",
                frame.ready && frame.catalog_loaded,
                s.welcome_probe_last_paint
            ));
        }
        if IsWindowVisible(h) == 0
            || IsIconic(h) != 0
            || !frame.ready
            || !frame.catalog_loaded
            || frame.auth != Auth::Ready
            || frame.busy
            || s.ctl.has_pending()
        {
            return Ok(None);
        }
        // Reject accidentally running against a populated or external account.
        if frame.scope != Scope::Drive
            || !frame.rows.is_empty()
            || !frame.folders.is_empty()
            || !frame.selected.is_empty()
            || frame.usage_bytes != 0
            || frame.transfer_notice.is_some()
            || frame.breadcrumbs.last().is_none_or(|last| last.path != "/")
        {
            return Err(
                "Welcome proof expected an unchanged empty, isolated local catalog.".into(),
            );
        }
        // This projection is not a sign-in step. The real credential EDIT
        // should not even exist; do not read any text out of an EDIT.
        if !s.welcome.editor_handle().is_null() {
            return Err("An auth EDIT was created on the offline continuation path.".into());
        }

        match &mut self.phase {
            Phase::Landing => {
                if !s.welcome_landing
                    || !s.mode_navigation
                    || !s.welcome_visible()
                    || !s.welcome_model().is_some_and(|m| {
                        m.page == Page::Welcome && !m.busy && m.can_open_offline && m.qr.is_none()
                    })
                {
                    return Err("The disposable offline Welcome panel was not presented.".into());
                }
                if !landing_endpaint
                    || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
                    || GetUpdateRect(h, null_mut(), 0) != 0
                {
                    // Verify the final text palette, not a genuine intermediate
                    // opacity on the neighboring Telegram CTA.
                    return Ok(None);
                }
                if s.edit.is_null() || IsWindowVisible(s.edit) != 0 {
                    return Err("The real Drive Search EDIT was not hidden by Welcome.".into());
                }
                let layout = s
                    .welcome_layout(h)
                    .ok_or("The live Welcome viewport did not realize its layout.")?;
                let mut client = RECT::default();
                if GetClientRect(h, &mut client) == 0 {
                    return Err("Could not obtain the Welcome HWND client bounds.".into());
                }
                let client = Rect::from_win(client);
                let offline = target(&layout, client, WelcomeHit::OpenOffline)?;
                let telegram = target(&layout, client, WelcomeHit::OpenTelegram)?;
                let language = target(&layout, client, WelcomeHit::Language)?;
                if layout.input().is_some()
                    || !separated(offline, telegram)
                    || !separated(offline, language)
                    || offline.y < telegram.bottom()
                    || layout.targets().iter().any(|t| {
                        matches!(
                            t.hit,
                            WelcomeHit::Phone
                                | WelcomeHit::Qr
                                | WelcomeHit::Submit
                                | WelcomeHit::RefreshQr
                                | WelcomeHit::RetrySetup
                        )
                    })
                {
                    return Err("A Welcome target overlaps or exposes a sign-in action.".into());
                }
                let dpi = effective_dpi(h, s.depth);
                if offline.w < paint::px(dpi, 110)
                    || offline.h < paint::px(dpi, 24)
                    || client.w < paint::px(dpi, 450)
                {
                    return Err(format!(
                        "The real local continuation target is clipped or too small: {offline:?}, client {client:?}, DPI {dpi}."
                    ));
                }
                let lang = s
                    .welcome_model()
                    .ok_or("Missing live Welcome label locale.")?
                    .language;
                let landing = verify_landing(h, client, offline, telegram, s.colors, dpi, lang)?;
                let (x, y) = midpoint(offline);
                post_local_click(h, x, y)?;
                self.phase = Phase::Drive {
                    original: h,
                    landing,
                    continued_since: None,
                };
                Ok(None)
            }
            Phase::Drive {
                original,
                landing,
                continued_since,
            } => {
                if *original != h {
                    return Err("The local Welcome choice replaced the original HWND.".into());
                }
                if !drive_brand_endpaint || s.welcome_visible() || s.welcome_landing {
                    *continued_since = None;
                    return Ok(None);
                }
                let layout = s.layout(h);
                let edit = child_rect(h, s.edit)
                    .filter(|r| *r == layout.edit())
                    .ok_or("Continuing Drive did not lay out its real Search EDIT.")?;
                if IsWindowVisible(s.edit) == 0 || !inside(layout.search, edit) {
                    return Err("Continuing Drive did not expose its real Search EDIT.".into());
                }
                if continued_since.get_or_insert_with(Instant::now).elapsed() < QUIET_AFTER_DRIVE {
                    return Ok(None);
                }
                let brand = verify_drive_header(h, layout, s.colors)?;
                let report = json!({
                    "schema": 1,
                    "status": "passed",
                    "phase": "offline_drive",
                    "ordinary_packaged_launch": true,
                    "same_hwnd": true,
                    "landing_end_paint": true,
                    "continued_drive_end_paint": true,
                    "open_offline_clicks": 1,
                    "auth_edit_visible": false,
                    "search_edit_visible": true,
                    "live_auth_permitted": false,
                    "drive_offline_ready": true,
                    "isolation": "offline_empty_catalog",
                    "catalog_unchanged": true,
                    "theme": if s.colors.dark { "dark" } else { "light" },
                    "dpi": layout.dpi,
                    "landing_pixels": landing,
                    "drive_brand_pixels": brand,
                });
                self.phase = Phase::Done;
                Ok(Some(report))
            }
            Phase::Done => Ok(None),
        }
    }
}

const LOGIN_TIMEOUT: Duration = Duration::from_secs(35);

const fn login_terminal(case: LoginStartupCase) -> (Page, Auth, Option<LoginIssue>, u64) {
    match case {
        LoginStartupCase::MissingConfigFresh => (
            Page::Unconfigured,
            Auth::Unavailable,
            Some(LoginIssue::MissingConfiguration),
            0,
        ),
        LoginStartupCase::InvalidConfigExistingLocal => (
            Page::Unconfigured,
            Auth::Unavailable,
            Some(LoginIssue::InvalidConfiguration),
            0,
        ),
        LoginStartupCase::TransportFailureRetry => (
            Page::Unavailable,
            Auth::Unavailable,
            Some(LoginIssue::ConnectionUnavailable),
            1,
        ),
        LoginStartupCase::PhoneReady => (Page::Phone, Auth::Phone, None, 1),
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct LoginPaint {
    pub(super) page: Page,
    pub(super) serial: u64,
}

impl LoginPaint {
    fn proves(self, page: Page, after_serial: u64) -> bool {
        self.page == page && self.serial > after_serial
    }
}

struct RetryWitness {
    initial: LoginPaint,
    attempt: u64,
    first_pixels: Value,
    connecting_paint: Option<u64>,
}

pub(super) struct LoginStartupSmoke {
    case: LoginStartupCase,
    started: Instant,
    hwnd: Option<HWND>,
    retry: Option<RetryWitness>,
}

impl LoginStartupSmoke {
    pub(super) fn new(case: LoginStartupCase) -> Self {
        Self {
            case,
            started: Instant::now(),
            hwnd: None,
            retry: None,
        }
    }

    pub(super) unsafe fn advance(
        &mut self,
        h: HWND,
        s: &State,
        painted: Option<LoginPaint>,
    ) -> Result<Option<Value>, String> {
        use crate::state::Mode;
        let frame = s.ctl.snapshot();
        if s.smoke
            || frame.mode != Mode::TelegramReadOnly
            || !s.mode_navigation
            || s.welcome_landing
            || IsWindow(h) == 0
        {
            return Err("Login startup proof must use the ordinary read-only Telegram choice, not the legacy chooser, a forced mode or a live account.".into());
        }
        if *self.hwnd.get_or_insert(h) != h {
            return Err("The ordinary startup or retry replaced the original Win32 HWND.".into());
        }
        if self.started.elapsed() >= LOGIN_TIMEOUT {
            return Err(format!(
                "Login proof {} timed out: auth={:?}, typed issue={:?}, attempt={}, painted={painted:?}, retry posted={}.",
                self.case.label(),
                frame.auth,
                frame.login_issue,
                frame.login_attempt,
                self.retry.is_some()
            ));
        }
        if frame.ready
            || frame.catalog_loaded
            || frame.qr.is_some()
            || !frame.rows.is_empty()
            || !frame.folders.is_empty()
            || frame.transfer_notice.is_some()
            || !matches!(frame.auth, Auth::Starting | Auth::Unavailable | Auth::Phone)
        {
            return Err("The isolated login proof unexpectedly exposed account/catalog data or a credential challenge.".into());
        }
        let Some(model) = s.welcome_model() else {
            return Err("Ordinary startup did not remain on the native Telegram panel.".into());
        };
        if model.page == Page::Welcome {
            return Err("Ordinary startup presented the obsolete mode chooser.".into());
        }
        if IsWindowVisible(h) == 0 || IsIconic(h) != 0 || painted.is_none() {
            return Ok(None);
        }
        if s.edit.is_null() || IsWindowVisible(s.edit) != 0 {
            return Err(
                "The Drive Search EDIT appeared over the real Telegram login panel.".into(),
            );
        }
        let painted = painted.unwrap();
        let (page, auth, issue, first_attempts) = login_terminal(self.case);
        if let Some(retry) = self.retry.as_mut()
            && painted.proves(Page::Connecting, retry.initial.serial)
        {
            retry.connecting_paint = Some(painted.serial);
        }
        let attempts = first_attempts + u64::from(self.retry.is_some());
        if model.page == Page::Connecting
            || frame.auth == Auth::Starting
            || frame.busy
            || s.ctl.has_pending()
            || s.frame_clock.roles() & welcome_host::WELCOME_MOTION != 0
            || GetUpdateRect(h, null_mut(), 0) != 0
        {
            return Ok(None);
        }
        // PostMessage queues each half separately. The observer is also
        // called between down and up, while the first failure is still valid.
        if let Some(retry) = self.retry.as_ref()
            && frame.login_attempt == retry.attempt
            && frame.auth == auth
            && model.page == page
            && frame.login_issue == issue
        {
            return Ok(None);
        }
        if model.page != page
            || frame.auth != auth
            || frame.login_issue != issue
            || frame.login_attempt != attempts
        {
            return Err(format!(
                "Login proof {} expected {page:?}/{auth:?}/{issue:?} with {attempts} credential-free transport starts; observed {:?}/{:?}/{:?}, attempts={}.",
                self.case.label(),
                model.page,
                frame.auth,
                frame.login_issue,
                frame.login_attempt,
            ));
        }
        let after_serial = self.retry.as_ref().map_or(0, |r| r.initial.serial);
        if !painted.proves(page, after_serial) {
            return Ok(None);
        }

        let layout = s
            .welcome_layout(h)
            .ok_or("No actual login viewport geometry was realized.")?;
        let mut client = RECT::default();
        if GetClientRect(h, &mut client) == 0 {
            return Err("Could not read ordinary login client geometry.".into());
        }
        let client = Rect::from_win(client);
        let dpi = effective_dpi(h, s.depth);
        let editor = s.welcome.editor_handle();
        let mut reference =
            verify_login_paint(h, &layout, client, model.language, page, s.colors, dpi)?;
        if self.case == LoginStartupCase::PhoneReady {
            verify_login_editor(h, editor, &layout, window_welcome::InputKind::Phone, false)?;
            let _ = target(&layout, client, WelcomeHit::Submit)?;
            reference["phone_edit_visible"] = Value::Bool(true);
        } else {
            if model.can_qr
                || frame.permits("login_qr")
                || layout.targets().iter().any(|target| {
                    matches!(
                        target.hit,
                        WelcomeHit::Phone
                            | WelcomeHit::Qr
                            | WelcomeHit::RefreshQr
                            | WelcomeHit::OpenTelegram
                    )
                })
            {
                return Err(
                    "A failed ordinary login gave access to a Telegram credential step.".into(),
                );
            }
            let offline = target(&layout, client, WelcomeHit::OpenOffline)?;
            reference["explicit_local_drive_only"] = Value::Bool(true);
            if page == Page::Unconfigured {
                verify_login_editor(
                    h,
                    editor,
                    &layout,
                    window_welcome::InputKind::TelegramApi,
                    true,
                )?;
                let config = target(&layout, client, WelcomeHit::Submit)?;
                if !separated(config, offline) {
                    return Err("The Telegram configuration target overlaps its explicit Local Drive fallback.".into());
                }
                reference["config_target_visible"] = Value::Bool(true);
                reference["blank_masked_config_edit_visible"] = Value::Bool(true);
                if self.case == LoginStartupCase::InvalidConfigExistingLocal {
                    use window_welcome::Feedback;
                    if model.feedback != Some(Feedback::InvalidConfiguration) {
                        return Err("The invalid API setup did not show its typed error on the native configuration panel.".into());
                    }
                    let feedback = layout
                        .startup_witness()
                        .feedback
                        .filter(|r| inside(client, *r))
                        .ok_or("The invalid-configuration notice was missing or clipped.")?;
                    let text_rect = feedback.inset(paint::px(dpi, 6), paint::px(dpi, 3));
                    let view = ClientDc::open(h)?;
                    reference["invalid_configuration_notice"] = scan(
                        view.1,
                        text_rect,
                        login_card_matte(s.colors),
                        s.colors.danger,
                        "Invalid Telegram configuration feedback",
                        dpi,
                        Literal {
                            text: Feedback::InvalidConfiguration.text(model.language),
                            layout_box: text_rect,
                            dip: 12,
                            weight: 400,
                            center: false,
                            multiline: true,
                        },
                    )?
                    .report();
                }
            } else if !editor.is_null()
                || layout.input().is_some()
                || layout
                    .targets()
                    .iter()
                    .any(|target| target.hit == WelcomeHit::Submit)
            {
                return Err(
                    "Connection failure exposed a credential EDIT or a configuration submission."
                        .into(),
                );
            }
            if self.case == LoginStartupCase::TransportFailureRetry {
                let retry = target(&layout, client, WelcomeHit::RetryConnection)?;
                if !separated(retry, offline) {
                    return Err(
                        "Connection Retry overlaps its explicit Local Drive fallback.".into(),
                    );
                }
                reference["retry_target_visible"] = Value::Bool(true);
                let view = ClientDc::open(h)?;
                let inset = |dip| paint::px(dpi, dip);
                reference["retry_label_pixels"] = scan(
                    view.1,
                    retry.inset(inset(14), inset(4)),
                    s.colors.primary,
                    s.colors.primary_text,
                    "Connection Retry label",
                    dpi,
                    Literal {
                        text: window_welcome::button_text(
                            WelcomeHit::RetryConnection,
                            &model,
                            false,
                        ),
                        layout_box: retry.inset(inset(7), 0),
                        dip: 12,
                        weight: 600,
                        center: true,
                        multiline: false,
                    },
                )?
                .report();

                if self.retry.is_none() {
                    let (x, y) = midpoint(retry);
                    post_local_click(h, x, y)?;
                    self.retry = Some(RetryWitness {
                        initial: painted,
                        attempt: attempts,
                        first_pixels: reference,
                        connecting_paint: None,
                    });
                    return Ok(None);
                }
            }
        }

        let mut result = json!({
            "schema": 1,
            "status": "passed",
            "scenario": self.case.label(),
            "ordinary_packaged_launch": true,
            "mode": "telegram_read_only",
            "transport_boundary": if first_attempts == 0 { "live_path_no_transport" } else { "synthetic_no_network" },
            "production_configuration_gate": first_attempts == 0,
            "same_hwnd": self.hwnd == Some(h),
            "native_end_paint": true,
            "first_terminal_page": match page {
                Page::Unconfigured => "unconfigured",
                Page::Unavailable => "unavailable",
                Page::Phone => "phone",
                _ => return Err("Unexpected fixture terminal page.".into()),
            },
            "typed_issue": match issue {
                Some(crate::state::LoginIssue::MissingConfiguration) => "missing_configuration",
                Some(crate::state::LoginIssue::InvalidConfiguration) => "invalid_configuration",
                Some(crate::state::LoginIssue::ConnectionUnavailable) => "connection_unavailable",
                None => "none",
                _ => return Err("Unexpected fixture failure class.".into()),
            },
            "session_authenticated": false,
            "search_edit_visible": false,
            "credential_edit_visible": !editor.is_null(),
            "transport_attempts": attempts,
            "final_paint_serial": painted.serial,
            "dpi": dpi,
            "theme": if s.colors.dark { "dark" } else { "light" },
            "rendered_controls": reference,
        });
        if let Some(retry) = self.retry.take() {
            result["retry"] = json!({
                "click_pairs": 1,
                "first_attempt": retry.attempt,
                "second_attempt": attempts,
                "first_failure_paint_serial": retry.initial.serial,
                "connecting_paint_serial": retry.connecting_paint,
                "second_failure_paint_serial": painted.serial,
                "first_failure_controls": retry.first_pixels,
            });
        }
        Ok(Some(result))
    }
}

unsafe fn verify_login_editor(
    h: HWND,
    editor: HWND,
    layout: &window_welcome::Layout,
    kind: window_welcome::InputKind,
    masked: bool,
) -> Result<(), String> {
    let input = layout
        .input()
        .filter(|i| i.kind == kind)
        .ok_or("The native login EDIT was not configured for the expected input kind.")?;
    if editor.is_null()
        || IsWindowVisible(editor) == 0
        || IsWindowEnabled(editor) == 0
        || child_rect(h, editor) != Some(input.rect)
        || GetWindowTextLengthW(editor) != 0
        || (GetWindowLongPtrW(editor, GWL_STYLE) as u32 & ES_PASSWORD as u32 != 0) != masked
    {
        return Err("The native login EDIT is not blank, visible, enabled, clipped correctly or masked as requested.".into());
    }
    Ok(())
}

fn login_card_matte(p: Palette) -> COLORREF {
    if p.dark && !p.high_contrast {
        crate::theme::color(0x141517)
    } else {
        p.surface
    }
}

unsafe fn verify_login_paint(
    h: HWND,
    layout: &window_welcome::Layout,
    client: Rect,
    lang: Language,
    page: Page,
    p: Palette,
    dpi: u32,
) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let g = layout.startup_witness();
    for r in [g.brand_icon, g.brand_title, g.title, g.subtitle] {
        if !inside(client, r) {
            return Err("The native Telegram login cropped its authored brand or title.".into());
        }
    }
    if !separated(g.brand_title, g.brand_icon) || g.brand_icon.w != g.brand_icon.h {
        return Err("The native Telegram login overlapped its authored brand.".into());
    }

    let icon = crate::app_icon::Icon::load_exact(g.brand_icon.w)
        .ok_or("Embedded authored application icon unavailable as a login reference.")?;
    let actual = crate::motion_surface::Surface::new(view.1, g.brand_icon)
        .ok_or("Could not read the authored login icon region.")?;
    let expected = crate::motion_surface::Surface::new(view.1, g.brand_icon)
        .ok_or("Could not allocate the independent authored icon reference.")?;
    let r = g.brand_icon;
    if !crate::motion_surface::fill(expected.dc, r, p.background)
        || DrawIconEx(
            expected.dc,
            r.x,
            r.y,
            icon.handle(),
            r.w,
            r.h,
            0,
            null_mut(),
            DI_NORMAL,
        ) == 0
        || BitBlt(actual.dc, r.x, r.y, r.w, r.h, view.1, r.x, r.y, SRCCOPY) == 0
    {
        return Err(
            "Could not compare actual authored login icon with its embedded resource.".into(),
        );
    }
    let (mut icon_ink, mut icon_mismatch) = (0, 0);
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let w = GetPixel(expected.dc, x, y);
            let a = GetPixel(actual.dc, x, y);
            if w == CLR_INVALID || a == CLR_INVALID {
                return Err("An authored login icon pixel was not readable.".into());
            }
            icon_ink += usize::from(w != p.background);
            icon_mismatch += usize::from(a != w);
        }
    }
    if icon_ink < 12 || icon_mismatch != 0 {
        return Err(format!(
            "Authored login icon mismatched its PE resource: {icon_mismatch} pixels changed, {icon_ink} expected ink pixels."
        ));
    }

    let name = scan(
        view.1,
        g.brand_title,
        p.background,
        p.text,
        "Startup product name",
        dpi,
        Literal {
            text: window_welcome::PRODUCT_NAME,
            layout_box: g.brand_title,
            dip: 24,
            weight: 600,
            center: false,
            multiline: false,
        },
    )?;
    let body_bg = login_card_matte(p);
    let title = scan(
        view.1,
        g.title,
        body_bg,
        p.text,
        "Actual Telegram login panel title",
        dpi,
        Literal {
            text: window_welcome::page_copy(page, lang).0,
            layout_box: g.title,
            dip: 18,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(json!({
        "brand": window_welcome::PRODUCT_NAME,
        "brand_icon_source": "embedded PE resource",
        "brand_icon_pixels": r.w * r.h,
        "brand_icon_ink": icon_ink,
        "brand_name_pixels": name.report(),
        "page_title_pixels": title.report(),
    }))
}

fn inside(outer: Rect, inner: Rect) -> bool {
    inner.w > 0
        && inner.h > 0
        && outer.contains(inner.x, inner.y)
        && outer.contains(inner.right() - 1, inner.bottom() - 1)
}
fn separated(a: Rect, b: Rect) -> bool {
    a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
}
fn midpoint(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}
fn target(l: &window_welcome::Layout, client: Rect, expected: WelcomeHit) -> Result<Rect, String> {
    let mut matches = l.targets().iter().filter(|t| t.hit == expected);
    let r = matches
        .next()
        .ok_or_else(|| format!("Welcome did not have a live {expected:?} target."))?
        .rect;
    if matches.next().is_some()
        || !inside(client, r)
        || l.hit(r.x, r.y) != Some(expected)
        || l.hit(midpoint(r).0, midpoint(r).1) != Some(expected)
        || l.hit(r.right() - 1, r.bottom() - 1) != Some(expected)
    {
        return Err(format!(
            "Welcome target {expected:?} has invalid live geometry."
        ));
    }
    Ok(r)
}

fn point_param(x: i32, y: i32) -> Option<LPARAM> {
    let x = i16::try_from(x).ok()?;
    let y = i16::try_from(y).ok()?;
    Some((x as u16 as isize) | ((y as u16 as isize) << 16))
}

unsafe fn post_local_click(h: HWND, x: i32, y: i32) -> Result<(), String> {
    let packed = point_param(x, y).ok_or("Local continuation is outside native coordinates.")?;
    if PostMessageW(h, WM_LBUTTONDOWN, 1, packed) == 0
        || PostMessageW(h, WM_LBUTTONUP, 0, packed) == 0
    {
        return Err("Could not queue the real local continuation click pair.".into());
    }
    Ok(())
}

struct ClientDc(HWND, HDC);
impl ClientDc {
    unsafe fn open(h: HWND) -> Result<Self, String> {
        let dc = GetDC(h);
        (!dc.is_null())
            .then_some(Self(h, dc))
            .ok_or_else(|| "Could not read the finished Welcome client.".into())
    }
}
impl Drop for ClientDc {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe { ReleaseDC(self.0, self.1) };
        }
    }
}

fn measure_contrast(a: COLORREF, b: COLORREF) -> f64 {
    fn light(c: COLORREF) -> f64 {
        let srgb = |shift: u32| {
            let c = f64::from((c >> shift) & 0xff) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * srgb(0) + 0.7152 * srgb(8) + 0.0722 * srgb(16)
    }
    let (a, b) = (light(a), light(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

const MIN_CONTRAST: f64 = 3.0;
const CHANNELS: [u32; 3] = [0, 8, 16];

#[derive(Default)]
struct MeasuredRegion {
    samples: usize,
    base_matches: usize,
    foreground: usize,
    reference_ink: usize,
    overlap: usize,
    ink_matches: usize,
    readable: usize,
    color_contrast: f64,
    reference_contrast: f64,
    strongest_pixel: COLORREF,
    nearest: Option<(u32, COLORREF)>,
    histogram: [usize; 8],
}

fn channel(c: COLORREF, shift: u32) -> f64 {
    f64::from((c >> shift) & 255)
}

fn rgb_distance(a: COLORREF, b: COLORREF) -> u32 {
    CHANNELS
        .into_iter()
        .map(|shift| ((a >> shift) & 255).abs_diff((b >> shift) & 255))
        .sum()
}

fn hex(c: COLORREF) -> String {
    format!(
        "#{:02x}{:02x}{:02x}",
        c & 255,
        (c >> 8) & 255,
        (c >> 16) & 255
    )
}

/// An antialiased glyph is a partial step from its matte to the ink color.
/// Require the intended direction but tolerate gamma/rounding across channels.
fn ink_axis(pixel: COLORREF, background: COLORREF, ink: COLORREF) -> Option<f64> {
    let d = CHANNELS.map(|shift| channel(ink, shift) - channel(background, shift));
    let v = CHANNELS.map(|shift| channel(pixel, shift) - channel(background, shift));
    let norm: f64 = d.into_iter().map(|v| v * v).sum();
    if norm == 0.0 {
        return None;
    }
    let t = d.into_iter().zip(v).map(|(a, b)| a * b).sum::<f64>() / norm;
    let residual = d
        .into_iter()
        .zip(v)
        .map(|(a, b)| (b - a * t).abs())
        .sum::<f64>();
    ((0.025..=1.055).contains(&t) && residual <= 26.0).then_some(t)
}

impl MeasuredRegion {
    fn observe(&mut self, actual: COLORREF, expected: COLORREF, base: COLORREF, ideal: COLORREF) {
        self.samples += 1;
        self.base_matches += usize::from(actual == base);
        // Ignore negligible anti-alias tail, not a missing or materially
        // wrong glyph. These spatial masks are generated independently.
        let actual_glyph = rgb_distance(actual, base) >= 8;
        let reference_glyph = rgb_distance(expected, base) >= 8;
        self.foreground += usize::from(actual_glyph);
        self.reference_ink += usize::from(reference_glyph);
        if reference_glyph {
            self.reference_contrast = self
                .reference_contrast
                .max(measure_contrast(expected, base));
        }
        if actual_glyph {
            let distance = rgb_distance(actual, ideal);
            if self.nearest.is_none_or(|(best, _)| distance < best) {
                self.nearest = Some((distance, actual));
            }
        }
        if !actual_glyph || !reference_glyph {
            return;
        }
        self.overlap += 1;
        if let Some(alpha) = ink_axis(actual, base, ideal) {
            self.ink_matches += 1;
            let contrast = measure_contrast(actual, base);
            self.readable += usize::from(contrast >= MIN_CONTRAST);
            self.histogram[((alpha * 8.0) as usize).min(7)] += 1;
            if contrast > self.color_contrast {
                self.color_contrast = contrast;
                self.strongest_pixel = actual;
            }
        }
    }

    fn passes(&self) -> bool {
        self.base_matches >= self.samples / 3
            && self.reference_ink >= 12
            && self.overlap * 10 >= self.reference_ink * 8
            && self.overlap * 10 >= self.foreground * 8
            && self.ink_matches * 10 >= self.overlap * 8
            && self.readable >= 3
            && self.color_contrast >= MIN_CONTRAST
    }

    fn report(&self) -> Value {
        json!({
            "samples": self.samples,
            "background_samples": self.base_matches,
            "actual_foreground_samples": self.foreground,
            "reference_glyph_samples": self.reference_ink,
            "glyph_overlap_samples": self.overlap,
            "ink_samples": self.ink_matches,
            "readable_ink_samples": self.readable,
            "sampled_color_contrast": self.color_contrast,
            "reference_color_contrast": self.reference_contrast,
            "strongest_ink_rgb": hex(self.strongest_pixel),
            "nearest_ink_rgb": self.nearest.map(|(_, c)| hex(c)),
            "nearest_ink_endpoint_distance": self.nearest.map(|(d, _)| d),
            "ink_opacity_histogram_8_bins": self.histogram,
        })
    }
}

struct Literal<'a> {
    text: &'a str,
    layout_box: Rect,
    dip: i32,
    weight: i32,
    center: bool,
    multiline: bool,
}

unsafe fn scan(
    dc: HDC,
    r: Rect,
    background: COLORREF,
    ideal_ink: COLORREF,
    label: &str,
    dpi: u32,
    text: Literal<'_>,
) -> Result<MeasuredRegion, String> {
    if r.w <= 0 || r.h <= 0 || i64::from(r.w) * i64::from(r.h) > MAX_PROBE_PIXELS as i64 {
        return Err(format!("Unexpected native evidence extent for {label}."));
    }
    let stage = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate bounded local pixels for {label}."))?;
    let reference = crate::motion_surface::Surface::new(dc, r)
        .ok_or_else(|| format!("Could not allocate an independent glyph reference for {label}."))?;
    if BitBlt(stage.dc, r.x, r.y, r.w, r.h, dc, r.x, r.y, SRCCOPY) == 0
        || !crate::motion_surface::fill(reference.dc, r, background)
    {
        return Err(format!(
            "Could not copy the real completed pixels for {label}."
        ));
    }

    let font = paint::font(dpi, text.dip, text.weight);
    if font.is_null() {
        return Err(format!(
            "Could not allocate the independent label font for {label}."
        ));
    }
    let previous = SelectObject(reference.dc, font);
    if previous.is_null() || previous as isize == -1 {
        DeleteObject(font);
        return Err(format!(
            "Could not select the independent label font for {label}."
        ));
    }
    SetBkMode(reference.dc, TRANSPARENT as i32);
    SetTextColor(reference.dc, ideal_ink);
    let literal = wide(text.text);
    let mut box_rect = text.layout_box.win();
    let drawn = DrawTextW(
        reference.dc,
        literal.as_ptr(),
        (literal.len() - 1) as i32,
        &mut box_rect,
        DT_NOPREFIX
            | if text.center { DT_CENTER } else { DT_LEFT }
            | if text.multiline {
                DT_WORDBREAK | DT_EDITCONTROL
            } else {
                DT_SINGLELINE | DT_VCENTER
            },
    ) > 0;
    SelectObject(reference.dc, previous);
    DeleteObject(font);
    if !drawn {
        return Err(format!(
            "Could not draw the independent literal for {label}."
        ));
    }

    // Full resolution samples keep thin/odd-row strokes. This is outside
    // timing benchmarks and the private client crop is never written out.
    let mut measured = MeasuredRegion::default();
    for y in r.y..r.bottom() {
        for x in r.x..r.right() {
            let pixel = GetPixel(stage.dc, x, y);
            let expected = GetPixel(reference.dc, x, y);
            if pixel == CLR_INVALID || expected == CLR_INVALID {
                return Err(format!("A completed {label} pixel is not readable."));
            }
            measured.observe(pixel, expected, background, ideal_ink);
        }
    }
    if !measured.passes() {
        return Err(format!(
            "{label} failed actual glyph/contrast (base={}, desired ink={}, minimum contrast={MIN_CONTRAST:.1}): {}.",
            hex(background),
            hex(ideal_ink),
            measured.report(),
        ));
    }
    Ok(measured)
}

unsafe fn verify_landing(
    h: HWND,
    client: Rect,
    offline: Rect,
    telegram: Rect,
    p: Palette,
    dpi: u32,
    lang: Language,
) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let base = if p.dark && !p.high_contrast {
        crate::theme::color(0x141517)
    } else {
        p.surface
    };
    let x = client.x + paint::px(dpi, 12);
    let y = client.y + client.h / 2;
    if !client.contains(x, y) || GetPixel(view.1, x, y) != p.background {
        return Err("Welcome did not replace and paint the client background.".into());
    }
    let offline_pixels = scan(
        view.1,
        offline,
        base,
        p.primary,
        "Local Drive link",
        dpi,
        Literal {
            text: lang.text("Open local Drive instead", "Открыть локальный диск"),
            layout_box: offline,
            dip: 12,
            weight: 400,
            center: true,
            multiline: false,
        },
    )?;
    let button_area = telegram.inset(paint::px(dpi, 14), paint::px(dpi, 4));
    let telegram_pixels = scan(
        view.1,
        button_area,
        p.primary,
        p.primary_text,
        "Telegram button",
        dpi,
        Literal {
            text: lang.text("Continue with Telegram", "Продолжить с Telegram"),
            layout_box: telegram.inset(paint::px(dpi, 7), 0),
            dip: 12,
            weight: 600,
            center: true,
            multiline: false,
        },
    )?;
    Ok(json!({
        "background_probe_matches": true,
        "offline_link": offline_pixels.report(),
        "telegram_button": telegram_pixels.report(),
        "open_offline_width_px": offline.w,
        "open_offline_height_px": offline.h,
        "targets_non_overlapping": true,
    }))
}

unsafe fn verify_drive_header(h: HWND, layout: Layout, p: Palette) -> Result<Value, String> {
    let view = ClientDc::open(h)?;
    let (ico, title) = layout.header_brand_rects();
    if !inside(layout.client, ico) || !inside(layout.client, title) || !separated(ico, title) {
        return Err("The continued Drive did not show a bounded header brand.".into());
    }
    // Full exact HICON/title comparisons are in the separate brand observer.
    // Here verify the actual Drive transition replaced Welcome with title ink.
    let title = scan(
        view.1,
        title,
        p.background,
        p.text,
        "Continued Drive title",
        layout.dpi,
        Literal {
            text: "RE-TeleDrive",
            layout_box: title,
            dip: if layout.nav >= layout.p(256) { 24 } else { 21 },
            weight: 600,
            center: false,
            multiline: false,
        },
    )?;
    Ok(title.report())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_pair_coordinates_are_exact_and_bounded() {
        let packed = point_param(17, 431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (17, 431));
        let packed = point_param(-17, -431).unwrap();
        assert_eq!((packed as i16, (packed >> 16) as i16), (-17, -431));
        assert_eq!(point_param(32768, 5), None);
    }

    #[test]
    fn target_bounds_reject_overlap_or_a_clipped_click() {
        let outer = Rect::new(12, 12, 150, 160);
        let a = Rect::new(20, 20, 110, 30);
        assert!(inside(outer, a));
        assert_eq!(midpoint(a), (75, 35));
        assert!(separated(a, Rect::new(20, 50, 110, 30)));
        assert!(!separated(a, Rect::new(20, 49, 110, 30)));
        assert!(!inside(outer, Rect::new(20, 11, 110, 30)));
    }

    #[test]
    fn color_metric_distinguishes_exact_background_from_readable_ink() {
        assert_eq!(rgb_distance(0x123456, 0x123457), 1);
        assert_eq!(measure_contrast(0x000000, 0xffffff), 21.0);
        assert_eq!(measure_contrast(0xabcabc, 0xabcabc), 1.0);
        assert!(measure_contrast(0x141517, 0x2c2d30) < 3.0);
        assert!(measure_contrast(0x141517, 0xa8c7fa) > 3.0);
    }

    fn fixture(actual: impl Fn(usize) -> COLORREF) -> MeasuredRegion {
        let mut observed = MeasuredRegion::default();
        for i in 0..256 {
            let expected = if (100..124).contains(&i) {
                0xd0d0d0
            } else {
                0x101010
            };
            observed.observe(actual(i), expected, 0x101010, 0xffffff);
        }
        observed
    }

    #[test]
    fn admits_adequate_coverage_without_any_near_opaque_font_pixel() {
        let stats = fixture(|i| {
            if (100..124).contains(&i) {
                0xa0a0a0
            } else {
                0x101010
            }
        });
        assert!(stats.passes());
        assert_eq!(stats.overlap, 24);
        assert!(stats.nearest.unwrap().0 > 18);
        assert!(stats.color_contrast >= MIN_CONTRAST);
    }

    #[test]
    fn rejects_matching_but_unreadable_glyphs_and_shifted_decorative_pixels() {
        let dim = fixture(|i| {
            if (100..124).contains(&i) {
                0x333333
            } else {
                0x101010
            }
        });
        assert_eq!(dim.overlap, 24);
        assert_eq!(dim.ink_matches, 24);
        assert_eq!(dim.readable, 0);
        assert!(!dim.passes());

        let shifted = fixture(|i| {
            if (130..154).contains(&i) {
                0xb0b0b0
            } else {
                0x101010
            }
        });
        assert_eq!(shifted.foreground, 24);
        assert_eq!(shifted.overlap, 0);
        assert!(!shifted.passes());

        let wrong_hue = fixture(|i| {
            if (100..124).contains(&i) {
                0x00e0ff
            } else {
                0x101010
            }
        });
        assert_eq!(wrong_hue.overlap, 24);
        assert_eq!(wrong_hue.ink_matches, 0);
        assert!(!wrong_hue.passes());
    }

    #[test]
    fn missing_and_invalid_ordinary_launches_are_distinguished_before_transport() {
        use LoginStartupCase::*;
        assert_eq!(
            login_terminal(MissingConfigFresh),
            (
                Page::Unconfigured,
                Auth::Unavailable,
                Some(LoginIssue::MissingConfiguration),
                0
            )
        );
        assert_eq!(
            login_terminal(InvalidConfigExistingLocal),
            (
                Page::Unconfigured,
                Auth::Unavailable,
                Some(LoginIssue::InvalidConfiguration),
                0
            )
        );
        assert_eq!(
            login_terminal(TransportFailureRetry),
            (
                Page::Unavailable,
                Auth::Unavailable,
                Some(LoginIssue::ConnectionUnavailable),
                1
            )
        );
        assert_eq!(
            login_terminal(PhoneReady),
            (Page::Phone, Auth::Phone, None, 1)
        );
    }

    #[test]
    fn terminal_generation_rejects_same_paint_and_connecting_after_retry() {
        let waiting = LoginPaint {
            page: Page::Connecting,
            serial: 9,
        };
        let failure = LoginPaint {
            page: Page::Unavailable,
            serial: 11,
        };
        assert!(waiting.proves(Page::Connecting, 7));
        assert!(!waiting.proves(Page::Unavailable, 7));
        assert!(failure.proves(Page::Unavailable, 9));
        assert!(!failure.proves(Page::Unavailable, 11));
        assert!(!failure.proves(Page::Unavailable, 12));
    }
}
