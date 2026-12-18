fn main() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../examples/rp235x");
    println!("cargo:rerun-if-changed={dir}/memory.x");
    println!("cargo:rustc-link-search={dir}");
    println!("cargo:rustc-link-arg-bins=--nmagic");
    println!("cargo:rustc-link-arg-bins=-Tlink.x");
    println!("cargo:rustc-link-arg-bins=-Tdefmt.x");
}
