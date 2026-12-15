use tokonomi_cli::release::{Signature, SignedRelease, package};
use tokonomi_core::model::sha256_hex;

pub(crate) const PLATFORMS: [&str; 5] = [
    "macos-arm64",
    "macos-x64",
    "linux-arm64",
    "linux-x64",
    "windows-x64",
];
pub(crate) const COMMIT: &str = "feedface0123456789abcdef0123456789abcdef";

// This records the bytes presented to the signing boundary without a private key.
pub(crate) struct TestSigner(pub &'static str);
impl Signature for TestSigner {
    fn sign(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        if self.0.is_empty() {
            return Err("signing unavailable".into());
        }
        Ok(sha256_hex(&[self.0.as_bytes(), bytes].concat()).into_bytes())
    }
    fn verify(&self, bytes: &[u8], signature: &[u8]) -> bool {
        self.sign(bytes).is_ok_and(|s| s == signature)
    }
}

pub(crate) fn candidate(label: &str) -> Result<SignedRelease, String> {
    package(
        label,
        COMMIT,
        &PLATFORMS.map(|p| (p, p.as_bytes())),
        &TestSigner("trusted"),
    )
}
