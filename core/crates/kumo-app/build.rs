fn main() {
    println!("cargo:rerun-if-changed=../../../packaging/kumo/kumo.ico");
    // libwebrtc's macOS code is in Objective-C categories the linker drops without -ObjC
    // (see webrtc-engine-libwebrtc's build.rs).
    if std::env::var_os("CARGO_FEATURE_CALLS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rustc-link-arg-bins=-ObjC");
    }
    // webrtc-sys compiles libwebrtc's screen-share portal code against GLib/GIO but leaves
    // linking them to the program. As link arguments they come after libwebrtc on the command
    // line; as `rustc-link-lib` they would come before it and `--as-needed` would drop them.
    if std::env::var_os("CARGO_FEATURE_CALLS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("linux")
    {
        println!("cargo:rustc-link-arg-bins=-Wl,--push-state,--no-as-needed");
        for lib in ["gio-2.0", "gobject-2.0", "glib-2.0"] {
            println!("cargo:rustc-link-arg-bins=-l{lib}");
        }
        println!("cargo:rustc-link-arg-bins=-Wl,--pop-state");
    }
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../../packaging/kumo/kumo.ico")
            // Task Manager and "Open with" show these: the app's name (main.rs APP_NAME).
            .set("ProductName", "Better Kumo Desktop")
            .set("FileDescription", "Better Kumo Desktop");
        res.compile().expect("Windows resources");
    }
}
