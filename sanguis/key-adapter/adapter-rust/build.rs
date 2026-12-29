//! Link `sanguis-key-adapter` against the Blood-built `libsanguiskeyadapter.so`.
//!
//! std-only build script: adds `-L <key-adapter/blood-key>`,
//! `-lsanguiskeyadapter`, and an absolute rpath so the binary and `cargo test`
//! find the .so without LD_LIBRARY_PATH.

use std::path::PathBuf;

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let libdir = manifest
        .parent()
        .expect("adapter-rust must live under sanguis/key-adapter")
        .join("blood-key");
    let so = libdir.join("libsanguiskeyadapter.so");
    println!("cargo:rerun-if-changed={}", so.display());
    if !so.exists() {
        panic!(
            "libsanguiskeyadapter.so not found at {}; build the Blood cdylib first:\n  \
             (cd {} && blood build sanguis_key_adapter.sanguis_abi_version --emit cdylib \
             --emit-header sanguis_key_adapter.h -o libsanguiskeyadapter.so)",
            so.display(),
            libdir.display()
        );
    }
    println!("cargo:rustc-link-search=native={}", libdir.display());
    println!("cargo:rustc-link-lib=dylib=sanguiskeyadapter");
    println!("cargo:rustc-link-arg=-Wl,-rpath,{}", libdir.display());
}
