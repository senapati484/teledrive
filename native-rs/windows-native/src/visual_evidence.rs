//! Bounded visual evidence for the disposable, offline Windows smoke profile.
//! The GDI client renderer paints into an application-owned DIB: no desktop
//! capture, other apps, user profile files, or remote data are involved.
use std::{fs::OpenOptions, io::Write, path::Path, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HANDLE, HWND},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, ReleaseDC,
        SelectObject,
    },
};

struct WindowDc(HWND, HDC);
impl Drop for WindowDc {
    fn drop(&mut self) {
        unsafe { ReleaseDC(self.0, self.1) };
    }
}
struct MemoryDc(HDC);
impl Drop for MemoryDc {
    fn drop(&mut self) {
        unsafe { DeleteDC(self.0) };
    }
}
struct Dib(HBITMAP);
impl Drop for Dib {
    fn drop(&mut self) {
        unsafe { DeleteObject(self.0) };
    }
}
struct Selected(HDC, HANDLE);
impl Drop for Selected {
    fn drop(&mut self) {
        unsafe { SelectObject(self.0, self.1) };
    }
}

pub fn capture(
    hwnd: HWND,
    path: &Path,
    width: i32,
    height: i32,
    render: impl FnOnce(HDC) -> bool,
) -> Result<(), String> {
    // Exactly one 32-bit pixel per client coordinate, up to 12 MiB.
    let bytes = usize::try_from(width)
        .ok()
        .zip(usize::try_from(height).ok())
        .and_then(|(w, h)| w.checked_mul(h))
        .and_then(|n| n.checked_mul(4))
        .filter(|n| *n > 0 && *n <= 12 * 1024 * 1024)
        .ok_or("Visual smoke client size is invalid or exceeds the capture limit.")?;
    if !path.is_absolute() {
        return Err("Visual smoke destination must be absolute.".into());
    }
    let bitmap_info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: 40,
            biWidth: width,
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB,
            biSizeImage: bytes as u32,
            ..Default::default()
        },
        ..Default::default()
    };
    let window = WindowDc(hwnd, unsafe { GetDC(hwnd) });
    if window.1.is_null() {
        return Err("Could not acquire the application's visual smoke device context.".into());
    }
    let memory = MemoryDc(unsafe { CreateCompatibleDC(window.1) });
    if memory.0.is_null() {
        return Err("Could not allocate the visual smoke device context.".into());
    }
    let mut dib_bits = null_mut();
    let raw = unsafe {
        CreateDIBSection(
            window.1,
            &bitmap_info,
            DIB_RGB_COLORS,
            &mut dib_bits,
            null_mut(),
            0,
        )
    };
    if raw.is_null() {
        return Err("Could not allocate the visual smoke image.".into());
    }
    let bitmap = Dib(raw);
    if dib_bits.is_null() {
        return Err("Visual smoke image has no pixels.".into());
    }
    let old = unsafe { SelectObject(memory.0, bitmap.0) };
    if old.is_null() || old as isize == -1 {
        return Err("Could not select the visual smoke image.".into());
    }
    let _selected = Selected(memory.0, old);
    if !render(memory.0) || unsafe { GdiFlush() } == 0 {
        return Err("The native visual smoke image did not render.".into());
    }
    let mut header = Vec::with_capacity(54);
    header.extend_from_slice(b"BM");
    header.extend_from_slice(&((bytes + 54) as u32).to_le_bytes());
    header.extend_from_slice(&[0; 4]);
    header.extend_from_slice(&54u32.to_le_bytes());
    header.extend_from_slice(&40u32.to_le_bytes());
    header.extend_from_slice(&width.to_le_bytes());
    header.extend_from_slice(&(-height).to_le_bytes());
    header.extend_from_slice(&1u16.to_le_bytes());
    header.extend_from_slice(&32u16.to_le_bytes());
    header.extend_from_slice(&0u32.to_le_bytes());
    header.extend_from_slice(&(bytes as u32).to_le_bytes());
    header.extend_from_slice(&[0; 16]);
    debug_assert_eq!(header.len(), 54);
    // The DIB is selected, GDI writes are flushed, and RAII keeps its bytes
    // valid until after the write. BMP BI_RGB ignores the reserved fourth byte.
    let pixels = unsafe { std::slice::from_raw_parts(dib_bits.cast::<u8>(), bytes) };
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| "Could not create the visual smoke image.")?;
    file.write_all(&header)
        .and_then(|_| file.write_all(pixels))
        .and_then(|_| file.sync_all())
        .map_err(|_| "Could not finish writing the visual smoke image.".to_owned())
}
