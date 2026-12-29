//! Projection syntaxique locale du graphe Archify Code Analysis v1.
//! Crédit du contrat : theshyfan et tt-a1i (MIT), voir README.md.
//! Le dépôt analysé n'est jamais compilé ni exécuté.
mod cargo;
mod fingerprint;
mod graph;
mod macro_args;
mod nested;
pub mod portable;
mod receivers;
mod standard;
mod syntax;

use fingerprint::digest;
pub use graph::rust_module_id;
pub use portable::{cargo_folders, read_with_cargo};
use serde_json::Value;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::{fs, io::Read, thread};
use syntax::Parsed;

#[derive(Default)]
pub struct CaptureCache {
    parsed: Map<String, (String, Set<String>, Parsed)>,
    pub parsed_files: usize,
    pub reused_files: usize,
    /// Another limit than the usual one, for the tests.
    compared: Option<usize>,
}

#[derive(Default)]
struct Inventory<'a> {
    files: Map<String, String>,
    rust: Map<String, Vec<u8>>,
    manifests: Map<String, toml::Table>,
    paths: Set<String>,
    /// What can still be read when the project is a folder of a mixed repository. Its
    /// links are then skipped and the manifests of its tests left aside, as in the
    /// rest of it.
    room: Option<Room<'a>>,
}

/// The limits of the portable profile, for all the projects of a repository.
#[derive(Clone, Copy)]
struct Room<'a> {
    /// Files and bytes, then the same for what the settings exclude. That is read, as
    /// the rest can use it, but it cannot prevent the reading of the rest.
    left: [(usize, u64); 2],
    excludes: &'a [String],
}

impl<'a> Room<'a> {
    const FULL: &'static str = "Trop de fichiers ou de texte";

    fn new(files: usize, bytes: u64, excludes: &'a [String]) -> Self {
        Self {
            left: [(files, bytes); 2],
            excludes,
        }
    }

    fn take(&mut self, excluded: bool, size: u64) -> Result<(), String> {
        let left = &mut self.left[usize::from(excluded)];
        let less = (left.0.checked_sub(1)).zip(left.1.checked_sub(size));
        // Once a file does not fit, nothing else does.
        *left = less.unwrap_or_default();
        less.map(|_| ()).ok_or_else(|| Self::FULL.into())
    }
}

impl Inventory<'_> {
    fn excluded(&self, root: &Path, path: &Path) -> bool {
        let excludes = self.room.map_or(&[][..], |room| room.excludes);
        let rel = path.strip_prefix(root).ok().and_then(Path::to_str);
        rel.is_some_and(|rel| portable::path_excluded(&rel.replace('\\', "/"), excludes))
    }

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
                    if self.room.is_some() {
                        continue;
                    }
                    return Err("Lien ou jonction non pris en charge".into());
                }
            }
            if meta.is_symlink() {
                if self.room.is_some() {
                    continue;
                }
                return Err("Lien symbolique non pris en charge".into());
            }
            if meta.is_dir() {
                let depth = path
                    .strip_prefix(root)
                    .map_or(0, |p| p.components().count());
                if self.room.is_some() && depth > portable::MAX_DEPTH {
                    return Err(Room::FULL.into());
                }
                let excluded = self.excluded(root, &path);
                if excluded && self.room.is_some_and(|room| room.left[1] == (0, 0)) {
                    continue;
                }
                let read = self.walk(root, &path);
                if read.is_err() && excluded {
                    continue;
                }
                read?;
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
            // The portable profile leaves them out as well, at no cost for the others.
            if self.room.is_some() && meta.len() > portable::MAX_FILE {
                continue;
            }
            let excluded = self.excluded(root, &path);
            if let Some(room) = &mut self.room {
                let read = room.take(excluded, meta.len());
                if read.is_err() && excluded {
                    continue;
                }
                read?;
            }
            let limit = self.room.map_or(u64::MAX, |_| portable::MAX_FILE);
            let mut bytes = Vec::new();
            let read = fs::File::open(&path);
            let read = read.and_then(|file| file.take(limit).read_to_end(&mut bytes));
            if read.is_err() && excluded {
                continue;
            }
            read.map_err(|_| format!("Lecture impossible de {rel}"))?;
            self.files.insert(rel.clone(), digest(&bytes));
            if name == "Cargo.toml" {
                if self.room.is_some() && portable::test_file(&rel) {
                    continue;
                }
                let table = std::str::from_utf8(&bytes)
                    .ok()
                    .and_then(|v| v.parse::<toml::Table>().ok())
                    .filter(cargo::named);
                match table {
                    Some(table) => drop(self.manifests.insert(rel, table)),
                    None if excluded => (),
                    None => return Err(format!("Manifeste invalide {rel}")),
                }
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
            let inventory = portable::Inventory::read(root, exclude_paths)?;
            let rust = nested::read(self, root, &inventory, target_os);
            return inventory.report(rust);
        }
        let mut inv = Inventory::default();
        inv.walk(root, root)?;
        if !inv.manifests.contains_key("Cargo.toml") {
            return Err("Cargo.toml manquant à la racine".into());
        }
        let packages = cargo::packages(&inv.manifests, &inv.files)?;
        self.project(inv, &packages, target_os)
    }

    fn project(
        &mut self,
        inv: Inventory,
        packages: &Map<String, cargo::Package>,
        target_os: Option<&str>,
    ) -> Result<Value, String> {
        self.reused_files = 0;
        self.parsed_files = 0;
        self.parsed.retain(|file, _| inv.rust.contains_key(file));
        let mut reused = Set::new();
        let mut unknown = Vec::new();
        for (file, bytes) in &inv.rust {
            // Those of the nearest package above.
            let above = std::iter::successors(Some(cargo::parent(file)), |dir| {
                (!dir.is_empty()).then(|| cargo::parent(dir))
            });
            let mut above = above.filter_map(|dir| packages.get(dir));
            let f = above.next().map(|p| p.features.clone());
            let f = f.unwrap_or_default();
            if self
                .parsed
                .get(file)
                .is_some_and(|(hash, features, _)| hash == &inv.files[file] && *features == f)
            {
                self.reused_files += 1;
                reused.insert(file.clone());
            } else {
                unknown.push(Source {
                    file: file.clone(),
                    text: std::str::from_utf8(bytes).ok(),
                    features: f,
                    policy: None,
                });
            }
        }
        self.parsed_files += unknown.len();
        for (source, parsed) in parse(unknown, target_os) {
            let hash = inv.files[&source.file].clone();
            self.parsed
                .insert(source.file, (hash, source.features, parsed));
        }
        // A parent can introduce a macro that masks the prelude without
        // changing any bytes in the file that contains the invocation.
        let masks = graph::macro_policies(
            &self
                .parsed
                .iter()
                .map(|(f, (_, _, v))| (f.clone(), v))
                .collect(),
            packages,
        );
        let mut masked = Vec::new();
        for (file, policy) in masks {
            let (_, features, parsed) = &self.parsed[&file];
            if parsed.macro_policy.as_ref() != Some(&policy) {
                let text = std::str::from_utf8(&inv.rust[&file]);
                masked.push(Source {
                    text: Some(text.map_err(|_| "Invalid Rust input")?),
                    features: features.clone(),
                    policy: Some(policy),
                    file,
                });
            }
        }
        for (source, parsed) in parse(masked, target_os) {
            if reused.contains(&source.file) {
                self.reused_files -= 1;
                self.parsed_files += 1;
            }
            self.parsed.get_mut(&source.file).unwrap().2 = parsed;
        }
        let facts = self
            .parsed
            .iter()
            .map(|(f, (_, _, v))| (f.clone(), v))
            .collect();
        let limit = self.compared.unwrap_or(graph::MAX_COMPARED);
        graph::project(&facts, packages, inv.files, limit)
    }
}

/// A Rust file to parse, or one that is not text.
struct Source<'a> {
    file: String,
    text: Option<&'a str>,
    /// Those of its package.
    features: Set<String>,
    policy: Option<macro_args::Policy>,
}

impl Source<'_> {
    fn parse(&self, target_os: Option<&str>) -> Parsed {
        match self.text {
            Some(text) => syntax::parse(text, &self.features, self.policy.clone(), target_os),
            None => Parsed {
                gaps: vec![(1, "parse_error")],
                ..Parsed::default()
            },
        }
    }
}

/// Parse these files on all the cores.
fn parse<'a>(sources: Vec<Source<'a>>, target_os: Option<&str>) -> Vec<(Source<'a>, Parsed)> {
    // Deeply nested code needs more room than a thread usually has.
    const STACK: usize = 12 * 1024 * 1024;
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(source) = sources.get(i) else {
                return done;
            };
            done.push((i, source.parse(target_os)));
        }
    };
    let cores = thread::available_parallelism().map_or(1, usize::from);
    let mut done = thread::scope(|scope| {
        let helper = |_| {
            let helper = thread::Builder::new().stack_size(STACK);
            helper.spawn_scoped(scope, work).ok()
        };
        // This thread works too, and alone when no other can start.
        let helpers = 1..cores.min(sources.len());
        let helpers: Vec<_> = helpers.map_while(helper).collect();
        let mut done = work();
        for helper in helpers {
            match helper.join() {
                Ok(more) => done.extend(more),
                Err(panic) => std::panic::resume_unwind(panic),
            }
        }
        done
    });
    done.sort_by_key(|(i, _)| *i);
    let parsed = done.into_iter().map(|(_, parsed)| parsed);
    sources.into_iter().zip(parsed).collect()
}
