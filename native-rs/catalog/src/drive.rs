use crate::{
    BACKUP_ROOT, Error, TeleFile, folder_record, join_path, normalize_path, normalized_name,
    under_backup, within,
};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    str::FromStr,
};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

fn validated_name(name: &str) -> Result<String, Error> {
    let n = normalized_name(name);
    if n.is_empty() {
        return Err(Error("empty"));
    }
    if n.contains('/') {
        return Err(Error("slash"));
    }
    if n.chars().count() > 255
        || n.chars().any(|c| c == '\\' || c.is_control())
        || matches!(n.as_str(), "." | "..")
    {
        return Err(Error("invalid_name"));
    }
    Ok(n)
}

pub fn create_folder(
    files: &mut Vec<TeleFile>,
    parent: &str,
    name: &str,
    channel: &str,
    now: u64,
) -> Result<String, Error> {
    let p = normalize_path(parent);
    let n = validated_name(name)?;
    let full = join_path(&p, &n);
    if under_backup(&full) {
        return Err(Error("backup_readonly"));
    }
    if files.iter().any(|f| f.is_dir() && f.full_path() == full) {
        return Err(Error("already_exists"));
    }
    let f = folder_record(&p, &n, channel, now);
    let id = f.id().to_owned();
    if files.iter().any(|f| f.id() == id) {
        return Err(Error("id_conflict"));
    }
    files.push(f);
    Ok(id)
}
pub fn rename(files: &mut [TeleFile], id: &str, new_name: &str) -> Result<(), Error> {
    let n = validated_name(new_name)?;
    let ids = vec![id.to_owned()];
    let mask = checked_selection(files, &ids)?;
    let target = files
        .iter()
        .position(|f| f.id() == id)
        .ok_or(Error("not_found"))?;
    let f = &files[target];
    if !f.is_dir() {
        if under_backup(&join_path(f.folder_path(), &n)) {
            return Err(Error("backup_readonly"));
        }
        if n == f.name() {
            return Err(Error("no_change"));
        }
        files[target].set("name", n);
        return Ok(());
    }
    let old = f.full_path();
    let new = join_path(f.folder_path(), &n);
    if n == f.name() && old == new {
        return Err(Error("no_change"));
    }
    if under_backup(&new) {
        return Err(Error("backup_readonly"));
    }
    if old != new
        && files
            .iter()
            .any(|e| e.active() && e.is_dir() && e.full_path() == new)
    {
        return Err(Error("already_exists"));
    }
    for (e, selected) in files.iter_mut().zip(mask) {
        if !selected {
            continue;
        }
        if e.is_dir() && e.full_path() == old {
            e.set("name", n.as_str());
            continue;
        }
        let p = normalize_path(e.folder_path());
        if within(&p, &old) {
            e.set("folderPath", format!("{new}{}", &p[old.len()..]));
        }
    }
    Ok(())
}
pub fn move_items(files: &mut [TeleFile], ids: &[String], target: &str) -> Result<usize, Error> {
    if ids.is_empty() {
        return Err(Error("nothing_to_move"));
    }
    let dest = normalize_path(target);
    if under_backup(&dest) {
        return Err(Error("backup_readonly"));
    }
    checked_selection(files, ids)?;
    let req: HashSet<_> = ids.iter().map(String::as_str).collect();
    let selected: Vec<_> = files.iter().filter(|f| req.contains(f.id())).collect();
    let count = selected.len();
    if count == 0 {
        return Err(Error("nothing_to_move"));
    }
    if dest != "/"
        && !files
            .iter()
            .any(|f| f.active() && f.is_dir() && f.full_path() == dest)
    {
        return Err(Error("destination_missing"));
    }
    let selected_dirs: Vec<_> = selected
        .iter()
        .filter(|f| f.is_dir())
        .map(|f| f.full_path())
        .collect();
    if selected_dirs.iter().any(|p| within(&dest, p)) {
        return Err(Error("into_itself"));
    }
    let mut roots = HashSet::new();
    let mut shifts = Vec::new();
    for f in selected {
        let p = if f.is_dir() {
            f.full_path()
        } else {
            normalize_path(f.folder_path())
        };
        if selected_dirs
            .iter()
            .any(|d| within(&p, d) && (!f.is_dir() || &p != d))
        {
            continue;
        }
        roots.insert(f.id().to_owned());
        if under_backup(&join_path(&dest, f.name())) {
            return Err(Error("backup_readonly"));
        }
        if f.is_dir() {
            validated_name(f.name())?;
            let new = join_path(&dest, f.name());
            if new != p && !shifts.iter().any(|(a, _)| a == &p) {
                shifts.push((p, new));
            }
        }
    }
    let mut new_paths = HashSet::new();
    for (_, new) in &shifts {
        if !new_paths.insert(new)
            || files.iter().any(|f| {
                f.is_dir()
                    && f.active()
                    && !f.is_backup()
                    && f.full_path() == *new
                    && !shifts.iter().any(|(from, _)| within(new, from))
            })
        {
            return Err(Error("target_conflict"));
        }
    }
    let mut changes = false;
    for f in files {
        if roots.contains(f.id())
            || f.is_dir() && shifts.iter().any(|(old, _)| *old == f.full_path())
        {
            if normalize_path(f.folder_path()) != dest {
                f.set("folderPath", dest.as_str());
                changes = true;
            }
            continue;
        }
        let p = normalize_path(f.folder_path());
        if let Some((old, new)) = shifts.iter().find(|(old, _)| within(&p, old)) {
            f.set("folderPath", format!("{new}{}", &p[old.len()..]));
            changes = true;
        }
    }
    if changes {
        Ok(count)
    } else {
        Err(Error("already_in_folder"))
    }
}
#[derive(Debug, Clone, Copy, Default)]
pub enum DateRange {
    #[default]
    All,
    Week,
    Month,
    Year,
}
#[derive(Debug, Clone, Copy, Default)]
pub enum SizeRange {
    #[default]
    All,
    Small,
    Medium,
    Large,
}
#[derive(Debug, Clone, Copy, Default)]
pub struct SearchFilters {
    pub date: DateRange,
    pub size: SizeRange,
}
fn filtered(f: &TeleFile, filter: SearchFilters, now: u64) -> bool {
    let days = match filter.date {
        DateRange::All => 0,
        DateRange::Week => 7,
        DateRange::Month => 30,
        DateRange::Year => 365,
    };
    if days > 0
        && f.number("uploadedAt").max(f.number("lastOpenedAt"))
            < now.saturating_sub(days * 86400000)
    {
        return false;
    }
    let n = f.number("size");
    let mb = 1024 * 1024;
    match filter.size {
        SizeRange::All => true,
        SizeRange::Small => !f.is_dir() && n < mb,
        SizeRange::Medium => !f.is_dir() && (mb..=100 * mb).contains(&n),
        SizeRange::Large => !f.is_dir() && n > 100 * mb,
    }
}
fn trigrams(s: &str) -> HashSet<[u16; 3]> {
    let s: Vec<_> = "  "
        .encode_utf16()
        .chain(s.encode_utf16())
        .chain(" ".encode_utf16())
        .collect();
    s.windows(3).map(|w| [w[0], w[1], w[2]]).collect()
}
struct SearchToken<'a> {
    text: &'a str,
    trigrams: Option<HashSet<[u16; 3]>>,
}
impl<'a> SearchToken<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            text,
            trigrams: (text.encode_utf16().count() >= 3).then(|| trigrams(text)),
        }
    }
}
fn token_score(query: &SearchToken<'_>, name: &str, path: &str, mime: &str) -> u32 {
    let q = query.text;
    let mut n = if name == q {
        100
    } else if name.starts_with(q) {
        80
    } else if name.contains(q) {
        50
    } else {
        0
    };
    if let Some(qset) = query.trigrams.as_ref().filter(|_| n == 0) {
        let mut best: f64 = 0.0;
        for token in std::iter::once(name)
            .chain(name.split(|c: char| c.is_whitespace() || "._-/".contains(c)))
        {
            if token.encode_utf16().count() < 3 {
                continue;
            }
            let t = trigrams(token);
            let overlap = qset.intersection(&t).count();
            if overlap >= 2 {
                best = best.max(2.0 * overlap as f64 / (qset.len() + t.len()) as f64);
            }
        }
        if best >= 0.42 {
            n = (15.0 + (best - 0.42) / 0.58 * 30.0).round() as u32;
        }
    }
    n + if path.contains(q) { 20 } else { 0 } + if mime.contains(q) { 10 } else { 0 }
}
/// The caller selects its visible scope (e.g. excludes trashed and backup
/// entries for Drive search); the pure upstream search engine does not hide them.
pub fn search<'a>(
    files: &'a [TeleFile],
    query: &str,
    filters: SearchFilters,
    now: u64,
) -> Vec<&'a TeleFile> {
    search_refs(files.iter(), query, filters, now)
}
fn search_refs<'a>(
    files: impl Iterator<Item = &'a TeleFile>,
    query: &str,
    filters: SearchFilters,
    now: u64,
) -> Vec<&'a TeleFile> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    const MAX_RESULTS: usize = 50;
    let whole = SearchToken::new(&q);
    let tokens: Vec<_> = q.split_whitespace().map(SearchToken::new).collect();
    let mut scored: Vec<(u32, &TeleFile)> = Vec::with_capacity(MAX_RESULTS + 1);
    for f in files.filter(|f| filtered(f, filters, now)) {
        let (name, path, mime) = (
            f.name().to_lowercase(),
            f.folder_path().to_lowercase(),
            f.mime().to_lowercase(),
        );
        let mut score = token_score(&whole, &name, &path, &mime);
        if tokens.len() > 1 {
            let mut sum = 0;
            let mut all = true;
            for t in &tokens {
                let s = token_score(t, &name, &path, &mime);
                if s == 0 {
                    all = false;
                    break;
                }
                sum += s;
            }
            if all {
                score = score.max((sum as f64 / tokens.len() as f64).round() as u32 + 10);
            }
        }
        if score > 0 {
            // Keep only the current best rows. Stable exact ties follow
            // input order, like the former complete stable sort.
            let i = scored.partition_point(|(seen, record)| {
                *seen > score || (*seen == score && record.name() <= f.name())
            });
            if i < MAX_RESULTS {
                scored.insert(i, (score, f));
                if scored.len() > MAX_RESULTS {
                    scored.pop();
                }
            }
        }
    }
    scored.into_iter().map(|(_, f)| f).collect()
}
/// Rebuild missing virtual ancestors without reassigning existing IDs.
pub fn reconstruct(files: &mut Vec<TeleFile>, channel: &str, now: u64) -> usize {
    let mut existing: HashSet<_> = files
        .iter()
        .filter(|f| f.is_dir())
        .map(|f| f.full_path())
        .collect();
    let mut walked = HashSet::new();
    let mut add = Vec::new();
    for f in files.iter().filter(|f| f.active()) {
        let path = normalize_path(f.folder_path());
        if !walked.insert(path.clone()) {
            continue;
        }
        let mut p = String::from("/");
        for name in path.split('/').filter(|s| !s.is_empty()) {
            let full = join_path(&p, name);
            if existing.insert(full.clone()) {
                add.push(folder_record(&p, name, channel, now));
            }
            p = full;
        }
    }
    let n = add.len();
    files.extend(add);
    n
}
fn segment_count(f: &TeleFile) -> usize {
    f.0.get("segments")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len)
}
fn part_name(f: &TeleFile) -> bool {
    f.id().starts_with("recovered_")
        || f.name()
            .to_ascii_lowercase()
            .rsplit_once(".part")
            .is_some_and(|(_, n)| n.len() >= 3 && n.bytes().all(|b| b.is_ascii_digit()))
}
fn same_upload(a: &TeleFile, b: &TeleFile) -> bool {
    let (ah, bh) = (a.text("hash"), b.text("hash"));
    if !ah.is_empty() && !bh.is_empty() {
        return ah == bh;
    }
    a.id().starts_with("recovered_") != b.id().starts_with("recovered_")
        && a.number("uploadedAt").abs_diff(b.number("uploadedAt")) <= 900_000
}
/// Canonical three-pass recovery matching metadataStore. Caller decides when
/// it is safe to persist (never save opportunistically over pending edits).
pub fn dedupe(files: Vec<TeleFile>) -> Vec<TeleFile> {
    let mut zero = Vec::new();
    let mut by_msg = Vec::<TeleFile>::new();
    let mut ix = HashMap::<u64, usize>::new();
    for f in files {
        let id = f.number("messageId");
        if id == 0 {
            zero.push(f);
            continue;
        }
        if let Some(&i) = ix.get(&id) {
            let a = &by_msg[i];
            let a_seg = segment_count(a) > 1;
            let b_seg = segment_count(&f) > 1;
            let prefer = if b_seg && !a_seg && part_name(a) {
                true
            } else if a_seg && !b_seg && part_name(&f) {
                false
            } else {
                (f.number("uploadedAt"), !f.id().starts_with("recovered_"))
                    > (a.number("uploadedAt"), !a.id().starts_with("recovered_"))
            };
            if prefer {
                by_msg[i] = f;
            }
        } else {
            ix.insert(id, by_msg.len());
            by_msg.push(f);
        }
    }
    let mut no_key = Vec::new();
    let mut grouped = Vec::<Vec<TeleFile>>::new();
    let mut keys = HashMap::new();
    for f in zero.into_iter().chain(by_msg) {
        if f.number("messageId") == 0 || f.is_dir() {
            no_key.push(f);
            continue;
        }
        let k = (
            f.folder_path().trim_end_matches('/').to_owned(),
            f.name().to_owned(),
            f.number("size"),
        );
        let i = *keys.entry(k).or_insert_with(|| {
            grouped.push(vec![]);
            grouped.len() - 1
        });
        let kept = &mut grouped[i];
        if let Some(a) = kept.iter_mut().find(|a| same_upload(a, &f)) {
            if (f.number("uploadedAt"), f.number("messageId"))
                > (a.number("uploadedAt"), a.number("messageId"))
            {
                *a = f;
            }
        } else {
            kept.push(f);
        }
    }
    let mut folders = Vec::<TeleFile>::new();
    let mut paths = HashMap::<String, usize>::new();
    let mut others = Vec::new();
    for mut f in no_key.into_iter().chain(grouped.into_iter().flatten()) {
        if !f.is_dir() {
            others.push(f);
            continue;
        }
        let n = normalized_name(f.name());
        let n = n.trim_matches('/');
        if !n.is_empty() {
            f.set("name", n);
        }
        f.set("folderPath", normalize_path(f.folder_path()));
        let p = f.full_path();
        if let Some(i) = paths.get(&p) {
            if f.id() < folders[*i].id() {
                folders[*i] = f;
            }
        } else {
            paths.insert(p, folders.len());
            folders.push(f);
        }
    }
    folders.extend(others);
    folders
}

#[derive(Clone, Copy, Debug)]
pub enum DriveAction {
    Trash,
    Restore,
    Archive,
    Unarchive,
    Star,
    Unstar,
}
fn subtree_selection(files: &[TeleFile], ids: &[String]) -> Vec<bool> {
    let selected: HashSet<_> = ids.iter().map(String::as_str).collect();
    let prefixes: HashSet<_> = files
        .iter()
        .filter(|f| selected.contains(f.id()) && f.is_dir())
        .map(|f| f.full_path())
        .collect();
    files
        .iter()
        .map(|f| {
            if selected.contains(f.id()) {
                return true;
            }
            if prefixes.is_empty() {
                return false;
            }
            if f.is_dir() && prefixes.contains(&f.full_path()) {
                return true;
            }
            let path = normalize_path(f.folder_path());
            let mut p = path.as_str();
            loop {
                if prefixes.contains(p) {
                    return true;
                }
                if p == "/" {
                    return false;
                }
                p = p
                    .rsplit_once('/')
                    .map_or("/", |(head, _)| if head.is_empty() { "/" } else { head });
            }
        })
        .collect()
}
/// Local-only bulk metadata mutation, including selected folders' contents.
/// For a single star toggle, use toggle_star; upstream does not recurse there.
pub fn apply_action(files: &mut [TeleFile], ids: &[String], action: DriveAction) -> usize {
    let keep = subtree_selection(files, ids);
    let mut count = 0;
    for (f, on) in files.iter_mut().zip(keep) {
        if !on {
            continue;
        }
        match action {
            DriveAction::Trash => f.set("trashed", true),
            DriveAction::Restore => f.set("trashed", false),
            DriveAction::Archive => {
                f.set("archived", true);
                f.set("starred", false)
            }
            DriveAction::Unarchive => f.set("archived", false),
            DriveAction::Star if f.active() => f.set("starred", true),
            DriveAction::Star => continue,
            DriveAction::Unstar => f.set("starred", false),
        }
        count += 1;
    }
    count
}
pub fn toggle_star(files: &mut [TeleFile], id: &str) -> Result<bool, Error> {
    let old = files
        .iter()
        .find(|f| f.id() == id)
        .ok_or(Error("not_found"))?
        .flag("starred");
    set_star(files, id, !old)?;
    Ok(!old)
}
/// Set exactly one item's star. In contrast, an explicit bulk star includes
/// its selected folder subtrees, as in the original file browser.
pub fn set_star(files: &mut [TeleFile], id: &str, starred: bool) -> Result<bool, Error> {
    let mut pairs = files.iter_mut().filter(|f| f.id() == id);
    let f = pairs.next().ok_or(Error("unknown_id"))?;
    if id.is_empty() || pairs.next().is_some() {
        return Err(Error("ambiguous_id"));
    }
    if f.is_backup() {
        return Err(Error("backup_readonly"));
    }
    if f.flag("starred") == starred {
        return Ok(false);
    }
    f.set("starred", starred);
    Ok(true)
}
/// Separate records without deleting a Telegram message. Callers must journal
/// tombstones, commit a coherent index, then clean up remote resources.
pub fn partition_delete(files: Vec<TeleFile>, ids: &[String]) -> (Vec<TeleFile>, Vec<TeleFile>) {
    let mask = subtree_selection(&files, ids);
    let (mut live, mut removed) = (Vec::new(), Vec::new());
    for (f, remove) in files.into_iter().zip(mask) {
        if remove {
            removed.push(f)
        } else {
            live.push(f)
        }
    }
    (live, removed)
}

macro_rules! tags {
    ($ty:ty, $err:literal, $($tag:pat => $value:path),+ $(,)?) => {
        impl FromStr for $ty {
            type Err = Error;
            fn from_str(tag:&str)->Result<Self,Error>{
                match tag { $($tag=>Ok($value),)+ _=>Err(Error($err)) }
            }
        }
    };
}
tags!(DateRange,"unknown date range","all"=>DateRange::All,"7d"=>DateRange::Week,"30d"=>DateRange::Month,"1y"=>DateRange::Year);
tags!(SizeRange,"unknown size range","all"=>SizeRange::All,"small"=>SizeRange::Small,"medium"=>SizeRange::Medium,"large"=>SizeRange::Large);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewScope {
    #[default]
    Drive,
    Starred,
    Recent,
    Archive,
    Trash,
    Backups,
    Search,
}
tags!(ViewScope,"unknown view","drive"=>ViewScope::Drive,"starred"=>ViewScope::Starred,"recent"=>ViewScope::Recent,"archived"=>ViewScope::Archive,"trash"=>ViewScope::Trash,"backups"=>ViewScope::Backups,"search"=>ViewScope::Search);
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewSort {
    #[default]
    NameAsc,
    NameDesc,
    DateAsc,
    DateDesc,
    SizeAsc,
    SizeDesc,
    Relevance,
}
tags!(ViewSort,"unknown sort","nameAsc"|"name_asc"=>ViewSort::NameAsc,"nameDesc"|"name_desc"=>ViewSort::NameDesc,"dateAsc"|"date_asc"=>ViewSort::DateAsc,"dateDesc"|"date_desc"|"recent"=>ViewSort::DateDesc,"sizeAsc"|"size_asc"=>ViewSort::SizeAsc,"sizeDesc"|"size_desc"=>ViewSort::SizeDesc,"relevance"=>ViewSort::Relevance);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileCategory {
    Documents,
    Images,
    Videos,
    Audio,
    Archives,
    /// Filter-only subtype: does not change storage breakdown classification.
    Zip,
    Other,
}
tags!(FileCategory,"unknown category","documents"=>FileCategory::Documents,"images"=>FileCategory::Images,"videos"=>FileCategory::Videos,"audio"=>FileCategory::Audio,"archives"=>FileCategory::Archives,"zip"=>FileCategory::Zip,"other"=>FileCategory::Other);
impl FileCategory {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Documents => "documents",
            Self::Images => "images",
            Self::Videos => "videos",
            Self::Audio => "audio",
            Self::Archives => "archives",
            Self::Zip => "zip",
            Self::Other => "other",
        }
    }
}

// Matches the extension families and precedence from upstream fileUtils.ts.
const IMAGE_EXT: &str = "jpg jpeg png gif bmp webp svg tiff tif heic heif ico psd ai raw cr2 nef orf arw dng avif jxl xbm ppm pgm pbm tga";
const VIDEO_EXT: &str =
    "mp4 mkv avi mov wmv flv webm m4v 3gp mpeg mpg ogv ts mts m2ts vob divx xvid rmvb rm asf amv";
const AUDIO_EXT: &str =
    "mp3 wav ogg m4a flac aac wma opus amr mpga aiff aif mid midi ra au voc oga spx caf mka";
const ARCHIVE_EXT: &str =
    "zip rar 7z tar gz bz2 xz zipx iso dmg cab pkg deb rpm apk ipa jar war ear tgz";
const DOC_EXT: &str = "pdf txt md doc docx xls xlsx ppt pptx csv rtf odt ods odp epub pages numbers key abw wpd wps tex latex bib ris enl djvu xps oxps";
const CODE_EXT: &str = "js ts jsx tsx html htm css scss sass less vue svelte json xml yaml yml toml ini conf cfg env properties plist lock py go rs c cpp cc cxx c++ h hpp hh cs java kt kts scala groovy clj cljs erl ex exs hs lhs ml mli fs fsx fsi v sv vhd vhdl swift m mm dart gradle sh bash zsh fish ps1 psm1 psd1 bat cmd vbs rb pl pm lua r rmd jl matlab awk sed sql ddl dml graphql gql tf tfvars hcl dockerfile makefile cmake mak mk proto thrift avsc wsdl xsd asm s lisp scm clojure coffee elm nim zig odin php phtml asp aspx jsp erb haml jade pug mustache hbs";
pub fn file_category(f: &TeleFile) -> FileCategory {
    let mime = f.mime().trim().to_ascii_lowercase();
    if matches!(mime.as_str(), "inode/directory" | "application/x-directory") {
        return FileCategory::Other;
    }
    let ext = f
        .name()
        .rsplit_once('.')
        .map(|(_, s)| s.trim().to_ascii_lowercase());
    let has = |list: &str| {
        ext.as_ref()
            .is_some_and(|e| list.split_ascii_whitespace().any(|v| v == e))
    };
    if mime.starts_with("image/") || has(IMAGE_EXT) {
        return FileCategory::Images;
    }
    if mime.starts_with("video/") || has(VIDEO_EXT) {
        return FileCategory::Videos;
    }
    if mime.starts_with("audio/") || has(AUDIO_EXT) {
        return FileCategory::Audio;
    }
    if ["zip", "tar", "rar", "gzip", "archive", "compressed"]
        .iter()
        .any(|s| mime.contains(s))
        || has(ARCHIVE_EXT)
    {
        return FileCategory::Archives;
    }
    if mime.starts_with("text/")
        || [
            "document",
            "msword",
            "pdf",
            "spreadsheet",
            "excel",
            "presentation",
            "powerpoint",
            "json",
            "javascript",
            "xml",
        ]
        .iter()
        .any(|s| mime.contains(s))
        || has(DOC_EXT)
        || has(CODE_EXT)
    {
        return FileCategory::Documents;
    }
    FileCategory::Other
}

#[derive(Clone, Copy, Debug)]
pub struct ViewOptions<'a> {
    pub scope: ViewScope,
    pub path: &'a str,
    pub query: &'a str,
    pub filters: SearchFilters,
    pub category: Option<FileCategory>,
    pub sort: ViewSort,
}
impl Default for ViewOptions<'_> {
    fn default() -> Self {
        Self {
            scope: ViewScope::Drive,
            path: "/",
            query: "",
            filters: SearchFilters::default(),
            category: None,
            sort: ViewSort::NameAsc,
        }
    }
}
fn modified(f: &TeleFile) -> u64 {
    let last = f.number("lastOpenedAt");
    if last == 0 {
        f.number("uploadedAt")
    } else {
        last
    }
}
fn fold_name(s: &str) -> String {
    s.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}
fn natural_cmp(mut a: &[u8], mut b: &[u8]) -> Ordering {
    while let (Some(&x), Some(&y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ax = a
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(a.len());
            let by = b
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(b.len());
            let significant = |d: &[u8]| d.iter().position(|c| *c != b'0').unwrap_or(d.len());
            let sa = &a[significant(&a[..ax])..ax];
            let sb = &b[significant(&b[..by])..by];
            let c = sa.len().cmp(&sb.len()).then_with(|| sa.cmp(sb));
            if c != Ordering::Equal {
                return c;
            }
            a = &a[ax..];
            b = &b[by..];
        } else {
            let c = x.cmp(&y);
            if c != Ordering::Equal {
                return c;
            }
            a = &a[1..];
            b = &b[1..];
        }
    }
    a.len().cmp(&b.len())
}
/// Borrowed listing: no file records are copied, mutated, or sent over a transport.
/// Apply visibility before ranking/capping search; never leak the contents of
/// archived, trashed or backup scopes through a general Drive search.
pub fn list_view<'a>(
    files: &'a [TeleFile],
    options: ViewOptions<'_>,
    now: u64,
) -> Result<Vec<&'a TeleFile>, Error> {
    let mut path = normalize_path(options.path);
    if options.scope == ViewScope::Backups {
        if path == "/" {
            path = BACKUP_ROOT.into();
        }
        if !under_backup(&path) {
            return Err(Error("invalid_backup_path"));
        }
    } else if under_backup(&path) {
        return Err(Error("backup_readonly"));
    }
    let scope = options.scope;
    let pool = files.iter().filter(|f| match scope {
        ViewScope::Drive => f.active() && !f.is_backup() && normalize_path(f.folder_path()) == path,
        ViewScope::Starred => f.active() && !f.is_backup() && f.flag("starred"),
        ViewScope::Recent | ViewScope::Search => f.active() && !f.is_backup(),
        ViewScope::Archive => {
            f.flag("archived")
                && !f.flag("trashed")
                && !f.is_backup()
                && (path == "/" || normalize_path(f.folder_path()) == path)
        }
        ViewScope::Trash => {
            f.flag("trashed")
                && !f.is_backup()
                && (path == "/" || normalize_path(f.folder_path()) == path)
        }
        ViewScope::Backups => f.active() && normalize_path(f.folder_path()) == path,
    });
    let mut rows = if scope == ViewScope::Search {
        search_refs(pool, options.query, options.filters, now)
    } else {
        pool.filter(|f| filtered(f, options.filters, now)).collect()
    };
    if let Some(c) = options.category {
        // Upstream applies this predicate after the fuzzy result cap and does
        // not let a folder pass a file category regardless of its suffix.
        rows.retain(|f| {
            !f.is_dir()
                && match c {
                    FileCategory::Zip => {
                        f.name().rsplit_once('.').is_some_and(|(stem, extension)| {
                            !stem.is_empty() && extension.eq_ignore_ascii_case("zip")
                        })
                    }
                    _ => file_category(f) == c,
                }
        });
    }
    let sort = match (scope, options.sort) {
        (ViewScope::Recent, ViewSort::NameAsc) => ViewSort::DateDesc,
        (ViewScope::Search, ViewSort::Relevance) => return Ok(rows),
        (_, ViewSort::Relevance) => ViewSort::NameAsc,
        (_, s) => s,
    };
    if matches!(sort, ViewSort::NameAsc | ViewSort::NameDesc) {
        let mut keyed = rows
            .iter()
            .map(|f| (*f, fold_name(f.name())))
            .collect::<Vec<_>>();
        keyed.sort_by(|(a, ka), (b, kb)| {
            b.is_dir().cmp(&a.is_dir()).then_with(|| {
                let ord = natural_cmp(ka.as_bytes(), kb.as_bytes());
                if sort == ViewSort::NameDesc {
                    ord.reverse()
                } else {
                    ord
                }
            })
        });
        return Ok(keyed.into_iter().map(|(f, _)| f).collect());
    }
    rows.sort_by(|a, b| {
        b.is_dir().cmp(&a.is_dir()).then_with(|| match sort {
            ViewSort::DateAsc => modified(a).cmp(&modified(b)),
            ViewSort::DateDesc => modified(b).cmp(&modified(a)),
            ViewSort::SizeAsc => a.number("size").cmp(&b.number("size")),
            ViewSort::SizeDesc => b.number("size").cmp(&a.number("size")),
            _ => Ordering::Equal,
        })
    });
    Ok(rows)
}

/// Resolve the whole selection before touching any record; unknown or stale
/// IDs, ambiguous identities, invalid virtual roots and read-only backups
/// fail the entire operation instead of partially changing valid matches.
fn checked_selection(files: &[TeleFile], ids: &[String]) -> Result<Vec<bool>, Error> {
    if ids.is_empty() {
        return Err(Error("empty_selection"));
    }
    let mut remaining: HashSet<_> = ids.iter().map(String::as_str).collect();
    if remaining.len() != ids.len() || remaining.contains("") {
        return Err(Error("duplicate_or_empty_id"));
    }
    let req = remaining.clone();
    for f in files.iter().filter(|f| req.contains(f.id())) {
        if !remaining.remove(f.id()) {
            return Err(Error("ambiguous_id"));
        }
        if f.is_dir() && f.full_path() == "/" {
            return Err(Error("invalid_folder_root"));
        }
    }
    if !remaining.is_empty() {
        return Err(Error("unknown_id"));
    }
    let mask = subtree_selection(files, ids);
    if files
        .iter()
        .zip(&mask)
        .any(|(f, selected)| *selected && f.is_backup())
    {
        return Err(Error("backup_readonly"));
    }
    validate_mask_ids(files, &mask)?;
    Ok(mask)
}
fn validate_mask_ids(files: &[TeleFile], mask: &[bool]) -> Result<(), Error> {
    let mut affected = HashSet::new();
    for (f, on) in files.iter().zip(mask) {
        if *on && (f.id().is_empty() || !affected.insert(f.id())) {
            return Err(Error("ambiguous_subtree_id"));
        }
    }
    if files
        .iter()
        .zip(mask)
        .any(|(f, on)| !*on && affected.contains(f.id()))
    {
        return Err(Error("ambiguous_subtree_id"));
    }
    Ok(())
}
/// Atomic local metadata change; make one persistence call with the result.
/// Success returns the number of rows whose logical flags changed.
pub fn apply_bulk_action(
    files: &mut [TeleFile],
    ids: &[String],
    action: DriveAction,
) -> Result<usize, Error> {
    let mask = checked_selection(files, ids)?;
    let mut changed = 0;
    for (f, on) in files.iter_mut().zip(mask) {
        if !on {
            continue;
        }
        let before = (f.flag("trashed"), f.flag("archived"), f.flag("starred"));
        let (trash, archive, star) = before;
        let after = match action {
            DriveAction::Trash => (true, archive, star),
            DriveAction::Restore => (false, archive, star),
            DriveAction::Archive => (trash, true, false),
            DriveAction::Unarchive => (trash, false, star),
            DriveAction::Star if f.active() => (trash, archive, true),
            DriveAction::Star => before,
            DriveAction::Unstar => (trash, archive, false),
        };
        if before != after {
            for (field, (old, new)) in [
                ("trashed", (trash, after.0)),
                ("archived", (archive, after.1)),
                ("starred", (star, after.2)),
            ] {
                if old != new {
                    f.set(field, new);
                }
            }
            changed += 1;
        }
    }
    Ok(changed)
}
fn split_records(files: Vec<TeleFile>, mask: Vec<bool>) -> (Vec<TeleFile>, Vec<TeleFile>) {
    let (mut kept, mut removed) = (vec![], vec![]);
    for (f, selected) in files.into_iter().zip(mask) {
        if selected {
            removed.push(f)
        } else {
            kept.push(f)
        }
    }
    (kept, removed)
}
/// Prepare metadata for irreversible deletion after separate confirmation.
/// Explicit and automatically included descendants must all already be trashed.
pub fn partition_trashed(
    files: Vec<TeleFile>,
    ids: &[String],
) -> Result<(Vec<TeleFile>, Vec<TeleFile>), Error> {
    let mask = checked_selection(&files, ids)?;
    if files
        .iter()
        .zip(&mask)
        .any(|(f, selected)| *selected && !f.flag("trashed"))
    {
        return Err(Error("item_not_trashed"));
    }
    Ok(split_records(files, mask))
}
/// Empty Trash removes only trashed non-backup rows, not an active descendant
/// once restored individually. This function never removes local or remote data.
pub fn partition_empty_trash(
    files: Vec<TeleFile>,
) -> Result<(Vec<TeleFile>, Vec<TeleFile>), Error> {
    let mask = files
        .iter()
        .map(|f| f.flag("trashed") && !f.is_backup())
        .collect::<Vec<_>>();
    validate_mask_ids(&files, &mask)?;
    Ok(split_records(files, mask))
}

#[cfg(test)]
mod zip_filter_tests {
    use super::*;

    #[test]
    fn zip_matches_final_case_insensitive_suffix_not_other_archives_or_folders() {
        let inputs = [
            ("summer.zip", "application/octet-stream"),
            ("docs.ZIP", "application/octet-stream"),
            ("foo.zip.rar", "application/vnd.rar"),
            ("seven.7z", "application/x-7z-compressed"),
            ("folder.zip", "inode/directory"),
            ("noext", "application/zip"),
            ("fake.zip.tmp", "application/zip"),
            ("name.zipx", "application/zip"),
            (".zip", "application/zip"),
        ];
        let files: Vec<_> = inputs.iter().enumerate().map(|(i, (name,mime))|
            TeleFile(serde_json::json!({"id":i.to_string(),"name":name,"mime":mime,"folderPath":"/"}).as_object().unwrap().clone())
        ).collect();
        let options = ViewOptions {
            scope: ViewScope::Drive,
            path: "/",
            category: Some(FileCategory::Zip),
            query: "",
            filters: SearchFilters::default(),
            sort: ViewSort::NameAsc,
        };
        let selected = list_view(&files, options, 0).unwrap();
        assert_eq!(
            selected.iter().map(|it| it.name()).collect::<Vec<_>>(),
            vec!["docs.ZIP", "summer.zip"]
        );
        assert_eq!(file_category(&files[0]), FileCategory::Archives);
        assert_eq!(file_category(&files[3]), FileCategory::Archives);
        assert_eq!(FileCategory::Zip.as_str(), "zip");
        assert_eq!("zip".parse::<FileCategory>().unwrap(), FileCategory::Zip);
    }
}
