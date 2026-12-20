//! Read-only previews. HTML output contains only generated tags and escaped text.
//! Formulas, hyperlinks, embedded apps, scripts and remote resources are never executed.
use crate::{
    archive::{self, Zip, MAX_BYTES, MAX_DOC_PART},
    invalid,
};
use roxmltree::{Document, Node};
use serde::Serialize;
use std::{collections::BTreeMap, io};
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Preview {
    Text { content: String },
    Document { html: String },
    Spreadsheet { sheets: Vec<Sheet> },
    Presentation { slides: Vec<Slide> },
    Archive { entries: Vec<archive::ArchiveEntry> },
}
#[derive(Debug, Serialize)]
pub struct Sheet {
    pub name: String,
    pub rows: Vec<Vec<String>>,
}
#[derive(Debug, Serialize)]
pub struct Slide {
    pub index: u32,
    pub lines: Vec<String>,
    pub notes: Option<String>,
}
const ROWS: usize = 20_000;
const COLS: usize = 256;
const OUTPUT: usize = 16 * 1024 * 1024;
struct Budget(usize);
impl Budget {
    fn use_n(&mut self, n: usize) -> io::Result<()> {
        self.0 = self
            .0
            .checked_sub(n)
            .ok_or_else(|| invalid("preview output budget exceeded"))?;
        Ok(())
    }
}
#[derive(Clone, Copy)]
enum Edge<N> {
    Start(N),
    End(N),
}
fn traverse<'a, 'b: 'a>(root: Node<'a, 'b>) -> impl Iterator<Item = Edge<Node<'a, 'b>>> {
    let mut next = Some(Edge::Start(root));
    std::iter::from_fn(move || {
        let edge = next.take()?;
        next = match edge {
            Edge::Start(n) => Some(n.first_child().map(Edge::Start).unwrap_or(Edge::End(n))),
            Edge::End(n) if n == root => None,
            Edge::End(n) => n
                .next_sibling()
                .map(Edge::Start)
                .or_else(|| n.parent().map(Edge::End)),
        };
        Some(edge)
    })
}
fn xml(s: &str) -> io::Result<Document<'_>> {
    let d = Document::parse_with_options(
        s,
        roxmltree::ParsingOptions {
            allow_dtd: false,
            nodes_limit: 150_000,
            ..Default::default()
        },
    )
    .map_err(invalid)?;
    let mut depth = 0;
    for edge in traverse(d.root()) {
        match edge {
            Edge::Start(_) => {
                depth += 1;
                if depth > 64 {
                    return Err(invalid("XML nesting limit"));
                }
            }
            Edge::End(_) => depth -= 1,
        }
    }
    Ok(d)
}
fn named<'a, 'b>(n: Node<'a, 'b>, k: &str) -> bool {
    n.is_element() && n.tag_name().name() == k
}
fn attr<'a, 'b: 'a>(n: Node<'a, 'b>, k: &str) -> Option<&'a str> {
    n.attributes().find(|a| a.name() == k).map(|a| a.value())
}
fn words(n: Node<'_, '_>) -> String {
    n.descendants()
        .filter(Node::is_text)
        .filter_map(|n| n.text())
        .collect()
}
fn texts(n: Node<'_, '_>, tag: &str) -> String {
    n.descendants()
        .filter(|n| named(*n, tag))
        .map(words)
        .collect()
}
fn escaped(s: &str) -> String {
    let mut o = String::new();
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            _ => o.push(c),
        }
    }
    o
}
fn add(o: &mut String, s: &str) -> io::Result<()> {
    if o.len().saturating_add(s.len()) > OUTPUT {
        return Err(invalid("document output budget exceeded"));
    }
    o.push_str(s);
    Ok(())
}
fn rel_target(base: &str, target: &str) -> io::Result<String> {
    if target.contains(':') || target.contains('\\') || target.starts_with("//") {
        return Err(invalid("external package target"));
    }
    let mut seg = Vec::new();
    if !target.starts_with('/') {
        seg.extend(base.split('/').filter(|s| !s.is_empty()));
    }
    for s in target.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                seg.pop()
                    .ok_or_else(|| invalid("package path escaped root"))?;
            }
            _ => seg.push(s),
        }
    }
    archive::safe_name(&seg.join("/"))
}
fn document(z: &mut Zip, name: &str) -> io::Result<String> {
    let s = z.xml(if name == "docx" {
        "word/document.xml"
    } else {
        "content.xml"
    })?;
    let d = xml(&s)?;
    let mut html = String::new();
    // Iterate structural open/close edges rather than recursively copying the XML DOM or emitting source HTML.
    let mut stack: Vec<(&str, bool)> = vec![];
    use Edge::*;
    for edge in traverse(d.root()) {
        match edge {
            Start(n) if n.is_element() => {
                let k = n.tag_name().name();
                let tag = match k {
                    "table" | "tbl" => "table",
                    "tr" | "table-row" => "tr",
                    "tc" | "table-cell" => "td",
                    "list" => "ul",
                    "list-item" => "li",
                    "h" => "h2",
                    "p" => {
                        let style = n
                            .children()
                            .find(|c| named(*c, "pPr"))
                            .and_then(|p| p.children().find(|c| named(*c, "pStyle")))
                            .and_then(|x| attr(x, "val"))
                            .unwrap_or("")
                            .to_ascii_lowercase();
                        match style.as_str() {
                            "heading1" | "title" => "h1",
                            "heading2" | "subtitle" => "h2",
                            "heading3" => "h3",
                            _ => "p",
                        }
                    }
                    _ => "",
                };
                let mut shown = false;
                if k == "r" {
                    if let Some(props) = n.children().find(|c| named(*c, "rPr")) {
                        for (style, elem) in [("b", "strong"), ("i", "em"), ("strike", "del")] {
                            if props.children().any(|c| {
                                named(c, style)
                                    && !matches!(attr(c, "val"), Some("0" | "false" | "off"))
                            }) {
                                add(&mut html, &format!("<{elem}>"))?;
                                shown = true;
                            }
                        }
                    }
                }
                if k == "br" || k == "line-break" {
                    add(&mut html, "<br/>")?;
                } else if k == "tab" {
                    add(&mut html, "&#9;")?;
                } else if !tag.is_empty() {
                    add(&mut html, &format!("<{tag}>"))?;
                }
                stack.push((tag, shown));
            }
            Start(n) if n.is_text() => {
                let p = n.parent_element();
                let use_text = p.is_some_and(|p| {
                    if name == "docx" {
                        matches!(p.tag_name().name(), "t" | "delText")
                    } else {
                        p.ancestors().any(|c| named(c, "p") || named(c, "h"))
                    }
                });
                if use_text {
                    add(&mut html, &escaped(n.text().unwrap_or("")))?;
                }
            }
            End(n) if n.is_element() => {
                if let Some((tag, styles)) = stack.pop() {
                    if !tag.is_empty() {
                        add(&mut html, &format!("</{tag}>"))?;
                    }
                    if styles {
                        if let Some(props) = n.children().find(|c| named(*c, "rPr")) {
                            for (style, elem) in [("strike", "del"), ("i", "em"), ("b", "strong")] {
                                if props.children().any(|c| {
                                    named(c, style)
                                        && !matches!(attr(c, "val"), Some("0" | "false" | "off"))
                                }) {
                                    add(&mut html, &format!("</{elem}>"))?;
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(html)
}
fn epub(z: &mut Zip) -> io::Result<String> {
    let container = z.xml("META-INF/container.xml")?;
    let c = xml(&container)?;
    let package = c
        .descendants()
        .find(|n| named(*n, "rootfile"))
        .and_then(|n| attr(n, "full-path"))
        .ok_or_else(|| invalid("EPUB package missing"))?;
    let package = rel_target("", package)?;
    let s = z.xml(&package)?;
    let d = xml(&s)?;
    let base = package.rsplit_once('/').map_or("", |x| x.0);
    let items: BTreeMap<_, _> = d
        .descendants()
        .filter(|n| named(*n, "item"))
        .filter_map(|n| Some((attr(n, "id")?, attr(n, "href")?)))
        .collect();
    let mut html = String::new();
    for item in d.descendants().filter(|n| named(*n, "itemref")) {
        let Some(target) = attr(item, "idref").and_then(|id| items.get(id)) else {
            continue;
        };
        let path = rel_target(base, target)?;
        let chapter = z.xml(&path)?;
        let doc = xml(&chapter)?;
        if !html.is_empty() {
            add(&mut html, "<hr/>")?
        }
        add(&mut html, "<section>")?;
        if let Some(body) = doc.descendants().find(|n| named(*n, "body")) {
            let mut skip = 0;
            for e in traverse(body) {
                use Edge::*;
                let (n, start) = match e {
                    Start(n) => (n, true),
                    End(n) => (n, false),
                };
                if n.is_element() {
                    let tag = n.tag_name().name();
                    if matches!(
                        tag,
                        "script" | "style" | "iframe" | "object" | "svg" | "head"
                    ) {
                        if start {
                            skip += 1;
                        } else {
                            skip -= 1;
                        }
                        continue;
                    }
                    if skip > 0 {
                        continue;
                    }
                    if matches!(
                        tag,
                        "p" | "h1"
                            | "h2"
                            | "h3"
                            | "h4"
                            | "h5"
                            | "h6"
                            | "ul"
                            | "ol"
                            | "li"
                            | "strong"
                            | "em"
                            | "blockquote"
                            | "table"
                            | "tr"
                            | "td"
                            | "th"
                    ) {
                        add(
                            &mut html,
                            &format!("<{}{tag}>", if start { "" } else { "/" }),
                        )?;
                    } else if start && tag == "br" {
                        add(&mut html, "<br/>")?;
                    }
                } else if start && skip == 0 && n.is_text() {
                    add(&mut html, &escaped(n.text().unwrap_or("")))?
                }
            }
        }
        add(&mut html, "</section>")?;
    }
    Ok(html)
}
fn column(s: &str) -> Option<usize> {
    let mut n = 0usize;
    for b in s.bytes().take_while(u8::is_ascii_alphabetic) {
        n = n
            .checked_mul(26)?
            .checked_add((b.to_ascii_uppercase() - b'A' + 1) as usize)?;
    }
    n.checked_sub(1)
}
fn xlsx(z: &mut Zip) -> io::Result<Vec<Sheet>> {
    let shared = if z.index.contains_key("xl/sharedStrings.xml") {
        let s = z.xml("xl/sharedStrings.xml")?;
        xml(&s)?
            .descendants()
            .filter(|n| named(*n, "si"))
            .map(|n| texts(n, "t"))
            .collect::<Vec<_>>()
    } else {
        vec![]
    };
    let mut specs = Vec::new();
    if z.index.contains_key("xl/workbook.xml") {
        let r = if z.index.contains_key("xl/_rels/workbook.xml.rels") {
            z.xml("xl/_rels/workbook.xml.rels")?
        } else {
            "<Relationships/>".into()
        };
        let rel = xml(&r)?;
        let targets: BTreeMap<_, _> = rel
            .descendants()
            .filter(|n| named(*n, "Relationship") && attr(*n, "TargetMode") != Some("External"))
            .filter_map(|n| Some((attr(n, "Id")?, attr(n, "Target")?)))
            .collect();
        let s = z.xml("xl/workbook.xml")?;
        let d = xml(&s)?;
        for (i, n) in d.descendants().filter(|n| named(*n, "sheet")).enumerate() {
            let path = if let Some(t) = attr(n, "id").and_then(|id| targets.get(id)) {
                rel_target("xl", t)?
            } else {
                format!("xl/worksheets/sheet{}.xml", i + 1)
            };
            if z.index.contains_key(&path) {
                specs.push((
                    attr(n, "name")
                        .map(str::to_string)
                        .unwrap_or_else(|| format!("Sheet {}", i + 1)),
                    path,
                ));
            }
        }
    }
    if specs.is_empty() {
        for p in z.index.keys() {
            if p.strip_prefix("xl/worksheets/sheet")
                .and_then(|s| s.strip_suffix(".xml"))
                .and_then(|s| s.parse::<u32>().ok())
                .is_some()
            {
                specs.push((format!("Sheet {}", specs.len() + 1), p.clone()));
            }
        }
    }
    if specs.len() > 512 {
        return Err(invalid("too many sheets"));
    }
    let mut out = Vec::new();
    let mut budget = Budget(OUTPUT);
    for (name, p) in specs {
        let s = z.xml(&p)?;
        let d = xml(&s)?;
        let mut rows = vec![];
        for r in d.descendants().filter(|n| named(*n, "row")).take(ROWS) {
            let mut row: Vec<String> = vec![];
            let mut seq = 0;
            for c in r.children().filter(|n| named(*n, "c")) {
                let col = attr(c, "r").and_then(column).unwrap_or(seq);
                seq = col.saturating_add(1);
                if col >= COLS {
                    continue;
                }
                let raw = c
                    .children()
                    .find(|n| named(*n, "v"))
                    .and_then(|v| v.text())
                    .unwrap_or("");
                let owned;
                let value = match attr(c, "t") {
                    Some("s") => raw
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| shared.get(i))
                        .map(String::as_str)
                        .unwrap_or(""),
                    Some("inlineStr") => {
                        owned = texts(c, "t");
                        &owned
                    }
                    Some("b") => {
                        if raw == "1" {
                            "TRUE"
                        } else {
                            "FALSE"
                        }
                    }
                    _ => raw,
                };
                let extra = (col + 1).saturating_sub(row.len());
                budget.use_n(value.len() + extra * std::mem::size_of::<String>())?;
                if extra > 0 {
                    row.resize(col + 1, String::new())
                }
                row[col] = value.to_owned();
            }
            if !row.is_empty() {
                rows.push(row);
            }
        }
        out.push(Sheet { name, rows });
    }
    Ok(out)
}
fn ods(z: &mut Zip) -> io::Result<Vec<Sheet>> {
    let s = z.xml("content.xml")?;
    let d = xml(&s)?;
    let mut out = vec![];
    let mut budget = Budget(OUTPUT);
    for t in d.descendants().filter(|n| named(*n, "table")) {
        if out.len() >= 512 {
            return Err(invalid("too many sheets"));
        }
        let mut rows = vec![];
        for r in t.children().filter(|n| named(*n, "table-row")).take(ROWS) {
            let mut row = vec![];
            for c in r.children().filter(|n| named(*n, "table-cell")) {
                let v = c
                    .children()
                    .filter(|n| named(*n, "p"))
                    .map(words)
                    .collect::<Vec<_>>()
                    .join(" ");
                let count = attr(c, "number-columns-repeated")
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 64)
                    .min(COLS - row.len());
                budget.use_n((v.len() + 24).saturating_mul(count))?;
                row.extend((0..count).map(|_| v.clone()));
                if row.len() >= COLS {
                    break;
                }
            }
            while row.last().is_some_and(String::is_empty) {
                row.pop();
            }
            if !row.is_empty() {
                rows.push(row)
            }
        }
        out.push(Sheet {
            name: attr(t, "name")
                .map(str::to_owned)
                .unwrap_or_else(|| format!("Sheet {}", out.len() + 1)),
            rows,
        })
    }
    Ok(out)
}
fn slides(z: &mut Zip, ext: &str) -> io::Result<Vec<Slide>> {
    let mut out = vec![];
    let mut budget = Budget(OUTPUT);
    if ext == "odp" {
        let s = z.xml("content.xml")?;
        let d = xml(&s)?;
        for page in d.descendants().filter(|n| named(*n, "page")) {
            let lines: Vec<_> = page
                .descendants()
                .filter(|n| named(*n, "p"))
                .map(words)
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            for l in &lines {
                budget.use_n(l.len() + 24)?
            }
            out.push(Slide {
                index: out.len() as u32 + 1,
                lines,
                notes: None,
            });
        }
    } else {
        let mut keys: Vec<(u32, String)> = z
            .index
            .keys()
            .filter_map(|p| {
                Some((
                    p.strip_prefix("ppt/slides/slide")?
                        .strip_suffix(".xml")?
                        .parse()
                        .ok()?,
                    p.clone(),
                ))
            })
            .collect();
        keys.sort();
        for (i, p) in keys {
            let s = z.xml(&p)?;
            let d = xml(&s)?;
            let lines: Vec<_> = d
                .descendants()
                .filter(|n| named(*n, "p"))
                .map(|n| texts(n, "t").trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect();
            for l in &lines {
                budget.use_n(l.len() + 24)?
            }
            let np = format!("ppt/notesSlides/notesSlide{i}.xml");
            let notes = if z.index.contains_key(&np) {
                let s = z.xml(&np)?;
                let d = xml(&s)?;
                let n = d
                    .descendants()
                    .filter(|n| named(*n, "t"))
                    .map(words)
                    .collect::<Vec<_>>()
                    .join(" ");
                budget.use_n(n.len())?;
                Some(n)
            } else {
                None
            };
            out.push(Slide {
                index: i,
                lines,
                notes,
            });
        }
    }
    Ok(out)
}
fn csv_sheet(data: &[u8], delim: u8) -> io::Result<Sheet> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .delimiter(delim)
        .from_reader(data);
    let mut rows = vec![];
    let mut budget = Budget(OUTPUT);
    for r in reader.records().take(ROWS) {
        let rec = r.map_err(invalid)?;
        let mut row = Vec::new();
        for v in rec.iter().take(COLS) {
            budget.use_n(v.len() + 24)?;
            row.push(v.into());
        }
        rows.push(row);
    }
    Ok(Sheet {
        name: "Sheet 1".into(),
        rows,
    })
}
/// Decode safe RTF text/control words. Never follow fields, embeddings, pictures or links.
fn rtf(data: &[u8]) -> io::Result<String> {
    let mut out = String::new();
    let mut stack = vec![(false, 1usize)];
    let mut i = 0usize;
    let mut skip = 0usize;
    while i < data.len() {
        let c = data[i];
        i += 1;
        let (hidden, uc) = *stack.last().unwrap();
        match c {
            b'{' => {
                if stack.len() > 256 {
                    return Err(invalid("RTF nesting limit"));
                }
                stack.push((hidden, uc))
            }
            b'}' => {
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            b'\\' => {
                if i >= data.len() {
                    break;
                }
                let start = i;
                let symbol = data[i];
                i += 1;
                if !symbol.is_ascii_alphabetic() {
                    if symbol == b'*' {
                        stack.last_mut().unwrap().0 = true;
                    } else if symbol == 39 && i + 2 <= data.len() {
                        let code = std::str::from_utf8(&data[i..i + 2])
                            .ok()
                            .and_then(|s| u8::from_str_radix(s, 16).ok());
                        i += 2;
                        if skip > 0 {
                            skip -= 1
                        } else if !hidden {
                            if let Some(b) = code {
                                out.push(char::from(b));
                            }
                        }
                    } else if skip > 0 {
                        skip -= 1
                    } else if !hidden {
                        match symbol {
                            b'\\' | b'{' | b'}' => out.push(symbol as char),
                            b'~' => out.push(' '),
                            _ => {}
                        }
                    }
                    continue;
                }
                while i < data.len() && data[i].is_ascii_alphabetic() {
                    i += 1
                }
                let word = &data[start..i];
                let number_start = i;
                if data.get(i) == Some(&b'-') {
                    i += 1
                }
                while i < data.len() && data[i].is_ascii_digit() {
                    i += 1
                }
                let val = std::str::from_utf8(&data[number_start..i])
                    .ok()
                    .and_then(|n| n.parse::<i32>().ok());
                if data.get(i) == Some(&b' ') {
                    i += 1
                }
                match word {
                    b"fonttbl" | b"colortbl" | b"stylesheet" | b"info" | b"pict" | b"object"
                    | b"fldinst" | b"header" | b"footer" => stack.last_mut().unwrap().0 = true,
                    b"bin" => {
                        let n = val
                            .and_then(|v| usize::try_from(v).ok())
                            .ok_or_else(|| invalid("invalid RTF binary count"))?;
                        i = i
                            .checked_add(n)
                            .filter(|p| *p <= data.len())
                            .ok_or_else(|| invalid("short RTF binary"))?;
                    }
                    b"uc" => stack.last_mut().unwrap().1 = val.unwrap_or(1).clamp(0, 32) as usize,
                    b"u" if !hidden => {
                        if let Some(v) = val {
                            out.push(
                                char::from_u32(v as u16 as u32)
                                    .unwrap_or(char::REPLACEMENT_CHARACTER),
                            );
                            skip = uc;
                        }
                    }
                    b"par" | b"line" if !hidden => out.push('\n'),
                    b"tab" if !hidden => out.push('\t'),
                    _ => {}
                }
            }
            b'\r' | b'\n' => {}
            _ if skip > 0 => skip -= 1,
            _ if !hidden => out.push(char::from(c)),
            _ => {}
        }
    }
    Ok(out)
}
/// Match TeleDrive's UTF-8/UTF-16 BOM handling and binary guard for text viewers.
pub fn decode_text(data: &[u8]) -> io::Result<std::borrow::Cow<'_, str>> {
    if data.len() > MAX_DOC_PART {
        return Err(invalid("text preview size limit"));
    }
    if let Some(big) = if data.starts_with(&[0xfe, 0xff]) {
        Some(true)
    } else if data.starts_with(&[0xff, 0xfe]) {
        Some(false)
    } else {
        None
    } {
        let words = data[2..].chunks(2).map(|b| {
            if b.len() == 1 {
                0xfffd
            } else if big {
                u16::from_be_bytes([b[0], b[1]])
            } else {
                u16::from_le_bytes([b[0], b[1]])
            }
        });
        return Ok(std::borrow::Cow::Owned(
            char::decode_utf16(words)
                .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        ));
    }
    if data.iter().take(4096).any(|b| *b == 0) {
        return Err(invalid("binary content is not text"));
    }
    Ok(String::from_utf8_lossy(
        data.strip_prefix(&[0xef, 0xbb, 0xbf]).unwrap_or(data),
    ))
}
pub fn preview(name: &str, data: &[u8]) -> io::Result<Preview> {
    if data.len() > MAX_BYTES {
        return Err(invalid("input exceeds preview limit"));
    }
    let ext = name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "zip" | "tar" | "tgz" | "gz" => Ok(Preview::Archive {
            entries: archive::list(name, data)?,
        }),
        "docx" | "odt" | "epub" | "xlsx" | "ods" | "pptx" | "odp" => {
            let mut z = Zip::new(data)?;
            match ext.as_str() {
                "docx" | "odt" => Ok(Preview::Document {
                    html: document(&mut z, &ext)?,
                }),
                "epub" => Ok(Preview::Document {
                    html: epub(&mut z)?,
                }),
                "xlsx" => Ok(Preview::Spreadsheet {
                    sheets: xlsx(&mut z)?,
                }),
                "ods" => Ok(Preview::Spreadsheet {
                    sheets: ods(&mut z)?,
                }),
                _ => Ok(Preview::Presentation {
                    slides: slides(&mut z, &ext)?,
                }),
            }
        }
        "csv" | "tsv" if data.len() <= MAX_DOC_PART => Ok(Preview::Spreadsheet {
            sheets: vec![csv_sheet(
                decode_text(data)?.as_bytes(),
                if ext == "tsv" { b'\t' } else { b',' },
            )?],
        }),
        "rtf" if data.len() <= MAX_DOC_PART => Ok(Preview::Text {
            content: rtf(data)?,
        }),
        "txt" | "md" | "json" | "xml" | "html" | "htm" | "css" | "js" | "ts" | "jsx" | "tsx"
        | "yaml" | "yml" | "toml" | "log" | "rs" | "py" | "sh" | "ini" | "sql"
            if data.len() <= MAX_DOC_PART =>
        {
            Ok(Preview::Text {
                content: decode_text(data)?.into_owned(),
            })
        }
        _ => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "unsupported type or document exceeds preview size limit",
        )),
    }
}

/// Formatted markup is deliberately a smaller preview than plain source.
pub const MAX_MARKUP_BYTES: usize = 1024 * 1024;
const MAX_MARKUP_OUTPUT: usize = 4 * 1024 * 1024;

struct Out(Vec<u8>);
impl io::Write for Out {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len().saturating_add(bytes.len()) > MAX_MARKUP_OUTPUT {
            return Err(invalid("formatted preview output limit exceeded"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Returns an **inert fragment**, not the uploaded HTML. The ordinary `preview` API
/// still shows markup source. This opt-in path keeps headings, text emphasis,
/// lists, code blocks, and tables; it removes all attributes and external resources.
/// Presentation hosts should still sandbox any document frame and use a no-network CSP.
pub fn render_markup(name: &str, bytes: &[u8]) -> io::Result<Option<String>> {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    let markdown = match ext.as_deref() {
        Some("md" | "markdown" | "mdown" | "mkd") => true,
        Some("html" | "htm" | "xhtml") => false,
        _ => return Ok(None),
    };
    if bytes.len() > MAX_MARKUP_BYTES {
        return Err(invalid("formatted preview limit exceeded"));
    }
    let source = decode_text(bytes)?;
    let input = if markdown {
        let mut output = Out(Vec::new());
        let options = pulldown_cmark::Options::ENABLE_TABLES
            | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
            | pulldown_cmark::Options::ENABLE_TASKLISTS;
        let parser = pulldown_cmark::Parser::new_ext(&source, options);
        // Disable Markdown HTML passthrough at the parser level too. Pure HTML takes the
        // independent allowlist path below. Escaped source remains visible as text.
        let parser = parser.map(|event| match event {
            pulldown_cmark::Event::Html(html) | pulldown_cmark::Event::InlineHtml(html) => {
                pulldown_cmark::Event::Text(html)
            }
            pulldown_cmark::Event::TaskListMarker(checked) => {
                pulldown_cmark::Event::Text(if checked { "☑ " } else { "☐ " }.into())
            }
            event => event,
        });
        pulldown_cmark::html::write_html_io(&mut output, parser)?;
        std::borrow::Cow::Owned(String::from_utf8(output.0).map_err(invalid)?)
    } else {
        source
    };
    if input.len() > MAX_MARKUP_OUTPUT
        || memchr::memchr_iter(b'<', input.as_bytes())
            .take(75_001)
            .count()
            > 75_000
    {
        return Err(invalid("markup preview structure limit exceeded"));
    }

    let mut builder = ammonia::Builder::new();
    builder
        .tags(
            [
                "p",
                "span",
                "div",
                "section",
                "article",
                "main",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "hr",
                "br",
                "blockquote",
                "strong",
                "b",
                "em",
                "i",
                "del",
                "s",
                "mark",
                "kbd",
                "samp",
                "abbr",
                "sub",
                "sup",
                "pre",
                "code",
                "ul",
                "ol",
                "li",
                "dl",
                "dt",
                "dd",
                "table",
                "caption",
                "thead",
                "tbody",
                "tfoot",
                "tr",
                "th",
                "td",
                "a",
            ]
            .into_iter()
            .collect(),
        )
        .clean_content_tags(
            [
                "script", "style", "template", "noscript", "iframe", "object", "embed", "applet",
                "svg", "math", "head", "title", "textarea", "select", "video", "audio", "canvas",
                "form", "button",
            ]
            .into_iter()
            .collect(),
        )
        .tag_attributes(Default::default())
        .generic_attributes(Default::default())
        .url_schemes(Default::default())
        .link_rel(None);
    let mut output = Out(Vec::new());
    builder.clean(&input).write_to(&mut output)?;
    Ok(Some(String::from_utf8(output.0).map_err(invalid)?))
}

/// Maximum complete byte length for safe text edits. A truncated preview is never
/// a valid edit base. Hosts must fetch the entire committed version before opening it.
pub const MAX_EDIT_BYTES: usize = 1024 * 1024;

#[derive(Debug, Copy, Clone, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TextEncoding {
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EditableText {
    pub text: String,
    pub encoding: TextEncoding,
    /// SHA-256 of the exact committed encoded bytes. The resolver must also guard the item id
    /// and storage revision atomically when it commits a replacement.
    pub revision: String,
}

fn can_edit_type(name: &str, mime: &str) -> bool {
    let mime = mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let name = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    let ext = name.rsplit_once('.').map(|(_, s)| s).unwrap_or("");
    if mime.starts_with("image/") && mime != "image/svg+xml"
        || mime.starts_with("audio/")
        || mime.starts_with("video/")
        || matches!(
            mime.as_str(),
            "inode/directory"
                | "application/x-directory"
                | "application/pdf"
                | "application/zip"
                | "application/gzip"
        )
        || matches!(
            ext,
            "pdf"
                | "zip"
                | "rar"
                | "7z"
                | "xpi"
                | "gz"
                | "xz"
                | "bz2"
                | "tar"
                | "tgz"
                | "docx"
                | "xlsx"
                | "pptx"
                | "doc"
                | "xls"
                | "ppt"
                | "ods"
                | "odt"
                | "odp"
                | "epub"
                | "png"
                | "webp"
                | "jpg"
                | "jpeg"
                | "gif"
                | "mp4"
                | "mkv"
                | "mp3"
                | "woff"
                | "woff2"
                | "exe"
        )
    {
        return false;
    }
    const MIME: &str = "image/svg+xml application/json application/ld+json application/xml application/sql application/yaml application/javascript application/typescript application/x-sh";
    const BASENAMES: &str = "dockerfile containerfile makefile readme license gemfile caddyfile jenkinsfile procfile vagrantfile .gitignore .gitattributes .gitmodules .npmrc .nvmrc .editorconfig .bashrc .zshrc .profile .inputrc .env";
    const EXTENSIONS: &str = "txt md markdown mdown mkd csv tsv json jsonc json5 ndjson geojson yaml yml toml ini conf config cfg properties env envrc xml svg html htm xhtml css scss less sass styl js mjs cjs ts tsx jsx mts cts py pyw pyi ipynb go mod sum rs rb rake php java gradle kt kts swift c h cpp hpp cs csx sh bash zsh fish ksh bat cmd ps1 sql graphql gql log rst adoc proto thrift tf tfvars hcl lua r dart ex exs clj cljs edn hs elm vue svelte astro zig sol prisma tex patch diff srt vtt ass vcf ics";
    mime.starts_with("text/")
        || MIME.split_ascii_whitespace().any(|m| m == mime)
        || BASENAMES.split_ascii_whitespace().any(|n| n == name)
        || EXTENSIONS.split_ascii_whitespace().any(|e| e == ext)
}

fn validate_edit_text(text: &str) -> io::Result<()> {
    if text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r' | '\x0c'))
    {
        return Err(invalid(
            "binary or control characters cannot be edited as text",
        ));
    }
    Ok(())
}

fn decode_edit(data: &[u8]) -> io::Result<(String, TextEncoding)> {
    let (start, encoding) = if data.starts_with(&[0xff, 0xfe]) {
        (2, TextEncoding::Utf16Le)
    } else if data.starts_with(&[0xfe, 0xff]) {
        (2, TextEncoding::Utf16Be)
    } else if data.starts_with(&[0xef, 0xbb, 0xbf]) {
        (3, TextEncoding::Utf8Bom)
    } else {
        (0, TextEncoding::Utf8)
    };
    let bytes = &data[start..];
    let text = match encoding {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => {
            std::str::from_utf8(bytes).map_err(invalid)?.to_owned()
        }
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            if bytes.len() % 2 != 0 {
                return Err(invalid("truncated UTF-16 code unit"));
            }
            char::decode_utf16(bytes.chunks_exact(2).map(|b| {
                if encoding == TextEncoding::Utf16Le {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            }))
            .collect::<Result<String, _>>()
            .map_err(invalid)?
        }
    };
    validate_edit_text(&text)?;
    Ok((text, encoding))
}

/// Strict, bounded input for an editor. Unlike the viewer this never uses lossy
/// decoding, and never opens a local file or executes content.
pub fn editable_text(name: &str, mime: &str, complete_bytes: &[u8]) -> io::Result<EditableText> {
    if complete_bytes.len() > MAX_EDIT_BYTES || !can_edit_type(name, mime) {
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "binary type or text edit size limit exceeded",
        ));
    }
    let (text, encoding) = decode_edit(complete_bytes)?;
    Ok(EditableText {
        text,
        encoding,
        revision: crate::backup::content_sha256(complete_bytes)?,
    })
}

/// Prepare a replacement to persist with the app's existing verified upload/commit
/// path. No disk/network writes, no implicit overwrite. Byte hashes are checked
/// here; the host still needs optimistic concurrency around lookup and commit.
pub fn replacement_text(
    name: &str,
    mime: &str,
    original: &[u8],
    expected_revision: &str,
    new_text: &str,
) -> io::Result<Vec<u8>> {
    if new_text.len() > MAX_EDIT_BYTES {
        return Err(invalid("text edit size limit exceeded"));
    }
    validate_edit_text(new_text)?;
    let base = editable_text(name, mime, original)?;
    if base.revision != expected_revision {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "file changed since the editor was opened",
        ));
    }
    let mut out = Vec::new();
    match base.encoding {
        TextEncoding::Utf8 | TextEncoding::Utf8Bom => {
            if base.encoding == TextEncoding::Utf8Bom {
                out.extend_from_slice(&[0xef, 0xbb, 0xbf]);
            }
            out.extend_from_slice(new_text.as_bytes());
        }
        TextEncoding::Utf16Le | TextEncoding::Utf16Be => {
            let le = base.encoding == TextEncoding::Utf16Le;
            if le {
                out.extend_from_slice(&[0xff, 0xfe]);
            } else {
                out.extend_from_slice(&[0xfe, 0xff]);
            }
            for ch in new_text.encode_utf16() {
                if out.len() + 2 > MAX_EDIT_BYTES {
                    return Err(invalid("encoded text edit size limit exceeded"));
                }
                out.extend_from_slice(&if le {
                    ch.to_le_bytes()
                } else {
                    ch.to_be_bytes()
                });
            }
        }
    }
    if out.len() > MAX_EDIT_BYTES {
        return Err(invalid("encoded text edit size limit exceeded"));
    }
    Ok(out)
}
