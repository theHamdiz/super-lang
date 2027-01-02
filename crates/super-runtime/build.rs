fn main() {
    // What this is built for, which `cfg!` does not say: that is where the script runs.
    let target = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let unix = std::env::var_os("CARGO_CFG_UNIX").is_some();
    let mut build = cc::Build::new();
    // GCC 16 mixes up the constants that calls of a function pass on; see `cc_common_args`.
    build.flag_if_supported("-fno-ipa-bit-cp");
    build
        .file("src/gui_dispatch.c")
        .include("src")
        .define("SUPER_PROVIDER_API", Some("static"))
        .std("c11");
    if unix {
        build.define("_DEFAULT_SOURCE", None);
    }
    build.warnings(false).compile("super_gui_provider");
    println!("cargo:rerun-if-changed=src/gui_dispatch.c");
    println!("cargo:rerun-if-changed=src/gtk_provider.c");
    println!("cargo:rerun-if-changed=src/win32_provider.c");
    println!("cargo:rerun-if-changed=src/cocoa_provider.c");
    println!("cargo:rerun-if-changed=src/gui_doc.h");
    println!("cargo:rerun-if-changed=src/gui_provider.h");
    if target == "windows" {
        println!("cargo:rustc-link-lib=comctl32");
        println!("cargo:rustc-link-lib=gdi32");
        println!("cargo:rustc-link-lib=user32");
    }
    if target == "macos" {
        println!("cargo:rustc-link-lib=framework=AppKit");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!("cargo:rustc-link-lib=framework=CoreGraphics");
    }
}
