//! Presentation-only previews. No document markup from the network is inserted into the page.
use crate::{esc, Item};
use serde_json::Value;

fn media_token(s: &str) -> bool {
    s.strip_prefix("/media/")
        .is_some_and(|t| t.len() == 32 && t.bytes().all(|c| c.is_ascii_hexdigit()))
}
fn asset_url(s: &str) -> bool {
    media_token(s)
        || ([
            "asset://localhost/",
            "http://asset.localhost/",
            "https://asset.localhost/",
        ]
        .iter()
        .any(|p| s.starts_with(p))
            && !s
                .chars()
                .any(|c| c.is_control() || c == '\\' || c == '"' || c == '\''))
}
struct Budget {
    chars: usize,
    truncated: bool,
}
impl Budget {
    fn text(&mut self, s: &str, cap: usize) -> String {
        let v = s.chars().take(cap.min(self.chars)).collect::<String>();
        self.truncated |= v.len() < s.len();
        self.chars = self.chars.saturating_sub(v.chars().count());
        esc(&v)
    }
    fn rows<'a>(&mut self, v: &'a Value, n: usize) -> &'a [Value] {
        let a = v.as_array().map(Vec::as_slice).unwrap_or_default();
        self.truncated |= a.len() > n;
        &a[..a.len().min(n)]
    }
    fn end(&self) -> &'static str {
        if self.truncated {
            "<p class='preview-limit'>This preview is limited. Download the file for the complete contents.</p>"
        } else {
            ""
        }
    }
}
fn rich(v: &Value, kind: &str) -> String {
    let mut b = Budget {
        chars: 192 * 1024,
        truncated: v["truncated"] == true,
    };
    let mut out = String::from("<div class='rich-preview'>");
    match kind {
        "spreadsheet" => {
            let mut cells_left = 4096;
            for (idx, sheet) in b.rows(&v["sheets"], 12).iter().enumerate() {
                if cells_left == 0 {
                    b.truncated = true;
                    break;
                }
                out += &format!(
                    "<details {}><summary>{}</summary><div class='table-scroll'><table><tbody>",
                    if idx == 0 { "open" } else { "" },
                    b.text(sheet["name"].as_str().unwrap_or("Sheet"), 128)
                );
                for row in b.rows(&sheet["rows"], 256) {
                    if cells_left == 0 {
                        b.truncated = true;
                        break;
                    }
                    out += "<tr>";
                    for cell in b.rows(row, 32) {
                        if cells_left == 0 {
                            b.truncated = true;
                            break;
                        }
                        cells_left -= 1;
                        out += &format!(
                            "<td dir='auto'>{}</td>",
                            b.text(cell.as_str().unwrap_or(""), 4096)
                        );
                    }
                    out += "</tr>"
                }
                out += "</tbody></table></div></details>";
            }
        }
        "presentation" => {
            for slide in b.rows(&v["slides"], 100) {
                if b.chars == 0 {
                    b.truncated = true;
                    break;
                }
                out += &format!(
                    "<section class='slide'><h3>Slide {}</h3>",
                    slide["index"].as_u64().unwrap_or(0)
                );
                for l in b.rows(&slide["lines"], 128) {
                    out += &format!(
                        "<p dir='auto'>{}</p>",
                        b.text(l.as_str().unwrap_or(""), 4096)
                    )
                }
                if let Some(s) = slide["notes"].as_str().filter(|s| !s.is_empty()) {
                    out += &format!(
                        "<details><summary>Speaker notes</summary><p>{}</p></details>",
                        b.text(s, 12288)
                    );
                }
                out += "</section>";
            }
        }
        "archive" => {
            out += "<ul class='archive-entries'>";
            for e in b.rows(&v["entries"], 500) {
                if b.chars == 0 {
                    b.truncated = true;
                    break;
                }
                let is_dir = e["is_dir"]
                    .as_bool()
                    .or(e["isDir"].as_bool())
                    .unwrap_or(false);
                out += &format!(
                    "<li>{}<span dir='auto'>{}</span><small>{}</small></li>",
                    crate::layout::icon(if is_dir { "folder" } else { "file" }),
                    b.text(
                        e["path"].as_str().or(e["name"].as_str()).unwrap_or(""),
                        3072
                    ),
                    if is_dir {
                        String::new()
                    } else {
                        e["size"]
                            .as_u64()
                            .map(crate::drive::size)
                            .unwrap_or_default()
                    }
                );
            }
            out += "</ul>";
        }
        _ => {}
    }
    out += b.end();
    out += "</div>";
    out
}
pub fn content(item: &Item, v: &Value) -> String {
    let kind = v["kind"].as_str().unwrap_or_default();
    if matches!(kind, "text" | "documentText") {
        let mut b = Budget {
            chars: 262144,
            truncated: v["truncated"] == true,
        };
        let text = b.text(
            v["text"].as_str().or(v["content"].as_str()).unwrap_or(""),
            262144,
        );
        return format!(
            "<pre class='preview-text' dir='auto'>{text}</pre>{}",
            b.end()
        );
    }
    if matches!(kind, "spreadsheet" | "presentation" | "archive") {
        return rich(v, kind);
    }
    let url = v["url"].as_str().filter(|s| asset_url(s)).map(esc);
    let mime = item.mime.as_deref().unwrap_or("");
    match (kind, url) {
        ("image", Some(u))
            if matches!(
                mime,
                "image/png" | "image/jpeg" | "image/gif" | "image/webp" | "image/avif"
            ) =>
        {
            format!("<img class='media' src='{u}' alt='{}'>", esc(&item.name))
        }
        ("audio", Some(u)) if mime.starts_with("audio/") => {
            format!("<audio class='media' controls preload='metadata' src='{u}'></audio>")
        }
        ("video", Some(u)) if mime.starts_with("video/") => {
            format!("<video class='media' controls preload='metadata' src='{u}'></video>")
        }
        _ => "<p>A preview is not available for this file.</p>".to_owned(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn only_native_urls() {
        assert!(asset_url("asset://localhost/path.jpg"));
        assert!(asset_url("/media/1234567890abcdef1234567890abcdef"));
        for x in [
            "file:///etc/passwd",
            "https://example.org/a",
            "http://asset.localhost.evil/a",
            "asset://localhost@evil.org/a",
            "asset://localhost/\n",
            "/media/nope",
            "//media/1234567890abcdef1234567890abcdef",
            "/media/1234567890abcdef1234567890abcdef?x",
            "/media/1234567890abcdef1234567890abcdeg",
        ] {
            assert!(!asset_url(x));
        }
    }
    #[test]
    fn archives_slides_and_cells_are_inert() {
        let i = Item::default();
        for v in [
            json!({"kind":"archive","entries":[{"path":"<script>","size":9}]}),
            json!({"kind":"spreadsheet","sheets":[{"name":"<script>","rows":[["<script>"]]}]}),
            json!({"kind":"presentation","slides":[{"index":1,"lines":["<script>"],"notes":"<script>"}]}),
            json!({"kind":"documentText","text":"<script>"}),
        ] {
            let h = content(&i, &v);
            assert!(h.contains("&lt;script&gt;"));
            assert!(!h.contains("<script>"));
        }
    }
    #[test]
    fn table_capped() {
        let r = vec![vec!["<td>"; 45]; 400];
        let h = content(
            &Item::default(),
            &json!({"kind":"spreadsheet","sheets":[{"name":"Sheet 1","rows":r}]}),
        );
        assert!(h.matches("<td ").count() <= 4096);
        assert!(h.contains("preview is limited"));
    }
}
