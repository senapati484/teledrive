use crate::{
    folder_record, join_path, normalize_path, normalized_name, under_backup, within, Error,
    TeleFile,
};
use std::collections::{HashMap, HashSet};

pub fn create_folder(
    files: &mut Vec<TeleFile>,
    parent: &str,
    name: &str,
    channel: &str,
    now: u64,
) -> Result<String, Error> {
    let p = normalize_path(parent);
    let n = normalized_name(name);
    if n.is_empty() {
        return Err(Error("empty"));
    }
    if n.contains('/') {
        return Err(Error("slash"));
    }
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
    let n = normalized_name(new_name);
    if n.is_empty() {
        return Err(Error("empty"));
    }
    let target = files
        .iter()
        .position(|f| f.id() == id)
        .ok_or(Error("not_found"))?;
    let f = &files[target];
    if f.is_backup() {
        return Err(Error("backup_readonly"));
    }
    if !f.is_dir() {
        if n == f.name() {
            return Err(Error("no_change"));
        }
        files[target].set("name", n);
        return Ok(());
    }
    if n.contains('/') {
        return Err(Error("slash"));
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
    for e in files {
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
    let req: HashSet<_> = ids.iter().map(String::as_str).collect();
    let selected: Vec<_> = files.iter().filter(|f| req.contains(f.id())).collect();
    let count = selected.len();
    if count == 0 {
        return Err(Error("nothing_to_move"));
    }
    if selected.iter().any(|f| f.is_backup()) {
        return Err(Error("backup_readonly"));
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
        if f.is_dir() {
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
fn token_score(q: &str, name: &str, path: &str, mime: &str) -> u32 {
    let mut n = if name == q {
        100
    } else if name.starts_with(q) {
        80
    } else if name.contains(q) {
        50
    } else {
        0
    };
    if n == 0 && q.encode_utf16().count() >= 3 {
        let qset = trigrams(q);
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
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let tokens: Vec<_> = q.split_whitespace().collect();
    let mut scored = Vec::new();
    for f in files.iter().filter(|f| filtered(f, filters, now)) {
        let (name, path, mime) = (
            f.name().to_lowercase(),
            f.folder_path().to_lowercase(),
            f.mime().to_lowercase(),
        );
        let mut score = token_score(&q, &name, &path, &mime);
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
            scored.push((score, f));
        }
    }
    scored.sort_by(|(sa, a), (sb, b)| sb.cmp(sa).then_with(|| a.name().cmp(b.name())));
    scored.into_iter().take(50).map(|(_, f)| f).collect()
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
    let f = files
        .iter_mut()
        .find(|f| f.id() == id)
        .ok_or(Error("not_found"))?;
    let state = !f.flag("starred");
    f.set("starred", state);
    Ok(state)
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
