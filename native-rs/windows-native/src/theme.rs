//! Current TeleDrive palette on the Folio-style native GDI and DWM pipeline.
use crate::state::Theme;
use windows_sys::Win32::{
    Foundation::HWND,
    Graphics::{
        Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute},
        Gdi::*,
    },
    System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    UI::{
        Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
        WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW},
    },
};

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Win32 RGB is a COLORREF with byte order R,G,B,0.
pub const fn color(rgb: u32) -> u32 {
    ((rgb >> 16) & 0xff) | (rgb & 0xff00) | ((rgb & 0xff) << 16)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub background: u32,
    pub surface: u32,
    pub text: u32,
    pub secondary_text: u32,
    pub secondary: u32,
    pub muted: u32,
    /// Neutral selected surface, not the brand accent.
    pub active: u32,
    pub active_text: u32,
    pub primary: u32,
    pub primary_text: u32,
    pub border: u32,
    pub danger: u32,
    pub dark: bool,
    pub high_contrast: bool,
}

impl Palette {
    pub const fn standard(dark: bool) -> Self {
        if dark {
            Self {
                background: color(0x000000),
                surface: color(0x0a0a0a),
                text: color(0xe3e3e3),
                secondary_text: color(0xc4c7c5),
                secondary: color(0x141414),
                muted: color(0x202020),
                active: color(0x303030),
                active_text: color(0xf2f2f2),
                primary: color(0xa8c7fa),
                primary_text: color(0x003258),
                border: color(0x232323),
                danger: color(0xf2b8b5),
                dark,
                high_contrast: false,
            }
        } else {
            Self {
                background: color(0xf8fafd),
                surface: color(0xffffff),
                text: color(0x1f1f1f),
                secondary_text: color(0x444746),
                secondary: color(0xf3f3f3),
                muted: color(0xf1f1f1),
                active: color(0xe7e7e7),
                active_text: color(0x262626),
                primary: color(0x0b57d0),
                primary_text: color(0xffffff),
                border: color(0xe1e1e1),
                danger: color(0xb3261e),
                dark,
                high_contrast: false,
            }
        }
    }
    /// The sidebar footer is a real opaque surface in both themes (and in high contrast).
    pub const fn storage_panel(self) -> u32 {
        self.surface
    }
    pub fn sheet_border(self) -> u32 {
        if self.high_contrast {
            self.border
        } else {
            mix(self.surface, self.border, 68)
        }
    }
    pub fn table_header(self) -> u32 {
        if self.high_contrast {
            self.secondary
        } else {
            mix(
                self.surface,
                if self.dark {
                    self.muted
                } else {
                    self.background
                },
                if self.dark { 39 } else { 70 },
            )
        }
    }
    pub fn file_card(self) -> u32 {
        if self.high_contrast || !self.dark {
            self.surface
        } else {
            color(0x121212)
        }
    }
    pub fn preview_well(self) -> u32 {
        if self.high_contrast {
            self.background
        } else if self.dark {
            color(0x0a0a0a)
        } else {
            color(0xf6f6f6)
        }
    }
    pub fn selected_row(self) -> u32 {
        if self.high_contrast {
            self.active
        } else {
            mix(self.surface, self.active, 74)
        }
    }
    pub fn selected_card(self) -> u32 {
        if self.high_contrast {
            self.active
        } else {
            mix(self.file_card(), self.active, 75)
        }
    }
    /// Keep check and selection affordances visible without a blue plate.
    pub fn selection_outline(self) -> u32 {
        if self.high_contrast {
            self.active
        } else {
            color(if self.dark { 0x858585 } else { 0x787878 })
        }
    }
    pub fn check_fill(self) -> u32 {
        if self.high_contrast {
            self.active
        } else {
            color(if self.dark { 0xc4c4c4 } else { 0x4d4d4d })
        }
    }
    pub fn check_ink(self) -> u32 {
        if self.high_contrast {
            self.active_text
        } else {
            color(if self.dark { 0x161616 } else { 0xffffff })
        }
    }
    pub fn muted_label(self) -> u32 {
        if self.high_contrast {
            self.secondary_text
        } else if self.dark {
            color(0x8e918f)
        } else {
            color(0x747775)
        }
    }
    pub fn by_theme(self, light: u32, dark: u32) -> u32 {
        if self.high_contrast {
            self.text
        } else {
            color(if self.dark { dark } else { light })
        }
    }
    pub fn for_theme(pref: Theme) -> Self {
        let dark = match pref {
            Theme::Dark => true,
            Theme::Light => false,
            Theme::System => system_dark(),
        };
        // Explicit OS high-contrast overrides app colors, not the saved preference.
        if high_contrast() {
            let c = |role| unsafe { GetSysColor(role) };
            Self {
                background: c(COLOR_WINDOW),
                surface: c(COLOR_WINDOW),
                text: c(COLOR_WINDOWTEXT),
                secondary_text: c(COLOR_WINDOWTEXT),
                secondary: c(COLOR_BTNFACE),
                muted: c(COLOR_BTNFACE),
                active: c(COLOR_HIGHLIGHT),
                active_text: c(COLOR_HIGHLIGHTTEXT),
                primary: c(COLOR_HIGHLIGHT),
                primary_text: c(COLOR_HIGHLIGHTTEXT),
                border: c(COLOR_WINDOWTEXT),
                danger: c(COLOR_WINDOWTEXT),
                dark,
                high_contrast: true,
            }
        } else {
            Self::standard(dark)
        }
    }
}

fn high_contrast() -> bool {
    let mut info = HIGHCONTRASTW {
        cbSize: core::mem::size_of::<HIGHCONTRASTW>() as u32,
        dwFlags: 0,
        lpszDefaultScheme: core::ptr::null_mut(),
    };
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            info.cbSize,
            (&mut info as *mut HIGHCONTRASTW).cast(),
            0,
        ) != 0
            && info.dwFlags & HCF_HIGHCONTRASTON != 0
    }
}

fn system_dark() -> bool {
    let mut light = 1u32;
    let mut size = core::mem::size_of::<u32>() as u32;
    let sub = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let key = wide("AppsUseLightTheme");
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            sub.as_ptr(),
            key.as_ptr(),
            RRF_RT_REG_DWORD,
            core::ptr::null_mut(),
            (&mut light as *mut u32).cast(),
            &mut size,
        )
    };
    result == 0 && light == 0
}

pub fn native_frame(hwnd: HWND, dark: bool) {
    let value = i32::from(dark && !high_contrast());
    // Documented DWM setting; ignores the attribute on unsupported Windows builds.
    unsafe {
        DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE as u32,
            (&value as *const i32).cast(),
            core::mem::size_of::<i32>() as u32,
        );
    }
}

/// Blend a pinned translucent web token over its true native background.
pub fn mix(base: u32, overlay: u32, percent: u32) -> u32 {
    let a = percent.min(100);
    let c = |shift: u32| -> u32 {
        ((((base >> shift) & 255u32) * (100u32 - a) + ((overlay >> shift) & 255u32) * a + 50u32)
            / 100u32)
            << shift
    };
    c(0) | c(8) | c(16)
}
