// SPDX-License-Identifier: GPL-3.0-only
//! Thread-safe, process-private Win32 typefaces from the pinned upstream web
//! font masters. No OS install, registry, temp files or runtime requests.
use std::{ptr::null, sync::OnceLock};
use windows_sys::Win32::{
    Foundation::HANDLE,
    Graphics::Gdi::{
        AddFontMemResourceEx, CreateFontW, DEFAULT_CHARSET, DEFAULT_PITCH, HFONT,
        RemoveFontMemResourceEx,
    },
};

/// Original CSS preference: Google Sans, Inter, the Windows platform sans,
/// then Roboto. Missing code points are left to Windows' platform behavior,
/// which need not match Chromium's linking for a private face or native EDIT.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Family {
    GoogleSans,
    Inter,
    Roboto,
}
impl Family {
    fn label(self) -> &'static str {
        match self {
            Self::GoogleSans => "Google Sans",
            Self::Inter => "Inter",
            Self::Roboto => "Roboto",
        }
    }
}

struct Bundle {
    raw_size: usize,
    chunks: &'static [&'static [u8]],
}
#[path = "../assets/fonts/bundles.rs"]
mod bundles;

impl Bundle {
    fn decode(&self, family: Family) -> Result<Vec<u8>, FontRegistrationError> {
        const MAX_BYTES: usize = 12 * 1024 * 1024;
        if self.raw_size < 40 || self.raw_size > MAX_BYTES {
            return Err(FontRegistrationError(family));
        }
        // Permit a zlib trailer which starts in a different source chunk.
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(self.raw_size + 1)
            .map_err(|_| FontRegistrationError(family))?;
        bytes.resize(self.raw_size + 1, 0u8);
        let used = miniz_oxide::inflate::decompress_slice_iter_to_slice(
            &mut bytes,
            self.chunks.iter().copied(),
            true,  // zlib stream, not loose raw deflate
            false, // always validate the Adler trailer
        )
        .map_err(|_| FontRegistrationError(family))?;
        if used != self.raw_size || bytes.get(..4) != Some(b"ttcf") {
            return Err(FontRegistrationError(family));
        }
        bytes.truncate(used);
        Ok(bytes)
    }
}

struct Collection {
    family: Family,
    // One TTC (not WOFF2) per family. Common tables are shared, but every
    // declared browser weight is a real native outline, never a fake bold.
    bundle: &'static Bundle,
    faces: &'static [(i32, &'static str)],
}

const COLLECTIONS: [Collection; 3] = [
    Collection {
        family: Family::GoogleSans,
        bundle: &bundles::GOOGLE_SANS,
        faces: &[
            (400, "Google Sans"),
            (500, "Google Sans Medium"),
            (600, "Google Sans SemiBold"),
            (700, "Google Sans"),
        ],
    },
    Collection {
        family: Family::Inter,
        bundle: &bundles::INTER,
        faces: &[
            (400, "Inter"),
            (500, "Inter Medium"),
            (600, "Inter SemiBold"),
            (700, "Inter"),
        ],
    },
    Collection {
        family: Family::Roboto,
        bundle: &bundles::ROBOTO,
        faces: &[(400, "Roboto"), (500, "Roboto Medium"), (700, "Roboto")],
    },
];

fn collection(family: Family) -> &'static Collection {
    &COLLECTIONS[match family {
        Family::GoogleSans => 0,
        Family::Inter => 1,
        Family::Roboto => 2,
    }]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FontRegistrationError(Family);
impl std::fmt::Display for FontRegistrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Could not register the bundled {} typeface",
            self.0.label()
        )
    }
}
impl std::error::Error for FontRegistrationError {}

#[derive(Default)]
struct ResourceHandles([usize; COLLECTIONS.len()]);
impl Drop for ResourceHandles {
    fn drop(&mut self) {
        for &handle in &self.0 {
            if handle != 0 {
                unsafe {
                    RemoveFontMemResourceEx(handle as HANDLE);
                }
            }
        }
    }
}

static REGISTERED: OnceLock<Result<ResourceHandles, FontRegistrationError>> = OnceLock::new();

/// Windows unloads these process-private resources at exit. If one collection
/// fails, drop earlier handles immediately and report the exact family;
/// callers may retain a usable, explicit platform fallback.
pub(crate) fn initialize() -> Result<(), FontRegistrationError> {
    REGISTERED
        .get_or_init(|| {
            let mut installed = ResourceHandles::default();
            for (i, family) in COLLECTIONS.iter().enumerate() {
                let data = family.bundle.decode(family.family)?;
                let length =
                    u32::try_from(data.len()).map_err(|_| FontRegistrationError(family.family))?;
                let mut count = 0u32;
                // The pNumFonts out-parameter is typed const by windows-sys.
                // Give the API writable provenance from a real mutable u32.
                let handle = unsafe {
                    AddFontMemResourceEx(data.as_ptr().cast(), length, null(), &mut count)
                };
                installed.0[i] = handle as usize;
                if handle.is_null() || count == 0 {
                    return Err(FontRegistrationError(family.family));
                }
            }
            Ok(installed)
        })
        .as_ref()
        .map(|_| ())
        .map_err(|e| *e)
}

/// For the Win32 dialog template's ordinary, normal-weight typeface.
pub(crate) fn ui_family() -> &'static str {
    if initialize().is_ok() {
        "Google Sans"
    } else {
        "Segoe UI"
    }
}

fn pick(family: Family, requested: i32) -> (i32, &'static str) {
    let range = collection(family).faces;
    // CSS fallback priority for sparse discrete declarations: 400–500 look
    // towards 500 first; above 500 prefer heavier before lighter.
    let actual = if (400..=500).contains(&requested) {
        range
            .iter()
            .find(|(weight, _)| *weight >= requested && *weight <= 500)
            .or_else(|| range.iter().rev().find(|(weight, _)| *weight < requested))
    } else if requested > 500 {
        range
            .iter()
            .find(|(weight, _)| *weight >= requested)
            .or_else(|| range.last())
    } else {
        range
            .iter()
            .rev()
            .find(|(weight, _)| *weight <= requested)
            .or_else(|| range.first())
    };
    *actual.unwrap_or(&range[0])
}

/// Build a HFONT with the requested physical-pixel em height. The caller
/// owns it and must restore the target DC's previous font before deletion.
pub(crate) fn font_px(height: i32, weight: i32, quality: u32) -> HFONT {
    font_px_for(Family::GoogleSans, height, weight, quality)
}

pub(crate) fn font_px_for(family: Family, height: i32, weight: i32, quality: u32) -> HFONT {
    let (weight, face) = if initialize().is_ok() {
        pick(family, weight)
    } else {
        (weight, ui_family())
    };
    let face: Vec<u16> = face.encode_utf16().chain(Some(0)).collect();
    unsafe {
        CreateFontW(
            -height.clamp(1, 2048),
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            0,
            0,
            quality,
            DEFAULT_PITCH as u32,
            face.as_ptr(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ptr::null_mut;
    use windows_sys::Win32::Graphics::Gdi::*;

    fn u16_at(bytes: &[u8], n: usize) -> u16 {
        u16::from_be_bytes(bytes[n..n + 2].try_into().unwrap())
    }
    fn u32_at(bytes: &[u8], n: usize) -> usize {
        u32::from_be_bytes(bytes[n..n + 4].try_into().unwrap()) as usize
    }
    fn embedded_table<'a>(data: &'a [u8], face: usize, tag: &[u8; 4]) -> &'a [u8] {
        assert_eq!(&data[..4], b"ttcf");
        assert!(face < u32_at(data, 8));
        let start = u32_at(data, 12 + face * 4);
        let tables = usize::from(u16_at(data, start + 4));
        for i in 0..tables {
            let t = start + 12 + 16 * i;
            if data.get(t..t + 4) == Some(&tag[..]) {
                let at = u32_at(data, t + 8);
                let len = u32_at(data, t + 12);
                return &data[at..at + len];
            }
        }
        panic!("Missing font table: {:?}", tag);
    }

    struct Canvas {
        dc: HDC,
        bmp: HBITMAP,
        old: HGDIOBJ,
        pixels: *mut u32,
    }
    impl Canvas {
        const WIDTH: i32 = 360;
        const HEIGHT: i32 = 72;
        fn new() -> Self {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: Self::WIDTH,
                    biHeight: -Self::HEIGHT,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            unsafe {
                let dc = CreateCompatibleDC(null_mut());
                assert!(!dc.is_null());
                let mut pixels = null_mut();
                let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
                assert!(!bmp.is_null() && !pixels.is_null());
                let old = SelectObject(dc, bmp);
                assert!(!old.is_null() && old as isize != -1);
                Self {
                    dc,
                    bmp,
                    old,
                    pixels: pixels.cast(),
                }
            }
        }
        fn ink(&self) -> usize {
            unsafe {
                GdiFlush();
            }
            let pixels = unsafe {
                std::slice::from_raw_parts(self.pixels, (Self::WIDTH * Self::HEIGHT) as usize)
            };
            pixels.iter().filter(|&&p| p & 0x00ff_ffff != 0).count()
        }
    }
    impl Drop for Canvas {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.dc, self.old);
                DeleteDC(self.dc);
                DeleteObject(self.bmp);
            }
        }
    }

    struct SelectedFont(HDC, HFONT, HGDIOBJ);
    impl Drop for SelectedFont {
        fn drop(&mut self) {
            unsafe {
                SelectObject(self.0, self.2);
                DeleteObject(self.1);
            }
        }
    }

    fn gdi_table(dc: HDC, tag: [u8; 4]) -> Vec<u8> {
        unsafe {
            let tag = u32::from_le_bytes(tag);
            let n = GetFontData(dc, tag, 0, null_mut(), 0);
            assert_ne!(n, GDI_ERROR as u32);
            let mut table = vec![0u8; n as usize];
            assert_eq!(GetFontData(dc, tag, 0, table.as_mut_ptr().cast(), n), n);
            table
        }
    }

    #[test]
    fn original_declared_weights_are_available_without_synthesis() {
        assert_eq!(pick(Family::GoogleSans, 600), (600, "Google Sans SemiBold"));
        assert_eq!(pick(Family::Roboto, 600).0, 700);
        for c in &COLLECTIONS {
            let bytes = c.bundle.decode(c.family).unwrap();
            for (face, (expected, _)) in c.faces.iter().enumerate() {
                let weight = u16_at(embedded_table(&bytes, face, b"OS/2"), 4);
                assert_eq!(i32::from(weight), *expected);
            }
        }
    }

    #[test]
    fn physical_gdi_realizes_licensed_outlines_and_glyphs_at_96_and_144_dpi() {
        initialize().unwrap();
        assert_eq!(ui_family(), "Google Sans");
        let rms = Canvas::new();
        let data = COLLECTIONS
            .each_ref()
            .map(|c| c.bundle.decode(c.family).unwrap());
        let mut normal_width = None;
        for dpi in [96i32, 144] {
            let physical = 18 * dpi / 96;
            for (c, bytes) in COLLECTIONS.iter().zip(&data) {
                for (face, &(weight, expected_name)) in c.faces.iter().enumerate() {
                    let font = if c.family == Family::GoogleSans {
                        font_px(physical, weight, NONANTIALIASED_QUALITY as u32)
                    } else {
                        font_px_for(c.family, physical, weight, NONANTIALIASED_QUALITY as u32)
                    };
                    assert!(!font.is_null());
                    unsafe {
                        let old = SelectObject(rms.dc, font);
                        assert!(!old.is_null() && old as isize != -1);
                        let _selection = SelectedFont(rms.dc, font, old);
                        let mut buf = [0u16; 64];
                        let n = GetTextFaceW(rms.dc, buf.len() as i32, buf.as_mut_ptr());
                        assert!(n > 0);
                        let end = buf.iter().position(|&x| x == 0).unwrap_or(n as usize);
                        assert_eq!(String::from_utf16(&buf[..end]).unwrap(), expected_name);
                        // Prove it is the bundled physical face, not a system
                        // fallback or GDI synthesis with the same LOGFONT request.
                        let os2 = gdi_table(rms.dc, *b"OS/2");
                        assert_eq!(u16_at(&os2, 4), weight as u16);
                        assert_eq!(os2, embedded_table(bytes, face, b"OS/2"));
                        assert_eq!(
                            gdi_table(rms.dc, *b"cmap"),
                            embedded_table(bytes, face, b"cmap")
                        );

                        let phrase = if c.family == Family::GoogleSans {
                            "AV Drive ЖЁя धक"
                        } else {
                            "AV Drive ЖЁя"
                        };
                        let glyphs: Vec<u16> = phrase.encode_utf16().collect();
                        let mut indices = vec![0; glyphs.len()];
                        assert_eq!(
                            GetGlyphIndicesW(
                                rms.dc,
                                glyphs.as_ptr(),
                                glyphs.len() as i32,
                                indices.as_mut_ptr(),
                                GGI_MARK_NONEXISTING_GLYPHS
                            ),
                            glyphs.len() as u32
                        );
                        assert!(
                            indices.iter().all(|&x| x != 0xffff),
                            "missing glyph in {phrase}"
                        );
                        assert_ne!(
                            PatBlt(rms.dc, 0, 0, Canvas::WIDTH, Canvas::HEIGHT, BLACKNESS),
                            0
                        );
                        SetTextColor(rms.dc, 0x00ff_ffff);
                        SetBkMode(rms.dc, TRANSPARENT as i32);
                        assert_ne!(
                            TextOutW(rms.dc, 10, 10, glyphs.as_ptr(), glyphs.len() as i32),
                            0
                        );
                        assert!(rms.ink() > 30);
                        if c.family == Family::GoogleSans && weight == 400 {
                            let mut pt = windows_sys::Win32::Foundation::SIZE::default();
                            assert_ne!(
                                GetTextExtentPoint32W(
                                    rms.dc,
                                    glyphs.as_ptr(),
                                    glyphs.len() as i32,
                                    &mut pt
                                ),
                                0
                            );
                            if let Some(at_96) = normal_width {
                                assert!(pt.cx > at_96);
                            } else {
                                normal_width = Some(pt.cx);
                            }
                        }
                    }
                }
            }
        }
    }
}
