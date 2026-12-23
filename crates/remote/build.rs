use std::fs;
use std::path::{Path, PathBuf};

const PART_OF_THE_HOST: [&str; 9] = [
    "core",
    "engine",
    "harness-acp",
    "harness-claude",
    "harness-codex",
    "harness-replay",
    "json-rpc",
    "mcp",
    "remote",
];

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0100_0000_01b3;

fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            sources(&path, found);
        } else {
            found.push(path);
        }
    }
}

fn main() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut files = Vec::new();
    for name in PART_OF_THE_HOST {
        let source = crates.join(name).join("src");
        println!("cargo::rerun-if-changed={}", source.display());
        sources(&source, &mut files);
    }
    files.sort();
    let hash = files
        .iter()
        .filter_map(|file| fs::read(file).ok())
        .flatten()
        .fold(FNV_OFFSET, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(FNV_PRIME)
        });
    println!("cargo::rustc-env=POLAR_HOST_BUILD={hash:016x}");
}
