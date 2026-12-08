//! Claude Desktop's sign-in, which is the account behind Settings → Usage.
//!
//! Claude Code's `~/.claude/.credentials.json` is a different grant. On a
//! machine that uses the Claude app, that file can read 0% while the app
//! itself shows a real session and week. The app keeps the grant in
//! `config.json` (`oauth:tokenCacheV2`), sealed with the OS key in
//! `Local State`.

use std::path::PathBuf;

use serde_json::Value;

use crate::store::now_ms;

/// A bearer token for `api.anthropic.com/api/oauth/usage`, or nothing when
/// Claude Desktop is not installed or its seal cannot be opened.
pub fn access_token() -> Option<String> {
    let now = now_ms();
    for dir in user_data_dirs() {
        let Some(token) = token_in(&dir, now) else {
            continue;
        };
        return Some(token);
    }
    None
}

/// Claude Desktop has kept a sign-in, fresh or expired. Its notch cell stays
/// while the token is expired, so the two Claude rings do not come and go.
pub fn signed_in() -> bool {
    user_data_dirs().iter().any(|dir| {
        std::fs::read_to_string(dir.join("config.json"))
            .is_ok_and(|cfg| cfg.contains("\"oauth:tokenCache"))
    })
}

/// The account the Claude app was last signed in to (`lastKnownAccountUuid`).
/// Read without opening its sealed token.
pub fn account_uuid() -> Option<String> {
    user_data_dirs().iter().find_map(|dir| {
        let cfg: Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).ok()?).ok()?;
        cfg["lastKnownAccountUuid"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

fn token_in(dir: &std::path::Path, now: u64) -> Option<String> {
    let cfg: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("config.json")).ok()?).ok()?;
    let sealed = cfg
        .get("oauth:tokenCacheV2")
        .and_then(Value::as_str)
        .or_else(|| cfg.get("oauth:tokenCache").and_then(Value::as_str))?;
    let blob = base64::Engine::decode(&base64::engine::general_purpose::STANDARD, sealed).ok()?;
    let key = os_key(dir)?;
    let plain = open_sealed(&key, &blob)?;
    let cache: Value = serde_json::from_slice(&plain).ok()?;
    pick_token(&cache, now)
}

/// The unexpired token that lasts the longest. Several grants share one
/// account; they report the same usage, and the short-lived one expires first.
pub(crate) fn pick_token(cache: &Value, now: u64) -> Option<String> {
    let mut best: Option<(u64, String)> = None;
    let obj = cache.as_object()?;
    for entry in obj.values() {
        let Some(token) = entry["token"].as_str().filter(|s| !s.is_empty()) else {
            continue;
        };
        let exp = json_ms(&entry["expiresAt"]);
        if exp != 0 && exp <= now.saturating_add(120_000) {
            continue;
        }
        let rank = if exp == 0 { 1 } else { exp };
        let replace = match &best {
            None => true,
            Some((have, _)) => rank > *have,
        };
        if replace {
            best = Some((rank, token.to_string()));
        }
    }
    best.map(|(_, token)| token)
}

fn json_ms(v: &Value) -> u64 {
    v.as_u64()
        .or_else(|| v.as_i64().filter(|n| *n > 0).map(|n| n as u64))
        .or_else(|| v.as_f64().filter(|n| *n > 0.0).map(|n| n as u64))
        .unwrap_or(0)
}

fn user_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let packages = PathBuf::from(&local).join("Packages");
            if let Ok(rd) = std::fs::read_dir(&packages) {
                let mut store: Vec<PathBuf> = rd
                    .flatten()
                    .filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"))
                    .map(|e| e.path().join("LocalCache").join("Roaming").join("Claude"))
                    .collect();
                store.sort();
                out.extend(store);
            }
            out.push(PathBuf::from(&local).join("Claude"));
        }
        if let Some(app) = std::env::var_os("APPDATA") {
            out.push(PathBuf::from(app).join("Claude"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        out.push(
            crate::paths::home_dir()
                .join("Library")
                .join("Application Support")
                .join("Claude"),
        );
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        out.push(crate::paths::home_dir().join(".config").join("Claude"));
    }
    out
}

/// `v10` + nonce + ciphertext, opened with the OS key.
fn open_sealed(key: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < 3 + 12 + 16 || &blob[..3] != b"v10" {
        return None;
    }
    // Windows (and a current Electron) uses a 12-byte GCM nonce.
    if let Some(plain) = open_gcm(key, &blob[3..15], &blob[15..]) {
        if serde_json::from_slice::<Value>(&plain).is_ok() {
            return Some(plain);
        }
    }
    // Mac and Linux Chromium still use AES-CBC with a fixed IV of spaces,
    // and the `v10` prefix sits in front of the ciphertext.
    open_cbc(key, &blob[3..])
}

fn open_gcm(key: &[u8], nonce: &[u8], cipher_and_tag: &[u8]) -> Option<Vec<u8>> {
    use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_128_GCM, AES_256_GCM};
    let algo = match key.len() {
        32 => &AES_256_GCM,
        16 => &AES_128_GCM,
        _ => return None,
    };
    let unbound = UnboundKey::new(algo, key).ok()?;
    let key = LessSafeKey::new(unbound);
    let nonce = Nonce::try_assume_unique_for_key(nonce).ok()?;
    let mut buf = cipher_and_tag.to_vec();
    let plain = key.open_in_place(nonce, Aad::empty(), &mut buf).ok()?;
    Some(plain.to_vec())
}

fn open_cbc(key: &[u8], cipher: &[u8]) -> Option<Vec<u8>> {
    use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
    if key.len() < 16 || cipher.len() < 16 || !cipher.len().is_multiple_of(16) {
        return None;
    }
    let iv = [b' '; 16];
    let dec = cbc::Decryptor::<aes::Aes128>::new_from_slices(&key[..16], &iv).ok()?;
    let mut buf = cipher.to_vec();
    let plain = dec.decrypt_padded_mut::<Pkcs7>(&mut buf).ok()?;
    serde_json::from_slice::<Value>(plain)
        .is_ok()
        .then(|| plain.to_vec())
}

#[cfg(windows)]
fn os_key(dir: &std::path::Path) -> Option<Vec<u8>> {
    let state: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("Local State")).ok()?).ok()?;
    let enc = base64::Engine::decode(
        &base64::engine::general_purpose::STANDARD,
        state["os_crypt"]["encrypted_key"].as_str()?,
    )
    .ok()?;
    let enc = enc.strip_prefix(b"DPAPI")?;
    dpapi_unprotect(enc)
}

#[cfg(windows)]
fn dpapi_unprotect(data: &[u8]) -> Option<Vec<u8>> {
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{
        CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    let mut raw = data.to_vec();
    let mut input = CRYPT_INTEGER_BLOB {
        cbData: raw.len() as u32,
        pbData: raw.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &mut input,
            None,
            None,
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    }
    .ok()?;
    let v = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) }.to_vec();
    unsafe { LocalFree(Some(HLOCAL(output.pbData as *mut _))) };
    Some(v)
}

#[cfg(not(windows))]
fn os_key(dir: &std::path::Path) -> Option<Vec<u8>> {
    let _ = dir;
    let password = platform_password()?;
    let mut key = [0u8; 16];
    ring::pbkdf2::derive(
        ring::pbkdf2::PBKDF2_HMAC_SHA1,
        std::num::NonZeroU32::new(1003)?,
        b"saltysalt",
        password.as_bytes(),
        &mut key,
    );
    Some(key.to_vec())
}

#[cfg(target_os = "macos")]
fn platform_password() -> Option<String> {
    for service in ["Claude Safe Storage", "Claude", "Chromium Safe Storage"] {
        let Ok(out) = std::process::Command::new("security")
            .args(["find-generic-password", "-s", service, "-w"])
            .output()
        else {
            continue;
        };
        if out.status.success() {
            let Ok(pw) = String::from_utf8(out.stdout) else {
                continue;
            };
            let pw = pw.trim();
            if !pw.is_empty() {
                return Some(pw.to_string());
            }
        }
    }
    None
}

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_password() -> Option<String> {
    let queries = [
        &["lookup", "application", "claude"][..],
        &["lookup", "application", "Claude"][..],
        &[
            "lookup",
            "xdg:schema",
            "chrome_libsecret_os_crypt_password_v2",
            "application",
            "claude",
        ][..],
    ];
    for args in queries {
        if let Some(pw) = secret_tool(args) {
            return Some(pw);
        }
    }
    // Chromium's fallback when no keyring is set. A real keyring password
    // wins above; this only covers the default install.
    Some("peanuts".into())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn secret_tool(args: &[&str]) -> Option<String> {
    let out = std::process::Command::new("secret-tool")
        .args(args)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let pw = String::from_utf8(out.stdout).ok()?;
    let pw = pw.trim();
    (!pw.is_empty()).then(|| pw.to_string())
}
