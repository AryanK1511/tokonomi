//! Public key pinned at build time. Only the release builder has signing material.
use super::Signature;
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};

#[derive(Debug)]
pub struct Trusted;
impl Signature for Trusted {
    fn sign(&self, _: &[u8]) -> Result<Vec<u8>, String> {
        Err("signing requires the release environment".into())
    }
    fn verify(&self, bytes: &[u8], sig: &[u8]) -> bool {
        let key = include_str!("../../../../scripts/release/public-key.b64").trim();
        STANDARD.decode(key).is_ok_and(|der| {
            UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, der)
                .verify(bytes, sig)
                .is_ok()
        })
    }
}
