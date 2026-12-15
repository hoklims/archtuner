//! Read-only, advisory source inventory for mixed repositories.
//! Outputs the Archify Code Analysis module-graph v1 contract (theshyfan and tt-a1i).
//! This profile cannot attest to compile-time bindings, tests, or public APIs.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::fs;
use std::io::Read;
use std::path::Path;

mod extract;
mod lex;
mod resolve;
#[cfg(test)]
mod tests;

const MAX_FILE: u64 = 4 * 1024 * 1024;
const MAX_INPUT: u64 = 256 * 1024 * 1024;
const MAX_FILES: usize = 50_000;
const MAX_EVIDENCE: usize = 5;
const MAX_UNKNOWN: usize = 1_000;
type Lang = &'static str;

fn digest(bytes: impl AsRef<[u8]>) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn language(file: &str) -> Option<Lang> {
    Some(match file.rsplit_once('.')?.1 {
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "js" | "jsx" | "cjs" | "mjs" => "javascript",
        "py" | "pyi" => "python",
        "go" => "go",
        "java" => "java",
        "cs" => "csharp",
        "php" => "php",
        "rb" => "ruby",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => "cpp",
        "rs" => "rust",
        _ => return None,
    })
}

fn skip(name: &str) -> bool {
    name.starts_with('.')
        || matches!(
            name,
            "target"
                | "node_modules"
                | "vendor"
                | "dist"
                | "out"
                | "coverage"
                | "build"
                | "obj"
                | "generated"
                | "venv"
                | "__pycache__"
                | "bower_components"
                | "site-packages"
                | "packages-cache"
                | "secrets"
                | "credentials"
                | "keys"
                | "private_keys"
                | "certs"
                | "bin-debug"
                | "bin-release"
        )
        || name.starts_with("cmake-build-")
        || name.ends_with(".min.js")
        || name.ends_with(".generated.cs")
        || name.ends_with(".g.cs")
        || name.ends_with(".designer.cs")
        || name.ends_with(".pb.go")
        || name.split(['.', '-', '_']).any(|s| {
            matches!(
                s,
                "secret"
                    | "secrets"
                    | "credential"
                    | "credentials"
                    | "privatekey"
                    | "password"
                    | "passwords"
                    | "apikey"
                    | "keystore"
                    | "id_rsa"
                    | "dotenv"
            )
        })
        || name.contains("private_key")
        || name.contains("api_key")
}

fn manifest(name: &str) -> bool {
    matches!(
        name,
        "cargo.toml"
            | "cargo.lock"
            | "go.mod"
            | "go.sum"
            | "package.json"
            | "package-lock.json"
            | "pnpm-lock.yaml"
            | "yarn.lock"
            | "tsconfig.json"
            | "jsconfig.json"
            | "pyproject.toml"
            | "poetry.lock"
            | "requirements.txt"
            | "uv.lock"
            | "pom.xml"
            | "build.gradle"
            | "composer.json"
            | "composer.lock"
            | "gemfile"
            | "gemfile.lock"
    ) || name.ends_with(".csproj")
}

fn test_file(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or("");
    path.split('/').any(|s| {
        matches!(
            s,
            "test"
                | "tests"
                | "__tests__"
                | "spec"
                | "specs"
                | "benches"
                | "fixtures"
                | "__fixtures__"
        )
    }) || name.starts_with("test_")
        || name.ends_with("_test.go")
        || name.ends_with("_test.py")
        || name.ends_with("_spec.rb")
        || name.ends_with("tests.cs")
        || name.ends_with("test.java")
        || name.contains(".test.")
        || name.contains(".spec.")
        || name == "tests.rs"
}

fn file_id(path: &str) -> String {
    let mut id: String = path
        .rsplit_once('.')
        .map_or(path, |p| p.0)
        .chars()
        .take(64)
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    if !id.starts_with(|c: char| c.is_ascii_alphanumeric()) {
        id.insert(0, 'm')
    }
    format!("{id}_{}", &digest(path)[..16])
}

#[derive(Default)]
struct Inventory {
    files: Map<String, String>,
    sources: Map<String, (Lang, String)>,
    go_roots: Map<String, String>,
    tests: Set<String>,
    names: Set<String>,
    skipped: usize,
    bytes: u64,
}

fn linked(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    meta.file_type().is_symlink()
}

impl Inventory {
    fn walk(&mut self, root: &Path, dir: &Path, depth: usize) -> Result<(), String> {
        if depth > 96 {
            return Err("PORTABLE_DEPTH_LIMIT".into());
        }
        let dir_meta = fs::symlink_metadata(dir).map_err(|_| "PORTABLE_UNREADABLE_DIRECTORY")?;
        if linked(&dir_meta) || !dir_meta.is_dir() {
            return Err("PORTABLE_DIRECTORY_REQUIRED".into());
        }
        for entry in fs::read_dir(dir).map_err(|_| "PORTABLE_UNREADABLE_DIRECTORY")? {
            let item = entry.map_err(|_| "PORTABLE_UNREADABLE_ENTRY")?;
            let os_name = item.file_name();
            let raw = os_name.to_str().ok_or("PORTABLE_NON_UTF8_PATH")?;
            if raw.contains(['\\', '\n', '\r']) {
                return Err("PORTABLE_INVALID_PATH".into());
            }
            let name = raw.to_ascii_lowercase();
            if skip(&name) {
                continue;
            }
            let path = item.path();
            let meta = fs::symlink_metadata(&path).map_err(|_| "PORTABLE_UNREADABLE_METADATA")?;
            if linked(&meta) {
                self.skipped += 1;
                continue;
            }
            if meta.is_dir() {
                self.walk(root, &path, depth + 1)?;
                continue;
            }
            let lang = language(&name);
            if !meta.is_file() || (lang.is_none() && !manifest(&name)) {
                continue;
            }
            let relative = path
                .strip_prefix(root)
                .map_err(|_| "PORTABLE_OUTSIDE_ROOT")?
                .to_str()
                .ok_or("PORTABLE_NON_UTF8_PATH")?
                .replace('\\', "/");
            if !self.names.insert(relative.to_lowercase()) {
                return Err("PORTABLE_CASE_COLLISION".into());
            }
            if self.files.len() >= MAX_FILES {
                return Err("PORTABLE_FILE_COUNT_LIMIT".into());
            }
            if meta.len() > MAX_FILE {
                self.skipped += 1;
                continue;
            }
            let mut data = Vec::new();
            fs::File::open(&path)
                .and_then(|f| f.take(MAX_FILE + 1).read_to_end(&mut data))
                .map_err(|_| "PORTABLE_READ_FAILED")?;
            self.bytes += data.len() as u64;
            if self.bytes > MAX_INPUT || data.len() as u64 > MAX_FILE {
                return Err("PORTABLE_INPUT_LIMIT".into());
            }
            self.files.insert(relative.clone(), digest(&data));
            if test_file(&relative) && lang.is_some() {
                self.tests.insert(relative);
                continue;
            }
            if name == "go.mod" {
                if let Ok(txt) = std::str::from_utf8(&data) {
                    for line in txt.lines() {
                        let mut words = line.split_whitespace();
                        if words.next() == Some("module") {
                            if let Some(module) = words.next() {
                                self.go_roots.insert(
                                    resolve::dir(&relative).into(),
                                    module.trim_matches('"').into(),
                                );
                            }
                            break;
                        }
                    }
                }
            }
            if let Some(lang) = lang {
                if data.contains(&0) {
                    self.skipped += 1;
                    continue;
                }
                let Ok(text) = String::from_utf8(data) else {
                    self.skipped += 1;
                    continue;
                };
                self.sources.insert(relative, (lang, text));
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Evidence {
    count: usize,
    examples: Vec<Value>,
}

/// The caller selects the root. No commands, interpreters or package managers
/// are invoked. Resolution uses only the already inventoried relative names.
pub fn capture(root: &Path) -> Result<Value, String> {
    let mut inv = Inventory::default();
    inv.walk(root, root, 0)?;
    if inv.sources.is_empty() {
        return Err("PORTABLE_NO_SUPPORTED_SOURCE".into());
    }
    let mut mapping = Map::new();
    let mut ids = Set::new();
    let mut languages = Map::<Lang, usize>::new();
    let mut index = resolve::Index::default();
    for (file, (lang, text)) in &inv.sources {
        let id = file_id(file);
        if !ids.insert(id.clone()) {
            return Err("PORTABLE_ID_COLLISION".into());
        }
        mapping.insert(file.clone(), id);
        *languages.entry(*lang).or_default() += 1;
        index.add(file, lang, text)?;
    }
    let mut links = Map::<(&str, &str), Evidence>::new();
    let mut unknown = Vec::new();
    let mut unknown_reasons = Map::new();
    let mut resolved = 0usize;
    for (file, (lang, text)) in &inv.sources {
        for import in extract::imports(text, lang)? {
            let result = index.resolve(file, lang, &import, &inv);
            match result {
                Ok(target) if target != file => {
                    resolved += 1;
                    let edge = links.entry((file, target)).or_default();
                    edge.count += 1;
                    if edge.examples.len() < MAX_EVIDENCE {
                        let mut e = json!({"file":file,"line":import.line,"to":target,
                            "contexts":["portable",import.kind]});
                        if import.kind == "type" {
                            e["typeOnly"] = json!(true)
                        }
                        if import.kind == "dynamic" {
                            e["deferred"] = json!(true)
                        }
                        edge.examples.push(e)
                    }
                }
                other => {
                    let reason = other.err().unwrap_or("self_reference");
                    *unknown_reasons.entry(reason).or_insert(0usize) += 1;
                    if unknown.len() < MAX_UNKNOWN {
                        unknown.push(json!({"file":file,"line":import.line,"kind":import.kind,"reason":reason}));
                    }
                }
            }
        }
    }
    let mut degree = Map::<&str, (usize, usize)>::new();
    let mut edges = Vec::new();
    for ((a, b), e) in links {
        degree.entry(a).or_default().1 += 1;
        degree.entry(b).or_default().0 += 1;
        edges.push(json!({"from":mapping[a],"to":mapping[b],"weight":e.count,"kinds":{"import":e.count},"evidence":e.examples}));
    }
    let mut modules = Vec::new();
    for (file, (_, text)) in &inv.sources {
        let (ins, outs) = degree.get(file.as_str()).copied().unwrap_or_default();
        let instability = (ins + outs > 0).then(|| outs as f64 / (ins + outs) as f64);
        modules.push(
            json!({"id":mapping[file],"label":file,"path":file,"files":1,"loc":text.lines().count(),
            "fanIn":ins,"fanOut":outs,"instability":instability,"entry":[file]}),
        );
    }
    let unresolved = unknown_reasons.values().sum::<usize>();
    let revision = digest(serde_json::to_vec(&inv.files).map_err(|_| "PORTABLE_DIGEST")?);
    Ok(json!({
        "graph":{
            "schema_version":1,"repository":{"name":"local","revision":revision},
            "grouping":{"depth":1,"packageBoundaries":false,"groups":[]},
            "excluded":{"roles":["tests","fixtures","generated","build","vendor","hidden","sensitive","unsupported","links"],"files":inv.tests.len()+inv.skipped},
            "modules":modules,"fileModules":mapping,"edges":edges,
            "unresolved":{"items":unknown,"counts":unknown_reasons,"truncated":unresolved>MAX_UNKNOWN,"advisory":true}
        },
        "files":inv.files,"public_api":[],
        "coverage":{"profile":"portable-static-v1","languages":languages.keys().collect::<Vec<_>>(),
            "files_by_language":languages,"production_files":modules.len(),"test_files":inv.tests,
            "skipped_entries":inv.skipped,"imports":resolved+unresolved,"observed_imports":resolved,
            "observed_import_edges":edges.len(),"confirmed_imports":0,"confirmed_import_edges":0,
            "unresolved_imports":unresolved,"public_signatures":0,
            "complete":false,"imports_complete":false,"public_api_complete":false,
            "syntax_complete":false,"semantic_complete":false,
            "limitations":["advisory_only","lexical_scan","source_subset","no_compiler","no_runtime_resolution","no_api_extraction","bounded_evidence"]}
    }))
}
