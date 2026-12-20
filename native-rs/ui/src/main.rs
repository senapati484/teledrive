//! Rust/WASM presentation for the staged native port. No auth or file data is persisted by this UI.
mod auth;
mod bridge;
mod drive;
mod layout;
mod preview;
mod settings;
use serde::Deserialize;
use serde_json::{json, Value};
use std::cell::RefCell;
use wasm_bindgen::{prelude::*, JsCast};
use wasm_bindgen_futures::spawn_local;
use web_sys::{Element, Event, HtmlDialogElement, HtmlInputElement, HtmlSelectElement};
#[derive(Debug, Deserialize, Default, Clone)]
pub struct Item {
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub starred: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub modified: Value,
}
impl Item {
    pub fn folder(&self) -> bool {
        self.kind == "folder"
    }
}
#[derive(Default, Clone)]
pub enum Overlay {
    #[default]
    None,
    New,
    Menu(String),
    Text(String, Option<String>),
    Confirm(String, Option<String>),
    Detail(String),
    Preview(String, Value),
    Move {
        id: String,
        path: Vec<(String, String)>,
        folders: Vec<Item>,
    },
}
#[derive(Default)]
pub struct App {
    qr: Option<Vec<Vec<bool>>>,
    expires: Option<u64>,
    auth: String,
    mode: String,
    lang: String,
    theme: String,
    scope: String,
    path: Vec<(String, String)>,
    query: String,
    items: Vec<Item>,
    caps: Vec<String>,
    error: Option<String>,
    name: Option<String>,
    usage: Option<u64>,
    busy: bool,
    loaded: bool,
    grid: bool,
    filter: String,
    sort: String,
    limit: usize,
    overlay: Overlay,
    drawer: bool,
    settings: String,
}
impl App {
    fn new() -> Self {
        Self {
            lang: "en".into(),
            theme: "system".into(),
            scope: "drive".into(),
            filter: "all".into(),
            sort: "nameAsc".into(),
            settings: "account".into(),
            limit: 100,
            ..Default::default()
        }
    }
    fn can(&self, s: &str) -> bool {
        self.caps.iter().any(|c| c == s)
    }
    fn get(&self, id: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.id == id)
    }
    fn folder(&self) -> Option<&str> {
        self.path.last().map(|p| p.0.as_str())
    }
    fn nav(&mut self, scope: &str) {
        self.scope = scope.to_owned();
        self.query.clear();
        self.path.clear();
        self.drawer = false;
        self.overlay = Overlay::None;
        self.filter = "all".into();
        self.limit = 100;
        self.sort = if scope == "recent" {
            "recent"
        } else {
            "nameAsc"
        }
        .into();
        self.items.clear();
        self.loaded = false;
    }
}
thread_local! {static APP:RefCell<App>=RefCell::new(App::new());}
fn read<T>(f: impl FnOnce(&App) -> T) -> T {
    APP.with(|a| f(&a.borrow()))
}
fn edit<T>(f: impl FnOnce(&mut App) -> T) -> T {
    APP.with(|a| f(&mut a.borrow_mut()))
}
pub fn esc(value: &str) -> String {
    let mut s = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\'' => s.push_str("&#39;"),
            _ => s.push(c),
        }
    }
    s
}
pub fn notice(a: &App) -> String {
    a.error
        .as_deref()
        .map(|e| format!("<p class='notice' role='alert'>{}</p>", esc(e)))
        .unwrap_or_default()
}
fn doc() -> web_sys::Document {
    web_sys::window()
        .expect("webview window")
        .document()
        .expect("webview document")
}
fn input(id: &str) -> String {
    doc()
        .get_element_by_id(id)
        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
        .map(|i| i.value())
        .unwrap_or_default()
}
fn render() {
    let d = doc();
    let Some(root) = d.get_element_by_id("root") else {
        return;
    };
    read(|a| {
        if let Some(el) = d.document_element() {
            let _ = el.set_attribute("data-theme", &a.theme);
            let _ = el.set_attribute("lang", &a.lang);
        }
        let html = if a.auth == "ready" {
            layout::shell(
                a,
                if a.scope == "settings" {
                    settings::page(a)
                } else {
                    drive::view(a)
                },
            ) + &drive::overlay(a)
        } else {
            auth::page(a)
        };
        let address = format!("{}:{}:{}", a.auth, a.scope, a.folder().unwrap_or(""));
        let prev_y = if root.get_attribute("data-screen").as_deref() == Some(&address) {
            d.get_element_by_id("main").map(|m| m.scroll_top())
        } else {
            None
        };
        root.set_inner_html(&html);
        let _ = root.set_attribute("data-screen", &address);
        if let (Some(y), Some(main)) = (prev_y, d.get_element_by_id("main")) {
            main.set_scroll_top(y);
        }

        let _ = root.set_attribute("aria-busy", if a.busy { "true" } else { "false" });
        if let Some(dialog) = d
            .get_element_by_id("dialog")
            .and_then(|x| x.dyn_into::<HtmlDialogElement>().ok())
        {
            let _ = dialog.show_modal();
        }
    });
}
fn state(a: &mut App, v: &Value) -> Result<(), String> {
    let Some(auth) = v["auth"]
        .as_str()
        .filter(|s| matches!(*s, "phone" | "code" | "password" | "ready" | "locked"))
    else {
        *a = App::new();
        return Err("Unsupported native authentication state. Use the original application for this sign-in method.".into());
    };
    if auth != "ready" || a.auth != "ready" {
        a.nav("drive");
    }
    a.auth = auth.into();
    a.qr = None;
    a.expires = None;
    if auth == "phone" && !v["qrMatrix"].is_null() {
        a.qr = Some(
            auth::decode_qr(&v["qrMatrix"])
                .ok_or("Invalid QR sign-in response from native host")?,
        );
        a.expires = v["expiresAt"].as_u64();
    }
    a.mode = v["mode"].as_str().unwrap_or("").into();
    a.name = v["name"].as_str().map(str::to_owned);
    a.usage = v["usageBytes"].as_u64();
    a.theme = v["theme"]
        .as_str()
        .filter(|s| matches!(*s, "system" | "light" | "dark"))
        .unwrap_or("system")
        .into();
    a.lang = v["language"]
        .as_str()
        .filter(|x| layout::LANGUAGES.iter().any(|(l, _)| l == x))
        .unwrap_or("en")
        .into();
    a.caps = v["capabilities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_owned))
        .collect();
    Ok(())
}
async fn reload() -> Result<(), String> {
    if read(|a| a.auth != "ready" || a.scope == "settings") {
        return Ok(());
    }
    let q =
        read(|a| json!({"action":"list","scope":a.scope,"folderId":a.folder(),"query":a.query}));
    let v = bridge::call(q).await?;
    let items: Vec<Item> = serde_json::from_value(v["items"].clone())
        .map_err(|_| "Invalid file listing from TeleDrive")?;
    edit(|a| {
        if let Some(caps) = v["capabilities"].as_array() {
            a.caps = caps
                .iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect();
        }
        a.items = items;
        a.loaded = true;
    });
    Ok(())
}
async fn apply_auth(req: Value) -> Result<(), String> {
    let v = bridge::call(req).await?;
    edit(|a| state(a, &v))?;
    reload().await
}
async fn move_browse(id: String, path: Vec<(String, String)>) -> Result<(), String> {
    let data = bridge::call(
        json!({"action":"list","scope":"drive","folderId":path.last().map(|x|&x.0),"query":""}),
    )
    .await?;
    let dirs: Vec<Item> =
        serde_json::from_value(data["items"].clone()).map_err(|_| "Invalid folder listing")?;
    edit(|a| {
        a.overlay = Overlay::Move {
            id,
            path,
            folders: dirs.into_iter().filter(|i| i.folder()).collect(),
        }
    });
    Ok(())
}
async fn refresh_usage() {
    if let Ok(v) = bridge::call(json!({"action":"state"})).await {
        edit(|a| a.usage = v["usageBytes"].as_u64());
    }
}
async fn mutate(request: Value) -> Result<(), String> {
    let changes_size = matches!(
        request["action"].as_str(),
        Some("delete" | "upload" | "upload_folder")
    );
    bridge::call(request).await?;
    if changes_size {
        refresh_usage().await;
    }
    edit(|a| {
        a.overlay = Overlay::None;
        a.loaded = false;
    });
    reload().await
}
async fn action(op: String, key: String, field: String) -> Result<(), String> {
    if op == "retry" {
        return apply_auth(json!({"action":"state"})).await;
    }
    if op == "phone_view" {
        edit(|a| {
            a.qr = None;
            a.expires = None;
        });
        return Ok(());
    }
    if op == "login_qr" && read(|a| a.auth == "phone" && a.can("login_qr")) {
        return apply_auth(json!({"action":"login_qr"})).await;
    }
    if op == "auth" {
        let (call, field_name) = match read(|a| a.auth.clone()).as_str() {
            "phone" => ("login_phone", "phone"),
            "code" => ("login_code", "code"),
            "password" => ("login_password", "password"),
            "locked" => ("unlock", "passcode"),
            _ => return Err("No sign-in challenge available".into()),
        };
        if field.trim().is_empty() {
            return Err("Enter a value first.".into());
        }
        return apply_auth(json!({"action":call,(field_name):field})).await;
    }
    if !read(|a| a.auth == "ready") {
        return Ok(());
    }
    match op.as_str() {
        "nav"
            if [
                "drive", "recent", "starred", "archived", "trash", "backups", "settings",
            ]
            .contains(&key.as_str()) =>
        {
            edit(|a| a.nav(&key));
            reload().await
        }
        "search" => {
            edit(|a| {
                if field.trim().is_empty() {
                    a.nav("drive")
                } else {
                    a.nav("search");
                    a.query = field.trim().chars().take(256).collect();
                }
            });
            reload().await
        }
        "crumb" => {
            if let Ok(i) = key.parse::<usize>() {
                edit(|a| {
                    a.path.truncate(i);
                    a.loaded = false;
                    a.limit = 100;
                })
            };
            reload().await
        }
        "refresh" => {
            if read(|a| a.can("sync")) {
                bridge::call(json!({"action":"sync"})).await?;
            }
            reload().await
        }
        "drawer" => {
            edit(|a| a.drawer = !a.drawer);
            Ok(())
        }
        "section" => {
            if ["account", "language", "storage", "appearance", "about"].contains(&key.as_str()) {
                edit(|a| a.settings = key)
            }
            Ok(())
        }
        "setting" if read(|a| a.can("set_setting")) => {
            let (k, v) = key.split_once(':').ok_or("Invalid setting")?;
            if !(k == "theme" && ["system", "dark", "light"].contains(&v)
                || k == "language" && layout::LANGUAGES.iter().any(|(l, _)| *l == v))
            {
                return Err("Invalid setting".into());
            }
            bridge::call(json!({"action":"set_setting","key":k,"value":v})).await?;
            let r = bridge::call(json!({"action":"state"})).await?;
            edit(|a| state(a, &r))
        }
        "grid" | "list" => {
            edit(|a| a.grid = op == "grid");
            Ok(())
        }
        "filter" => {
            edit(|a| {
                a.filter = key;
                a.limit = 100;
            });
            Ok(())
        }
        "sort" => {
            edit(|a| a.sort = key);
            Ok(())
        }
        "load_more" => {
            edit(|a| a.limit = a.limit.saturating_add(100));
            Ok(())
        }
        "close" => {
            edit(|a| a.overlay = Overlay::None);
            Ok(())
        }
        "new" => {
            edit(|a| a.overlay = Overlay::New);
            Ok(())
        }
        "menu" | "detail" => {
            edit(|a| {
                if a.get(&key).is_some() {
                    a.overlay = if op == "menu" {
                        Overlay::Menu(key)
                    } else {
                        Overlay::Detail(key)
                    }
                }
            });
            Ok(())
        }
        "open" => {
            let i = read(|a| a.get(&key).cloned()).ok_or("Item not found")?;
            if i.folder() {
                edit(|a| {
                    if a.scope == "search" || a.scope == "recent" || a.scope == "starred" {
                        a.nav("drive")
                    }
                    a.path.push((i.id, i.name));
                    a.limit = 100;
                    a.loaded = false;
                });
                reload().await
            } else {
                show_item(i).await
            }
        }
        "preview" if read(|a| a.can("preview")) => {
            let i = read(|a| a.get(&key).cloned()).ok_or("Item not found")?;
            show_item(i).await
        }
        "create_folder" | "rename" if read(|a| a.can(&op)) => {
            edit(|a| a.overlay = Overlay::Text(op, if key.is_empty() { None } else { Some(key) }));
            Ok(())
        }
        "name" => {
            let Overlay::Text(call, id) = read(|a| a.overlay.clone()) else {
                return Ok(());
            };
            if !read(|a| a.can(&call)) {
                return Err("Unsupported action".into());
            }
            let n = field.trim();
            if n.is_empty()
                || n.chars().count() > 255
                || n.contains(['\0', '/', '\\'])
                || matches!(n, "." | "..")
            {
                return Err(
                    "Enter a valid name (1–255 characters, without path separators).".into(),
                );
            }
            let mut q = json!({"action":call,"name":n});
            if let Some(id) = id {
                q["id"] = json!(id)
            } else {
                q["folderId"] = read(|a| json!(a.folder()))
            };
            mutate(q).await
        }
        "star" | "archive" if read(|a| a.can(&op)) => {
            let i = read(|a| a.get(&key).cloned()).ok_or("Item not found")?;
            let q = if op == "star" {
                json!({"action":"star","id":key,"starred":!i.starred})
            } else {
                json!({"action":"archive","id":key,"archived":!i.archived&&!read(|a|a.scope=="archived")})
            };
            mutate(q).await
        }
        "download_url" if read(|a| a.can("download_url")) => {
            let v = bridge::call(json!({"action":"download_url","id":key})).await?;
            bridge::start_download(&v)?;
            edit(|a| a.overlay = Overlay::None);
            Ok(())
        }
        "restore" | "download" if read(|a| a.can(&op)) => {
            mutate(json!({"action":op,"id":key})).await
        }
        "upload" | "upload_folder" if read(|a| a.can(&op)) => {
            mutate(read(|a| json!({"action":op,"folderId":a.folder()}))).await
        }
        "lock" if read(|a| a.can("lock")) => apply_auth(json!({"action":"lock"})).await,
        "trash" | "delete" | "logout" if read(|a| a.can(&op)) => {
            edit(|a| {
                a.overlay = Overlay::Confirm(op, if key.is_empty() { None } else { Some(key) })
            });
            Ok(())
        }
        "confirm" => {
            let Overlay::Confirm(call, id) = read(|a| a.overlay.clone()) else {
                return Ok(());
            };
            if !read(|a| a.can(&call)) {
                return Err("Unsupported action".into());
            }
            if call == "logout" {
                apply_auth(json!({"action":"logout"})).await
            } else {
                mutate(json!({"action":call,"id":id})).await
            }
        }
        "move" if read(|a| a.can("move")) => move_browse(key, vec![]).await,
        "move_into" | "move_up" | "move_here" if read(|a| a.can("move")) => {
            let Overlay::Move {
                id,
                mut path,
                folders,
            } = read(|a| a.overlay.clone())
            else {
                return Ok(());
            };
            if op == "move_here" {
                return mutate(
                    json!({"action":"move","id":id,"folderId":path.last().map(|x|&x.0)}),
                )
                .await;
            }
            if op == "move_into" {
                let i = folders
                    .into_iter()
                    .find(|x| x.id == key && x.id != id)
                    .ok_or("Folder unavailable")?;
                path.push((i.id, i.name));
            } else {
                path.pop();
            }
            move_browse(id, path).await
        }
        _ => Ok(()),
    }
}
async fn show_item(i: Item) -> Result<(), String> {
    if read(|a| a.can("preview")) {
        let p = bridge::call(json!({"action":"preview","id":i.id})).await?;
        edit(|a| a.overlay = Overlay::Preview(i.id, p));
    } else {
        edit(|a| a.overlay = Overlay::Detail(i.id))
    }
    Ok(())
}
fn run(op: &str, key: String, field: String) {
    let locked = edit(|a| {
        if a.busy {
            return true;
        }
        a.busy = true;
        a.error = None;
        false
    });
    if locked {
        return;
    }
    let op = op.to_owned();
    if let Some(r) = doc().get_element_by_id("root") {
        let _ = r.set_attribute("aria-busy", "true");
    }
    spawn_local(async move {
        let r = action(op, key, field).await;
        edit(|a| {
            a.busy = false;
            if let Err(e) = r {
                a.error = Some(e);
            }
        });
        render();
    });
}
fn event_target(e: &Event) -> Option<Element> {
    e.target()?.dyn_into::<Element>().ok()
}
fn listen(ty: &str, f: impl Fn(Event) + 'static) {
    let cb = Closure::<dyn Fn(Event)>::new(f);
    doc()
        .add_event_listener_with_callback(ty, cb.as_ref().unchecked_ref())
        .expect("event registration");
    cb.forget();
}
fn browser_file(file: web_sys::File) {
    if !edit(|a| {
        if a.busy || a.auth != "ready" || !a.can("load_file") {
            false
        } else {
            a.busy = true;
            a.error = None;
            true
        }
    }) {
        return;
    }
    let folder = read(|a| a.folder().map(str::to_owned));
    let root = doc().get_element_by_id("root");
    if let Some(r) = root {
        let _ = r.set_attribute("aria-busy", "true");
    }
    spawn_local(async move {
        let result = async {
            bridge::upload(file, folder).await?;
            refresh_usage().await;
            edit(|a| {
                a.overlay = Overlay::None;
                a.loaded = false
            });
            reload().await
        }
        .await;
        edit(|a| {
            a.busy = false;
            if let Err(e) = result {
                a.error = Some(e)
            }
        });
        render();
    });
}
fn main() {
    listen("click", |e| {
        let Some(btn) = event_target(&e).and_then(|el| el.closest("[data-act]").ok().flatten())
        else {
            return;
        };
        if let Some(op) = btn.get_attribute("data-act") {
            e.prevent_default();
            if op == "load_file" {
                if !read(|a| a.busy) && read(|a| a.can("load_file")) {
                    if let Some(i) = doc()
                        .get_element_by_id("upload-picker")
                        .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                    {
                        i.click();
                    }
                }
                return;
            }
            run(
                &op,
                btn.get_attribute("data-key").unwrap_or_default(),
                String::new(),
            )
        }
    });
    listen("submit", |e| {
        e.prevent_default();
        if let Some(op) = event_target(&e).and_then(|el| el.get_attribute("data-form")) {
            let field = input(if op == "auth" {
                "credential"
            } else if op == "name" {
                "name"
            } else {
                "search"
            });
            if op == "auth" {
                if let Some(i) = doc()
                    .get_element_by_id("credential")
                    .and_then(|e| e.dyn_into::<HtmlInputElement>().ok())
                {
                    i.set_value("")
                }
            }
            run(&op, String::new(), field)
        }
    });
    listen("change", |e| {
        if let Some(i) = event_target(&e).and_then(|x| x.dyn_into::<HtmlInputElement>().ok()) {
            if i.id() == "upload-picker" {
                if let Some(f) = i.files().and_then(|l| l.get(0)) {
                    i.set_value("");
                    browser_file(f);
                }
                return;
            }
        }
        if let Some(s) = event_target(&e).and_then(|x| x.dyn_into::<HtmlSelectElement>().ok()) {
            match s.id().as_str() {
                "sort" => run("sort", s.value(), String::new()),
                "language" => run("setting", format!("language:{}", s.value()), String::new()),
                _ => (),
            }
        }
    });
    listen("keydown", |e| {
        let Some(k) = e.dyn_ref::<web_sys::KeyboardEvent>() else {
            return;
        };
        if k.key() == "Escape" && !read(|a| matches!(a.overlay, Overlay::None)) {
            e.prevent_default();
            run("close", String::new(), String::new());
        } else if k.key() == "/"
            && !k.ctrl_key()
            && !k.alt_key()
            && !k.meta_key()
            && !event_target(&e)
                .is_some_and(|el| matches!(el.tag_name().as_str(), "INPUT" | "TEXTAREA" | "SELECT"))
        {
            if let Some(i) = doc()
                .get_element_by_id("search")
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
            {
                e.prevent_default();
                let _ = i.focus();
            }
        }
    });
    run("retry", String::new(), String::new());
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn escapes_untrusted_markup() {
        assert_eq!(esc("<a x='1'>&"), "&lt;a x=&#39;1&#39;&gt;&amp;");
    }
    #[test]
    fn auth_state_fails_closed() {
        let mut a = App::new();
        assert!(state(&mut a, &json!({"auth":"unrecognized"})).is_err());
        assert_ne!(a.auth, "ready");
    }
    #[test]
    fn account_lock_clears_personal_rows() {
        let mut a = App::new();
        state(&mut a, &json!({"auth":"ready","capabilities":["star"]})).unwrap();
        a.items.push(Item::default());
        state(&mut a, &json!({"auth":"locked"})).unwrap();
        assert!(a.items.is_empty());
        assert!(!a.can("star"));
    }
    #[test]
    fn injected_names_are_text() {
        let mut a = App::new();
        a.items.push(Item {
            id: "x'".into(),
            name: "<img onerror=evil>".into(),
            kind: "file".into(),
            ..Default::default()
        });
        a.loaded = true;
        let h = drive::view(&a);
        assert!(h.contains("&lt;img onerror=evil&gt;"));
        assert!(!h.contains("<img onerror"));
    }
}
