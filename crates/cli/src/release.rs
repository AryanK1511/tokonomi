//! Native release selection and installation.
//! Behavior: spec/release.md

mod archive;
mod catalog;
mod client;
pub mod installation;
mod manifest;
mod purge;
mod services;
mod trust;
pub(crate) use client::maintenance;
pub mod publication;
pub use archive::{filename, verify_archive_paths};
pub use catalog::{Release, installer_target, listing, reserve_candidate, select};
pub use manifest::{Package, Signature, SignedRelease, package, verify_package};
pub use manifest::{binary_name, metadata_name};
pub use trust::Trusted;

pub const PLATFORMS: [&str; 5] = [
    "macos-arm64",
    "macos-x64",
    "linux-arm64",
    "linux-x64",
    "windows-x64",
];

fn platform() -> Result<&'static str, String> {
    let arch = match std::env::consts::ARCH {
        "aarch64" => "arm64",
        "x86_64" => "x64",
        other => other,
    };
    let target = format!("{}-{arch}", std::env::consts::OS);
    PLATFORMS
        .into_iter()
        .find(|p| *p == target)
        .ok_or_else(|| format!("unsupported platform: {target}"))
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}
