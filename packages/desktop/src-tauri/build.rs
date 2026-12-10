fn main() {
    println!("cargo:rerun-if-changed=tauri.linux.conf.json");
    println!("cargo:rerun-if-changed=tauri.macos.conf.json");
    tauri_build::build()
}
