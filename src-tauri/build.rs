fn main() {
    // keep cargo rebuilds in sync when logo-derived icons change
    println!("cargo:rerun-if-changed=app-icon.svg");
    println!("cargo:rerun-if-changed=app-icon.png");
    println!("cargo:rerun-if-changed=icons/icon.png");
    println!("cargo:rerun-if-changed=icons/icon.icns");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    tauri_build::build()
}
