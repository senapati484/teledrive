//! Rust/WASM presentation for the staged native port. No auth or file data is persisted by this UI.
mod auth;
mod bridge;
mod drive;
mod layout;
mod preview;
mod settings;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{cell::RefCell, collections::BTreeSet};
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
    ConfirmSelection(String, Vec<String>),
    Shortcuts,
    Detail(String),
    Preview(String, Value),
    Move {
        ids: Vec<String>,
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
    selected: BTreeSet<String>,
    anchor: Option<String>,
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
    fn clear_selected(&mut self) {
        self.selected.clear();
        self.anchor = None;
    }
    fn selection_limit(&self) -> usize {
        if self.mode == "telegram" {
            12
        } else {
            100
        }
    }
    fn permits(&self, op: &str) -> bool {
        if !self.can(op) {
            return false;
        }
        match op {
            "delete" | "restore" => self.scope == "trash",
            "rename" | "move" | "star" | "archive" | "trash" => {
                !matches!(self.scope.as_str(), "trash" | "backups" | "settings")
            }
            "create_folder" | "upload" | "load_file" | "upload_folder" => self.scope == "drive",
            "preview" | "download" | "download_url" => {
                !matches!(self.scope.as_str(), "trash" | "settings")
            }
            _ => true,
        }
    }
    fn nav(&mut self, scope: &str) {
        self.clear_selected();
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
thread_local! {
 static APP:RefCell<App>=RefCell::new(App::new());
 static G_PREFIX:std::cell::Cell<Option<f64>>=const{std::cell::Cell::new(None)};
}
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
        let focused = d.active_element().map(|x| x.id()).filter(|x| !x.is_empty());
        let had_dialog = d.get_element_by_id("dialog").is_some();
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
        } else if let Some(el) = focused
            .and_then(|id| d.get_element_by_id(&id))
            .or_else(|| {
                if had_dialog {
                    a.anchor
                        .as_deref()
                        .and_then(|id| d.get_element_by_id(&drive::item_dom_id(id)))
                } else {
                    None
                }
            })
            .and_then(|el| el.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = el.focus();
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
        let ids: BTreeSet<&str> = items.iter().map(|i| i.id.as_str()).collect();
        a.selected.retain(|id| ids.contains(id.as_str()));
        if a.anchor.as_deref().is_some_and(|id| !ids.contains(id)) {
            a.anchor = None;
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
async fn move_browse(ids: Vec<String>, path: Vec<(String, String)>) -> Result<(), String> {
    let data = bridge::call(
        json!({"action":"list","scope":"drive","folderId":path.last().map(|x|&x.0),"query":""}),
    )
    .await?;
    let dirs: Vec<Item> =
        serde_json::from_value(data["items"].clone()).map_err(|_| "Invalid folder listing")?;
    edit(|a| {
        a.overlay = Overlay::Move {
            ids,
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
fn select(a: &mut App, key: &str, modifier: &str) {
    let ids: Vec<String> = drive::entries(a)
        .into_iter()
        .map(|i| i.id.clone())
        .collect();
    let Some(at) = ids.iter().position(|x| x == key) else {
        return;
    };
    if matches!(modifier, "range" | "extend") {
        let start = a
            .anchor
            .as_ref()
            .and_then(|id| ids.iter().position(|x| x == id))
            .unwrap_or(at);
        if modifier == "range" {
            a.selected.clear();
        }
        a.selected
            .extend(ids[start.min(at)..=start.max(at)].iter().cloned());
        if a.anchor.is_none() {
            a.anchor = Some(key.to_owned());
        }
    } else {
        if !a.selected.remove(key) {
            a.selected.insert(key.to_owned());
        }
        a.anchor = Some(key.to_owned());
    }
}
fn selection(a: &App, op: &str) -> Result<Vec<String>, String> {
    if !a.permits(op) || (op == "move" && a.scope != "drive") {
        return Err("This action is not available in this view.".into());
    }
    let ids: Vec<String> = drive::entries(a)
        .into_iter()
        .filter(|i| a.selected.contains(&i.id))
        .map(|i| i.id.clone())
        .collect();
    if ids.is_empty() {
        return Err("Select one or more items first.".into());
    }
    if ids.len() > a.selection_limit() {
        return Err(format!(
            "Select at most {} items for one operation.",
            a.selection_limit()
        ));
    }
    Ok(ids)
}
async fn batch(op: &str, ids: Vec<String>, folder: Option<String>) -> Result<(), String> {
    if !read(|a| a.permits(op) && ids.len() <= a.selection_limit()) || ids.is_empty() {
        return Err("This operation is unavailable.".into());
    }
    let count = ids.len();
    // Apply the existing, individually validated host mutations serially. Stop on the first failure
    // (do not unknowingly retry rejected operations or start a burst of Telegram writes).
    let mut completed = 0;
    for id in ids {
        let q = match op {
            "star" => json!({"action":"star","id":id,"starred":!read(|a|a.scope=="starred")}),
            "archive" => {
                json!({"action":"archive","id":id,"archived":!read(|a|a.scope=="archived")})
            }
            "move" => json!({"action":"move","id":id,"folderId":folder}),
            "trash" | "restore" | "delete" => json!({"action":op,"id":id}),
            _ => return Err("Unsupported selection operation".into()),
        };
        if bridge::call(q).await.is_err() {
            break;
        }
        completed += 1;
        edit(|a| {
            a.selected.remove(&id);
        });
    }
    edit(|a| a.overlay = Overlay::None);
    if op == "delete" && completed > 0 {
        refresh_usage().await;
    }
    let list = reload().await;
    if completed < count {
        return Err(format!("Completed {completed} of {count}. Stopped when the host did not confirm the next item. Refresh before retrying."));
    }
    list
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
                    a.clear_selected();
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
                a.clear_selected();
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
        "select" => {
            edit(|a| select(a, &key, &field));
            Ok(())
        }
        "select_all" => {
            edit(|a| {
                let ids = drive::entries(a)
                    .into_iter()
                    .map(|i| i.id.clone())
                    .collect();
                a.selected = ids;
            });
            Ok(())
        }
        "clear_selected" => {
            edit(App::clear_selected);
            Ok(())
        }
        "shortcuts" => {
            edit(|a| a.overlay = Overlay::Shortcuts);
            Ok(())
        }
        "selection_action" => {
            let ids = read(|a| selection(a, &key))?;
            match key.as_str() {
                "move" => move_browse(ids, vec![]).await,
                "trash" | "delete" => {
                    edit(|a| a.overlay = Overlay::ConfirmSelection(key, ids));
                    Ok(())
                }
                "star" | "archive" | "restore" => batch(&key, ids, None).await,
                _ => Err("Unsupported selection operation".into()),
            }
        }
        "selection_confirm" => {
            let Overlay::ConfirmSelection(op, ids) = read(|a| a.overlay.clone()) else {
                return Ok(());
            };
            batch(&op, ids, None).await
        }
        "new" => {
            edit(|a| a.overlay = Overlay::New);
            Ok(())
        }
        "menu" | "detail" => {
            edit(|a| {
                if a.get(&key).is_some() {
                    a.anchor = Some(key.clone());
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
                    a.clear_selected();
                    a.path.push((i.id, i.name));
                    a.limit = 100;
                    a.loaded = false;
                });
                reload().await
            } else {
                edit(|a| a.anchor = Some(i.id.clone()));
                show_item(i).await
            }
        }
        "preview_prev" | "preview_next" if read(|a| a.permits("preview")) => {
            if let Some(i) = read(|a| drive::preview_neighbor(a, op == "preview_next").cloned()) {
                show_item(i).await?;
            }
            Ok(())
        }
        "preview" if read(|a| a.permits("preview")) => {
            let i = read(|a| a.get(&key).cloned()).ok_or("Item not found")?;
            show_item(i).await
        }
        "create_folder" | "rename" if read(|a| a.permits(&op)) => {
            edit(|a| a.overlay = Overlay::Text(op, if key.is_empty() { None } else { Some(key) }));
            Ok(())
        }
        "name" => {
            let Overlay::Text(call, id) = read(|a| a.overlay.clone()) else {
                return Ok(());
            };
            if !read(|a| a.permits(&call)) {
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
        "star" | "archive" if read(|a| a.permits(&op)) => {
            let i = read(|a| a.get(&key).cloned()).ok_or("Item not found")?;
            let q = if op == "star" {
                json!({"action":"star","id":key,"starred":!i.starred})
            } else {
                json!({"action":"archive","id":key,"archived":!i.archived&&!read(|a|a.scope=="archived")})
            };
            mutate(q).await
        }
        "download_url" if read(|a| a.permits("download_url")) => {
            let v = bridge::call(json!({"action":"download_url","id":key})).await?;
            bridge::start_download(&v)?;
            edit(|a| a.overlay = Overlay::None);
            Ok(())
        }
        "restore" | "download" if read(|a| a.permits(&op)) => {
            mutate(json!({"action":op,"id":key})).await
        }
        "upload" | "upload_folder" if read(|a| a.permits(&op)) => {
            mutate(read(|a| json!({"action":op,"folderId":a.folder()}))).await
        }
        "lock" if read(|a| a.can("lock")) => apply_auth(json!({"action":"lock"})).await,
        "trash" | "delete" | "logout" if read(|a| a.permits(&op)) => {
            edit(|a| {
                a.overlay = Overlay::Confirm(op, if key.is_empty() { None } else { Some(key) })
            });
            Ok(())
        }
        "confirm" => {
            let Overlay::Confirm(call, id) = read(|a| a.overlay.clone()) else {
                return Ok(());
            };
            if !read(|a| a.permits(&call)) {
                return Err("Unsupported action".into());
            }
            if call == "logout" {
                apply_auth(json!({"action":"logout"})).await
            } else {
                mutate(json!({"action":call,"id":id})).await
            }
        }
        "move" if read(|a| a.permits("move")) => move_browse(vec![key], vec![]).await,
        "move_into" | "move_up" | "move_here" if read(|a| a.permits("move")) => {
            let Overlay::Move {
                ids,
                mut path,
                folders,
            } = read(|a| a.overlay.clone())
            else {
                return Ok(());
            };
            if op == "move_here" {
                let folder = path.last().map(|x| x.0.clone());
                if ids.len() == 1 {
                    return mutate(json!({"action":"move","id":ids[0],"folderId":folder})).await;
                }
                return batch("move", ids, folder).await;
            }
            if op == "move_into" {
                let i = folders
                    .into_iter()
                    .find(|x| x.id == key && !ids.contains(&x.id))
                    .ok_or("Folder unavailable")?;
                path.push((i.id, i.name));
            } else {
                path.pop();
            }
            move_browse(ids, path).await
        }
        _ => Ok(()),
    }
}
async fn show_item(i: Item) -> Result<(), String> {
    if read(|a| a.permits("preview")) {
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
fn modifier(e: &Event, name: &str) -> bool {
    js_sys::Reflect::get(e.as_ref(), &name.into())
        .ok()
        .and_then(|x| x.as_bool())
        .unwrap_or(false)
}
fn keyboard(e: Event) {
    let Some(k) = e.dyn_ref::<web_sys::KeyboardEvent>() else {
        return;
    };
    if k.is_composing() || !read(|a| a.auth == "ready") {
        return;
    }
    let key = k.key();
    let cmd = k.ctrl_key() || k.meta_key();
    let el = event_target(&e);
    let text = el.as_ref().is_some_and(|x| {
        x.closest("input, textarea, select, [contenteditable]:not([contenteditable=false])")
            .ok()
            .flatten()
            .is_some()
    });
    let modal = read(|a| !matches!(a.overlay, Overlay::None));
    if key == "Escape" && modal {
        e.prevent_default();
        run("close", String::new(), String::new());
        return;
    }
    if modal {
        let media = el.as_ref().is_some_and(|x| {
            x.closest("audio, video, table, pre, summary")
                .ok()
                .flatten()
                .is_some()
        });
        if !cmd
            && !k.alt_key()
            && !text
            && !media
            && read(|a| matches!(a.overlay, Overlay::Preview(..)))
        {
            match key.as_str() {
                "ArrowLeft" => {
                    e.prevent_default();
                    run("preview_prev", String::new(), String::new())
                }
                "ArrowRight" => {
                    e.prevent_default();
                    run("preview_next", String::new(), String::new())
                }
                _ => {}
            }
        }
        return;
    }
    if key == "Escape" && text {
        if let Some(active) = el.and_then(|x| x.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = active.blur();
        }
        return;
    }
    if text || k.alt_key() {
        return;
    }
    let op = match key.as_str() {
        "/" if !cmd => Some(("focus_search", String::new())),
        "f" | "F" if cmd => Some(("focus_search", String::new())),
        "a" | "A" if cmd => {
            read(|a| (a.scope != "settings").then_some(("select_all", String::new())))
        }
        "d" | "D" if cmd => read(|a| {
            let i = a
                .selected
                .first()
                .filter(|_| a.selected.len() == 1)
                .and_then(|id| a.get(id))
                .filter(|i| !i.folder())?;
            let op = ["download_url", "download"]
                .into_iter()
                .find(|op| a.permits(op))?;
            Some((op, i.id.clone()))
        }),
        "F2" if !cmd => read(|a| {
            if !a.permits("rename") {
                return None;
            }
            Some((
                "rename",
                a.selected
                    .first()
                    .filter(|_| a.selected.len() == 1)?
                    .clone(),
            ))
        }),
        "Delete" | "Backspace" if !cmd && !k.repeat() => read(|a| {
            let op = if a.scope == "trash" {
                "delete"
            } else {
                "trash"
            };
            (a.permits(op) && !a.selected.is_empty()).then_some(("selection_action", op.into()))
        }),
        "Escape" if !cmd => read(|a| {
            if a.drawer {
                Some(("drawer", String::new()))
            } else if !a.selected.is_empty() {
                Some(("clear_selected", String::new()))
            } else {
                None
            }
        }),
        "?" if !cmd => Some(("shortcuts", String::new())),
        "ContextMenu" if !cmd => el
            .as_ref()
            .and_then(|el| el.closest("[data-row]").ok().flatten())
            .and_then(|row| row.get_attribute("data-row"))
            .map(|id| ("menu", id)),
        "F10" if k.shift_key() && !cmd => el
            .as_ref()
            .and_then(|el| el.closest("[data-row]").ok().flatten())
            .and_then(|row| row.get_attribute("data-row"))
            .map(|id| ("menu", id)),
        _ => None,
    };
    if let Some((op, key)) = op {
        G_PREFIX.with(|g| g.set(None));
        e.prevent_default();
        if op == "focus_search" {
            if let Some(i) = doc()
                .get_element_by_id("search")
                .and_then(|el| el.dyn_into::<HtmlInputElement>().ok())
            {
                let _ = i.focus();
                i.select();
            }
        } else {
            run(op, key, String::new());
        }
        return;
    }
    if !cmd && !k.shift_key() && !k.repeat() && read(|a| a.scope != "settings") {
        let now = js_sys::Date::now();
        let prefix = G_PREFIX.with(|g| g.replace(None).is_some_and(|stamp| now - stamp < 550.));
        if prefix && matches!(key.as_str(), "g" | "l") {
            if let Some(sheet) = doc().get_element_by_id("main") {
                e.prevent_default();
                sheet.set_scroll_top(if key == "g" { 0 } else { sheet.scroll_height() });
            }
        } else if key == "g" {
            G_PREFIX.with(|g| g.set(Some(now)));
        }
    }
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
            let key = btn.get_attribute("data-key").unwrap_or_default();
            let extend = modifier(&e, "ctrlKey") || modifier(&e, "metaKey");
            let shift = modifier(&e, "shiftKey");
            if matches!(op.as_str(), "select" | "open") && (op == "select" || extend || shift) {
                run(
                    "select",
                    key,
                    if shift && extend {
                        "extend"
                    } else if shift {
                        "range"
                    } else {
                        "toggle"
                    }
                    .into(),
                );
            } else {
                run(&op, key, String::new())
            }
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
    listen("input", |e| {
        let Some(i) = event_target(&e)
            .and_then(|x| x.dyn_into::<HtmlInputElement>().ok())
            .filter(|x| x.id() == "move-search")
        else {
            return;
        };
        let q = i.value().to_lowercase();
        let mut node = doc()
            .get_element_by_id("move-folders")
            .and_then(|el| el.first_element_child());
        let mut has_any = false;
        while let Some(el) = node {
            if el.get_attribute("data-act").as_deref() == Some("move_into") {
                let matching = el
                    .text_content()
                    .unwrap_or_default()
                    .to_lowercase()
                    .contains(q.trim());
                if matching {
                    let _ = el.remove_attribute("hidden");
                } else {
                    let _ = el.set_attribute("hidden", "");
                }
                has_any |= matching;
            }
            node = el.next_element_sibling();
        }
        if let Some(note) = doc().get_element_by_id("move-empty") {
            if has_any {
                let _ = note.set_attribute("hidden", "");
            } else {
                let _ = note.remove_attribute("hidden");
            }
            let msg = read(|a| {
                layout::tr(
                    a,
                    if q.trim().is_empty() {
                        "files.browser.dialogs.moveTo.noSubfolders"
                    } else {
                        "files.browser.dialogs.moveTo.noMatchingFolders"
                    },
                )
            });
            note.set_inner_html(&msg);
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
    listen("contextmenu", |e| {
        if !read(|a| a.auth == "ready" && matches!(a.overlay, Overlay::None)) {
            return;
        }
        if let Some(id) = event_target(&e)
            .and_then(|el| el.closest("[data-row]").ok().flatten())
            .and_then(|el| el.get_attribute("data-row"))
        {
            e.prevent_default();
            run("menu", id, String::new());
        }
    });
    listen("keydown", keyboard);
    run("retry", String::new(), String::new());
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sorted_range_selection_and_safe_batch_bounds() {
        let mut a = App::new();
        a.caps = vec![
            "move".into(),
            "delete".into(),
            "load_file".into(),
            "trash".into(),
        ];
        a.items = ["a", "c", "b", "d"]
            .into_iter()
            .map(|n| Item {
                id: n.into(),
                name: n.into(),
                kind: "file".into(),
                ..Default::default()
            })
            .collect();
        select(&mut a, "a", "toggle");
        select(&mut a, "c", "range");
        assert_eq!(selection(&a, "move").unwrap(), vec!["a", "b", "c"]);
        select(&mut a, "d", "extend");
        assert_eq!(a.selected.len(), 4);
        assert!(selection(&a, "delete").is_err());
        a.nav("backups");
        assert!(a.selected.is_empty());
        assert!(!a.permits("load_file"));
        assert!(!a.permits("trash"));
        a.nav("trash");
        assert!(a.permits("delete"));
        a.mode = "telegram".into();
        assert_eq!(a.selection_limit(), 12);
    }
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
