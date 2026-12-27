//! Embeds the app icon (and version info) into the Windows executable, so
//! Explorer, shortcuts and the taskbar show it. Nothing to do elsewhere: on
//! Linux the icon comes from the desktop entry and the window icon set at
//! startup.

fn main() {
    println!("cargo:rerun-if-changed=assets/icon/hoodedlay.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon/hoodedlay.ico");
        res.set("ProductName", "hoodedlay");
        res.set("FileDescription", "hoodedlay: Path of Exile 2 companion");
        if let Err(e) = res.compile() {
            // A missing resource compiler shouldn't break the build; the exe
            // just won't have an icon.
            println!("cargo:warning=couldn't embed the Windows icon: {e}");
        }
    }
}
