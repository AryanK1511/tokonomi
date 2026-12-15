fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_dashboard)");
    println!("cargo:rerun-if-changed=../../web/dist");
    if std::path::Path::new("../../web/dist/index.html").is_file() {
        println!("cargo:rustc-cfg=has_dashboard");
    }
}
