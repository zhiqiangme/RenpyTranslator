fn main() {
    println!("cargo:rerun-if-env-changed=RENPY_TRANSLATOR_VERSION");
    println!("cargo:rerun-if-changed=../../packaging/version.txt");
    tauri_build::build()
}
