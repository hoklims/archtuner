//! Projection syntaxique locale du graphe Archify Code Analysis v1.
//! Crédit du contrat : theshyfan et tt-a1i (MIT), voir README.md.
//! Le dépôt analysé n'est jamais compilé ni exécuté.
mod cargo;
mod fingerprint;
mod graph;
mod macro_args;
pub mod portable;
mod receivers;
mod standard;
mod syntax;

use fingerprint::digest;
pub use graph::rust_module_id;
use serde_json::Value;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::fs;
use std::path::Path;
use syntax::Parsed;

#[derive(Default)]
pub struct CaptureCache {
    parsed: Map<String, (String, Set<String>, Parsed)>,
    pub parsed_files: usize,
    pub reused_files: usize,
}

#[derive(Default)]
struct Inventory {
    files: Map<String, String>,
    rust: Map<String, Vec<u8>>,
    manifests: Map<String, toml::Table>,
    paths: Set<String>,
}

impl Inventory {
    fn walk(&mut self, root: &Path, dir: &Path) -> Result<(), String> {
        for entry in fs::read_dir(dir).map_err(|_| "Répertoire inaccessible")? {
            let item = entry.map_err(|_| "Entrée inaccessible")?;
            let path = item.path();
            let name = item.file_name();
            let name = name.to_str().ok_or("Nom non UTF-8")?;
            if name.starts_with('.') || matches!(name, "target" | "node_modules" | "vendor") {
                continue;
            }
            let meta = fs::symlink_metadata(&path).map_err(|_| "Métadonnées indisponibles")?;
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("Lien ou jonction non pris en charge".into());
                }
            }
            if meta.is_symlink() {
                return Err("Lien symbolique non pris en charge".into());
            }
            if meta.is_dir() {
                self.walk(root, &path)?;
                continue;
            }
            if !meta.is_file()
                || !(name.ends_with(".rs") || matches!(name, "Cargo.toml" | "Cargo.lock"))
            {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .map_err(|_| "Chemin hors dépôt")?
                .to_str()
                .ok_or("Chemin non UTF-8")?
                .replace('\\', "/");
            if !self.paths.insert(rel.to_lowercase()) {
                return Err("Collision de chemins".into());
            }
            let bytes = fs::read(&path).map_err(|_| format!("Lecture impossible de {rel}"))?;
            self.files.insert(rel.clone(), digest(&bytes));
            if name == "Cargo.toml" {
                let table = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|v| v.parse::<toml::Table>().ok())
                    .ok_or_else(|| format!("Manifeste invalide {rel}"))?;
                self.manifests.insert(rel, table);
            } else if name.ends_with(".rs") {
                self.rust.insert(rel, bytes);
            }
        }
        Ok(())
    }
}

pub fn capture(root: &Path) -> Result<Value, String> {
    CaptureCache::default().capture(root)
}

pub fn capture_with_excludes(root: &Path, exclude_paths: &[String]) -> Result<Value, String> {
    CaptureCache::default().capture_with_excludes(root, exclude_paths)
}

/// The Rust profile, chosen by a root `Cargo.toml`, has its own perimeter.
pub fn honors_excludes(root: &Path) -> bool {
    !root.join("Cargo.toml").exists()
}

/// Independent syntax projection. Never reuse neutral cache entries here.
pub fn capture_for_target_os(root: &Path, target_os: &str) -> Result<Value, String> {
    CaptureCache::default().capture_profile(root, Some(target_os), &[])
}

impl CaptureCache {
    /// Le cache garde les faits locaux indexés par empreinte et options.
    /// La résolution globale est reconstruite pour chaque instantané.
    pub fn capture(&mut self, root: &Path) -> Result<Value, String> {
        self.capture_profile(root, None, &[])
    }

    pub fn capture_with_excludes(
        &mut self,
        root: &Path,
        exclude_paths: &[String],
    ) -> Result<Value, String> {
        self.capture_profile(root, None, exclude_paths)
    }

    fn capture_profile(
        &mut self,
        root: &Path,
        target_os: Option<&str>,
        exclude_paths: &[String],
    ) -> Result<Value, String> {
        if !root
            .join("Cargo.toml")
            .try_exists()
            .map_err(|e| e.to_string())?
        {
            self.parsed_files = 0;
            self.reused_files = 0;
            return portable::capture_with_excludes(root, exclude_paths);
        }
        let mut inv = Inventory::default();
        inv.walk(root, root)?;
        if !inv.manifests.contains_key("Cargo.toml") {
            return Err("Cargo.toml manquant à la racine".into());
        }
        let packages = cargo::packages(&inv.manifests, &inv.files)?;
        self.reused_files = 0;
        self.parsed_files = 0;
        self.parsed.retain(|file, _| inv.rust.contains_key(file));
        let mut reused = Set::new();
        for (file, bytes) in &inv.rust {
            let f = packages
                .iter()
                .filter(|(dir, _)| dir.is_empty() || file.starts_with(&(dir.to_string() + "/")))
                .max_by_key(|(dir, _)| dir.len())
                .map(|(_, p)| p.features.clone())
                .unwrap_or_default();
            if self
                .parsed
                .get(file)
                .is_some_and(|(hash, features, _)| hash == &inv.files[file] && *features == f)
            {
                self.reused_files += 1;
                reused.insert(file.clone());
            } else {
                let parsed = match std::str::from_utf8(bytes) {
                    Ok(src) => syntax::parse(src, &f, None, target_os),
                    Err(_) => Parsed {
                        gaps: vec![(1, "parse_error")],
                        ..Parsed::default()
                    },
                };
                self.parsed
                    .insert(file.clone(), (inv.files[file].clone(), f, parsed));
                self.parsed_files += 1;
            }
        }
        // A parent can introduce a macro that masks the prelude without
        // changing any bytes in the file that contains the invocation.
        let masks = graph::macro_policies(
            &self
                .parsed
                .iter()
                .map(|(f, (_, _, v))| (f.clone(), v))
                .collect(),
            &packages,
        );
        for (file, policy) in masks {
            let (_, features, parsed) = self.parsed.get_mut(&file).unwrap();
            if parsed.macro_policy.as_ref() != Some(&policy) {
                let src =
                    std::str::from_utf8(&inv.rust[&file]).map_err(|_| "Invalid Rust input")?;
                *parsed = syntax::parse(src, features, Some(policy), target_os);
                if reused.contains(&file) {
                    self.reused_files -= 1;
                    self.parsed_files += 1;
                }
            }
        }
        let facts = self
            .parsed
            .iter()
            .map(|(f, (_, _, v))| (f.clone(), v))
            .collect();
        graph::project(&facts, &packages, inv.files)
    }
}
