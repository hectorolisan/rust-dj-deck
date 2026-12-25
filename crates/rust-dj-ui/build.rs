fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    // ONNX Runtime needs `__isPlatformVersionAtLeast`, and the one of Rust is lost with LTO: take the one of clang.
    if os == "macos" {
        println!("cargo:rustc-link-arg-bins=-fapple-link-rtlib");
    }
    // Explorer, the Start menu and the taskbar read the icon and the name from the .exe.
    if os == "windows" {
        winresource::WindowsResource::new()
            .set_icon("assets/icon.ico")
            .set("ProductName", "Rust DJ Deck")
            .set("FileDescription", "Rust DJ Deck")
            .compile()
            .expect("the icon goes into the .exe");
    }
}
