fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // ONNX Runtime needs `__isPlatformVersionAtLeast`, and the one of Rust is lost with LTO: take the one of clang.
    if std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "macos") {
        println!("cargo:rustc-link-arg-bins=-fapple-link-rtlib");
    }
}
