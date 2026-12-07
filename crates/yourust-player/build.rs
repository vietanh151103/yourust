use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let mpv_dev_dir = manifest_dir
        .join("..")
        .join("..")
        .join("bin")
        .join("mpv-dev");
    if mpv_dev_dir.exists() {
        println!("cargo:rustc-link-search=native={}", mpv_dev_dir.display());
    }
    println!("cargo:rerun-if-changed=../../bin/mpv-dev");
}
