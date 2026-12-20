//! Capability-gated native projection of the pinned TeleDrive file menus.
//! The owner revalidates the snapshot after the modal and dispatches commands.
use super::drive_popup::PopupRow;
use crate::{
    icons::Icon,
    state::{Language, Row, Scope, Snapshot},
};
use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Command {
    Open,
    Preview,
    Download,
    Rename,
    Move,
    Star(bool),
    Archive(bool),
    Trash,
    Restore,
    Delete,
    Info,
    ClearSelection,
}
impl Command {
    fn id(self) -> usize {
        match self {
            Self::Open => 0,
            Self::Preview => 1,
            Self::Download => 2,
            Self::Rename => 3,
            Self::Move => 4,
            Self::Star(_) => 5,
            Self::Archive(_) => 6,
            Self::Trash => 7,
            Self::Restore => 8,
            Self::Delete => 9,
            Self::Info => 10,
            Self::ClearSelection => 12,
        }
    }
}

const OFFLINE_INFORMATION: usize = 11;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Retrieve,
    Metadata,
    Archive,
    Trash,
    Delete,
    Selection,
}

#[derive(Default)]
pub(super) struct Menu {
    rows: Vec<PopupRow<'static>>,
    commands: Vec<Command>,
    last: Option<Group>,
}
impl Menu {
    pub(super) fn rows(&self) -> &[PopupRow<'static>] {
        &self.rows
    }
    pub(super) fn command(&self, id: usize) -> Option<Command> {
        self.commands
            .iter()
            .copied()
            .find(|action| action.id() == id)
    }
    pub(super) fn contains(&self, action: Command) -> bool {
        self.commands.contains(&action)
    }
    fn push(&mut self, group: Group, command: Command, label: &'static str, icon: Icon) {
        let divider_before = self.last.replace(group).is_some_and(|last| last != group);
        self.rows.push(PopupRow {
            id: command.id(),
            label,
            icon: Some(icon),
            divider_before,
            danger: matches!(command, Command::Trash | Command::Delete),
            // A true Star state accents its leading icon; File doesn't add
            // a trailing check to a starred item.
            selected: command == Command::Star(false),
            enabled: true,
        });
        self.commands.push(command);
    }
    fn offline_information(&mut self, lang: Language) {
        // The existing native cache is image thumbnails, not file pinning.
        // Show the familiar reference row as unavailable, with no command
        // ID that can dispatch or imply complete bytes exist locally.
        let group = Group::Retrieve;
        self.rows.push(PopupRow {
            id: OFFLINE_INFORMATION,
            label: lang.text("Available offline", "Доступно офлайн"),
            icon: Some(Icon::CheckCircle),
            divider_before: self.last.replace(group).is_some_and(|last| last != group),
            danger: false,
            selected: false,
            enabled: false,
        });
    }
}

fn ready(s: &Snapshot) -> bool {
    s.ready && s.catalog_loaded && s.scope != Scope::Settings
}

pub(super) fn single(s: &Snapshot, item: &Row) -> Menu {
    use Command::*;
    use Group as G;
    let mut m = Menu::default();
    if !ready(s) {
        return m;
    }
    let l = s.language;
    let writable = !s.busy && s.mode.can_write();
    let allowed = |key| writable && s.permits(key);
    let active =
        !item.trashed && !item.archived && !matches!(s.scope, Scope::Trash | Scope::Archived);
    if active {
        if item.is_dir {
            // Existing native folder navigation, not an unimplemented ZIP.
            m.push(
                G::Retrieve,
                Open,
                l.text("Open", "Открыть"),
                Icon::FolderOpen,
            );
        } else {
            if !s.busy && s.permits("preview") {
                m.push(
                    G::Retrieve,
                    Preview,
                    l.text("Preview", "Предпросмотр"),
                    Icon::Eye,
                );
            }
            if !s.busy && s.permits("download") {
                m.push(
                    G::Retrieve,
                    Download,
                    l.text("Download", "Скачать"),
                    Icon::Download,
                );
            }
            m.offline_information(l);
        }
        if allowed("rename") {
            m.push(
                G::Metadata,
                Rename,
                l.text("Rename", "Переименовать"),
                Icon::Edit2,
            );
        }
        if allowed("move") {
            m.push(
                G::Metadata,
                Move,
                l.text("Move to", "Переместить в"),
                Icon::FolderInput,
            );
        }
        if allowed("star") {
            m.push(
                G::Metadata,
                Star(!item.starred),
                if item.starred {
                    l.text("Remove from Starred", "Убрать из избранного")
                } else {
                    l.text("Add to Starred", "Добавить в избранное")
                },
                Icon::Star,
            );
        }
    }
    // Get Info is an actual read of the present snapshot, not a storage op.
    // Upstream's Russian screenshot leaves its label untranslated.
    m.push(
        G::Metadata,
        Info,
        l.text("Get Info", "Get Info"),
        Icon::Info,
    );

    if item.trashed && s.scope == Scope::Trash {
        if allowed("restore") {
            m.push(
                G::Trash,
                Restore,
                l.text("Restore", "Восстановить"),
                Icon::RotateCcw,
            );
        }
        if allowed("delete") && !s.mode.is_telegram() {
            m.push(
                G::Delete,
                Delete,
                l.text("Delete permanently", "Удалить навсегда"),
                Icon::Trash2,
            );
        }
    } else if allowed("archive") && !item.trashed && (active || item.archived) {
        add_archive(&mut m, l, !item.archived);
    }
    if active && allowed("trash") {
        m.push(
            G::Trash,
            Trash,
            l.text("Move to Trash", "Переместить в корзину"),
            Icon::Trash2,
        );
    }
    m
}

fn add_archive(m: &mut Menu, lang: Language, archive: bool) {
    let (name, icon) = if archive {
        (lang.text("Archive", "Архивировать"), Icon::Archive)
    } else {
        (
            lang.text("Unarchive", "Разархивировать"),
            Icon::ArchiveRestore,
        )
    };
    m.push(Group::Archive, Command::Archive(archive), name, icon);
}

pub(super) fn selection(s: &Snapshot) -> Menu {
    use Command::*;
    use Group as G;
    let mut m = Menu::default();
    if !ready(s) || s.selected.is_empty() {
        return m;
    }
    let l = s.language;
    if let [id] = s.selected.as_slice() {
        if let Some(item) = s.row(id) {
            m = single(s, item);
        }
    } else if !s.busy && s.mode.can_write() {
        // One bounded scan of the current catalog projection, not a full
        // row lookup for every selected ID. Stale picks never mutate.
        let ids: HashSet<_> = s.selected.iter().map(String::as_str).collect();
        let mut count = 0;
        let mut archived = 0;
        let mut trashed = 0;
        for item in s.rows.iter().filter(|item| ids.contains(item.id.as_str())) {
            count += 1;
            trashed += usize::from(item.trashed);
            archived += usize::from(item.archived && !item.trashed);
        }
        if count == ids.len() && count == s.selected.len() {
            if s.scope == Scope::Trash && trashed == count {
                if s.permits("restore") {
                    m.push(
                        G::Trash,
                        Restore,
                        l.text("Restore selected", "Восстановить выбранное"),
                        Icon::RotateCcw,
                    );
                }
                if s.permits("delete") && !s.mode.is_telegram() {
                    m.push(
                        G::Delete,
                        Delete,
                        l.text("Delete permanently", "Удалить навсегда"),
                        Icon::Trash2,
                    );
                }
            } else if trashed == 0 && archived == count && s.permits("archive") {
                add_archive(&mut m, l, false);
            } else if archived == 0
                && trashed == 0
                && !matches!(s.scope, Scope::Trash | Scope::Archived)
            {
                if s.permits("move") {
                    m.push(
                        G::Metadata,
                        Move,
                        l.text("Move selected", "Переместить выбранное"),
                        Icon::FolderInput,
                    );
                }
                if s.permits("archive") {
                    add_archive(&mut m, l, true);
                }
                if s.permits("trash") {
                    m.push(
                        G::Trash,
                        Trash,
                        l.text("Move selected to trash", "В корзину"),
                        Icon::Trash2,
                    );
                }
            }
        }
    }
    m.push(
        G::Selection,
        ClearSelection,
        l.text("Clear selection", "Снять выделение"),
        Icon::X,
    );
    m
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{Auth, Capabilities, Mode};

    fn example(id: &str) -> Row {
        Row {
            id: id.into(),
            name: "Очень длинное имя клипа DIO - A Rose for the longest title.mp4".into(),
            path: "/".into(),
            is_dir: false,
            size: 4096,
            modified: 0,
            mime: "video/mp4".into(),
            starred: false,
            archived: false,
            trashed: false,
        }
    }

    fn loaded() -> Snapshot {
        let mut s = Snapshot::starting(Mode::Offline);
        s.auth = Auth::Ready;
        s.ready = true;
        s.catalog_loaded = true;
        s.busy = false;
        s.capabilities = Capabilities {
            download: true,
            preview: true,
            rename: true,
            move_items: true,
            star: true,
            archive: true,
            trash: true,
            restore: true,
            delete: true,
            ..Capabilities::default()
        };
        s
    }

    #[test]
    fn provided_russian_screenshot_has_exact_order_captions_icons_and_groups() {
        let mut s = loaded();
        s.language = Language::Russian;
        let item = example("a");
        let menu = single(&s, &item);
        let rows = menu.rows();
        assert_eq!(
            rows.iter().map(|r| r.label).collect::<Vec<_>>(),
            [
                "Предпросмотр",
                "Скачать",
                "Доступно офлайн",
                "Переименовать",
                "Переместить в",
                "Добавить в избранное",
                "Get Info",
                "Архивировать",
                "Переместить в корзину",
            ]
        );
        assert_eq!(
            rows.iter().filter_map(|r| r.icon).collect::<Vec<_>>(),
            [
                Icon::Eye,
                Icon::Download,
                Icon::CheckCircle,
                Icon::Edit2,
                Icon::FolderInput,
                Icon::Star,
                Icon::Info,
                Icon::Archive,
                Icon::Trash2,
            ]
        );
        assert_eq!(
            rows.iter()
                .enumerate()
                .filter_map(|(i, r)| r.divider_before.then_some(i))
                .collect::<Vec<_>>(),
            [3, 7, 8]
        );
        assert_eq!(
            rows.iter()
                .enumerate()
                .filter_map(|(i, r)| r.danger.then_some(i))
                .collect::<Vec<_>>(),
            [8]
        );
        assert_eq!(rows.iter().filter(|r| !r.enabled).count(), 1);
        assert_eq!(menu.command(rows[2].id), None);
        assert_eq!(menu.command(rows[8].id), Some(Command::Trash));
        assert!(rows.iter().all(|r| r.label != item.name)); // title is on the card only
    }

    #[test]
    fn folders_archive_and_trash_keep_only_reachable_variants() {
        let mut s = loaded();
        let mut item = example("a");
        item.is_dir = true;
        let menu = single(&s, &item);
        assert!(menu.contains(Command::Open));
        assert!(!menu.contains(Command::Preview) && !menu.contains(Command::Download));
        assert!(
            !menu
                .rows()
                .iter()
                .any(|r| r.label.contains("ZIP") || r.id == OFFLINE_INFORMATION)
        );

        item.archived = true;
        s.scope = Scope::Archived;
        assert_eq!(
            single(&s, &item).commands,
            [Command::Info, Command::Archive(false)]
        );

        item.trashed = true;
        s.scope = Scope::Trash;
        assert_eq!(
            single(&s, &item).commands,
            [Command::Info, Command::Restore, Command::Delete]
        );
        s.mode = Mode::TelegramWritable;
        assert_eq!(
            single(&s, &item).commands,
            [Command::Info, Command::Restore]
        );
        item.trashed = false;
        assert_eq!(single(&s, &item).commands, [Command::Info]);
    }

    #[test]
    fn readonly_busy_and_missing_catalog_dont_claim_unavailable_commands() {
        let mut s = loaded();
        let item = example("a");
        s.mode = Mode::TelegramReadOnly;
        let menu = single(&s, &item);
        assert_eq!(
            menu.commands,
            [Command::Preview, Command::Download, Command::Info]
        );
        assert!(
            menu.rows()
                .iter()
                .all(|r| !r.divider_before || r.id == Command::Info.id())
        );
        s.busy = true;
        assert_eq!(single(&s, &item).commands, [Command::Info]);
        s.catalog_loaded = false;
        assert!(single(&s, &item).rows().is_empty());
    }

    #[test]
    fn selection_is_all_or_nothing_and_matches_exact_ids_after_change() {
        let mut s = loaded();
        s.rows = vec![example("a"), example("b")];
        s.selected = vec!["a".into(), "b".into()];
        assert_eq!(
            selection(&s).commands,
            [
                Command::Move,
                Command::Archive(true),
                Command::Trash,
                Command::ClearSelection
            ]
        );
        s.rows[0].archived = true;
        assert_eq!(selection(&s).commands, [Command::ClearSelection]);
        s.rows[1].archived = true;
        s.scope = Scope::Archived;
        assert_eq!(
            selection(&s).commands,
            [Command::Archive(false), Command::ClearSelection]
        );
        s.rows.pop();
        assert_eq!(selection(&s).commands, [Command::ClearSelection]);

        s.selected.pop();
        let one = selection(&s);
        assert_eq!(
            one.commands,
            [
                Command::Info,
                Command::Archive(false),
                Command::ClearSelection
            ]
        );
        assert_eq!(
            one.command(Command::Archive(true).id()),
            Some(Command::Archive(false))
        );
        assert!(!one.contains(Command::Archive(true)));
    }

    #[test]
    fn actual_catalog_star_moves_the_command_and_icon_together() {
        let s = loaded();
        let mut item = example("a");
        item.starred = true;
        let menu = single(&s, &item);
        let row = menu
            .rows()
            .iter()
            .find(|r| r.icon == Some(Icon::Star))
            .unwrap();
        assert!(row.selected);
        assert_eq!(menu.command(row.id), Some(Command::Star(false)));
        assert!(!menu.contains(Command::Star(true)));
    }
}
