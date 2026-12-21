//! Embeds the app icon in the Windows executable, and the name Windows shows
//! for it, such as in Task Manager. GPUI loads icon resource 1 for the
//! window, the taskbar and Alt+Tab.

fn main() {
    println!("cargo:rerun-if-changed=resources/blockout.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        winresource::WindowsResource::new()
            .set_icon("resources/blockout.ico")
            .set("ProductName", "Blockout")
            .set("FileDescription", "Blockout")
            .compile()
            .expect("embed the app icon");
    }
}
