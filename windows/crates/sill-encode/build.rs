//! Builds the oneVPL shim (`vpl/sill_vpl.c`) on Windows: C against the vendored API headers only;
//! libvpl.dll itself is loaded at run time.
fn main() {
    println!("cargo:rerun-if-changed=vpl/sill_vpl.c");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    cc::Build::new().file("vpl/sill_vpl.c").include("vpl/api").warnings(false).compile("sill_vpl");
    println!("cargo:rustc-link-lib=d3d11");
    println!("cargo:rustc-link-lib=dxguid");
}
