//! Explicit, bounded check for successful builds of this fork's Windows workflow.
use http_body_util::{BodyExt, Empty, Limited};
use hyper::{Request, StatusCode, body::Bytes, client::conn::http1};
use hyper_util::rt::TokioIo;
use std::{io, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncRead, AsyncWrite},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};

const HOST: &str = "api.github.com";
const PATH: &str = "/repos/saymonpolicity/RE-TeleDrive/actions/workflows/re-teledrive-windows-native.yml/runs?branch=folio-native&status=success&per_page=1";

pub(crate) async fn latest_build() -> io::Result<u64> {
    timeout(Duration::from_secs(10), async {
        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = ClientConfig::builder_with_provider(Arc::new(
            tokio_rustls::rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(io::Error::other)?
        .with_root_certificates(roots)
        .with_no_client_auth();
        let server = ServerName::try_from(HOST).map_err(io::Error::other)?;
        let tcp = TcpStream::connect((HOST, 443)).await?;
        let stream = TlsConnector::from(Arc::new(tls))
            .connect(server, tcp)
            .await?;
        request_build(stream).await
    })
    .await?
}

async fn request_build(stream: impl AsyncRead + AsyncWrite + Unpin) -> io::Result<u64> {
    let (mut client, connection) = http1::handshake(TokioIo::new(stream))
        .await
        .map_err(io::Error::other)?;
    let request = Request::get(PATH)
        .header("Host", HOST)
        .header("User-Agent", "RE-TeleDrive-Windows")
        .header("Accept", "application/vnd.github+json")
        .body(Empty::<Bytes>::new())
        .map_err(io::Error::other)?;
    // Drive the connection in this task: timeout or shutdown drops the entire exchange.
    let response = async {
        let reply = client
            .send_request(request)
            .await
            .map_err(io::Error::other)?;
        if reply.status() != StatusCode::OK {
            return Err(io::Error::other("workflow request failed"));
        }
        let bytes = Limited::new(reply.into_body(), 128 * 1024)
            .collect()
            .await
            .map_err(io::Error::other)?
            .to_bytes();
        parse_run(&bytes)
    };
    tokio::pin!(response);
    tokio::select! {
        result = &mut response => result,
        finished = connection => {
            finished.map_err(io::Error::other)?;
            response.await
        }
    }
}

fn parse_run(bytes: &[u8]) -> io::Result<u64> {
    let json: serde_json::Value = serde_json::from_slice(bytes)?;
    let run = &json["workflow_runs"][0];
    if run["head_branch"] != "folio-native"
        || run["conclusion"] != "success"
        || run["path"] != ".github/workflows/re-teledrive-windows-native.yml"
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "unexpected workflow",
        ));
    }
    run["run_number"]
        .as_u64()
        .filter(|&n| n > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "missing build number"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    const RUN: &str = r#"{"workflow_runs":[{"head_branch":"folio-native","conclusion":"success","path":".github/workflows/re-teledrive-windows-native.yml","run_number":61}]}"#;

    #[test]
    fn incomplete_or_unrelated_runs_are_not_updates() {
        for bad in [
            RUN.replace("success", "failure"),
            RUN.replace("folio-native", "main"),
            RUN.replace("windows-native", "android"),
            RUN.replace("61", "0"),
            "{}".into(),
        ] {
            assert!(parse_run(bad.as_bytes()).is_err());
        }
    }

    #[tokio::test]
    async fn public_check_reads_only_the_successful_native_build() {
        let (client, server) = tokio::io::duplex(4096);
        let respond = async {
            let mut server = BufReader::new(server);
            let mut line = String::new();
            server.read_line(&mut line).await.unwrap();
            assert!(line.starts_with("GET /repos/saymonpolicity/RE-TeleDrive/actions/workflows/re-teledrive-windows-native.yml/runs?branch=folio-native&status=success&per_page=1 "));
            loop {
                line.clear();
                assert_ne!(server.read_line(&mut line).await.unwrap(), 0);
                if line == "\r\n" {
                    break;
                }
                assert!(!line.to_ascii_lowercase().contains("authorization"));
            }
            let reply = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{RUN}",
                RUN.len()
            );
            server.write_all(reply.as_bytes()).await.unwrap();
        };
        let (result, ()) = tokio::join!(request_build(client), respond);
        assert_eq!(result.unwrap(), 61);
    }
}
