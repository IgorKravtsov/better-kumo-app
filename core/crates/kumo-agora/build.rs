//! libwebrtc's macOS/iOS code lives in Objective-C categories inside a static library; the
//! linker drops them unless told `-ObjC` (else: "unrecognized selector … stringForStdString").
//! Link arguments only apply to this package's own tests and examples: a binary that enables
//! `media` (kumo-app) needs the same line in its build script.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if std::env::var_os("CARGO_FEATURE_MEDIA").is_some()
        && (target_os == "macos" || target_os == "ios")
    {
        println!("cargo:rustc-link-arg=-ObjC");
    }
}
