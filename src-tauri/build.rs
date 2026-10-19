fn main() {
    // keep cargo rebuilds in sync when logo-derived icons change
    println!("cargo:rerun-if-changed=app-icon.svg");
    println!("cargo:rerun-if-changed=app-icon.png");
    println!("cargo:rerun-if-changed=icons/icon.png");
    // tauri-build embeds this as the exe icon (resource 32512) but emits no
    // rerun directive of its own, so a regenerated .ico would otherwise not
    // reach an incremental build.
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.icns");
    println!("cargo:rerun-if-changed=icons/128x128.png");
    tauri_build::build()
}
