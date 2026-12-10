use std::env;
use std::fs;
use std::path::PathBuf;
use std::process;

fn main() {
    let manifest_dir = match env::var_os("CARGO_MANIFEST_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => process::exit(1),
    };
    let out_dir = match env::var_os("OUT_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => process::exit(1),
    };

    let web_dist = manifest_dir.join("../../web/dist");
    println!("cargo:rerun-if-changed={}", web_dist.display());
    println!(
        "cargo:rerun-if-changed={}",
        web_dist.join("index.html").display()
    );

    let generated = if web_dist.join("index.html").is_file() {
        let resolved = web_dist.canonicalize().unwrap_or(web_dist);
        let folder_literal = format!("{:?}", resolved.to_string_lossy());
        format!(
            "#[derive(rust_embed::Embed)]\n\
             #[folder = {folder_literal}]\n\
             struct DistEmbed;\n\n\
             impl AssetSource for EmbeddedAssets {{\n\
                 fn get(&self, path: &str) -> Option<RawAsset> {{\n\
                     DistEmbed::get(path).map(|file| RawAsset {{\n\
                         bytes: file.data,\n\
                         sha256: file.metadata.sha256_hash(),\n\
                     }})\n\
                 }}\n\
             }}\n"
        )
    } else {
        "impl AssetSource for EmbeddedAssets {\n\
             fn get(&self, _path: &str) -> Option<RawAsset> {\n\
                 None\n\
             }\n\
         }\n"
        .to_owned()
    };

    if fs::write(out_dir.join("dist_embed.rs"), generated).is_err() {
        process::exit(1);
    }
}
