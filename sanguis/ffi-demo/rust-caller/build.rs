//! Link `sanguis-rust-caller` against the Blood-built `libsanguisvt.so`.
//!
//! std-only build script: adds `-L <ffi-demo/blood-vt-ffi>`, `-lsanguisvt`,
//! and an absolute rpath so the binary and `cargo test` find the .so without
//! LD_LIBRARY_PATH.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let libdir = manifest
        .parent()
        .expect("rust-caller must live under sanguis/ffi-demo")
        .join("blood-vt-ffi");
    let so = libdir.join("libsanguisvt.so");
    println!("cargo:rerun-if-changed={}", so.display());
    if !so.exists() {
        panic!(
            "libsanguisvt.so not found at {}; build the Blood cdylib first:\n  \
             (cd {} && blood build blood_vt_ffi.sanguis_abi_version --emit cdylib \
             --emit-header sanguis_vt.h -o libsanguisvt.so)",
            so.display(),
            libdir.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", libdir.display());
    println!("cargo:rustc-link-lib=dylib=sanguisvt");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", libdir.display());
}
