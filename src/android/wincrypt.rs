//! Android cryptographic primitives for SayHand (A3).
//! - `random` / `sha256` / `rs256` are backed by `ring`.
//! - `seal` / `unseal` are backed by `AndroidKeyStore` AES-256-GCM via `KeystoreHelper`.

use anyhow::{Context, Result, anyhow, bail};
use jni::objects::{Global, JByteArray, JClass, JValue};
use jni::{Env, JavaVM, jni_sig, jni_str};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents};
use std::sync::OnceLock;

struct KeystoreBridge {
    vm: JavaVM,
    helper_class: Global<JClass<'static>>,
}

// `JavaVM` and `Global<JClass>` are safe to share across threads in JNI.
unsafe impl Send for KeystoreBridge {}
unsafe impl Sync for KeystoreBridge {}

static BRIDGE: OnceLock<KeystoreBridge> = OnceLock::new();

pub fn init_keystore(env: &mut Env) -> Result<()> {
    if BRIDGE.get().is_some() {
        return Ok(());
    }
    let vm = env.get_java_vm()?;
    let cls = env
        .find_class(jni_str!("com/ufomaker/sayhand/KeystoreHelper"))
        .map_err(|e| {
            env.exception_clear();
            anyhow!("无法加载 KeystoreHelper 类: {e}")
        })?;
    let global_cls = env
        .new_global_ref(cls)
        .map_err(|e| anyhow!("无法创建 KeystoreHelper 全局引用: {e}"))?;
    let _ = BRIDGE.set(KeystoreBridge {
        vm,
        helper_class: global_cls,
    });
    Ok(())
}

pub fn keystore_ready() -> bool {
    BRIDGE.get().is_some()
}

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

fn call_keystore_bytes(method: &'static str, input: &[u8]) -> Result<Vec<u8>> {
    let bridge = BRIDGE
        .get()
        .context("Android Keystore 桥接尚未初始化")?;
    bridge
        .vm
        .attach_current_thread(|env| -> Result<Vec<u8>, jni::errors::Error> {
            let j_in = env.byte_array_from_slice(input)?;
            let ret = match method {
                "seal" => env.call_static_method(
                    &bridge.helper_class,
                    jni_str!("seal"),
                    jni_sig!("([B)[B"),
                    &[JValue::Object(&j_in)],
                ),
                _ => env.call_static_method(
                    &bridge.helper_class,
                    jni_str!("unseal"),
                    jni_sig!("([B)[B"),
                    &[JValue::Object(&j_in)],
                ),
            };
            let val = match ret {
                Ok(v) => v,
                Err(e) => {
                    env.exception_clear();
                    return Err(e);
                }
            };
            let obj = val.l()?;
            if obj.is_null() {
                return Err(jni::errors::Error::NullPtr("KeystoreHelper returned null"));
            }
            let arr = unsafe { JByteArray::from_raw(env, obj.into_raw()) };
            env.convert_byte_array(arr)
        })
        .map_err(|e| anyhow!("Android Keystore {method} 失败: {e}"))
}

pub fn seal(plain: &[u8]) -> Result<Vec<u8>> {
    call_keystore_bytes("seal", plain)
}

pub fn unseal(sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.is_empty() {
        bail!("待解密内容为空");
    }
    call_keystore_bytes("unseal", sealed)
}

fn call_keystore_slot_bytes(method: &'static str, slot: &str, input: &[u8]) -> Result<Vec<u8>> {
    let bridge = BRIDGE
        .get()
        .context("Android Keystore 桥接尚未初始化")?;
    let slot_owned = slot.to_string();
    bridge
        .vm
        .attach_current_thread(|env| -> Result<Vec<u8>, jni::errors::Error> {
            let j_slot = env.new_string(&slot_owned)?;
            let j_in = env.byte_array_from_slice(input)?;
            let ret = match method {
                "sealFor" => env.call_static_method(
                    &bridge.helper_class,
                    jni_str!("sealFor"),
                    jni_sig!("(Ljava/lang/String;[B)[B"),
                    &[JValue::Object(&j_slot), JValue::Object(&j_in)],
                ),
                _ => env.call_static_method(
                    &bridge.helper_class,
                    jni_str!("unsealFor"),
                    jni_sig!("(Ljava/lang/String;[B)[B"),
                    &[JValue::Object(&j_slot), JValue::Object(&j_in)],
                ),
            };
            let val = match ret {
                Ok(v) => v,
                Err(e) => {
                    env.exception_clear();
                    return Err(e);
                }
            };
            let obj = val.l()?;
            if obj.is_null() {
                return Err(jni::errors::Error::NullPtr("KeystoreHelper returned null"));
            }
            let arr = unsafe { JByteArray::from_raw(env, obj.into_raw()) };
            env.convert_byte_array(arr)
        })
        .map_err(|e| anyhow!("Android Keystore {method}({slot}) 失败: {e}"))
}

pub fn seal_slot(slot: &str, plain: &[u8]) -> Result<Vec<u8>> {
    call_keystore_slot_bytes("sealFor", slot, plain)
}

pub fn unseal_slot(slot: &str, sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.is_empty() {
        bail!("待解密内容为空");
    }
    call_keystore_slot_bytes("unsealFor", slot, sealed)
}
