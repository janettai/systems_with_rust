// Compile the C library and link it into this crate.
fn main() {
    cc::Build::new().file("csrc/stats.c").warnings(true).compile("stats");
    println!("cargo:rerun-if-changed=csrc/stats.c");
    println!("cargo:rerun-if-changed=csrc/stats.h");
}
