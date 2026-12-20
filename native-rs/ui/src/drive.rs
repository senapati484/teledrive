use crate::{
    esc,
    layout::{icon, nav_key, tr},
    App, Item, Overlay,
};
use std::cmp::Ordering;
pub fn size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB", "PB", "EB"];
    let (mut v, mut p) = (n as f64, 0);
    while v >= 1024. && p + 1 < units.len() {
        v /= 1024.;
        p += 1
    }
    if p == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", units[p])
    }
}
fn group(i: &Item) -> &str {
    let m = i.mime.as_deref().unwrap_or("");
    if i.folder() {
        "folder"
    } else if m.starts_with("image/") {
        "images"
    } else if m.starts_with("video/") {
        "videos"
    } else if m.starts_with("audio/") {
        "audio"
    } else {
        "documents"
    }
}
fn ico(i: &Item) -> &str {
    match group(i) {
        "folder" => "folder",
        "images" => "image",
        "videos" => "video",
        "audio" => "audio",
        _ => "file",
    }
}
fn type_label(a: &App, i: &Item) -> String {
    let kind = if i.folder() {
        "folder"
    } else {
        let mime = i.mime.as_deref().unwrap_or("");
        let ext = i
            .name
            .rsplit_once('.')
            .map(|v| v.1.to_ascii_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "pdf" => "pdf",
            "doc" | "docx" | "odt" | "rtf" => "word",
            "xls" | "xlsx" | "ods" | "csv" | "tsv" => "spreadsheet",
            "ppt" | "pptx" | "odp" => "presentation",
            "zip" | "tar" | "gz" | "tgz" | "rar" | "7z" => "archive",
            "js" | "rs" | "py" | "json" | "css" | "html" | "ts" | "tsx" | "jsx" | "c" | "cpp"
            | "java" | "sh" => "sourceCode",
            _ if mime.starts_with("image/") => "image",
            _ if mime.starts_with("video/") => "video",
            _ if mime.starts_with("audio/") => "audio",
            _ if mime.starts_with("text/") => "text",
            _ => "file",
        }
    };
    tr(a, &format!("files.browser.fileType.{kind}"))
}
fn date_key(i: &Item) -> String {
    match &i.modified {
        serde_json::Value::Number(n) => n.as_u64().map(|n| format!("{n:020}")).unwrap_or_default(),
        serde_json::Value::String(s) => s.to_owned(),
        _ => String::new(),
    }
}
fn date(i: &Item) -> String {
    match &i.modified {
        serde_json::Value::String(s) => esc(s),
        serde_json::Value::Number(n) => {
            let Some(ms) = n.as_i64() else {
                return "—".into();
            };
            if !(-62135596800000..=253402300799999).contains(&ms) {
                return "—".into();
            }
            let z = ms.div_euclid(86_400_000) + 719468;
            let era = z.div_euclid(146097);
            let doe = z - era * 146097;
            let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
            let mut y = yoe + era * 400;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            if m <= 2 {
                y += 1
            }
            format!("{y:04}-{m:02}-{day:02}")
        }
        _ => "—".into(),
    }
}
fn compare(x: &Item, y: &Item, s: &str) -> Ordering {
    y.folder()
        .cmp(&x.folder())
        .then_with(|| match s {
            "nameDesc" => y.name.to_lowercase().cmp(&x.name.to_lowercase()),
            "dateDesc" => date_key(y).cmp(&date_key(x)),
            "dateAsc" => date_key(x).cmp(&date_key(y)),
            "sizeDesc" => y.size.cmp(&x.size),
            "sizeAsc" => x.size.cmp(&y.size),
            _ => x.name.to_lowercase().cmp(&y.name.to_lowercase()),
        })
        .then_with(|| x.id.cmp(&y.id))
}
fn act(k: &str, id: &str, label: &str) -> String {
    format!(
        "<button type='button' data-act='{k}' data-key='{}'>{label}</button>",
        esc(id)
    )
}
pub fn view(a: &App) -> String {
    let mut entries: Vec<_> = a
        .items
        .iter()
        .filter(|i| a.filter == "all" || a.filter == group(i))
        .collect();
    if a.sort != "recent" {
        entries.sort_by(|x, y| compare(x, y, &a.sort));
    }
    let title = if a.scope == "search" {
        format!(
            "{}: {}",
            tr(a, "drive.search.matchingHeader"),
            esc(&a.query)
        )
    } else {
        tr(a, nav_key(&a.scope))
    };
    let mut crumbs = format!("<button data-act='crumb' data-key='0'>{title}</button>");
    for (n, (_, name)) in a.path.iter().enumerate() {
        crumbs += &format!(
            "<span aria-hidden='true'>›</span><button data-act='crumb' data-key='{}'>{}</button>",
            n + 1,
            esc(name)
        );
    }
    let opts = [
        "nameAsc", "nameDesc", "dateDesc", "dateAsc", "sizeDesc", "sizeAsc",
    ]
    .iter()
    .map(|s| {
        format!(
            "<option value='{s}' {}>{}</option>",
            if a.sort == *s { "selected" } else { "" },
            tr(a, &format!("files.browser.sort.options.{s}"))
        )
    })
    .collect::<String>();
    let opts = if a.scope == "recent" {
        format!(
            "<option value='recent' {}>{}</option>{opts}",
            if a.sort == "recent" { "selected" } else { "" },
            tr(a, "drive.nav.recent")
        )
    } else {
        opts
    };
    let filters = ["all", "documents", "images", "videos", "audio"]
        .iter()
        .map(|s| {
            format!(
                "<button data-act='filter' data-key='{s}' aria-pressed='{}'>{}</button>",
                a.filter == *s,
                tr(a, &format!("files.browser.filters.{s}"))
            )
        })
        .collect::<String>();
    let reload_button=format!("<button class='refresh-btn' data-act='refresh' aria-label='Refresh' title='Refresh'>{}</button>",icon("retry"));
    let header=format!("<div class='view-head'><h1 class='crumb'>{crumbs}</h1><div class='switch'>{reload_button}<button data-act='list' aria-pressed='{}' aria-label='{}'>{}</button><button data-act='grid' aria-pressed='{}' aria-label='{}'>{}</button></div></div><section class='toolbar'><div class='filters'>{filters}</div><select id='sort' aria-label='Sort'>{opts}</select></section>",!a.grid,tr(a,"files.browser.switchToListView"),icon("list"),a.grid,tr(a,"files.browser.switchToGridView"),icon("grid"));
    if !a.loaded {
        return format!(
            "{header}<p class='state' role='status'>{}</p>",
            if a.busy {
                "Loading…"
            } else {
                "<button data-act='refresh'>Retry</button>"
            }
        );
    }
    if entries.is_empty() {
        let s = if a.filter != "all" {
            "search"
        } else if a.path.is_empty() {
            a.scope.as_str()
        } else {
            "folder"
        };
        return format!(
            "{header}<div class='empty'>{}<h2>{}</h2><p>{}</p></div>",
            icon(if s == "drive" { "folder" } else { s }),
            tr(a, &format!("files.browser.emptyState.{s}.title")),
            tr(a, &format!("files.browser.emptyState.{s}.subtitle"))
                .replace("{{query}}", &esc(&a.query))
        );
    }
    let mut body = String::new();
    for item in entries.iter().take(a.limit) {
        let key = esc(&item.id);
        let name = esc(&item.name);
        body+=&format!("<div class='entry' role='listitem'><button class='entry-name' data-act='open' data-key='{key}'><span class='glyph {}'>{}</span><span dir='auto'>{name}</span>{}</button><span class='col'>{}</span><span class='col'>{}</span><span class='col'>{}</span><button class='round' aria-label='More actions: {name}' data-act='menu' data-key='{key}'>{}</button></div>",
 ico(item),icon(ico(item)),if item.starred{icon("star")}else{String::new()},type_label(a,item),item.size.map(size).unwrap_or_else(||"—".into()),date(item),icon("more"));
    }
    let cols = if a.grid {
        String::new()
    } else {
        format!(
            "<div class='heads'><span>{}</span><span>{}</span><span>{}</span><span>{}</span></div>",
            tr(a, "files.browser.columns.name"),
            tr(a, "files.browser.columns.type"),
            tr(a, "files.browser.columns.fileSize"),
            tr(a, "files.browser.columns.lastModified")
        )
    };
    format!(
        "{header}{cols}<div class='{}' role='list'>{body}</div>{}",
        if a.grid { "cards" } else { "rows" },
        if entries.len() > a.limit {
            format!(
                "<button class='more' data-act='load_more'>Show more ({} / {})</button>",
                a.limit,
                entries.len()
            )
        } else {
            "".into()
        }
    )
}
pub fn overlay(a: &App) -> String {
    let close=format!("<button type='button' class='round dialogclose' data-act='close' aria-label='{}'>{}</button>",tr(a,"drive.actions.close"),icon("close"));
    let button = |op: &str, id: &str, key: &str| {
        if a.can(op) {
            act(op, id, &tr(a, key))
        } else {
            String::new()
        }
    };
    let (label, content) = match &a.overlay {
        Overlay::None => return String::new(),
        Overlay::New => (
            tr(a, "drive.newMenu.new"),
            format!(
                "<div class='menu'>{}{}{}</div>",
                button("create_folder", "", "drive.newMenu.newFolder"),
                if a.can("load_file") {
                    format!(
                        "{}<input type='file' hidden id='upload-picker'>",
                        button("load_file", "", "drive.newMenu.fileUpload")
                    )
                } else {
                    button("upload", "", "drive.newMenu.fileUpload")
                },
                button("upload_folder", "", "drive.newMenu.folderUpload")
            ),
        ),
        Overlay::Menu(id) => {
            let Some(i) = a.get(id) else {
                return String::new();
            };
            let readonly = a.scope == "backups";
            let mut out = String::new();
            if a.scope == "trash" {
                out += &button("restore", id, "files.menu.restore");
                out += &button("delete", id, "files.menu.deletePermanently");
            } else {
                if !i.folder() {
                    out += &button("preview", id, "files.menu.preview");
                    out += &button(
                        if a.can("download_url") {
                            "download_url"
                        } else {
                            "download"
                        },
                        id,
                        "files.menu.download",
                    );
                }
                if !readonly {
                    out += &button("rename", id, "files.menu.rename");
                    out += &button("move", id, "files.menu.moveTo");
                    out += &button(
                        "star",
                        id,
                        if i.starred {
                            "files.menu.removeStar"
                        } else {
                            "files.menu.addStar"
                        },
                    );
                    out += &button(
                        "archive",
                        id,
                        if a.scope == "archived" || i.archived {
                            "files.menu.unarchive"
                        } else {
                            "files.menu.archive"
                        },
                    );
                    out += &button("trash", id, "files.menu.moveToTrash");
                }
            }
            out += &act("detail", id, "File information");
            (esc(&i.name), format!("<div class='menu'>{out}</div>"))
        }
        Overlay::Detail(id) => {
            let Some(i) = a.get(id) else {
                return String::new();
            };
            (
                esc(&i.name),
                format!(
                    "<dl><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd><dt>{}</dt><dd>{}</dd></dl>",
                    tr(a, "files.browser.columns.type"),
                    type_label(a, i),
                    tr(a, "files.browser.columns.fileSize"),
                    i.size.map(size).unwrap_or_else(|| "—".into()),
                    tr(a, "files.browser.columns.lastModified"),
                    date(i)
                ),
            )
        }
        Overlay::Text(op, id) => {
            let new = op == "create_folder";
            let title = if new { "createFolder" } else { "rename" };
            let s = |k: &str| tr(a, &format!("files.browser.dialogs.{title}.{k}"));
            (s("title"),format!("<form data-form='name'><label for='name'>{}</label><input id='name' value='{}' maxlength='255' required autofocus placeholder='{}'><footer>{}<button class='primary'>{}</button></footer></form>",tr(a,"files.browser.columns.name"),id.as_ref().and_then(|x|a.get(x)).map(|i|esc(&i.name)).unwrap_or_default(),s("placeholder"),act("close","",&tr(a,"files.browser.dialogs.cancel")),s("submit")))
        }
        Overlay::Confirm(op, id) => {
            let title = match op.as_str() {
                "logout" => "settings.logout.title",
                "trash" => "files.menu.moveToTrash",
                _ => "files.browser.dialogs.deleteItem.title",
            };
            let description = if op == "logout" {
                tr(a, "settings.logout.description")
            } else {
                id.as_ref()
                    .and_then(|x| a.get(x))
                    .map(|i| esc(&i.name))
                    .unwrap_or_default()
            };
            (tr(a,title),format!("<p>{description}</p>{}<footer>{}<button class='danger' data-act='confirm'>{}</button></footer>",if op=="delete"{"<p>This cannot be undone.</p>"}else{""},act("close","",&tr(a,"files.browser.dialogs.cancel")),tr(a,if op=="logout"{"settings.logout.confirm"}else if op=="trash"{"files.menu.moveToTrash"}else{"files.browser.dialogs.deleteForever"})))
        }
        Overlay::Preview(id, v) => {
            let Some(i) = a.get(id) else {
                return String::new();
            };
            (esc(&i.name), crate::preview::content(i, v))
        }
        Overlay::Move { id, path, folders } => {
            let mut dirs = String::new();
            if !path.is_empty() {
                dirs += &act("move_up", "", "↑  ..")
            }
            for i in folders.iter().filter(|i| &i.id != id) {
                dirs += &act(
                    "move_into",
                    &i.id,
                    &format!("{} {}", icon("folder"), esc(&i.name)),
                )
            }
            (tr(a,"files.menu.moveTo"),format!("<p>{}</p><div class='menu folders'>{dirs}</div><footer>{}<button data-act='move_here' class='primary'>{}</button></footer>",path.last().map(|(_,name)|esc(name)).unwrap_or_else(||tr(a,"drive.nav.myDrive")),act("close","",&tr(a,"files.browser.dialogs.cancel")),tr(a,"files.browser.dialogs.moveTo.submit")))
        }
    };
    format!("<dialog id='dialog' aria-labelledby='dialog-title'>{close}<h2 id='dialog-title'>{label}</h2>{}{content}</dialog>",crate::notice(a))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sizes_and_dates() {
        assert_eq!(size(1024), "1.0 KB");
        let mut x = Item::default();
        x.modified = serde_json::json!(0);
        assert_eq!(date(&x), "1970-01-01");
        x.modified = serde_json::json!(1709164800000i64);
        assert_eq!(date(&x), "2024-02-29");
    }
    #[test]
    fn folders_first() {
        let a = Item {
            kind: "folder".into(),
            ..Item::default()
        };
        let b = Item {
            kind: "file".into(),
            ..Item::default()
        };
        assert_eq!(compare(&a, &b, "nameDesc"), Ordering::Less);
    }
}
