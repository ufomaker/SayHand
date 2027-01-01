//! Safe Rust bindings over `src/macos/crypto_bridge.m` (Keychain, CommonCrypto, Security.framework,
//! POSIX `flock`, and macOS `SCDynamicStoreCopyProxies`).

use std::ffi::{CString, c_char};
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;

unsafe extern "C" {
    pub fn sh_random_bytes(buf: *mut u8, len: usize) -> bool;
    pub fn sh_sha256(data: *const u8, len: usize, out: *mut u8);
    pub fn sh_rs256_verify(
        mod_bytes: *const u8,
        mod_len: usize,
        exp_bytes: *const u8,
        exp_len: usize,
        data: *const u8,
        data_len: usize,
        sig: *const u8,
        sig_len: usize,
    ) -> bool;
    pub fn sh_rsa_generate_and_sign_test(
        data: *const u8,
        data_len: usize,
        out_mod: *mut *mut u8,
        out_mod_len: *mut usize,
        out_exp: *mut *mut u8,
        out_exp_len: *mut usize,
        out_sig: *mut *mut u8,
        out_sig_len: *mut usize,
    ) -> bool;
    pub fn sh_keychain_seal(
        service: *const c_char,
        ephemeral: bool,
        plain: *const u8,
        plain_len: usize,
        out_buf: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    pub fn sh_keychain_unseal(
        service: *const c_char,
        ephemeral: bool,
        sealed: *const u8,
        sealed_len: usize,
        out_buf: *mut *mut u8,
        out_len: *mut usize,
    ) -> i32;
    pub fn sh_keychain_delete(service: *const c_char) -> bool;
    pub fn sh_keychain_roundtrip_probe(service: *const c_char) -> i32;
    pub fn sh_crypto_free(buf: *mut u8, len: usize);
    pub fn sh_flock_try(fd: i32, exclusive: bool) -> i32;
    pub fn sh_system_proxy_copy(
        server_buf: *mut c_char,
        server_cap: usize,
        bypass_buf: *mut c_char,
        bypass_cap: usize,
    ) -> bool;
    pub fn sh_network_online() -> bool;
    pub fn sh_locale_is_chinese() -> bool;
}

/// Non-blocking POSIX `flock`. Returns `Ok(true)` if acquired, `Ok(false)` if held by another opener.
pub fn try_flock(file: &File, exclusive: bool) -> io::Result<bool> {
    match unsafe { sh_flock_try(file.as_raw_fd(), exclusive) } {
        1 => Ok(true),
        0 => Ok(false),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Read the active macOS system HTTP/HTTPS proxy from `SCDynamicStoreCopyProxies`.
/// Returns `(server, bypass)` in SayHand's `http=host:port;https=host:port` / `a;b;<local>` format.
pub fn system_proxy() -> Option<(String, String)> {
    let mut server = vec![0 as c_char; 1024];
    let mut bypass = vec![0 as c_char; 4096];
    let ok = unsafe { sh_system_proxy_copy(server.as_mut_ptr(), server.len(), bypass.as_mut_ptr(), bypass.len()) };
    if !ok {
        return None;
    }
    let s = crate::macos::bridge::cbuf_to_string(&server);
    if s.is_empty() {
        return None;
    }
    let b = crate::macos::bridge::cbuf_to_string(&bypass);
    Some((s, b))
}

/// Check macOS network path satisfaction via `NWPathMonitor`.
pub fn network_online() -> bool {
    unsafe { sh_network_online() }
}

/// Return true if macOS preferred language starts with `zh`.
pub fn locale_is_chinese() -> bool {
    unsafe { sh_locale_is_chinese() }
}

#[allow(dead_code)]
pub fn keychain_roundtrip_probe(service: &str) -> Result<(), i32> {
    let c = CString::new(service).map_err(|_| -50)?;
    let st = unsafe { sh_keychain_roundtrip_probe(c.as_ptr()) };
    if st == 0 { Ok(()) } else { Err(st) }
}

#[allow(dead_code)]
pub fn keychain_delete(service: &str) -> bool {
    CString::new(service).is_ok_and(|c| unsafe { sh_keychain_delete(c.as_ptr()) })
}

/// Generate an ephemeral RSA-2048 keypair and sign `data` with RS256 (PKCS#1 v1.5 + SHA-256).
/// Returns `(modulus, exponent, signature)` for live OAuth/JWKS tests.
#[allow(dead_code)]
pub fn rsa_generate_and_sign_test(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>, Vec<u8>)> {
    let (mut m, mut e, mut s) = (std::ptr::null_mut(), std::ptr::null_mut(), std::ptr::null_mut());
    let (mut ml, mut el, mut sl) = (0usize, 0usize, 0usize);
    let ok = unsafe {
        sh_rsa_generate_and_sign_test(data.as_ptr(), data.len(), &mut m, &mut ml, &mut e, &mut el, &mut s, &mut sl)
    };
    if !ok {
        return None;
    }
    unsafe {
        let mv = std::slice::from_raw_parts(m, ml).to_vec();
        let ev = std::slice::from_raw_parts(e, el).to_vec();
        let sv = std::slice::from_raw_parts(s, sl).to_vec();
        sh_crypto_free(m, ml);
        sh_crypto_free(e, el);
        sh_crypto_free(s, sl);
        Some((mv, ev, sv))
    }
}
