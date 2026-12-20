//! Tauri desktop IPC or an explicitly local HTTP origin; no external network fallback.
use js_sys::{Function, Promise, Reflect, JSON};
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

pub async fn call(req: Value) -> Result<Value, String> {
    let win = web_sys::window().ok_or("No application window")?;
    if loopback(&win) {
        return localhost(&win, req).await;
    }
    let host = Reflect::get(win.as_ref(), &"__TAURI_INTERNALS__".into())
        .map_err(|_| "TeleDrive desktop is not connected")?;
    let Some(invoke) = Reflect::get(&host, &"invoke".into())
        .ok()
        .and_then(|f| f.dyn_into::<Function>().ok())
    else {
        return localhost(&win, req).await;
    };
    let msg = JSON::parse(&serde_json::json!({"request":req}).to_string())
        .map_err(|_| "Invalid request")?;
    let promise = invoke
        .call2(&host, &JsValue::from_str("re_ui"), &msg)
        .map_err(|_| "Could not reach TeleDrive desktop")?;
    let result=JsFuture::from(Promise::resolve(&promise)).await.map_err(|err|{
        // Expose only an explicit host-sanitized message. Raw IPC errors may contain private paths/tokens.
        Reflect::get(&err,&"publicMessage".into()).ok().and_then(|x|x.as_string()).filter(|x|!x.is_empty()&&x.len()<=360)
          .unwrap_or_else(||"TeleDrive could not complete that action. Check the native connection and try again.".to_owned())
    })?;
    if result.is_null() || result.is_undefined() {
        return Ok(Value::Null);
    }
    let s = JSON::stringify(&result)
        .ok()
        .and_then(|s| s.as_string())
        .ok_or("Invalid reply from TeleDrive")?;
    serde_json::from_str(&s).map_err(|_| "Invalid reply from TeleDrive".into())
}

async fn localhost(win: &web_sys::Window, req: Value) -> Result<Value, String> {
    use web_sys::{
        Request, RequestCache, RequestCredentials, RequestInit, RequestMode, RequestRedirect,
        Response,
    };
    let loc = win.location();
    let proto = loc.protocol().unwrap_or_default();
    if !matches!(proto.as_str(), "http:" | "https:")
        || !matches!(
            loc.hostname().unwrap_or_default().as_str(),
            "127.0.0.1" | "[::1]" | "localhost"
        )
    {
        return Err("Open this interface in the native TeleDrive application.".into());
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_mode(RequestMode::SameOrigin);
    init.set_redirect(RequestRedirect::Error);
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_cache(RequestCache::NoStore);
    init.set_body(&JsValue::from_str(&req.to_string()));
    let request = Request::new_with_str_and_init("/api", &init)
        .map_err(|_| "Could not create local request")?;
    request
        .headers()
        .set("Content-Type", "application/json")
        .map_err(|_| "Could not set content type")?;
    request
        .headers()
        .set("X-Re-TeleDrive", "1")
        .map_err(|_| "Could not verify request")?;
    let resp = JsFuture::from(win.fetch_with_request(&request))
        .await
        .map_err(|_| "Local TeleDrive service is unavailable")?
        .dyn_into::<Response>()
        .map_err(|_| "Invalid local response")?;
    let status = resp.status();
    if !resp.ok() {
        return Err(match status {
            401 | 403 => {
                "The native host denied this request. Reopen TeleDrive or sign in again.".into()
            }
            404 => "This version of the native host does not support that action.".into(),
            429 => "Too many requests. Wait before trying again.".into(),
            _ => format!("TeleDrive could not complete the action (HTTP {status})."),
        });
    }
    let text = JsFuture::from(resp.text().map_err(|_| "Could not read local reply")?)
        .await
        .map_err(|_| "Could not read local reply")?
        .as_string()
        .ok_or("Invalid local reply")?;
    if text.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str(&text).map_err(|_| "Invalid JSON from the local TeleDrive service".into())
}

pub fn loopback(w: &web_sys::Window) -> bool {
    let l = w.location();
    matches!(
        l.protocol().unwrap_or_default().as_str(),
        "http:" | "https:"
    ) && matches!(
        l.hostname().unwrap_or_default().as_str(),
        "127.0.0.1" | "[::1]" | "localhost"
    )
}
pub async fn upload(file: web_sys::File, folder: Option<String>) -> Result<(), String> {
    use web_sys::{
        Request, RequestCache, RequestCredentials, RequestInit, RequestMode, RequestRedirect,
        Response,
    };
    let w = web_sys::window().ok_or("No application window")?;
    if !loopback(&w) {
        return Err("Browser streaming is only available from the local host".into());
    }
    let init = RequestInit::new();
    init.set_method("POST");
    init.set_mode(RequestMode::SameOrigin);
    init.set_redirect(RequestRedirect::Error);
    init.set_credentials(RequestCredentials::SameOrigin);
    init.set_cache(RequestCache::NoStore);
    init.set_body(file.as_ref());
    let url = folder
        .map(|id| {
            format!(
                "/upload?folderId={}",
                String::from(js_sys::encode_uri_component(&id))
            )
        })
        .unwrap_or_else(|| "/upload".into());
    let r = Request::new_with_str_and_init(&url, &init).map_err(|_| "Could not start upload")?;
    for (k, v) in [
        ("Content-Type", "application/octet-stream".to_owned()),
        ("X-Re-TeleDrive", "1".to_owned()),
        (
            "X-File-Name",
            String::from(js_sys::encode_uri_component(&file.name())),
        ),
    ] {
        r.headers()
            .set(k, &v)
            .map_err(|_| "Could not set upload headers")?;
    }
    let response = JsFuture::from(w.fetch_with_request(&r))
        .await
        .map_err(|_| "Upload interrupted")?
        .dyn_into::<Response>()
        .map_err(|_| "Invalid upload response")?;
    if !response.ok() {
        return Err(format!(
            "Upload could not complete (HTTP {}).",
            response.status()
        ));
    }
    Ok(())
}
pub fn valid_download_url(url: &str) -> bool {
    url.strip_prefix("/files/").is_some_and(|token| {
        !token.is_empty()
            && token.len() <= 512
            && token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
    })
}
pub fn start_download(v: &Value) -> Result<(), String> {
    let w = web_sys::window().ok_or("No application window")?;
    if !loopback(&w) {
        return Err("Download links can only be used on the local host".into());
    }
    let url = v["url"]
        .as_str()
        .filter(|u| valid_download_url(u))
        .ok_or("Invalid native download URL")?;
    let filename = v["name"]
        .as_str()
        .filter(|n| {
            !n.is_empty()
                && n.len() <= 1024
                && !n.contains(['/', char::from(92)])
                && !n.chars().any(char::is_control)
        })
        .unwrap_or("download");
    let doc = w.document().ok_or("No document")?;
    let link = doc
        .create_element("a")
        .ok()
        .and_then(|e| e.dyn_into::<web_sys::HtmlAnchorElement>().ok())
        .ok_or("Cannot create download")?;
    link.set_href(url);
    link.set_download(filename);
    link.set_rel("noreferrer");
    let b = doc.body().ok_or("No document body")?;
    b.append_child(&link).map_err(|_| "Cannot offer download")?;
    link.click();
    link.remove();
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn token_paths_are_single_safe_segments() {
        assert!(valid_download_url("/files/Abc-12_3"));
        for v in [
            "https://site.test/a",
            "//site.test/a",
            "/files/",
            "/files/../api",
            "/files/a?evil",
            "/files/a%2fb",
        ] {
            assert!(!valid_download_url(v));
        }
    }
}
