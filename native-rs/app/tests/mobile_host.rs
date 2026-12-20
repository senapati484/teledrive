use re_teledrive::mobile::start_offline;
use std::path::Path;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

async fn request(origin: &str, method: &str, path: &str, headers: &str, body: &str) -> String {
    let host = origin.strip_prefix("http://").unwrap();
    let mut stream = TcpStream::connect(host).await.unwrap();
    let raw = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n{headers}\r\n{body}",
        body.len()
    );
    stream.write_all(raw.as_bytes()).await.unwrap();
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).await.unwrap();
    String::from_utf8(bytes).unwrap()
}

fn write_assets(p: &Path) {
    std::fs::create_dir(p).unwrap();
    std::fs::write(p.join("index.html"), "isolated mobile preview").unwrap();
}

#[tokio::test]
async fn one_time_mobile_webview_entry_unlocks_only_its_own_profile() {
    let temp = tempfile::tempdir().unwrap();
    let profile = temp.path().join("mobile");
    let assets = temp.path().join("assets");
    write_assets(&assets);
    let server = start_offline(profile.clone(), assets).await.unwrap();
    assert!(profile.join("catalog.json").is_file());
    let origin = server.origin();
    assert!(origin.starts_with("http://127.0.0.1:"));
    let boot = server.launch_url().strip_prefix(origin).unwrap();

    let unauthorized = request(origin, "GET", "/", "", "").await;
    assert!(unauthorized.starts_with("HTTP/1.1 403"));
    let fake = request(origin, "GET", "/__retd_launch?key=not-a-key", "", "").await;
    assert!(fake.starts_with("HTTP/1.1 403"));
    let response = request(origin, "GET", boot, "", "").await;
    assert!(response.starts_with("HTTP/1.1 303"));
    assert!(response.contains("\r\nlocation: /\r\n"));
    assert!(response.contains("\r\nreferrer-policy: no-referrer\r\n"));
    let cookie = response
        .lines()
        .find_map(|l| l.strip_prefix("set-cookie: "))
        .unwrap();
    assert!(cookie.contains("; HttpOnly; SameSite=Strict"));
    assert!(!cookie.contains(boot));
    assert!(!cookie.contains(boot.split_once("key=").unwrap().1));
    let cookie_header = format!("Cookie: {}\r\n", cookie.split(';').next().unwrap());
    assert!(
        request(origin, "GET", "/", &cookie_header, "")
            .await
            .ends_with("isolated mobile preview")
    );
    assert!(
        request(origin, "GET", boot, "", "")
            .await
            .starts_with("HTTP/1.1 403")
    );
    let body = "{\"action\":\"state\"}";
    let common = format!("{cookie_header}Content-Type: application/json\r\nX-Re-TeleDrive: 1\r\n");
    let wrong_origin = format!("{common}Origin: http://localhost:9500\r\n");
    assert!(
        request(origin, "POST", "/api", &wrong_origin, body)
            .await
            .starts_with("HTTP/1.1 403")
    );
    let own_origin = format!("{common}Origin: {origin}\r\n");
    let response = request(origin, "POST", "/api", &own_origin, body).await;
    assert!(response.starts_with("HTTP/1.1 200"));
    assert!(response.contains("\"mode\":\"local\""));
}

/// Opt-in smoke check for browser cookie delivery with a real local Chromium.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "set RETD_MOBILE_CHROMIUM and run with --ignored"]
async fn chromium_mobile_cookie_flow() {
    use std::{
        io::Write,
        process::{Command, Stdio},
    };
    let chromium = std::env::var_os("RETD_MOBILE_CHROMIUM").expect("set RETD_MOBILE_CHROMIUM");
    let temp = tempfile::tempdir().unwrap();
    let assets = temp.path().join("assets");
    write_assets(&assets);
    let server = start_offline(temp.path().join("mobile"), assets)
        .await
        .unwrap();
    let message = serde_json::json!([server.origin(), server.launch_url()]);
    let success = tokio::task::spawn_blocking(move || {
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/mobile_chromium.py");
        let mut child = Command::new("python3")
            .arg(script)
            .arg(chromium)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let mut input = child.stdin.take().unwrap();
        input.write_all(message.to_string().as_bytes()).unwrap();
        drop(input);
        child.wait().unwrap().success()
    })
    .await
    .unwrap();
    assert!(success);
}
