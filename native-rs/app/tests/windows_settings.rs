//! Native-only settings API on fresh synthetic profiles. Never opens Telegram.
use re_teledrive::native_session::{Session, SyncInterval};
use serde_json::{Value, json};

async fn cmd(session: &mut Session, json: Value) -> Value {
    session.command(json).await.unwrap()
}

#[tokio::test]
async fn native_settings_validate_reopen_and_never_return_opaque_fields() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    // Keep backward compatibility with older profiles and omit arbitrary
    // future/private fields from every settings HTTP-free readback.
    drop(Session::open(profile.clone(), false, false).await.unwrap());
    let seed = json!({"theme":"light","language":"pt-BR","future":{"opaque":["untouched"]}});
    std::fs::write(profile.join("settings.json"), seed.to_string()).unwrap();
    let mut session = Session::open(profile.clone(), false, false).await.unwrap();
    let original = cmd(&mut session, json!({"action":"windows_settings"})).await;
    assert_eq!(
        original,
        json!({"theme":"light","language":"pt-BR","syncIntervalMs":SyncInterval::default().as_millis(),"startMinimizedToTray":false,"notificationsEnabled":true,"notificationsBackgroundOnly":true})
    );
    for language in [
        "en", "pt-BR", "es", "zh-TW", "zh-CN", "hi", "fr", "id", "ja", "de", "ru",
    ] {
        let setting = cmd(
            &mut session,
            json!({"action":"set_windows_setting","key":"language","value":language}),
        )
        .await;
        assert_eq!(setting["language"], language);
    }
    let updated = cmd(
        &mut session,
        json!({"action":"set_windows_setting","key":"theme","value":"dark"}),
    )
    .await;
    assert_eq!(updated["theme"], "dark");
    let stable = std::fs::read(profile.join("settings.json")).unwrap();
    for (key, value) in [
        ("language", json!("pt")),
        ("theme", json!("auto")),
        ("syncIntervalMs", json!(0)),
        ("proxy", json!({"password":"not stored"})),
        ("autoDelete", json!(true)),
    ] {
        assert!(
            session
                .command(json!({"action":"set_windows_setting","key":key,"value":value}))
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(profile.join("settings.json")).unwrap(),
            stable
        );
    }
    drop(session);
    let mut reopened = Session::open(profile.clone(), false, false).await.unwrap();
    let saved = cmd(&mut reopened, json!({"action":"windows_settings"})).await;
    assert_eq!(
        saved,
        json!({"theme":"dark","language":"ru","syncIntervalMs":30_000,"startMinimizedToTray":false,"notificationsEnabled":true,"notificationsBackgroundOnly":true})
    );
    let data: Value =
        serde_json::from_slice(&std::fs::read(profile.join("settings.json")).unwrap()).unwrap();
    assert_eq!(data["future"], seed["future"]);
}

#[tokio::test]
async fn native_storage_figures_use_loaded_catalog_and_original_scope() {
    let dir = tempfile::tempdir().unwrap();
    let profile = dir.path().join("profile");
    let mut session = Session::open(profile, false, false).await.unwrap();
    let initial = cmd(&mut session, json!({"action":"windows_storage_summary"})).await;
    assert_eq!(
        initial,
        json!({"ready":true,"fileCount":0,"folderCount":0,"trashedCount":0,"totalBytes":0,"channelId":null})
    );
    cmd(
        &mut session,
        json!({"action":"create_folder","name":"Sample"}),
    )
    .await;
    let path = dir.path().join("sample.txt");
    std::fs::write(&path, b"test").unwrap();
    let file = session.upload_path(&path, None).await.unwrap();
    let id = file["id"].as_str().unwrap();
    cmd(
        &mut session,
        json!({"action":"archive","id":id,"archived":true}),
    )
    .await;
    let archived = cmd(&mut session, json!({"action":"windows_storage_summary"})).await;
    assert_eq!(archived["fileCount"], 1);
    assert_eq!(archived["folderCount"], 1);
    assert_eq!(archived["totalBytes"], 4);
    cmd(&mut session, json!({"action":"trash","id":id})).await;
    let trashed = cmd(&mut session, json!({"action":"windows_storage_summary"})).await;
    assert_eq!(trashed["fileCount"], 0);
    assert_eq!(trashed["trashedCount"], 1);
    assert_eq!(trashed["totalBytes"], 0);
}

#[tokio::test]
async fn native_general_booleans_are_distinct_strict_and_persist_without_os_actions() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    let mut session = Session::open(profile.clone(), false, false).await.unwrap();
    let settings = cmd(&mut session, json!({"action":"windows_settings"})).await;
    assert_eq!(settings["startMinimizedToTray"], false);
    assert_eq!(settings["notificationsEnabled"], true);
    assert_eq!(settings["notificationsBackgroundOnly"], true);
    assert!(settings.get("launchAtLogin").is_none());

    for (key, value) in [
        ("startMinimizedToTray", true),
        ("notificationsEnabled", false),
        ("notificationsBackgroundOnly", false),
    ] {
        let changed = cmd(
            &mut session,
            json!({"action":"set_windows_setting","key":key,"value":value}),
        )
        .await;
        assert_eq!(changed[key], value);
    }
    let before = std::fs::read(profile.join("settings.json")).unwrap();
    for (key, invalid) in [
        ("startMinimizedToTray", json!("false")),
        ("notificationsEnabled", json!(1)),
        ("notificationsBackgroundOnly", Value::Null),
        ("launchAtLogin", json!(true)),
        ("launch_at_login", json!(true)),
        ("notificationPermission", json!("granted")),
    ] {
        assert!(
            session
                .command(json!({"action":"set_windows_setting","key":key,"value":invalid}))
                .await
                .is_err()
        );
        assert_eq!(
            std::fs::read(profile.join("settings.json")).unwrap(),
            before
        );
    }
    // The existing WebView/Android action cannot change any of these keys.
    assert!(
        session
            .command(json!({"action":"set_setting","key":"notificationsEnabled","value":"true"}))
            .await
            .is_err()
    );
    assert_eq!(
        std::fs::read(profile.join("settings.json")).unwrap(),
        before
    );
    drop(session);
    let mut reopened = Session::open(profile, false, false).await.unwrap();
    let persisted = cmd(&mut reopened, json!({"action":"windows_settings"})).await;
    assert_eq!(persisted["startMinimizedToTray"], true);
    assert_eq!(persisted["notificationsEnabled"], false);
    assert_eq!(persisted["notificationsBackgroundOnly"], false);
    assert!(persisted.get("launchAtLogin").is_none());
}
