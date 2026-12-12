use std::env;
use std::fs;
use std::path::PathBuf;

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