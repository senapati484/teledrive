//! Exercise the packaged app's actual native Search input and suggestion hits.
//! All actor data is generated for the initial, explicitly synthetic smoke run.
use super::*;

const PARENT: &str = "RETD Smoke Search Parent";
const PREFIX: &str = "ret-native-needle";
const FOLDER: &str = "ret-native-needle-folder";
const TEXT: &str = "ret-native-needle-note.txt";
const MARKER: &str = "RE-TeleDrive synthetic preview sentinel 927";
const MISSING: &str = "qzzvxj404notindrive";
const VISIBLE_CAP: usize = 5;

#[derive(Clone, Copy, Debug, Default)]
enum PopoutStage {
    #[default]
    Start,
    CreateParent,
    EnterParent,
    UploadFiles,
    ParentContents,
    RootAfterSeed,
    ParentSelected,
    FocusEmpty,
    BlankInput,
    MissingResult,
    BlankBeforeMatches,
    Matches,
    Blur,
    Refocus,
    Escape,
    ClearBeforeEnter,
    EnterMatches,
    SearchRoute,
    BackToRoot,
    FolderQuery,
    FolderOpened,
    RootForPreview,
    PreviewQuery,
    PreviewOpened,
    NextTheme,
    RestoreDark,
    Done,
}

#[derive(Default)]
pub(crate) struct PopoutSmoke {
    stage: PopoutStage,
    since: Option<Instant>,
    source: Option<tempfile::TempDir>,
    root_id: Option<String>,
    light: bool,
    early: bool,
    settled: bool,
    folder_opened: bool,
}

impl PopoutSmoke {
    fn go(&mut self, stage: PopoutStage) {
        // This state machine is entered only after the synthetic smoke gate.
        eprintln!(
            "[search-popup-smoke {}] {:?} -> {:?}",
            if self.light { "light" } else { "dark" },
            self.stage,
            stage,
        );
        self.stage = stage;
        self.since = Some(Instant::now());
    }
}

fn enabled(s: &State) -> bool {
    s.smoke
        && s.ctl.snapshot().mode == crate::state::Mode::Offline
        && std::env::var_os("RE_TELEDRIVE_SEARCH_SYNTHETIC").is_some_and(|v| v == "1")
}

fn source_files() -> Result<(tempfile::TempDir, Vec<PathBuf>), String> {
    let tmp = tempfile::Builder::new()
        .prefix("reteledrive-search-smoke-")
        .tempdir()
        .map_err(|_| "Could not create disposable Search input directory.")?;
    let names =
        std::iter::once(TEXT.to_owned()).chain((1..=5).map(|i| format!("{PREFIX}-row-{i}.txt")));
    let mut paths = Vec::new();
    for name in names {
        let p = tmp.path().join(&name);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&p)
            .map_err(|_| "Could not create disposable Search input file.")?;
        file.write_all(if name == TEXT {
            MARKER.as_bytes()
        } else {
            b"Fixture only"
        })
        .map_err(|_| "Could not write synthetic Search input.")?;
        paths.push(p);
    }
    Ok((tmp, paths))
}

unsafe fn input(edit: HWND, text: &str) -> Result<(), String> {
    for c in text.encode_utf16() {
        post(edit, WM_CHAR, usize::from(c), 1)?;
    }
    Ok(())
}

unsafe fn pointer(h: HWND, r: Rect) -> Result<(), String> {
    let x = i16::try_from(r.x + r.w / 2).map_err(|_| "Search click outside Win32 range.")?;
    let y = i16::try_from(r.y + r.h / 2).map_err(|_| "Search click outside Win32 range.")?;
    let packed = (x as u16 as isize) | ((y as u16 as isize) << 16);
    post(h, WM_MOUSEMOVE, 0, packed)?;
    post(h, WM_LBUTTONDOWN, 1, packed)?;
    post(h, WM_LBUTTONUP, 0, packed)
}

unsafe fn clear(h: HWND, s: &State) -> Result<(), String> {
    let r = s
        .layout(h)
        .hover_rect(Hit::SearchClear)
        .ok_or("Search smoke expected the actual clear control.")?;
    pointer(h, r)
}

fn at_root(s: &State) -> bool {
    let frame = s.ctl.snapshot();
    frame.scope == Scope::Drive && frame.path() == "/"
}

fn at_parent(s: &State) -> bool {
    let frame = s.ctl.snapshot();
    frame.scope == Scope::Drive && frame.breadcrumbs.last().is_some_and(|c| c.name == PARENT)
}

fn selection_unchanged(s: &State) -> Result<(), String> {
    let Some(id) = s.smoke_search.popout.root_id.as_ref() else {
        return Err("Search fixture has no parent identity.".into());
    };
    if s.ctl.snapshot().selected.as_slice() != std::slice::from_ref(id) {
        return Err("A non-submitting Search interaction changed the Drive selection.".into());
    }
    Ok(())
}

fn select_parent(h: HWND, s: &mut State) -> Result<(), String> {
    let id = s
        .smoke_search
        .popout
        .root_id
        .clone()
        .ok_or("Search fixture has no parent identity.")?;
    unsafe {
        s.dispatch(
            h,
            Action::Select {
                id,
                toggle: false,
                extend: false,
            },
        )
    };
    Ok(())
}

unsafe fn popup_matches(h: HWND, s: &State, text: &str, count: usize) -> bool {
    let now = Instant::now();
    GetFocus() == s.edit
        && read_edit(s.edit, 256) == text
        && s.suggestion_geometry(h, now).is_some()
        && s.search_suggestions
            .view(now)
            .is_some_and(|v| !v.stale && v.rows.len() == count)
}

unsafe fn popup_top(h: HWND, s: &State, text: &str) -> bool {
    let now = Instant::now();
    GetFocus() == s.edit
        && read_edit(s.edit, 256) == text
        && s.suggestion_geometry(h, now).is_some()
        && s.search_suggestions.view(now).is_some_and(|v| {
            // Legitimate fuzzy matches can also be present; verify that the
            // exact-name match actually ranked first, not that it was alone.
            v.interactive
                && !v.stale
                && v.rows.first().is_some_and(|r| r.name == text)
                && now.saturating_duration_since(v.since) >= search_popup::ENTRANCE
        })
}

unsafe fn popup_closed(h: HWND, s: &State) -> bool {
    s.suggestion_geometry(h, Instant::now()).is_none()
}

unsafe fn first_row(h: HWND, s: &State) -> Result<Rect, String> {
    s.suggestion_geometry(h, Instant::now())
        .and_then(|g| g.row(0))
        .ok_or_else(|| "The real Search suggestion had no pointer rectangle.".into())
}

fn result_dir() -> Result<PathBuf, String> {
    std::env::var_os("RE_TELEDRIVE_VISUAL_SMOKE_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| "Search smoke needs a designated evidence directory.".into())
}

unsafe fn copy_client_as_seen(h: HWND, s: &State, name: &str) -> Result<(), String> {
    let r = s.layout(h).client;
    crate::visual_evidence::capture(h, &result_dir()?.join(name), r.w, r.h, |dest| {
        let dc = GetDC(h);
        if dc.is_null() {
            return false;
        }
        let copied = BitBlt(dest, 0, 0, r.w, r.h, dc, 0, 0, SRCCOPY) != 0;
        ReleaseDC(h, dc);
        copied
    })
}

/// Called only after successful present of a real Search popup in WM_PAINT.
pub(in crate::window) unsafe fn record_suggestions_presented(
    h: HWND,
    s: &mut State,
    opacity: f32,
) -> Result<(), String> {
    if !enabled(s)
        || !matches!(s.smoke_search.popout.stage, PopoutStage::Matches)
        || GetFocus() != s.edit
        || read_edit(s.edit, 256) != PREFIX
    {
        return Ok(());
    }
    let light = s.smoke_search.popout.light;
    if s.colors.dark == light {
        return Err("Search panel was presented in the wrong theme.".into());
    }
    if !s.smoke_search.popout.early && (0.03..0.96).contains(&opacity) {
        // This frame can still contain the asynchronously updating results.
        // The settled evidence separately requires the exact capped rows.
        copy_client_as_seen(
            h,
            s,
            if light {
                "search-suggestions-light-early.bmp"
            } else {
                "search-suggestions-early.bmp"
            },
        )?;
        eprintln!("[search-popup-smoke] early frame captured (light={light})");
        s.smoke_search.popout.early = true;
        s.smoke_search.suggestions_motion_frames += 1;
    }
    if !s.smoke_search.popout.settled
        && opacity >= 0.995
        && popup_matches(h, s, PREFIX, VISIBLE_CAP)
    {
        copy_client_as_seen(
            h,
            s,
            if light {
                "search-suggestions-light.bmp"
            } else {
                "search-suggestions-settled.bmp"
            },
        )?;
        eprintln!("[search-popup-smoke] settled frame captured (light={light})");
        s.smoke_search.popout.settled = true;
    }
    Ok(())
}

#[derive(Clone, Copy, Default)]
enum PreviewWatch {
    #[default]
    Idle,
    Waiting(HWND),
    Opened,
    Failed(&'static str),
}

thread_local! {
    static PREVIEW_WATCH: Cell<PreviewWatch> = const { Cell::new(PreviewWatch::Idle) };
}

fn watch_preview(owner: HWND) -> Result<(), String> {
    PREVIEW_WATCH.with(|slot| {
        if matches!(slot.get(), PreviewWatch::Waiting(_)) {
            return Err("A synthetic Search preview is already being verified.".into());
        }
        slot.set(PreviewWatch::Waiting(owner));
        eprintln!("[search-popup-smoke] native text preview watch armed");
        Ok(())
    })
}

unsafe fn is_owned_file_preview(owner: HWND, dialog: HWND) -> bool {
    if owner.is_null()
        || dialog.is_null()
        || dialog == owner
        || GetWindow(dialog, GW_OWNER) != owner
    {
        return false;
    }
    let mut classname = [0u16; 64];
    let n = GetClassNameW(dialog, classname.as_mut_ptr(), classname.len() as i32);
    n > 0
        && String::from_utf16_lossy(&classname[..n as usize])
            == crate::window::preview_dialog::CLASS
}

/// The synthetic read-only preview's visible boundary, before its nested
/// pump. No guessed HWNDs, thread timers, cross-window scans or polling.
pub(in crate::window) unsafe fn observe_preview_open(owner: HWND, dialog: HWND, edit: HWND) {
    PREVIEW_WATCH.with(|slot| {
        if !matches!(slot.get(), PreviewWatch::Waiting(armed) if armed == owner) {
            return;
        }
        let record_failure = |reason| {
            slot.set(PreviewWatch::Failed(reason));
            eprintln!("[search-popup-smoke] preview failed: {reason}");
        };
        if !is_owned_file_preview(owner, dialog) {
            record_failure(
                "The shown preview is not the synthetic app's owned FilePreview window.",
            );
            return;
        }

        let mut owner_rect = RECT::default();
        let mut preview_rect = RECT::default();
        let mut client_origin = POINT::default();
        let full_client = GetClientRect(owner, &mut owner_rect) != 0
            && GetWindowRect(dialog, &mut preview_rect) != 0
            && ClientToScreen(owner, &mut client_origin) != 0
            && preview_rect.left == client_origin.x
            && preview_rect.top == client_origin.y
            && preview_rect.right - preview_rect.left == owner_rect.right
            && preview_rect.bottom - preview_rect.top == owner_rect.bottom;
        let valid_edit = !edit.is_null()
            && GetParent(edit) == dialog
            && IsWindowVisible(edit) != 0
            && (GetWindowLongW(edit, GWL_STYLE) as u32 & ES_READONLY as u32) != 0;
        if IsWindowVisible(dialog) != 0 && valid_edit {
            // Paint and measure the real shown widgets; don't test controller
            // payload as a proxy for a working native dialog.
            UpdateWindow(dialog);
            UpdateWindow(edit);
        }
        if IsWindowVisible(dialog) != 0
            && valid_edit
            && full_client
            && read_edit(dialog, 120) == TEXT
            && read_edit(edit, 1024) == MARKER
        {
            slot.set(PreviewWatch::Opened);
            eprintln!("[search-popup-smoke] real preview EDIT and title verified");
        } else {
            record_failure(
                "The full-client native preview did not show the expected fixture text.",
            );
        }

        // Use this exact owned FilePreview's normal Close handler before
        // entering its nested GetMessage loop; normal teardown stays in it.
        SendMessageW(dialog, WM_CLOSE, 0, 0);
        eprintln!("[search-popup-smoke] native preview Close delivered");
    });
}

pub(in crate::window) unsafe fn advance_popout(h: HWND, s: &mut State) -> Result<bool, String> {
    use PopoutStage::*;
    if !enabled(s) {
        return Err("Search suggestions test requires an explicit disposable offline run.".into());
    }
    let stage = s.smoke_search.popout.stage;
    if s.smoke_search
        .popout
        .since
        .is_some_and(|start| start.elapsed() > Duration::from_secs(5))
        && !matches!(stage, Done)
    {
        return Err(format!("Search suggestions timed out in {stage:?}."));
    }
    let edit = s.edit;
    match stage {
        Start => {
            if !at_root(s) || !s.ctl.snapshot().rows.is_empty() || s.colors.high_contrast {
                return Err("Search fixture must start in the fresh normal offline Drive.".into());
            }
            s.dispatch(h, Action::CreateFolder(PARENT.to_owned()));
            s.smoke_search.popout.go(CreateParent);
        }
        CreateParent => {
            let Some(id) = s
                .ctl
                .snapshot()
                .rows
                .iter()
                .find(|r| r.is_dir && r.name == PARENT)
                .map(|r| r.id.clone())
            else {
                return Ok(false);
            };
            s.smoke_search.popout.root_id = Some(id.clone());
            s.dispatch(h, Action::Open(id));
            s.smoke_search.popout.go(EnterParent);
        }
        EnterParent if at_parent(s) => {
            s.dispatch(h, Action::CreateFolder(FOLDER.to_owned()));
            s.smoke_search.popout.go(UploadFiles);
        }
        UploadFiles
            if s.ctl
                .snapshot()
                .rows
                .iter()
                .any(|r| r.name == FOLDER && r.is_dir) =>
        {
            let (tmp, files) = source_files()?;
            s.smoke_search.popout.source = Some(tmp);
            s.dispatch(h, Action::Upload(files));
            s.smoke_search.popout.go(ParentContents);
        }
        ParentContents
            if s.ctl
                .snapshot()
                .rows
                .iter()
                .filter(|r| r.name.starts_with(PREFIX))
                .count()
                == 7 =>
        {
            s.smoke_search.popout.source = None;
            s.dispatch(h, Action::Navigate(Scope::Drive));
            s.smoke_search.popout.go(RootAfterSeed);
        }
        RootAfterSeed
            if at_root(s)
                && s.ctl
                    .snapshot()
                    .rows
                    .iter()
                    .all(|r| !r.name.starts_with(PREFIX)) =>
        {
            select_parent(h, s)?;
            s.smoke_search.popout.go(ParentSelected);
        }
        ParentSelected => {
            selection_unchanged(s)?;
            click_search_icon(h, s)?;
            s.smoke_search.popout.go(FocusEmpty);
        }
        FocusEmpty if at_root(s) && GetFocus() == edit => {
            if !read_edit(edit, 256).is_empty() || !popup_closed(h, s) {
                return Err("Focused empty Search opened a popup.".into());
            }
            input(edit, " ")?;
            s.smoke_search.popout.go(BlankInput);
        }
        BlankInput if at_root(s) && read_edit(edit, 256) == " " => {
            if !popup_closed(h, s) {
                return Err("Whitespace-only Search opened a popup.".into());
            }
            input(edit, MISSING)?;
            s.smoke_search.popout.go(MissingResult);
        }
        MissingResult if popup_matches(h, s, &format!(" {MISSING}"), 0) => {
            if !at_root(s) {
                return Err("Typing a no-match query navigated away before Enter.".into());
            }
            selection_unchanged(s)?;
            clear(h, s)?;
            s.smoke_search.popout.go(BlankBeforeMatches);
        }
        BlankBeforeMatches if read_edit(edit, 256).is_empty() && popup_closed(h, s) => {
            if GetFocus() != edit {
                click_search_icon(h, s)?;
            }
            input(edit, PREFIX)?;
            s.smoke_search.popout.go(Matches);
        }
        Matches if popup_matches(h, s, PREFIX, VISIBLE_CAP) => {
            if !at_root(s) {
                return Err("Typing a matching query navigated away before Enter.".into());
            }
            selection_unchanged(s)?;
            if !s.smoke_search.popout.early || !s.smoke_search.popout.settled {
                return Ok(false);
            }
            post(edit, WM_KEYDOWN, VK_TAB as usize, 1)?;
            s.smoke_search.popout.go(Blur);
        }
        Blur if GetFocus() != edit && popup_closed(h, s) => {
            selection_unchanged(s)?;
            if !at_root(s) {
                return Err("Blurring Search changed the route.".into());
            }
            click_search_icon(h, s)?;
            s.smoke_search.popout.go(Refocus);
        }
        Refocus if popup_matches(h, s, PREFIX, VISIBLE_CAP) => {
            if selection(edit) != (PREFIX.len() as u32, PREFIX.len() as u32) {
                return Err("Refocusing the existing query selected or changed it.".into());
            }
            post(edit, WM_KEYDOWN, VK_ESCAPE as usize, 1)?;
            s.smoke_search.popout.go(Escape);
        }
        Escape if popup_closed(h, s) => {
            if !at_root(s) {
                return Err("Escape submitted or moved the Drive.".into());
            }
            selection_unchanged(s)?;
            if !read_edit(edit, 256).is_empty() {
                clear(h, s)?;
            }
            s.smoke_search.popout.go(ClearBeforeEnter);
        }
        ClearBeforeEnter if read_edit(edit, 256).is_empty() && popup_closed(h, s) => {
            if GetFocus() != edit {
                click_search_icon(h, s)?;
            }
            input(edit, PREFIX)?;
            s.smoke_search.popout.go(EnterMatches);
        }
        EnterMatches if popup_matches(h, s, PREFIX, VISIBLE_CAP) => {
            if !at_root(s) {
                return Err("Only Enter should submit this quick-search query.".into());
            }
            selection_unchanged(s)?;
            post(edit, WM_KEYDOWN, VK_RETURN as usize, 1)?;
            s.smoke_search.popout.go(SearchRoute);
        }
        SearchRoute if s.ctl.snapshot().scope == Scope::Search && popup_closed(h, s) => {
            let frame = s.ctl.snapshot();
            let matches = frame
                .rows
                .iter()
                .filter(|r| r.name.starts_with(PREFIX))
                .count();
            if frame.query != PREFIX || matches != 7 {
                return Err(
                    "Enter did not open the full matching catalog beyond the five suggestions."
                        .into(),
                );
            }
            s.dispatch(h, Action::Navigate(Scope::Drive));
            s.smoke_search.popout.go(BackToRoot);
        }
        BackToRoot if at_root(s) && read_edit(edit, 256).is_empty() => {
            click_search_icon(h, s)?;
            input(edit, FOLDER)?;
            s.smoke_search.popout.go(FolderQuery);
        }
        FolderQuery if popup_top(h, s, FOLDER) => {
            if !at_root(s) || s.ctl.snapshot().rows.iter().any(|r| r.name == FOLDER) {
                return Err("Folder suggestion was not an off-view catalog item.".into());
            }
            pointer(h, first_row(h, s)?)?;
            s.smoke_search.popout.go(FolderOpened);
        }
        FolderOpened
            if s.ctl.snapshot().scope == Scope::Drive
                && s.ctl
                    .snapshot()
                    .breadcrumbs
                    .last()
                    .is_some_and(|crumb| crumb.name == FOLDER)
                && popup_closed(h, s) =>
        {
            if !s
                .ctl
                .snapshot()
                .breadcrumbs
                .iter()
                .any(|crumb| crumb.name == PARENT)
            {
                return Err("Suggestion did not open the correct nested Drive folder.".into());
            }
            if !read_edit(edit, 256).is_empty() {
                return Err("Choosing the folder suggestion did not clear the Search text.".into());
            }
            s.smoke_search.popout.folder_opened = true;
            s.dispatch(h, Action::Navigate(Scope::Drive));
            s.smoke_search.popout.go(RootForPreview);
        }
        RootForPreview if at_root(s) && read_edit(edit, 256).is_empty() => {
            click_search_icon(h, s)?;
            input(edit, TEXT)?;
            s.smoke_search.popout.go(PreviewQuery);
        }
        PreviewQuery if popup_top(h, s, TEXT) => {
            if !at_root(s) || s.ctl.snapshot().rows.iter().any(|r| r.name == TEXT) {
                return Err("Text suggestion was not an off-view catalog item.".into());
            }
            let r = first_row(h, s)?;
            watch_preview(h)?;
            pointer(h, r)?;
            s.smoke_search.popout.go(PreviewOpened);
        }
        PreviewOpened => {
            match PREVIEW_WATCH.with(Cell::get) {
                PreviewWatch::Failed(reason) => return Err(reason.into()),
                PreviewWatch::Opened
                    if s.ctl.snapshot().preview.is_none() && popup_closed(h, s) => {}
                _ => return Ok(false),
            }
            if !at_root(s)
                || !read_edit(edit, 256).is_empty()
                || !s.smoke_search.popout.folder_opened
            {
                return Err("Opening a text suggestion disturbed the current Drive or did not clear Search.".into());
            }
            if s.smoke_search.popout.light {
                s.smoke_search.suggestions_light_verified = true;
                s.smoke_search.suggestions_open_verified = true;
                click_theme(h, s)?;
                s.smoke_search.popout.go(RestoreDark);
            } else {
                s.smoke_search.suggestions_dark_verified = true;
                click_theme(h, s)?;
                s.smoke_search.popout.go(NextTheme);
            }
        }
        NextTheme if s.ctl.snapshot().theme == Theme::Light && !s.colors.dark => {
            {
                let popup = &mut s.smoke_search.popout;
                popup.light = true;
                popup.early = false;
                popup.settled = false;
                popup.folder_opened = false;
            }
            select_parent(h, s)?;
            s.smoke_search.popout.go(ParentSelected);
        }
        RestoreDark if s.ctl.snapshot().theme == Theme::Dark && s.colors.dark => {
            s.smoke_search.popout.go(Done);
            return Ok(true);
        }
        Done => return Ok(true),
        _ => {}
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reduced_motion_renders_immediate_settled_geometry_and_real_pixels() {
        let client = Rect::new(0, 0, 420, 300);
        let anchor = Rect::new(28, 15, 325, 42);
        let g = search_popup::layout(anchor, client, 96, 0).expect("visible empty result popup");
        let immediate = g.visual_outer(Duration::ZERO, true);
        assert_eq!(immediate, g.outer);
        assert_eq!(g.visual_outer(search_popup::ENTRANCE, false), immediate);

        // Exercise the same production native renderer with a supplied reduced
        // policy on our own device context and no real profile or screen.
        unsafe {
            let dc = CreateCompatibleDC(null_mut());
            assert!(!dc.is_null());
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: client.w,
                    biHeight: -client.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            assert!(!bitmap.is_null() && !bits.is_null());
            let old = SelectObject(dc, bitmap);
            assert!(!old.is_null() && old as isize != -1);
            let brush = CreateSolidBrush(crate::theme::color(0x40b64f));
            assert!(!brush.is_null());
            let pixel = (g.outer.x + 12, g.outer.y + g.outer.h / 2);
            for palette in [Palette::standard(false), Palette::standard(true)] {
                let draw = |elapsed, reduced| {
                    assert_ne!(FillRect(dc, &client.win(), brush), 0);
                    let before = GetPixel(dc, pixel.0, pixel.1);
                    assert!(search_popup::render(
                        dc,
                        g,
                        &[],
                        Language::English,
                        palette,
                        elapsed,
                        reduced,
                        1.0,
                        None
                    ));
                    assert_ne!(GdiFlush(), 0);
                    assert_ne!(GetPixel(dc, pixel.0, pixel.1), before);
                    assert_eq!(GetPixel(dc, 0, 0), before);
                    GetPixel(dc, pixel.0, pixel.1)
                };
                assert_eq!(
                    draw(Duration::ZERO, true),
                    draw(search_popup::ENTRANCE, false)
                );
            }
            SelectObject(dc, old);
            DeleteObject(brush);
            DeleteObject(bitmap);
            DeleteDC(dc);
        }
    }
}
