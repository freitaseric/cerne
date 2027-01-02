//! Programs need their own memory layout.
fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    for arg in [&format!("-T{dir}/../../user/linker.ld"), "-zmax-page-size=0x1000", "-znorelro", "-s"] {
        println!("cargo:rustc-link-arg-bins={arg}");
    }
    println!("cargo:rerun-if-changed=build.rs");
}
