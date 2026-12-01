fn main() {
    println!("cargo:rerun-if-changed=../../../packaging/kumo/kumo.ico");
    // libwebrtc's macOS code is in Objective-C categories the linker drops without -ObjC
    // (see kumo-daily's build.rs).
    if std::env::var_os("CARGO_FEATURE_CALLS").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos")
    {
        println!("cargo:rustc-link-arg-bins=-ObjC");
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
