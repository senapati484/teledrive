//! Short-lived native GDI compositor for the original Drive page entrance.
use crate::{motion::Frame, paint::Rect};
use std::ptr::null_mut;
use windows_sys::Win32::Graphics::Gdi::*;

pub fn shift(frame: Frame, dpi: u32) -> (i32, i32) {
    let scale = dpi as f32 / 96.0;
    (
        (frame.offset_x * scale).round() as i32,
        (frame.offset_y * scale).round() as i32,
    )
}

pub unsafe fn composite_enter(
    target: HDC,
    client: Rect,
    body: Rect,
    dpi: u32,
    frame: Frame,
    background: u32,
    mut render: impl FnMut(HDC) -> bool,
) -> bool {
    if body.w <= 0 || body.h <= 0 || i64::from(client.w) * i64::from(client.h) > 16_777_216 {
        return false;
    }
    let alpha = (frame.opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
    let (dx, dy) = shift(frame, dpi);
    if alpha == 255 && dx == 0 && dy == 0 {
        return render(target);
    }
    unsafe {
        let source = CreateCompatibleDC(target);
        if source.is_null() {
            return false;
        }
        let bitmap = CreateCompatibleBitmap(target, client.w, client.h);
        if bitmap.is_null() {
            DeleteDC(source);
            return false;
        }
        let old = SelectObject(source, bitmap);
        if old.is_null() || old as isize == -1 {
            DeleteObject(bitmap);
            DeleteDC(source);
            return false;
        }
        let mut ok = render(source);
        if ok && body.y > 0 {
            // The original fixed top bar (including the sibling EDIT) does
            // not fade or slide with the mounted Drive body.
            ok = BitBlt(target, 0, 0, client.w, body.y, source, 0, 0, SRCCOPY) != 0;
        }
        if ok {
            let saved = SaveDC(target);
            if saved == 0 {
                ok = false;
            } else {
                let visible = IntersectClipRect(
                    target,
                    body.x,
                    body.y,
                    body.x.saturating_add(body.w),
                    body.y.saturating_add(body.h),
                );
                if visible == ERROR as i32 {
                    ok = false;
                } else {
                    let brush = CreateSolidBrush(background);
                    if brush.is_null() {
                        ok = false;
                    } else {
                        ok = FillRect(target, &body.win(), brush) != 0
                            || visible == NULLREGION as i32;
                        DeleteObject(brush);
                        if ok && alpha != 0 && visible != NULLREGION as i32 {
                            let blend = BLENDFUNCTION {
                                BlendOp: AC_SRC_OVER as u8,
                                BlendFlags: 0,
                                SourceConstantAlpha: alpha,
                                AlphaFormat: 0,
                            };
                            ok = GdiAlphaBlend(
                                target,
                                body.x + dx,
                                body.y + dy,
                                body.w,
                                body.h,
                                source,
                                body.x,
                                body.y,
                                body.w,
                                body.h,
                                blend,
                            ) != 0;
                        }
                    }
                }
                RestoreDC(target, saved);
            }
        }
        SelectObject(source, old);
        DeleteObject(bitmap);
        DeleteDC(source);
        ok
    }
}
