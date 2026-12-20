//! The OS still owns the caption, window buttons, hit testing and resize frame.
use crate::theme::{Palette, color};
use windows_sys::Win32::Graphics::Dwm::DWMWA_COLOR_DEFAULT;
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    },
    UI::Input::KeyboardAndMouse::GetActiveWindow,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ChromeSupport {
    /// These indicate accepted DWM requests, not a screenshot/pixel reading.
    pub immersive: bool,
    pub caption_colors: bool,
    pub border: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChromePolicy {
    immersive: i32, // BOOL (true is 1)
    caption: u32,   // COLORREF
    text: u32,
    border: u32,
}

impl ChromePolicy {
    fn for_palette(p: Palette, active: bool) -> Self {
        if p.high_contrast {
            return Self {
                immersive: 0,
                caption: DWMWA_COLOR_DEFAULT,
                text: DWMWA_COLOR_DEFAULT,
                border: DWMWA_COLOR_DEFAULT,
            };
        }
        Self {
            immersive: i32::from(p.dark),
            // The documented immersive preference follows the *OS* when it
            // uses dark mode. An explicit caption follows our own app theme.
            caption: if p.dark {
                color(0x000000)
            } else {
                p.background
            },
            text: p.text,
            border: border_color(p, active),
        }
    }
}

fn border_color(p: Palette, active: bool) -> u32 {
    if p.high_contrast {
        return DWMWA_COLOR_DEFAULT;
    }
    // Keep a visible native edge and a distinct inactive state; don't request
    // COLOR_NONE and do not change the underlying resize/hit-test geometry.
    match (p.dark, active) {
        (true, true) => color(0x505050),
        (true, false) => color(0x292929),
        (false, true) => color(0xa9a9a9),
        (false, false) => color(0xd4d4d4),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Immersive(i32),
    Caption(u32),
    Text(u32),
    Border(u32),
}

#[cfg(windows)]
impl Request {
    fn write(self, h: HWND) -> bool {
        fn set<T>(h: HWND, attr: DWMWINDOWATTRIBUTE, value: T) -> bool {
            unsafe {
                DwmSetWindowAttribute(
                    h,
                    attr as u32,
                    (&value as *const T).cast(),
                    size_of::<T>() as u32,
                ) >= 0
            }
        }
        match self {
            Self::Immersive(allow_dark) => set(h, DWMWA_USE_IMMERSIVE_DARK_MODE, allow_dark),
            Self::Caption(color) => set(h, DWMWA_CAPTION_COLOR, color),
            Self::Text(color) => set(h, DWMWA_TEXT_COLOR, color),
            Self::Border(color) => set(h, DWMWA_BORDER_COLOR, color),
        }
    }
}

fn apply_policy(policy: ChromePolicy, mut write: impl FnMut(Request) -> bool) -> ChromeSupport {
    // Probe by the actual API result. The documented COLORREF attributes are
    // supported on Windows 11; older systems may accept only immersive mode.
    let immersive = write(Request::Immersive(policy.immersive));
    let caption = write(Request::Caption(policy.caption));
    let text = write(Request::Text(policy.text));
    let caption_colors = caption && text;
    if !caption_colors {
        // If only one operation succeeded, don't leave a mismatched foreground
        // and background (e.g. explicit white text on a system light caption).
        if caption && policy.caption != DWMWA_COLOR_DEFAULT {
            let _ = write(Request::Caption(DWMWA_COLOR_DEFAULT));
        }
        if text && policy.text != DWMWA_COLOR_DEFAULT {
            let _ = write(Request::Text(DWMWA_COLOR_DEFAULT));
        }
    }
    let border = write(Request::Border(policy.border));
    ChromeSupport {
        immersive,
        caption_colors,
        border,
    }
}

/// Call for the top-level app window on its UI thread at startup and theme changes.
/// Windows retains its own non-client controls even if DWM rejects every request.
#[cfg(windows)]
pub(crate) fn apply_window_chrome(h: HWND, palette: Palette) -> ChromeSupport {
    if h.is_null() {
        return ChromeSupport::default();
    }
    let active = unsafe { GetActiveWindow() } == h;
    apply_policy(ChromePolicy::for_palette(palette, active), |r| r.write(h))
}

/// Update just the border on native activation/deactivation.
#[cfg(windows)]
pub(crate) fn apply_window_border(h: HWND, palette: Palette, active: bool) -> bool {
    !h.is_null() && Request::Border(border_color(palette, active)).write(h)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    use crate::theme::wide;
    #[cfg(windows)]
    use std::ptr::{null, null_mut};
    #[cfg(windows)]
    use windows_sys::Win32::{
        Graphics::Dwm::{DWMWA_NCRENDERING_ENABLED, DwmGetWindowAttribute},
        UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GWL_STYLE, GetWindowLongW, IsWindow,
            WS_OVERLAPPEDWINDOW,
        },
    };

    #[test]
    fn caption_follows_explicit_app_palette_and_high_contrast_restores_all_defaults() {
        let dark = Palette::standard(true);
        let light = Palette::standard(false);
        let d = ChromePolicy::for_palette(dark, true);
        let l = ChromePolicy::for_palette(light, true);
        assert_eq!(d.caption, 0x000000);
        assert_eq!(d.text, dark.text);
        assert_eq!(d.immersive, 1);
        assert_eq!(l.caption, light.background);
        assert_eq!(l.text, light.text);
        assert_eq!(l.immersive, 0);
        for p in [dark, light] {
            assert_ne!(border_color(p, true), border_color(p, false));
            let expected = ChromePolicy {
                immersive: 0,
                caption: DWMWA_COLOR_DEFAULT,
                text: DWMWA_COLOR_DEFAULT,
                border: DWMWA_COLOR_DEFAULT,
            };
            let hc = Palette {
                high_contrast: true,
                ..p
            };
            assert_eq!(ChromePolicy::for_palette(hc, true), expected);
            assert_eq!(ChromePolicy::for_palette(hc, false), expected);
        }
    }

    #[test]
    fn partial_or_unavailable_caption_support_never_leaves_unpaired_override() {
        let p = ChromePolicy::for_palette(Palette::standard(true), false);
        for fail in [Request::Caption(p.caption), Request::Text(p.text)] {
            let mut writes = Vec::new();
            let support = apply_policy(p, |r| {
                writes.push(r);
                r != fail && !matches!(r, Request::Border(_))
            });
            assert_eq!(
                support,
                ChromeSupport {
                    immersive: true,
                    caption_colors: false,
                    border: false
                }
            );
            let sibling_reset = match fail {
                Request::Caption(_) => Request::Text(DWMWA_COLOR_DEFAULT),
                Request::Text(_) => Request::Caption(DWMWA_COLOR_DEFAULT),
                _ => unreachable!(),
            };
            assert_eq!(writes.len(), 5);
            assert_eq!(writes[3], sibling_reset);
            assert_eq!(writes[4], Request::Border(p.border));
        }
        assert_eq!(apply_policy(p, |_| false), ChromeSupport::default());
        #[cfg(windows)]
        assert_eq!(
            apply_window_chrome(null_mut(), Palette::standard(true)),
            ChromeSupport::default()
        );
    }

    #[cfg(windows)]
    fn read_setting<T: Copy>(h: HWND, attr: DWMWINDOWATTRIBUTE, mut value: T) -> Option<T> {
        let hr = unsafe {
            DwmGetWindowAttribute(
                h,
                attr as u32,
                (&mut value as *mut T).cast(),
                size_of::<T>() as u32,
            )
        };
        (hr >= 0).then_some(value)
    }

    #[cfg(windows)]
    #[test]
    fn real_hwnd_keeps_native_nonclient_rendering_and_frame_styles() {
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) {
                unsafe { DestroyWindow(self.0) };
            }
        }
        let class = wide("STATIC");
        let title = wide("RE-TeleDrive non-client test");
        let h = Window(unsafe {
            CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                340,
                220,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            )
        });
        assert!(!h.0.is_null(), "create real top-level Win32 test window");
        let styles = unsafe { GetWindowLongW(h.0, GWL_STYLE) } as u32;
        assert_eq!(styles & WS_OVERLAPPEDWINDOW, WS_OVERLAPPEDWINDOW);
        // The official color options are documented as setters. Query the
        // non-client-rendering flag instead of asserting an unsupported color
        // getter or claiming HRESULT acceptance proves composition pixels.
        let render_before = read_setting(h.0, DWMWA_NCRENDERING_ENABLED, 0i32);
        for p in [Palette::standard(true), Palette::standard(false)] {
            let policy = ChromePolicy::for_palette(p, false);
            let support = apply_window_chrome(h.0, p);
            if support.caption_colors {
                // Probe optional color readback where provided by the system.
                for (attr, want) in [
                    (DWMWA_CAPTION_COLOR, policy.caption),
                    (DWMWA_TEXT_COLOR, policy.text),
                ] {
                    if let Some(accepted) = read_setting(h.0, attr, 0u32) {
                        assert_eq!(accepted, want, "reported DWM request, not a pixel");
                    }
                }
            }
            let _ = apply_window_border(h.0, p, true);
            if let Some(before) = render_before {
                assert_eq!(
                    read_setting(h.0, DWMWA_NCRENDERING_ENABLED, 0i32),
                    Some(before)
                );
            }
            assert_eq!(unsafe { GetWindowLongW(h.0, GWL_STYLE) } as u32, styles);
        }
        let _ = apply_window_chrome(
            h.0,
            Palette {
                high_contrast: true,
                ..Palette::standard(true)
            },
        );
        assert_ne!(unsafe { IsWindow(h.0) }, 0);
        assert_eq!(unsafe { GetWindowLongW(h.0, GWL_STYLE) } as u32, styles);
    }
}
