fn main() {
    for icon in [
        "icons/icon.ico",
        "icons/icon.png",
        "icons/128x128.png",
        "icons/32x32.png",
    ] {
        println!("cargo:rerun-if-changed={icon}");
    }
    tauri_build::build()
}
