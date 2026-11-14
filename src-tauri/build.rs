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
    // The app's version is tauri.conf.json's - what releases bump and the updater
    // checks. Cargo.toml's stays 0.1.0, so everything that reports a version
    // reads APP_VERSION, never CARGO_PKG_VERSION.
    println!("cargo:rerun-if-changed=tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string("tauri.conf.json").expect("read tauri.conf.json"),
    )
    .expect("parse tauri.conf.json");
    let version = conf["version"]
        .as_str()
        .expect("tauri.conf.json has a version");
    println!("cargo:rustc-env=APP_VERSION={version}");
    tauri_build::build()
}
