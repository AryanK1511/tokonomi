use std::env;
use std::path::PathBuf;
use std::process;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(tokonomi_has_web_dist)");

    let manifest_dir = match env::var_os("CARGO_MANIFEST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => process::exit(1),
    };

    let web_dist = manifest_dir.join("../../web/dist");
    println!("cargo:rerun-if-changed={}", web_dist.display());
    println!(
        "cargo:rerun-if-changed={}",
        web_dist.join("index.html").display()
    );

    if web_dist.join("index.html").is_file() {
        println!("cargo:rustc-cfg=tokonomi_has_web_dist");
    }
}
