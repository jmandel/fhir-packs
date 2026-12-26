//! Gives the program a digest of the source that it is built from: every file of the library, its resources, and the
//! versions of what it depends on. What one version has worked out and put into a file is then never used by another one
//! (see `src/package/prepared.rs`), and nobody has to remember which code that depends on.

use std::path::{Path, PathBuf};

/// Folders, and files beside them. `src/bin` has programs that use the library, and cannot change what it does.
const ALL: [&str; 5] = ["src", "resources", "build.rs", "Cargo.toml", "Cargo.lock"];
const PROGRAMS: &str = "src/bin";

/// All files of the library, sorted, with their names from the root.
pub fn files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut all = Vec::new();
    ALL.iter().for_each(|name| add(name.to_string(), root.join(name), false, &mut all));
    all.sort();
    all
}

fn add(name: String, path: PathBuf, programs: bool, all: &mut Vec<(String, PathBuf)>) {
    if path.is_file() {
        all.push((name, path));
    } else if (programs || name != PROGRAMS) && path.is_dir() {
        for entry in std::fs::read_dir(&path).expect("can be read") {
            let entry = entry.expect("can be read");
            add(format!("{name}/{}", entry.file_name().to_string_lossy()), entry.path(), programs, all);
        }
    }
}

/// The digest of the library.
pub fn digest(root: &Path) -> u128 {
    digest_of(files(root))
}

/// The digest of the library and of the programs.
pub fn digest_with_programs(root: &Path) -> u128 {
    let mut all = files(root);
    add(PROGRAMS.into(), root.join(PROGRAMS), true, &mut all);
    all.sort();
    digest_of(all)
}

/// FNV-1a over the name, the length and the content of each file.
fn digest_of(files: Vec<(String, PathBuf)>) -> u128 {
    let mut digest: u128 = 0x6c62272e07bb014262b821756295c58d;
    for (name, path) in files {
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
    // `validate version` says it, and tools/built_from.sh compares it with a checkout.
    println!("cargo::rustc-env=PROGRAM_DIGEST={:032x}", digest_with_programs(Path::new(&root)));
    // Cargo says only on which profile this one is based. Its own name is that of the folder that has `build`.
    let out = std::env::var("OUT_DIR").unwrap_or_default();
    let before: Vec<&str> = out.split(['/', '\\']).collect();
    let profile = before.iter().rposition(|p| *p == "build").and_then(|i| before.get(i.checked_sub(1)?)).unwrap_or(&"unknown");
    println!("cargo::rustc-env=PROGRAM_PROFILE={profile}");
}
