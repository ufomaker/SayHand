//! Android cryptographic primitives for SayHand (A0).
//! - `random` / `sha256` / `rs256` are backed by `ring` (pure Rust + BoringSSL-derived crypto already in `Cargo.lock`).
//! - `seal` / `unseal` intentionally return an error in A0 until Android Keystore integration lands in A3.

use anyhow::{Result, bail};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};

pub fn random<const N: usize>() -> [u8; N] {
    let mut b = [0u8; N];
    SystemRandom::new()
        .fill(&mut b)
        .expect("Android SystemRandom failed");
    b
}

pub fn sha256(data: &[u8]) -> [u8; 32] {
    let d = digest(&SHA256, data);
    let mut out = [0u8; 32];
    out.copy_from_slice(d.as_ref());
    out
}

pub fn rs256(modulus: &[u8], exponent: &[u8], data: &[u8], sig: &[u8]) -> bool {
    if modulus.len() < 256 || exponent.is_empty() || exponent.len() > 8 {
        return false;
    }
    let pk = RsaPublicKeyComponents { n: modulus, e: exponent };
    pk.verify(&RSA_PKCS1_2048_8192_SHA256, data, sig).is_ok()
}

pub fn seal(_plain: &[u8]) -> Result<Vec<u8>> {
    bail!("Android Keystore seal not implemented in A0 (planned in A3)")
}

pub fn unseal(_sealed: &[u8]) -> Result<Vec<u8>> {
    bail!("Android Keystore unseal not implemented in A0 (planned in A3)")
}
