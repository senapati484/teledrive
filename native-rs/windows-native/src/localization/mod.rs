//! Original TeleDrive translations for shared labels. Native-only strings
//! keep their explicit English or Russian wording rather than guessing.
mod batch0;
mod batch1;
mod batch2;
mod batch3;
mod batch4;
mod settings0;
mod settings1;
mod settings2;

const SETTINGS: [&[(&str, [&str; 11])]; 3] = [settings0::ROWS, settings1::ROWS, settings2::ROWS];

const TABLES: [&[(&str, [&str; 9])]; 5] = [
    batch0::ROWS,
    batch1::ROWS,
    batch2::ROWS,
    batch3::ROWS,
    batch4::ROWS,
];

pub(super) fn lookup(label: &str, locale: usize) -> Option<&'static str> {
    let rows = TABLES.iter().find(|rows| {
        rows.first().is_some_and(|first| label >= first.0)
            && rows.last().is_some_and(|last| label <= last.0)
    })?;
    let i = rows.binary_search_by_key(&label, |row| row.0).ok()?;
    rows[i]
        .1
        .get(locale)
        .copied()
        .filter(|value| !value.is_empty())
}

pub(super) fn setting(key: &str, locale: usize) -> Option<&'static str> {
    let key = key.strip_prefix("settings:").unwrap_or(key);
    let rows = SETTINGS.iter().find(|rows| {
        rows.first().is_some_and(|first| key >= first.0)
            && rows.last().is_some_and(|last| key <= last.0)
    })?;
    let i = rows.binary_search_by_key(&key, |row| row.0).ok()?;
    let values = rows[i].1;
    values
        .get(locale)
        .map(|value| if value.is_empty() { values[0] } else { value })
}

#[cfg(test)]
mod tests {
    use super::{SETTINGS, lookup, setting};

    #[test]
    fn ui_labels_use_real_upstream_translations_with_a_safe_fallback() {
        for locale in 0..9 {
            assert!(lookup("Settings", locale).is_some());
            assert!(lookup("Language", locale).is_some());
            assert!(lookup("Unrecognized local diagnostic", locale).is_none());
        }
        assert_ne!(lookup("Settings", 1), Some("Settings")); // Spanish
        assert_ne!(lookup("Settings", 7), Some("Settings")); // Japanese
        assert!(lookup("Settings", 9).is_none());
        assert_eq!(setting("page.title", 0), Some("Settings"));
        assert_ne!(setting("settings:page.title", 10), Some("Settings"));
        assert!(setting("missing.settings.key", 1).is_none());
        for &(key, values) in SETTINGS.iter().flat_map(|rows| rows.iter()) {
            assert_eq!(setting(key, 0), Some(values[0]), "{key}");
        }
    }
}
