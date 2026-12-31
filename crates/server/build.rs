fn main() {
    // The interface is embedded in the program; the folder must exist even before it is built.
    std::fs::create_dir_all("../../frontend/dist").ok();
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=../../frontend/dist");
}
