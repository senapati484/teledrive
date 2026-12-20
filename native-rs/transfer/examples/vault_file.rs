//! Passphrase-only local file operations. Paths and sizes are the only arguments;
//! an authorized owner's passphrase is read from the local tty without echo.
use re_teledrive_transfer::{
    stream::{OnConflict, StagedFile},
    tde1::{decrypt_file, encrypt_file, VaultCanary, VaultKey, BLOCK_SIZE},
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, BufRead, BufReader, IsTerminal, Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

const MAX_CONFIG: u64 = 8 * 1024;
const MAX_PASSPHRASE: u64 = 4096;
const USAGE: &str = "usage: vault_file [--passphrase-stdin] init <new-config.json>\n       vault_file [--passphrase-stdin] encrypt <config.json> <input> <new-output>\n       vault_file [--passphrase-stdin] decrypt <config.json> <expected-plain-size-bytes> <input.tde1> <new-output>";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Config {
    v: u8,
    mode: String,
    salt_b64: String,
    canary_iv_b64: String,
    canary_ct_b64: String,
    #[serde(default)]
    encrypt_new_uploads: bool,
    #[serde(default)]
    remember_key: bool,
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn read_config(path: &Path) -> io::Result<VaultCanary> {
    let mut data = Vec::new();
    input_file(path)?
        .take(MAX_CONFIG + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MAX_CONFIG {
        return Err(invalid("vault config exceeds its size limit"));
    }
    let json: Config =
        serde_json::from_slice(&data).map_err(|_| invalid("invalid vault config JSON"))?;
    if !matches!(json.v, 1 | 2) || json.mode != "passphrase" {
        return Err(invalid(
            "only passphrase vault configs in format 1 or 2 are supported",
        ));
    }
    Ok(VaultCanary {
        salt_b64: json.salt_b64,
        canary_iv_b64: json.canary_iv_b64,
        canary_ct_b64: json.canary_ct_b64,
    })
}

fn save_config(path: &Path, canary: VaultCanary) -> io::Result<()> {
    let json = Config {
        v: 1,
        mode: "passphrase".into(),
        salt_b64: canary.salt_b64,
        canary_iv_b64: canary.canary_iv_b64,
        canary_ct_b64: canary.canary_ct_b64,
        encrypt_new_uploads: true,
        remember_key: false,
    };
    let mut out = StagedFile::create(path)?;
    serde_json::to_writer_pretty(&mut out, &json)?;
    out.write_all(b"\n")?;
    out.commit(OnConflict::Fail)
}

fn read_passphrase(from_stdin: bool) -> io::Result<Zeroizing<String>> {
    let pass = if from_stdin {
        // Use a single owned, zeroizing byte buffer, then borrow its UTF-8 as
        // a String without making an extra passphrase copy.
        let stdin = io::stdin();
        if stdin.is_terminal() {
            return Err(invalid("--passphrase-stdin requires redirected input; omit it for the hidden terminal prompt"));
        }
        let mut line = Zeroizing::new(Vec::with_capacity((MAX_PASSPHRASE + 3) as usize));
        let mut input = BufReader::with_capacity(1, stdin.lock().take(MAX_PASSPHRASE + 3));
        input.read_until(b'\n', &mut line)?;
        if line.last() == Some(&b'\n') {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
        }
        if line.len() as u64 > MAX_PASSPHRASE {
            return Err(invalid("passphrase exceeds its size limit"));
        }
        // Convert after validating, so failure does not move the passphrase
        // to an unzeroized FromUtf8Error.
        std::str::from_utf8(&line).map_err(|_| invalid("expected UTF-8 passphrase"))?;
        Zeroizing::new(
            String::from_utf8(std::mem::take(&mut *line))
                .map_err(|_| invalid("expected UTF-8 passphrase"))?,
        )
    } else {
        Zeroizing::new(rpassword::prompt_password("Vault passphrase: ")?)
    };
    if pass.is_empty() || pass.len() as u64 > MAX_PASSPHRASE {
        return Err(invalid(
            "expected a non-empty UTF-8 passphrase within the size limit",
        ));
    }
    Ok(pass)
}

fn input_file(path: &Path) -> io::Result<File> {
    if !fs::metadata(path)?.is_file() {
        return Err(invalid("input must be a regular file"));
    }
    let file = File::open(path)?;
    if !file.metadata()?.is_file() {
        return Err(invalid("input must be a regular file"));
    }
    Ok(file)
}

fn run() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let mut command = args.next().ok_or_else(|| invalid(USAGE))?;
    let from_stdin = command == OsStr::new("--passphrase-stdin");
    if from_stdin {
        command = args.next().ok_or_else(|| invalid(USAGE))?;
    }
    let paths: Vec<_> = args.take(5).map(PathBuf::from).collect();
    match (command.to_str(), paths.as_slice()) {
        (Some("init"), [path]) => {
            // Preflight only; publication itself also atomically refuses clobbering.
            if fs::symlink_metadata(path).is_ok() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination already exists",
                ));
            }
            let pass = read_passphrase(from_stdin)?;
            let (_, check) = VaultKey::new_passphrase(&pass)?;
            save_config(path, check)?;
        }
        (Some("encrypt"), [config, input, output]) => {
            let check = read_config(config)?;
            let source = input_file(input)?;
            let expected = source.metadata()?.len();
            let pass = read_passphrase(from_stdin)?;
            let key = VaultKey::unlock(&pass, &check)?;
            drop(pass);
            encrypt_file(&key, source, expected, BLOCK_SIZE, output, OnConflict::Fail)?;
        }
        (Some("decrypt"), [config, plain_size, input, output]) => {
            let n = plain_size
                .to_str()
                .and_then(|s| s.parse::<u64>().ok())
                .ok_or_else(|| invalid("expected a plaintext size in bytes"))?;
            let check = read_config(config)?;
            let source = input_file(input)?;
            let pass = read_passphrase(from_stdin)?;
            let key = VaultKey::unlock(&pass, &check)?;
            drop(pass);
            decrypt_file(&key, source, n, output, OnConflict::Fail)?;
        }
        _ => return Err(invalid(USAGE)),
    }
    println!("Done. Existing files were not overwritten.");
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        eprintln!("vault_file: {e}");
        std::process::exit(1);
    }
}
