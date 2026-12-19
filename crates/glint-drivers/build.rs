fn main() {
    // The data files are embedded, so a new one must trigger a rebuild.
    println!("cargo:rerun-if-changed=../../devices");
}
