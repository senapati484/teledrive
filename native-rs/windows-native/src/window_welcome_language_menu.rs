//! The welcome language control is the same native menu as Drive Sort,
//! with a trailing check for the current language. No account state is read.
use super::drive_popup::{self, PopupKind, PopupRow};
use crate::{motion::Policy, state::Language, theme::Palette};
use windows_sys::Win32::Foundation::{HWND, RECT};

fn rows(current: Language) -> [PopupRow<'static>; Language::ALL.len()] {
    std::array::from_fn(|id| {
        let language = Language::ALL[id];
        PopupRow {
            id,
            label: language.endonym(),
            icon: None,
            divider_before: false,
            danger: false,
            selected: language == current,
            enabled: true,
        }
    })
}

/// Call from the active owner UI thread with a screen-coordinate trigger,
/// outside the owner's mutable state borrow and after releasing any capture.
/// The shared popup pumps window messages, but commits no setting itself.
pub(super) unsafe fn pick(
    owner: HWND,
    screen_anchor: RECT,
    dpi: u32,
    palette: Palette,
    current: Language,
    policy: Policy,
    observe: bool,
) -> Option<Language> {
    let observer: fn(HWND, drive_popup::PopupProof) =
        super::welcome_smoke::observe_active_language_popup;
    let id = unsafe {
        drive_popup::pick_with_policy(
            owner,
            screen_anchor,
            dpi,
            palette,
            PopupKind::Language,
            &rows(current),
            policy,
            observe.then_some(observer),
        )
    }?;
    Language::ALL.get(id).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_locale_keeps_its_own_enabled_endonym_and_only_current_is_checked() {
        for current in Language::ALL {
            let all = rows(current);
            assert_eq!(all.len(), 11);
            assert_eq!(all.iter().filter(|row| row.selected).count(), 1);
            for (index, row) in all.iter().enumerate() {
                let lang = Language::ALL[index];
                assert_eq!(row.id, index);
                assert_eq!(row.label, lang.endonym());
                assert_eq!(row.selected, current == lang);
                assert!(row.enabled && !row.divider_before && !row.danger && row.icon.is_none());
            }
        }
    }
}
