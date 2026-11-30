//! Windows: embeds the app icon and the version into trebuchet.exe (Explorer, taskbar, installer).

fn main() {
    println!("cargo:rerun-if-changed=assets/icon/trebuchet.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/trebuchet.ico")
            .set("ProductName", "Tot!Trebuchet")
            .set("FileDescription", "Trebuchet, launcher and server manager for Conan Exiles")
            .set("CompanyName", "totchinuko");
        // Cross builds from Linux use the MinGW tools; MSVC builds find rc.exe themselves.
        if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("gnu") && cfg!(not(windows)) {
            res.set_windres_path("x86_64-w64-mingw32-windres").set_ar_path("x86_64-w64-mingw32-ar");
        }
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
}
