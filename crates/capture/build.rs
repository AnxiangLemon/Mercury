use std::path::PathBuf;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_embedded_windivert)");
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let drv_dir = manifest_dir.join("../../drv");
    let dll = drv_dir.join("WinDivert.dll");
    let sys = drv_dir.join("WinDivert64.sys");
    println!("cargo:rerun-if-changed={}", dll.display());
    println!("cargo:rerun-if-changed={}", sys.display());
    if dll.is_file() && sys.is_file() {
        println!("cargo:rustc-cfg=has_embedded_windivert");
    }
}
