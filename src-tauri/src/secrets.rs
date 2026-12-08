//! Sealed credential files. `pithub.json` (the OpenPrompt web session) and
//! `github.json` (GitHub token) are encrypted at rest with ChaCha20-Poly1305
//! under a random per-install key that never sits next to them: it lives in
//! the OS credential store - the macOS Keychain, a Windows DPAPI blob bound to
//! the signed-in user, or libsecret on Linux (`secret-tool`), falling back to
//! an owner-only key file where no secret service runs.
//!
//! A file written by an older build is plain JSON; it is read once and sealed
//! on the spot, so the plaintext copy is gone after the first launch.
#![cfg_attr(test, allow(dead_code))]

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, CHACHA20_POLY1305, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use serde_json::{json, Value};

/// Leads every sealed file; anything else is legacy plaintext.
const MAGIC: &[u8; 4] = b"OPV1";

const KEY_LEN: usize = 32;

/// Credential-store coordinates of the vault key (Keychain, libsecret).
#[cfg(unix)]
const SERVICE: &str = "OpenPrompt";
#[cfg(unix)]
const ACCOUNT: &str = "vault-key";

/// Owner-only key file, used only where the OS keeps no secret store for us.
const KEY_FILE: &str = "vault.key";

// ---- files ----

/// The JSON in `path`, sealed or legacy plaintext; `{}` when absent or unreadable.
/// Legacy plaintext is re-written sealed.
pub fn read_json(path: &Path) -> Value {
    let Ok(raw) = std::fs::read(path) else {
        return json!({});
    };
    if raw.starts_with(MAGIC) {
        return open(&raw)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or(json!({}));
    }
    let v: Value = serde_json::from_slice(&raw).unwrap_or(json!({}));
    if v.as_object().is_some_and(|o| !o.is_empty()) {
        // Seal in place; if that fails the plaintext stays and the next read retries.
        let _ = write_json(path, &v);
    }
    v
}

/// Seal `v` into `path`: written owner-only to a temp file, then renamed, so
/// there is never a moment when a readable half-written file exists.
pub fn write_json(path: &Path, v: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let body = serde_json::to_vec(v).map_err(|e| e.to_string())?;
    let sealed = seal(&body)?;
    write_private(path, &sealed)
}

/// Owner-only atomic write, used for every file under the app data dir that
/// holds anything about the account.
pub fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, bytes).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

// ---- sealing ----

/// `MAGIC || nonce || ciphertext+tag`.
fn seal(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &vault_key()?).map_err(|_| "bad vault key")?,
    );
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| "no randomness available")?;
    let mut body = plaintext.to_vec();
    key.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::from(MAGIC),
        &mut body,
    )
    .map_err(|_| "couldn't seal the credentials")?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + body.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

fn open(blob: &[u8]) -> Result<Vec<u8>, String> {
    let rest = blob.strip_prefix(MAGIC).ok_or("not a sealed file")?;
    if rest.len() < NONCE_LEN {
        return Err("sealed file is truncated".into());
    }
    let (nonce, body) = rest.split_at(NONCE_LEN);
    let key = LessSafeKey::new(
        UnboundKey::new(&CHACHA20_POLY1305, &vault_key()?).map_err(|_| "bad vault key")?,
    );
    let mut body = body.to_vec();
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| "bad nonce")?;
    let plain = key
        .open_in_place(nonce, Aad::from(MAGIC), &mut body)
        .map_err(|_| "couldn't open the sealed credentials - the vault key changed")?;
    Ok(plain.to_vec())
}

// ---- the vault key ----

static KEY: OnceLock<Mutex<Option<[u8; KEY_LEN]>>> = OnceLock::new();

/// The per-install key: from the OS store, else the key file, else freshly
/// generated and stored. Cached for the process.
fn vault_key() -> Result<[u8; KEY_LEN], String> {
    let cell = KEY.get_or_init(|| Mutex::new(None));
    let mut held = cell.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = *held {
        return Ok(k);
    }
    let k = fresh_key()?;
    *held = Some(k);
    Ok(k)
}

fn fresh_key() -> Result<[u8; KEY_LEN], String> {
    if let Some(k) = load_key() {
        return Ok(k);
    }
    let mut k = [0u8; KEY_LEN];
    SystemRandom::new()
        .fill(&mut k)
        .map_err(|_| "no randomness available")?;
    store_key(&k)?;
    Ok(k)
}

fn load_key() -> Option<[u8; KEY_LEN]> {
    os_store::load().or_else(|| decode_key(&std::fs::read(key_file()).ok()?))
}

fn store_key(k: &[u8; KEY_LEN]) -> Result<(), String> {
    if os_store::store(k) {
        return Ok(());
    }
    // No secret service: an owner-only file is what `gh`, `aws` and friends do.
    write_private(&key_file(), hex(k).as_bytes())
}

/// Uninstall and account deletion: the key leaves the OS store and its file.
/// The copy cached for this process stays, so nothing running now makes and
/// stores a new one.
pub fn forget_key() -> Result<(), String> {
    match std::fs::remove_file(key_file()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
        _ => {}
    }
    os_store::forget()
}

fn key_file() -> std::path::PathBuf {
    crate::paths::app_data_dir().join(KEY_FILE)
}

fn hex(k: &[u8]) -> String {
    k.iter().map(|b| format!("{b:02x}")).collect()
}

fn decode_key(raw: &[u8]) -> Option<[u8; KEY_LEN]> {
    let s = std::str::from_utf8(raw).ok()?.trim();
    // hex only: the slices below are by byte, and a stored value that is not
    // this app's (or is damaged) may hold any text of the same length
    if s.len() != KEY_LEN * 2 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; KEY_LEN];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

#[cfg(target_os = "macos")]
mod os_store {
    //! Keychain generic password, readable by this app without a prompt once
    //! created (a development build that changes signature may be asked once).
    use super::{decode_key, hex, ACCOUNT, KEY_LEN, SERVICE};
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    pub fn load() -> Option<[u8; KEY_LEN]> {
        decode_key(&get_generic_password(SERVICE, ACCOUNT).ok()?)
    }

    pub fn store(k: &[u8; KEY_LEN]) -> bool {
        set_generic_password(SERVICE, ACCOUNT, hex(k).as_bytes()).is_ok()
    }

    pub fn forget() -> Result<(), String> {
        /// errSecItemNotFound: there was nothing to delete.
        const NOT_FOUND: i32 = -25300;
        match delete_generic_password(SERVICE, ACCOUNT) {
            Err(e) if e.code() != NOT_FOUND => Err(e.to_string()),
            _ => Ok(()),
        }
    }
}

#[cfg(windows)]
mod os_store {
    //! DPAPI: the key file holds a blob only this Windows user can unprotect.
    use super::{decode_key, hex, key_file, write_private, KEY_LEN};
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };

    fn blob(bytes: &mut [u8]) -> CRYPT_INTEGER_BLOB {
        CRYPT_INTEGER_BLOB {
            cbData: bytes.len() as u32,
            pbData: bytes.as_mut_ptr(),
        }
    }

    fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize) }.to_vec();
        unsafe { LocalFree(Some(HLOCAL(out.pbData as *mut _))) };
        v
    }

    pub fn load() -> Option<[u8; KEY_LEN]> {
        let mut raw = std::fs::read(key_file()).ok()?;
        // A hex key file from a non-DPAPI build is not a blob; leave it to the caller.
        if raw.len() == KEY_LEN * 2 && raw.iter().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let mut out = CRYPT_INTEGER_BLOB::default();
        unsafe {
            CryptUnprotectData(
                &blob(&mut raw),
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .ok()?;
        decode_key(&take(out))
    }

    pub fn store(k: &[u8; KEY_LEN]) -> bool {
        let mut plain = hex(k).into_bytes();
        let mut out = CRYPT_INTEGER_BLOB::default();
        let ok = unsafe {
            CryptProtectData(
                &blob(&mut plain),
                windows::core::w!("OpenPrompt vault key"),
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
        .is_ok();
        ok && write_private(&key_file(), &take(out)).is_ok()
    }

    /// The blob is the key file, which [`super::forget_key`] removes.
    pub fn forget() -> Result<(), String> {
        Ok(())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod os_store {
    //! libsecret through `secret-tool` (GNOME Keyring, KWallet via the portal).
    //! The key travels over stdin/stdout, never on a command line.
    use super::{decode_key, hex, ACCOUNT, KEY_LEN, SERVICE};
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub fn load() -> Option<[u8; KEY_LEN]> {
        let out = Command::new("secret-tool")
            .args(["lookup", "service", SERVICE, "account", ACCOUNT])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status
            .success()
            .then(|| decode_key(&out.stdout))
            .flatten()
    }

    pub fn store(k: &[u8; KEY_LEN]) -> bool {
        let Ok(mut child) = Command::new("secret-tool")
            .args([
                "store",
                "--label=OpenPrompt vault key",
                "service",
                SERVICE,
                "account",
                ACCOUNT,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            return false;
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(hex(k).as_bytes());
        }
        child.wait().is_ok_and(|s| s.success()) && load().as_ref() == Some(k)
    }

    pub fn forget() -> Result<(), String> {
        // Exits non-zero when there was nothing to clear, or no secret service.
        let _ = Command::new("secret-tool")
            .args(["clear", "service", SERVICE, "account", ACCOUNT])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        Ok(())
    }
}
