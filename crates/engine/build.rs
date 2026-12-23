use std::{env, fs, path::PathBuf};

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    // Keep the portable executable small enough for older updaters. The
    // original tables remain available to catalog tools and contributors.
    for name in ["layouts.json", "panels.json", "leds.tsv"] {
        let source = format!("../../devices/{name}");
        println!("cargo:rerun-if-changed={source}");
        let data = fs::read(source).unwrap();
        let packed = snap::raw::Encoder::new().compress_vec(&data).unwrap();
        fs::write(out.join(format!("{name}.snap")), packed).unwrap();
    }
}
