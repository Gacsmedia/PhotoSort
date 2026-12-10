//! Puts the PhotoSort icon into the exe (Explorer, taskbar, Alt+Tab).
//! assets/icon.res is made from assets/icon.ico with: rc /fo icon.res icon.rc

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.res");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        println!("cargo:rustc-link-arg-bins={dir}/assets/icon.res");
    }
}
