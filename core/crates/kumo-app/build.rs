fn main() {
    println!("cargo:rerun-if-changed=../../../packaging/kumo/kumo.ico");
    // libwebrtc's macOS code is in Objective-C categories the linker drops without -ObjC
    // (see kumo-daily's build.rs).
    if std::env::var_os("CARGO_FEATURE_CALLS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rustc-link-arg-bins=-ObjC");
    }
    // webrtc-sys compiles libwebrtc's screen-share portal code against GLib/GIO but leaves
    // linking them to the program.
    if std::env::var_os("CARGO_FEATURE_CALLS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        for lib in ["gio-2.0", "gobject-2.0", "glib-2.0"] {
            println!("cargo:rustc-link-lib=dylib={lib}");
        }
    }
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../../packaging/kumo/kumo.ico")
            .set("ProductName", "Kumo")
            .set("FileDescription", "Kumo");
        res.compile().expect("Windows resources");
    }
}
