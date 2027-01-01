//! On Cerne, programs need their own memory layout.
fn main() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("none") {
        let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
        for arg in [&format!("-T{dir}/../../user/linker.ld"), "-zmax-page-size=0x1000", "-znorelro", "-s"] {
            println!("cargo:rustc-link-arg-bins={arg}");
        }
    }
    println!("cargo:rerun-if-changed=build.rs");
}
