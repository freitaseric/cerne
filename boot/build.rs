fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("uefi") {
        // Otherwise strict firmware may refuse to run code we put into memory.
        println!("cargo:rustc-link-arg-bins=/nxcompat:no");
    }
}
