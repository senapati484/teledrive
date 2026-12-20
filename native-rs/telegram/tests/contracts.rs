use re_teledrive_telegram::{matches_storage_title, prepare_session_directory, validate_range};
use std::fs;
#[test]
fn storage_aliases_are_exact() {
    for s in [
        "TeleDrive Storage",
        "teledrive-storage",
        " teledrive_STORAGE ",
        "TeleDrive",
    ] {
        assert!(matches_storage_title(s));
    }
    for s in [
        "Drive",
        "TeleDrive Storage public",
        "teledrive  storage",
        "",
    ] {
        assert!(!matches_storage_title(s));
    }
}
#[test]
fn transfer_ranges_are_half_open() {
    assert_eq!(validate_range(50, None).unwrap(), 0..50);
    assert_eq!(validate_range(50, Some(7..15)).unwrap(), 7..15);
    assert_eq!(validate_range(50, Some(50..50)).unwrap(), 50..50);
    assert!(validate_range(50, Some(30..22)).is_err());
    assert!(validate_range(50, Some(0..51)).is_err());
    assert_eq!(validate_range(0, None).unwrap(), 0..0);
}
#[cfg(unix)]
#[test]
fn session_is_private_and_rejects_links() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let root = std::env::temp_dir().join(format!(
        "retd-tg-dir-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let db = prepare_session_directory(&root).unwrap();
    assert_eq!(
        fs::metadata(&root).unwrap().permissions().mode() & 0o777,
        0o700
    );
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(prepare_session_directory(&root).is_err());
    fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(
        fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );
    fs::remove_file(&db).unwrap();
    symlink("unrelated", &db).unwrap();
    assert!(prepare_session_directory(&root).is_err());
    fs::remove_file(db).unwrap();
    fs::remove_dir(root).unwrap();
}

#[test]
fn explicit_channel_selection_is_strict() {
    use re_teledrive_telegram::{ChannelTarget, parse_channel_target};
    assert_eq!(
        parse_channel_target("https://t.me/c/1723456789/55").unwrap(),
        ChannelTarget::Id(-1001723456789)
    );
    assert_eq!(
        parse_channel_target("1723456789").unwrap(),
        ChannelTarget::Id(-1001723456789)
    );
    assert_eq!(
        parse_channel_target("-1001723456789").unwrap(),
        ChannelTarget::Id(-1001723456789)
    );
    assert_eq!(
        parse_channel_target("@drive_test").unwrap(),
        ChannelTarget::Username("drive_test".into())
    );
    assert!(parse_channel_target("https://example.com/drive_test").is_err());
    assert!(parse_channel_target("https://t.me/+abc").is_err());
    assert!(parse_channel_target("0").is_err());
}

// The same queue primitive used in download_controlled, using a synthetic source.
// No client, socket, real peer or Telegram credential is created by this test.
#[test]
fn synthetic_download_is_ordered_and_honors_cancel() {
    use re_teledrive_transfer::{Config, Control, Error, async_download};
    use std::sync::atomic::{AtomicUsize, Ordering};
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
        .block_on(async {
            let wire: Vec<u8> = (0..30001).map(|x| (x % 251) as u8).collect();
            let calls = AtomicUsize::new(0);
            let mut out = Vec::new();
            let cfg = Config {
                chunk_size: 4096,
                ..Default::default()
            };
            let source = |off: u64, limit: usize| {
                let bytes = &wire;
                let count = &calls;
                async move {
                    count.fetch_add(1, Ordering::Relaxed);
                    let start = off as usize;
                    Ok(bytes[start..(start + limit).min(bytes.len())].to_vec())
                }
            };
            let ctl = Control::default();
            let result =
                async_download(wire.len() as u64, 3977..21893, &mut out, &cfg, &ctl, source)
                    .await
                    .unwrap();
            assert_eq!(out.as_slice(), &wire[3977..21893]);
            assert_eq!(result.bytes, 17916);
            let n = calls.load(Ordering::Relaxed);
            ctl.cancel();
            assert!(matches!(
                async_download(
                    wire.len() as u64,
                    120..28000,
                    &mut Vec::new(),
                    &cfg,
                    &ctl,
                    source
                )
                .await,
                Err(Error::Cancelled)
            ));
            assert_eq!(n, calls.load(Ordering::Relaxed));
        });
}
