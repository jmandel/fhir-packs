//! Gives the program a digest of the source that it is built from: every file of the library, its resources, and the
//! versions of what it depends on. What one version has worked out and put into a file is then never used by another one
//! (see `src/package/prepared.rs`), and nobody has to remember which code that depends on.

use std::path::{Path, PathBuf};

/// Folders, and files beside them. `src/bin` has programs that use the library, and cannot change what it does.
const ALL: [&str; 5] = ["src", "resources", "build.rs", "Cargo.toml", "Cargo.lock"];
const PROGRAMS: &str = "src/bin";

/// All files of the library, sorted, with their names from the root.
pub fn files(root: &Path) -> Vec<(String, PathBuf)> {
    fn add(name: String, path: PathBuf, all: &mut Vec<(String, PathBuf)>) {
        if path.is_file() {
            all.push((name, path));
        } else if name != PROGRAMS && path.is_dir() {
            for entry in std::fs::read_dir(&path).expect("can be read") {
                let entry = entry.expect("can be read");
                add(format!("{name}/{}", entry.file_name().to_string_lossy()), entry.path(), all);
            }
        }
    }
    let mut all = Vec::new();
    ALL.iter().for_each(|name| add(name.to_string(), root.join(name), &mut all));
    all.sort();
    all
}

/// FNV-1a over the name, the length and the content of each file.
pub fn digest(root: &Path) -> u128 {
    let mut digest: u128 = 0x6c62272e07bb014262b821756295c58d;
    for (name, path) in files(root) {
        let data = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        for byte in name.bytes().chain((data.len() as u64).to_le_bytes()).chain(data) {
            digest = (digest ^ u128::from(byte)).wrapping_mul(0x0000000001000000000000000000013B);
        }
    }
    digest
}

fn main() {
    let root = std::env::var("CARGO_MANIFEST_DIR").expect("cargo says it");
    for name in ALL.iter().filter(|name| Path::new(&root).join(name).exists()) {
        println!("cargo::rerun-if-changed={name}");
    }
    println!("cargo::rustc-env=SOURCE_DIGEST={:032x}", digest(Path::new(&root)));
}
