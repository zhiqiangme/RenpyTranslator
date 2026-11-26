use std::fs;
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-env-changed=RENPY_TRANSLATOR_VERSION");
    println!("cargo:rerun-if-changed=../../../../packaging/version.txt");

    let version = std::env::var("RENPY_TRANSLATOR_VERSION")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let path = Path::new("../../../../packaging/version.txt");
            fs::read_to_string(path).ok().map(|s| s.trim().to_string())
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string());

    println!("cargo:rustc-env=RENPY_TRANSLATOR_VERSION={version}");
}
