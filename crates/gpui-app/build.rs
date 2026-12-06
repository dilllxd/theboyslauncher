fn main() {
    println!("cargo:rerun-if-changed=assets/logo/tbl.ico");
    println!("cargo:rerun-if-changed=app.manifest");
    println!("cargo:rerun-if-env-changed=TBL_RELEASE_VERSION");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let version = std::env::var("TBL_RELEASE_VERSION")
            .unwrap_or_else(|_| env!("CARGO_PKG_VERSION").into());
        // GPUI loads icon resource 1 for its native window class.
        winresource::WindowsResource::new()
            .set_icon("assets/logo/tbl.ico")
            .set_manifest_file("app.manifest")
            .set("FileVersion", &version)
            .set("ProductVersion", &version)
            .set("ProductName", "TheBoysLauncher")
            .set("FileDescription", "TheBoysLauncher")
            .compile()
            .expect("embed TBL icon (Windows SDK rc.exe or MinGW windres required)");
    }
}
