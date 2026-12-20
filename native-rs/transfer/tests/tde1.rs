use base64::{engine::general_purpose::STANDARD, Engine};
use re_teledrive_transfer::{
    stream::OnConflict,
    tde1::{decrypt_file, encrypt_file, wire_size, VaultCanary, VaultKey, BLOCK_SIZE},
};
use std::{
    fs,
    path::PathBuf,
    sync::atomic::{AtomicUsize, Ordering},
};

const PASS: &str = "public fixture / тест";
const PLAIN: &[u8] = "Synthetic TDE1 test: Привет 🌿".as_bytes();
const WIRE: &str = "VERFMTAxMjM0NTY3ODk6Ozw9Pj8AAAAQAAAAAAAAAAAAAAAQXWd9VSNNgqkOhE3DkClxFJqcwiOcUnfgNLf8O/1EwrIAAAAQpvueWg5fBNUFH0HPttyOi0kgYDICqu2Xc9YMz9xc1MsAAAAGlWW+exBjhGhg+gAcZDQ+p5dRbInX9w==";
fn webcrypto_config() -> VaultCanary {
    VaultCanary {
        salt_b64: "EBESExQVFhcYGRobHB0eHw==".into(),
        canary_iv_b64: "YGFiY2RlZmdoaWpr".into(),
        canary_ct_b64: "5pvrxWDVaVRif0DvWqcWFqE84AkAnMuyyfGtayONAACa38vn".into(),
    }
}

struct Temp(PathBuf);
impl Temp {
    fn new() -> Self {
        static ID: AtomicUsize = AtomicUsize::new(0);
        loop {
            let dir = std::env::temp_dir().join(format!(
                "retd-tde1-{}-{}",
                std::process::id(),
                ID.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::create_dir(&dir) {
                Ok(()) => return Self(dir),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create temp dir: {e}"),
            }
        }
    }
}
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn decrypts_webcrypto_fixture_and_verifies_its_vault_canary() {
    // Public fixture produced by Node WebCrypto with fixed synthetic test-only
    // inputs. Production always obtains fresh random values from the OS.
    let key = VaultKey::unlock(PASS, &webcrypto_config()).unwrap();
    let wire = STANDARD.decode(WIRE).unwrap();
    assert_eq!(
        wire_size(PLAIN.len() as u64, 16).unwrap(),
        wire.len() as u64
    );
    let d = Temp::new();
    let file = d.0.join("opened");
    decrypt_file(&key, &wire[..], PLAIN.len() as u64, &file, OnConflict::Fail).unwrap();
    assert_eq!(fs::read(file).unwrap(), PLAIN);
}

#[test]
fn exact_size_and_failed_decryption_do_not_publish() {
    let key = VaultKey::unlock(PASS, &webcrypto_config()).unwrap();
    let wire = STANDARD.decode(WIRE).unwrap();
    let d = Temp::new();
    let path = d.0.join("output");
    fs::write(&path, b"existing destination").unwrap();
    let n = PLAIN.len() as u64;
    assert!(decrypt_file(&key, &wire[..wire.len() - 1], n, &path, OnConflict::Replace).is_err());
    assert!(decrypt_file(&key, &wire[..], n + 1, &path, OnConflict::Replace).is_err());
    let mut extra = wire.clone();
    extra.push(0);
    assert!(decrypt_file(&key, &extra[..], n, &path, OnConflict::Replace).is_err());
    let mut corrupt = wire.clone();
    *corrupt.last_mut().unwrap() ^= 1;
    assert!(decrypt_file(&key, &corrupt[..], n, &path, OnConflict::Replace).is_err());
    assert!(encrypt_file(
        &key,
        &PLAIN[..PLAIN.len() - 1],
        n,
        BLOCK_SIZE,
        &path,
        OnConflict::Replace
    )
    .is_err());
    assert_eq!(fs::read(&path).unwrap(), b"existing destination");
    assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
}

#[test]
fn default_frame_size_multiblock_and_empty_round_trip() {
    let (key, canary) = VaultKey::new_passphrase(PASS).unwrap();
    let opened = VaultKey::unlock(PASS, &canary).unwrap();
    assert!(VaultKey::unlock("incorrect synthetic passphrase", &canary).is_err());
    let d = Temp::new();
    for (idx, payload) in [vec![], vec![82; BLOCK_SIZE as usize * 2 + 31]]
        .into_iter()
        .enumerate()
    {
        let encrypted = d.0.join(format!("encrypted{idx}"));
        let plain = d.0.join(format!("plain{idx}"));
        let n = payload.len() as u64;
        encrypt_file(
            &key,
            &payload[..],
            n,
            BLOCK_SIZE,
            &encrypted,
            OnConflict::Fail,
        )
        .unwrap();
        assert_eq!(
            fs::metadata(&encrypted).unwrap().len(),
            wire_size(n, BLOCK_SIZE).unwrap()
        );
        decrypt_file(
            &opened,
            fs::File::open(&encrypted).unwrap(),
            n,
            &plain,
            OnConflict::Fail,
        )
        .unwrap();
        assert_eq!(fs::read(plain).unwrap(), payload);
    }
}

#[test]
#[ignore = "explicitly run external Node WebCrypto interoperability check with --ignored"]
fn webcrypto_opens_rust_output() {
    use std::process::Command;
    let (key, c) = VaultKey::new_passphrase(PASS).unwrap();
    let d = Temp::new();
    let encrypted = d.0.join("from-rust");
    encrypt_file(
        &key,
        PLAIN,
        PLAIN.len() as u64,
        16,
        &encrypted,
        OnConflict::Fail,
    )
    .unwrap();
    let node=Command::new("node").args(["--input-type=module","-e",r#"
import {readFileSync} from 'node:fs';
import assert from 'node:assert/strict';
const [path, salt, iv, canary, pass, plain]=process.argv.slice(1);
const decode=s=>Buffer.from(s,'base64');
const subtle=crypto.subtle;
const raw=await subtle.importKey('raw',new TextEncoder().encode(pass),'PBKDF2',false,['deriveKey']);
const key=await subtle.deriveKey({name:'PBKDF2',salt:decode(salt),hash:'SHA-256',iterations:150000},raw,{name:'AES-GCM',length:256},false,['decrypt']);
assert.equal(new TextDecoder().decode(await subtle.decrypt({name:'AES-GCM',iv:decode(iv)},key,decode(canary))),'TELEDRIVE_E2EE_V1_OK');
const wire=readFileSync(path);
assert.equal(wire.toString('ascii',0,4),'TDE1');
assert.equal(wire.readUInt32BE(20),16);
const parts=[];
for(let i=0,p=32;p<wire.length;i++){
  const n=wire.readUInt32BE(p);p+=4;
  const input=Buffer.alloc(20);input.set(wire.subarray(4,20));input.writeUInt32BE(i,16);
  const iv=new Uint8Array(await subtle.digest('SHA-256',input)).slice(0,12);
  const aad=Buffer.alloc(12);aad.write('TDE1');aad.writeUInt32BE(i,4);aad.writeUInt32BE(n,8);
  const ct=wire.subarray(p,p+n+16);p+=n+16;
  parts.push(Buffer.from(await subtle.decrypt({name:'AES-GCM',iv,additionalData:aad},key,ct)));
}
assert.equal(Buffer.concat(parts).toString('utf8'),plain);
"#,"--"]).arg(encrypted).args([c.salt_b64,c.canary_iv_b64,c.canary_ct_b64,PASS.into(),String::from_utf8(PLAIN.to_vec()).unwrap()])
        .output().unwrap();
    assert!(
        node.status.success(),
        "{}",
        String::from_utf8_lossy(&node.stderr)
    );
}
