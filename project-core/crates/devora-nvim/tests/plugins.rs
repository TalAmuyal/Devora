//! The vendored plugins are what `plugins.tsv` pins: each tree under `neovim/pack/devora/start` hashes as recorded, and
//! nothing else is there. Offline: `vendor-plugins.sh` is the only step that downloads.

use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

const CRATE_DIR: &str = env!("CARGO_MANIFEST_DIR");

#[test]
fn each_vendored_plugin_hashes_as_its_pin_records() {
    let manifest = fs::read_to_string(Path::new(CRATE_DIR).join("plugins.tsv")).unwrap();
    let pack = Path::new(CRATE_DIR).join("neovim/pack/devora/start");
    let mut pinned: Vec<String> = Vec::new();
    for line in manifest
        .lines()
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
    {
        let fields: Vec<&str> = line.split('\t').collect();
        let [name, _, _, _, digest] = fields[..] else {
            panic!("a pin has five tab-separated fields: {line:?}")
        };
        assert_eq!(
            tree_digest(&pack.join(name)),
            digest,
            "{name}'s vendored files differ from its pin: run `mise run nvim-plugins` from project-core"
        );
        pinned.push(name.to_string());
    }
    let mut vendored: Vec<String> = fs::read_dir(&pack)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    vendored.sort();
    pinned.sort();
    assert_eq!(
        vendored, pinned,
        "every vendored plugin is pinned, and every pin vendored"
    );
}

/// `vendor-plugins.sh`'s `tree_digest`: the SHA-256 of `shasum -a 256`'s lines for every file, by path in byte order.
fn tree_digest(root: &Path) -> String {
    let mut files = Vec::new();
    collect_files(root, &mut files);
    let mut paths: Vec<String> = files
        .iter()
        .map(|file| format!("./{}", file.strip_prefix(root).unwrap().to_str().unwrap()))
        .collect();
    paths.sort();
    let listing: String = paths
        .iter()
        .map(|path| {
            format!(
                "{}  {path}\n",
                hex(&Sha256::digest(fs::read(root.join(&path[2..])).unwrap()))
            )
        })
        .collect();
    hex(&Sha256::digest(listing.as_bytes()))
}

fn collect_files(dir: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_files(&path, files)
        } else {
            files.push(path)
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
