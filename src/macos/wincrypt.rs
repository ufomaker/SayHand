//! Hashing, random numbers, signature checks and encryption at rest backed by macOS
//! Security.framework (Login Keychain + `SecRandomCopyBytes` + `SecKeyVerifySignature`)
//! and CommonCrypto (SHA-256, AES-256-CBC + HMAC-SHA256 Encrypt-then-MAC).

use crate::macos::crypto_bridge;
use anyhow::{Result, bail};
use std::ffi::CString;
use std::sync::Mutex;
use std::time::{Duration, Instant};

const KEYCHAIN_BACKOFF: Duration = Duration::from_secs(15);
static LAST_KEYCHAIN_ERR: Mutex<Option<(i32, Instant)>> = Mutex::new(None);

/// Clears the negative-cache backoff so the next Keychain operation retries immediately.
#[allow(dead_code)]
pub fn reset_keychain_backoff() {
    *LAST_KEYCHAIN_ERR.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn format_keychain_error(op: &str, st: i32) -> String {
    match st {
        -25308 => format!(
            "{op}失败（OSStatus -25308 errSecInteractionNotAllowed）：钥匙串当前已锁定或无交互权限，请先解锁登录钥匙串后重试 / Login Keychain is locked or non-interactive"
        ),
        -128 => format!(
            "{op}失败（OSStatus -128 errSecUserCanceled）：用户取消了钥匙串授权，请在弹窗中点击「始终允许」后重试 / Keychain authorization canceled by user"
        ),
        -25293 => format!(
            "{op}失败（OSStatus -25293 errSecAuthFailed）：钥匙串认证失败，请检查登录钥匙串权限或密码 / Keychain authentication failed"
        ),
        other => format!("{op}失败（OSStatus {other}）"),
    }
}

fn check_backoff(op: &str) -> Result<()> {
    let guard = LAST_KEYCHAIN_ERR.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((st, at)) = *guard
        && at.elapsed() < KEYCHAIN_BACKOFF
    {
        bail!("{}", format_keychain_error(op, st));
    }
    Ok(())
}

fn note_keychain_result(st: i32) {
    let mut guard = LAST_KEYCHAIN_ERR.lock().unwrap_or_else(|e| e.into_inner());
    if st == 0 {
        *guard = None;
    } else if matches!(st, -25308 | -128 | -25293) {
        *guard = Some((st, Instant::now()));
    }
}

fn keychain_service() -> (CString, bool) {
    #[cfg(test)]
    {
        let svc = format!("com.sayhand.test.{}", std::process::id());
        (CString::new(svc).expect("valid keychain service"), true)
    }
    #[cfg(not(test))]
    {
        if let Ok(custom) = std::env::var("SAYHAND_KEYCHAIN_SERVICE")
            && !custom.trim().is_empty()
        {
            return (CString::new(custom.trim()).expect("valid keychain service"), true);
        }
        (CString::new("com.sayhand.master-key").expect("valid keychain service"), false)
    }
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    let ok = unsafe { crypto_bridge::sh_random_bytes(b.as_mut_ptr(), N) };
    assert!(ok, "macOS SecRandomCopyBytes failed");
    b
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    unsafe { crypto_bridge::sh_sha256(data.as_ptr(), data.len(), out.as_mut_ptr()) };
    out
}

/// Whether `sig` is an RS256 signature of `data` by the owner of the public key (modulus, exponent).
pub fn rs256(modulus: &[u8], exponent: &[u8], data: &[u8], sig: &[u8]) -> bool {
    if modulus.len() < 256 || exponent.is_empty() || exponent.len() > 8 {
        return false;
    }
    unsafe {
        crypto_bridge::sh_rs256_verify(
            modulus.as_ptr(),
            modulus.len(),
            exponent.as_ptr(),
            exponent.len(),
            data.as_ptr(),
            data.len(),
            sig.as_ptr(),
            sig.len(),
        )
    }
}

/// Encrypt with a 256-bit master key stored in macOS Keychain (AES-256-CBC + HMAC-SHA256).
pub fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    check_backoff("加密")?;
    let (svc, ephemeral) = keychain_service();
    let (mut ptr, mut len) = (std::ptr::null_mut(), 0usize);
    let st = unsafe { crypto_bridge::sh_keychain_seal(svc.as_ptr(), ephemeral, plain.as_ptr(), plain.len(), &mut ptr, &mut len) };
    note_keychain_result(st);
    if st != 0 || ptr.is_null() {
        bail!("{}", format_keychain_error("加密", st));
    }
    let out = unsafe {
        let v = std::slice::from_raw_parts(ptr, len).to_vec();
        crypto_bridge::sh_crypto_free(ptr, len);
        v
    };
    Ok(out)
}

/// Decrypt a blob produced by `seal`, verifying its HMAC-SHA256 tag in constant time.
pub fn unseal(sealed: &[u8]) -> Result<Vec<u8>> {
    check_backoff("解密")?;
    let (svc, ephemeral) = keychain_service();
    let (mut ptr, mut len) = (std::ptr::null_mut(), 0usize);
    let st = unsafe { crypto_bridge::sh_keychain_unseal(svc.as_ptr(), ephemeral, sealed.as_ptr(), sealed.len(), &mut ptr, &mut len) };
    note_keychain_result(st);
    if st != 0 || ptr.is_null() {
        bail!("{}", format_keychain_error("解密", st));
    }
    let out = unsafe {
        let v = std::slice::from_raw_parts(ptr, len).to_vec();
        crypto_bridge::sh_crypto_free(ptr, len);
        v
    };
    Ok(out)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn known_hash_and_random_numbers_differ() {
        let hex: String = sha256(b"abc").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let empty_hex: String = sha256(b"").iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(empty_hex, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_ne!(random::<16>(), random::<16>());
    }

    #[test]
    fn what_is_sealed_can_be_read_again_but_not_in_the_file() {
        let s = seal(b"a secret token").unwrap();
        assert!(!s.windows(6).any(|w| w == b"secret"));
        assert_eq!(unseal(&s).unwrap(), b"a secret token");
        let empty = seal(b"").unwrap();
        assert_eq!(unseal(&empty).unwrap(), b"");
        let mut broken = s.clone();
        let n = broken.len();
        broken[n / 2] ^= 1;
        assert!(unseal(&broken).is_err());
        let mut bad_tag = s.clone();
        bad_tag[n - 1] ^= 1;
        assert!(unseal(&bad_tag).is_err());
    }

    #[test]
    fn rs256_verifies_real_rsa_signature_and_rejects_tampering() {
        let msg = b"sayhand-m4-rs256-payload";
        let (n, e, sig) = crypto_bridge::rsa_generate_and_sign_test(msg).expect("ephemeral RSA-2048");
        assert!(rs256(&n, &e, msg, &sig));
        assert!(!rs256(&n, &e, b"sayhand-m4-rs256-tampered", &sig));
        let mut bad_sig = sig.clone();
        bad_sig[0] ^= 0x01;
        assert!(!rs256(&n, &e, msg, &bad_sig));
        assert!(!rs256(&[1u8; 64], &e, msg, &sig));
    }
}
