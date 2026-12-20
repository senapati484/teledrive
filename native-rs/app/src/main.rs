mod commit;
mod host;
mod qr;
mod remote;
mod storage;
use clap::{Parser, Subcommand};
use re_teledrive_catalog::{IndexMessage, decode_chunk, decode_chunk_strict, select_snapshot};
use serde_json::json;
use std::path::PathBuf;
type E = Box<dyn std::error::Error + Send + Sync>;
#[derive(Parser)]
#[command(
    about = "RE-TeleDrive native preview. Never modifies an original TeleDrive installation."
)]
struct Args {
    #[command(subcommand)]
    command: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Inspect an individual upstream Telegram index message without logging in.
    Inspect { message: PathBuf },
    /// Create a separate local working catalog (never a Telegram account).
    Init { profile: PathBuf },
    /// Import a complete snapshot into a NEW, empty local profile, ignoring no missing chunks.
    /// Provide files named <positive Telegram message ID>.txt; each contains the original message text.
    Import {
        profile: PathBuf,
        #[arg(required = true)]
        messages: Vec<PathBuf>,
    },
    /// Run the Rust/WASM application locally. With --telegram, use a separate account session.
    Serve {
        #[arg(long)]
        profile: PathBuf,
        #[arg(long)]
        assets: PathBuf,
        #[arg(long, default_value_t = 0)]
        port: u16,
        #[arg(long)]
        telegram: bool,
        #[arg(long, requires = "telegram")]
        allow_remote_write: bool,
        #[arg(long, hide = true)]
        stop_on_stdin_eof: bool,
    },
    /// Download an existing non-encrypted item in order to a NEW destination; never overwrites.
    Fetch {
        #[arg(long)]
        profile: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: PathBuf,
    },
    /// Export an offline item; use the same private stage and destination to resume.
    ExportLocal {
        #[arg(long)]
        profile: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        output: PathBuf,
        #[arg(long)]
        stage: PathBuf,
    },
    /// Preview supported local document formats as inert text/metadata.
    Preview { path: PathBuf },
}
#[tokio::main(worker_threads = 2)]
async fn main() -> Result<(), E> {
    match Args::parse().command {
        Cmd::Inspect { message } => {
            let c = decode_chunk(&storage::read_message(&message)?)?;
            println!(
                "{}",
                serde_json::to_string_pretty(
                    &json!({"version":c.version,"chunkIndex":c.chunk_index,"totalChunks":c.total_chunks,"files":c.files.len(),"encryptedVault":c.e2ee.is_some()})
                )?
            );
        }
        Cmd::Init { profile } => storage::create(&profile, Vec::new())?,
        Cmd::Import { profile, messages } => {
            let mut rows = Vec::new();
            for p in messages {
                let id = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .and_then(|s| s.parse::<i64>().ok())
                    .filter(|v| *v > 0)
                    .ok_or("message names must be their positive Telegram message IDs")?;
                let c = decode_chunk_strict(&storage::read_message(&p)?)?;
                rows.push(IndexMessage {
                    msg_id: id,
                    edited_at: 0,
                    chunk: c,
                })
            }
            let snapshot =
                select_snapshot(&rows).ok_or("no complete catalog; nothing was imported")?;
            if rows.len() != snapshot.len() {
                return Err("provide only the messages from exactly one complete snapshot".into());
            }
            storage::create(&profile, snapshot)?;
        }
        Cmd::Serve {
            profile,
            assets,
            port,
            telegram,
            allow_remote_write,
            stop_on_stdin_eof,
        } => {
            host::serve(
                profile,
                assets,
                port,
                telegram,
                allow_remote_write,
                stop_on_stdin_eof,
            )
            .await?
        }
        Cmd::Fetch {
            profile,
            id,
            output,
        } => host::fetch(profile, &id, &output).await?,
        Cmd::ExportLocal {
            profile,
            id,
            output,
            stage,
        } => host::export_local(&profile, &id, &output, &stage).await?,
        Cmd::Preview { path } => host::print_preview(&path)?,
    }
    Ok(())
}
