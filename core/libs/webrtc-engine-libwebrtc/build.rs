//! libwebrtc's macOS/iOS code lives in Objective-C categories inside a static library; the
//! linker drops them unless told `-ObjC` (else: "unrecognized selector … stringForStdString").
//! Link arguments only apply to this package's own tests and examples: a binary that uses this
//! engine needs the same line in its own build script.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os == "macos" || target_os == "ios" {
        println!("cargo:rustc-link-arg=-ObjC");
    }
}
