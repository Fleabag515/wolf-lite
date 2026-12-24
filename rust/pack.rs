// Part of the build of wl-demo and wolf-shell: packs pages and scripts for the program.
// Lines that are only a comment, and what lines are indented with, are left out; then the
// rest is compressed. wl_demo::Packed unpacks it, or the web engine does.

use std::io::Write;
use std::path::Path;

pub fn pack(files: &[&str]) {
    println!("cargo:rerun-if-changed=../pack.rs");
    let out = std::env::var("OUT_DIR").unwrap();
    for file in files {
        println!("cargo:rerun-if-changed={file}");
        let text = std::fs::read_to_string(file).unwrap_or_else(|e| panic!("{file}: {e}"));
        let script = file.ends_with(".js") || file.ends_with(".html");
        let lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !(script && l.starts_with("//")));
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        for l in lines {
            writeln!(gz, "{l}").unwrap();
        }
        let name = Path::new(file).file_name().unwrap().to_string_lossy();
        std::fs::write(Path::new(&out).join(format!("{name}.gz")), gz.finish().unwrap()).unwrap();
    }
}
