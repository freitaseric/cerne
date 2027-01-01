fn main() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    println!("cargo:rustc-link-arg-bins=-T{dir}/linker.ld");
    println!("cargo:rustc-link-arg-bins=-zmax-page-size=0x1000");
    // There is no dynamic linker that could make use of RELRO segments.
    println!("cargo:rustc-link-arg-bins=-znorelro");
    // Programs are kept in memory: leave out symbols.
    println!("cargo:rustc-link-arg-bins=-s");
    println!("cargo:rerun-if-changed=linker.ld");
}
