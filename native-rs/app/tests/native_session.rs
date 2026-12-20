use re_teledrive::native_session::Session;
use serde_json::json;
use std::fs;

#[tokio::test]
async fn native_session_catalog_and_transfer_need_no_http_runtime() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    let mut session = Session::open(profile.clone(), false, false).await.unwrap();
    assert!(Session::open(profile.clone(), false, false).await.is_err());

    // Refuse an offline catalog as a live target before reading settings or starting a client.
    assert!(Session::open(profile.clone(), true, false).await.is_err());

    let state = session.command(json!({"action":"state"})).await.unwrap();
    assert_eq!(state["auth"], "ready");
    assert_eq!(state["mode"], "local");
    let caps = state["capabilities"].as_array().unwrap();
    assert!(caps.contains(&json!("download_path")));
    assert!(!caps.contains(&json!("download_url")));
    assert!(
        session
            .command(json!({"action":"login_phone","phone":"+000"}))
            .await
            .is_err()
    );
    assert!(
        session
            .command(json!({"action":"download_url","id":"unused"}))
            .await
            .is_err()
    );

    session
        .command(json!({"action":"create_folder","name":"Inbox"}))
        .await
        .unwrap();
    let list = session
        .command(json!({"action":"list","scope":"drive"}))
        .await
        .unwrap();
    assert_eq!(list["items"][0]["name"], "Inbox");
    let inbox = list["items"][0]["id"].as_str().unwrap();

    let src = root.path().join("raw.html");
    let body = b"<script>document.write('not executed');</script>\n\0";
    fs::write(&src, body).unwrap();
    let up = session.upload_path(&src, Some(inbox)).await.unwrap();
    let id = up["id"].as_str().unwrap();
    assert_eq!(up["size"], body.len() as u64);
    assert_eq!(fs::read(&src).unwrap(), body);
    assert_eq!(session.files().len(), 2);
    assert!(session.upload_path(&src, Some(inbox)).await.is_err());

    let preview = session
        .command(json!({"action":"preview","id":id}))
        .await
        .unwrap();
    assert_eq!(preview["kind"], "text");
    assert!(preview["text"].as_str().unwrap().contains("<script>"));
    assert!(!preview["text"].as_str().unwrap().contains('\0'));
    assert!(preview.get("url").is_none() && preview.get("html").is_none());

    let destination = root.path().join("saved.html");
    session.download_path(id, &destination).await.unwrap();
    assert_eq!(fs::read(&destination).unwrap(), body);
    assert!(session.download_path(id, &destination).await.is_err());
    assert!(
        session
            .download_path(id, &profile.join("injected"))
            .await
            .is_err()
    );
    assert!(!profile.join("injected").exists());
    assert!(
        session
            .download_path("missing", &root.path().join("not-created"))
            .await
            .is_err()
    );
    assert!(!root.path().join("not-created").exists());

    session
        .command(json!({"action":"rename","id":id,"name":"renamed.html"}))
        .await
        .unwrap();
    session
        .command(json!({"action":"star","id":id,"starred":true}))
        .await
        .unwrap();
    session
        .command(json!({"action":"set_setting","key":"theme","value":"dark"}))
        .await
        .unwrap();
    drop(session);

    let mut reopened = Session::open(profile, false, false).await.unwrap();
    assert_eq!(
        reopened.command(json!({"action":"state"})).await.unwrap()["theme"],
        "dark"
    );
    let items = reopened
        .command(json!({"action":"list","scope":"starred"}))
        .await
        .unwrap();
    assert_eq!(items["items"][0]["name"], "renamed.html");
    assert_eq!(fs::read(&destination).unwrap(), body);
}

#[tokio::test]
async fn truncated_previews_and_failed_exports_do_not_publish_a_file() {
    let root = tempfile::tempdir().unwrap();
    let profile = root.path().join("profile");
    assert!(Session::open(profile.clone(), false, true).await.is_err());
    assert!(!profile.exists());
    let mut session = Session::open(profile.clone(), false, false).await.unwrap();
    let reference = root.path().join("long.txt");
    fs::write(&reference, vec![b'a'; 300 * 1024]).unwrap();
    let row = session.upload_path(&reference, None).await.unwrap();
    let id = row["id"].as_str().unwrap();
    let p = session.preview(id).await.unwrap();
    assert_eq!(p["truncated"], true);
    assert_eq!(p["text"].as_str().unwrap().len(), 256 * 1024);

    fs::write(profile.join("objects").join(id), b"corrupt").unwrap();
    let out = root.path().join("broken.txt");
    assert!(session.download_path(id, &out).await.is_err());
    assert!(!out.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn dangling_destination_symlink_is_not_followed_or_overwritten() {
    use std::os::unix::fs::symlink;
    let root = tempfile::tempdir().unwrap();
    let mut s = Session::open(root.path().join("profile"), false, false)
        .await
        .unwrap();
    let input = root.path().join("source.txt");
    fs::write(&input, b"immutable").unwrap();
    let up = s.upload_path(&input, None).await.unwrap();
    let id = up["id"].as_str().unwrap();

    let link = root.path().join("out.txt");
    let target = root.path().join("target.txt");
    symlink(&target, &link).unwrap();
    assert!(s.download_path(id, &link).await.is_err());
    assert_eq!(fs::read_link(link).unwrap(), target);
    assert!(!target.exists());

    let source_link = root.path().join("linked-source.txt");
    symlink(&input, &source_link).unwrap();
    assert!(s.upload_path(&source_link, None).await.is_err());
}
