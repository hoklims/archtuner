use sha2::{Digest, Sha256};
use std::path::Path;
fn add(dir: &Path, h: &mut Sha256) {
    let mut items: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|r| r.unwrap().path())
        .collect();
    items.sort();
    for p in items {
        if p.is_dir() {
            if !p.ends_with("target") {
                add(&p, h)
            }
        } else if matches!(
            p.extension().and_then(|x| x.to_str()),
            Some("rs" | "toml" | "html" | "json" | "js" | "css")
        ) {
            h.update(p.to_string_lossy().replace('\\', "/"));
            h.update(Sha256::digest(std::fs::read(p).unwrap()));
        }
    }
}
fn main() {
    let mut h = Sha256::new();
    for dir in [
        "src",
        "crates",
        "docs/reference",
        "examples",
        "docs/contrats",
    ] {
        println!("cargo:rerun-if-changed={dir}");
        add(Path::new(dir), &mut h)
    }
    for p in ["Cargo.toml", "Cargo.lock", "build.rs"] {
        println!("cargo:rerun-if-changed={p}");
        h.update(std::fs::read(p).unwrap());
    }
    println!("cargo:rustc-env=ARCH_BUILD_ID={:x}", h.finalize());
}
