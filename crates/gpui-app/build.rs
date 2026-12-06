fn main() {
    println!("cargo:rerun-if-changed=assets/logo/tbl.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // GPUI loads icon resource 1 for its native window class.
        winresource::WindowsResource::new()
            .set_icon("assets/logo/tbl.ico")
            .set("ProductName", "TheBoysLauncher")
            .set("FileDescription", "TheBoysLauncher")
            .compile()
            .expect("embed TBL icon (Windows SDK rc.exe or MinGW windres required)");
    }
}
