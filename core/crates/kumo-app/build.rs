fn main() {
    println!("cargo:rerun-if-changed=../../../packaging/kumo/kumo.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../../packaging/kumo/kumo.ico")
            .set("ProductName", "Kumo")
            .set("FileDescription", "Kumo");
        res.compile().expect("Windows resources");
    }
}
