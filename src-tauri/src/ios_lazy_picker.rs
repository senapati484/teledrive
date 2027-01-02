use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IosLazyPhotoRef {
    pub id: String,
    pub name: String,
    pub mime: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IosPreparedLazyPhoto {
    pub path: String,
    pub size: u64,
    pub name: String,
    pub mime: String,
}

/// Validates an iOS lazy picker handle ID so path traversal (`../`, `/`, `\`, NUL)
/// can never escape `NSTemporaryDirectory()/teledrive_lazy_picker/`.
#[cfg(any(target_os = "ios", test))]
pub fn is_valid_lazy_photo_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[cfg(target_os = "ios")]
mod native {
    use super::{IosLazyPhotoRef, IosPreparedLazyPhoto};
    use std::ffi::{c_char, c_void, CStr, CString};
    use tokio::sync::oneshot;

    type PickCallback = extern "C" fn(*const c_char, *mut c_void);
    type PrepareCallback = extern "C" fn(
        *const c_char,
        i64,
        *const c_char,
        *const c_char,
        *const c_char,
        *mut c_void,
    );

    extern "C" {
        fn teledrive_ios_pick_photos(callback: PickCallback, ctx: *mut c_void);
        fn teledrive_ios_prepare_photo(
            id_utf8: *const c_char,
            callback: PrepareCallback,
            ctx: *mut c_void,
        );
        fn teledrive_ios_release_photo(id_utf8: *const c_char);
    }

    extern "C" fn on_picked(json_ptr: *const c_char, ctx: *mut c_void) {
        if ctx.is_null() {
            return;
        }
        let sender = unsafe { Box::from_raw(ctx as *mut oneshot::Sender<String>) };
        let json = if json_ptr.is_null() {
            "[]".to_string()
        } else {
            unsafe { CStr::from_ptr(json_ptr) }
                .to_string_lossy()
                .into_owned()
        };
        let _ = sender.send(json);
    }

    extern "C" fn on_prepared(
        path_ptr: *const c_char,
        size: i64,
        name_ptr: *const c_char,
        mime_ptr: *const c_char,
        err_ptr: *const c_char,
        ctx: *mut c_void,
    ) {
        if ctx.is_null() {
            return;
        }
        let sender = unsafe {
            Box::from_raw(ctx as *mut oneshot::Sender<Result<IosPreparedLazyPhoto, String>>)
        };
        if !err_ptr.is_null() {
            let msg = unsafe { CStr::from_ptr(err_ptr) }
                .to_string_lossy()
                .into_owned();
            let _ = sender.send(Err(msg));
            return;
        }
        if path_ptr.is_null() {
            let _ = sender.send(Err("iOS photo staging returned no path".to_string()));
            return;
        }
        let path = unsafe { CStr::from_ptr(path_ptr) }
            .to_string_lossy()
            .into_owned();
        let name = if name_ptr.is_null() {
            "media".to_string()
        } else {
            unsafe { CStr::from_ptr(name_ptr) }
                .to_string_lossy()
                .into_owned()
        };
        let mime = if mime_ptr.is_null() {
            "application/octet-stream".to_string()
        } else {
            unsafe { CStr::from_ptr(mime_ptr) }
                .to_string_lossy()
                .into_owned()
        };
        let _ = sender.send(Ok(IosPreparedLazyPhoto {
            path,
            size: size.max(0) as u64,
            name,
            mime,
        }));
    }

    pub async fn pick_photos() -> Result<Vec<IosLazyPhotoRef>, String> {
        let (tx, rx) = oneshot::channel::<String>();
        let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
        unsafe {
            teledrive_ios_pick_photos(on_picked, ctx);
        }
        let json = rx
            .await
            .map_err(|_| "iOS photo picker channel closed unexpectedly".to_string())?;
        serde_json::from_str::<Vec<IosLazyPhotoRef>>(&json)
            .map_err(|e| format!("Failed to parse iOS picker results: {e}"))
    }

    pub async fn prepare_photo(id: String) -> Result<IosPreparedLazyPhoto, String> {
        if !super::is_valid_lazy_photo_id(&id) {
            return Err("Invalid photo handle id".to_string());
        }
        let c_id = CString::new(id).map_err(|_| "Invalid photo handle id".to_string())?;
        let (tx, rx) = oneshot::channel::<Result<IosPreparedLazyPhoto, String>>();
        let ctx = Box::into_raw(Box::new(tx)) as *mut c_void;
        unsafe {
            teledrive_ios_prepare_photo(c_id.as_ptr(), on_prepared, ctx);
        }
        rx.await
            .map_err(|_| "iOS photo preparation channel closed unexpectedly".to_string())?
    }

    pub fn release_photo(id: &str) {
        if !super::is_valid_lazy_photo_id(id) {
            return;
        }
        if let Ok(c_id) = CString::new(id) {
            unsafe {
                teledrive_ios_release_photo(c_id.as_ptr());
            }
        }
    }
}

#[tauri::command]
pub async fn ios_pick_photos_lazy() -> Result<Vec<IosLazyPhotoRef>, String> {
    #[cfg(target_os = "ios")]
    {
        native::pick_photos().await
    }
    #[cfg(not(target_os = "ios"))]
    {
        Err("ios_pick_photos_lazy is only available on iOS".to_string())
    }
}

#[tauri::command]
pub async fn ios_prepare_lazy_photo(id: String) -> Result<IosPreparedLazyPhoto, String> {
    #[cfg(target_os = "ios")]
    {
        native::prepare_photo(id).await
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = id;
        Err("ios_prepare_lazy_photo is only available on iOS".to_string())
    }
}

#[tauri::command]
pub fn ios_release_lazy_photo(id: String) {
    #[cfg(target_os = "ios")]
    {
        native::release_photo(&id);
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = id;
    }
}

#[cfg(test)]
mod tests {
    use super::is_valid_lazy_photo_id;

    #[test]
    fn validates_lazy_photo_handle_ids() {
        assert!(is_valid_lazy_photo_id("A1B2C3D4-E5F6-7890-1234-567890ABCDEF"));
        assert!(is_valid_lazy_photo_id("photo_123-abc"));
        assert!(!is_valid_lazy_photo_id(""));
        assert!(!is_valid_lazy_photo_id("../secret"));
        assert!(!is_valid_lazy_photo_id("foo/bar"));
        assert!(!is_valid_lazy_photo_id("foo\\bar"));
        assert!(!is_valid_lazy_photo_id(".."));
        assert!(!is_valid_lazy_photo_id(&"a".repeat(129)));
    }
}
