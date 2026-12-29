//! Cargo build script for `optikos-ffi` that generates the C/C++ header `include/optikos.h`.
//!
//! Invokes `cbindgen` using `cbindgen.toml` whenever the FFI source files or configuration
//! change, emitting non-fatal `cargo:warning` diagnostics if directory creation, config
//! loading, or header generation fails so that pure Rust builds are not blocked.

use std::env;
use std::fs;
use std::path::PathBuf;

/// Runs `cbindgen` during the Cargo build to produce `include/optikos.h`.
///
/// Registers `cargo:rerun-if-changed` directives for `src/lib.rs`, `src/types.rs`,
/// `src/error.rs`, and `cbindgen.toml`, ensures the `include/` output directory exists,
/// loads `cbindgen.toml`, and writes the generated C/C++ bindings to `include/optikos.h`.
///
/// Any failure while creating the directory, reading `cbindgen.toml`, or running
/// `cbindgen` is reported via `cargo:warning` and returns early instead of panicking.
///
/// # Panics
/// - Panics if the `CARGO_MANIFEST_DIR` environment variable is not set by Cargo.
fn main() {
    let crate_dir = PathBuf::from(
        env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR must be set by Cargo"),
    );

    println!("cargo:rerun-if-changed=src/lib.rs");
    println!("cargo:rerun-if-changed=src/types.rs");
    println!("cargo:rerun-if-changed=src/error.rs");
    println!("cargo:rerun-if-changed=cbindgen.toml");

    let include_dir = crate_dir.join("include");
    if let Err(err) = fs::create_dir_all(&include_dir) {
        println!("cargo:warning=failed to create include directory: {err}");
        return;
    }

    let config_path = crate_dir.join("cbindgen.toml");
    let config = match cbindgen::Config::from_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => {
            println!("cargo:warning=failed to read cbindgen.toml: {err}");
            return;
        }
    };

    let output_header = include_dir.join("optikos.h");
    match cbindgen::Builder::new()
        .with_crate(&crate_dir)
        .with_config(config)
        .generate()
    {
        Ok(bindings) => {
            bindings.write_to_file(&output_header);
        }
        Err(err) => {
            println!("cargo:warning=cbindgen failed to generate optikos.h: {err}");
        }
    }
}