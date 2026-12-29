//! The Rust of the folders that have a `Cargo.toml`, read by the Rust profile and
//! joined to the report of the portable one.
use super::{digest, file_id, path_excluded};
use crate::graph::limits_imports;
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// The Rust of these projects, or why it is left to this profile.
#[derive(Default)]
pub(crate) struct Projects {
    /// Folders of the projects that were read.
    pub roots: Set<String>,
    pub unread: Vec<(String, String)>,
    /// A report of the Rust profile, with paths from the root of the repository.
    pub report: Value,
    /// Files that a tool writes.
    pub generated: Set<String>,
    /// What the reading takes from the manifests.
    pub manifests: String,
}

/// Whether this file is in one of these folders.
pub(crate) fn within(folders: &Set<String>, file: &str) -> bool {
    let above = file.match_indices('/').map(|(at, _)| &file[..at]);
    !folders.is_empty() && above.into_iter().any(|above| folders.contains(above))
}

/// Folders whose Rust a scan read with their `Cargo.toml`, in a mixed repository.
pub fn cargo_folders(coverage: &Value) -> Set<String> {
    let roots = coverage["rust"]["roots"].as_array();
    let roots = roots.into_iter().flatten().filter_map(Value::as_str);
    roots.map(str::to_owned).collect()
}

/// Whether a scan with these folders read this file with a `Cargo.toml`.
pub fn read_with_cargo(folders: &Set<String>, file: &str) -> bool {
    file.ends_with(".rs") && within(folders, file)
}

impl Projects {
    /// What the scan says about this reading.
    pub(super) fn coverage(&self, rust: &Rust) -> Value {
        let from = &self.report["coverage"];
        let mut coverage = json!({"roots":self.roots,"modules":rust.modules.len(),
            "manifests":self.manifests,"imports_complete":rust.complete,
            "unresolved_imports":rust.reasons.values().sum::<usize>(),"unresolved_paths":rust.paths,
            "unresolved_truncated":rust.unlisted,
            "unknown_calls":rust.calls,
            "unread":self.unread.iter().map(|(folder, why)| json!({"folder":folder,"reason":why}))
                .collect::<Vec<_>>()});
        for key in KEPT {
            if !from[key].is_null() {
                coverage[key] = from[key].clone();
            }
        }
        coverage
    }
}

/// The other counters of the Rust profile, which cover excluded files as well.
const KEPT: [&str; 18] = [
    "profile",
    "syntax_complete",
    "imports",
    "confirmed_imports",
    "external_imports",
    "block_imports",
    "unresolved_block_imports",
    "qualified_paths",
    "method_calls",
    "resolved_method_calls",
    "standard_method_calls",
    "local_method_calls",
    "unresolved_method_calls",
    "macro_calls",
    "analyzed_macro_calls",
    "opaque_macro_calls",
    "limitations",
    "import_limitations",
];

/// Imports and paths without a target in the report, many times those of a large project.
pub(super) const MAX_UNRESOLVED: usize = 20_000;

/// The part of a report of the Rust profile that joins this one.
#[derive(Default)]
pub(super) struct Rust {
    /// Digests of what these projects hold.
    pub files: Map<String, String>,
    /// Identifier and number of lines of each file.
    pub modules: Map<String, (String, u64)>,
    /// Links between identifiers, with their files.
    pub edges: Vec<(String, String, Value)>,
    /// Imports and qualified paths without a target, up to a limit.
    pub unresolved: Vec<Value>,
    pub unlisted: bool,
    /// Number of these imports by reason, and of these paths.
    pub reasons: Map<String, usize>,
    pub paths: usize,
    /// The nearest file of the graph that holds the module of each file.
    pub holders: Map<String, String>,
    /// Names taken through such a file, by the file that defines them.
    pub passed: Map<String, Map<String, Value>>,
    /// Lines of each file with calls that have no known target.
    pub calls: Map<String, u64>,
    /// Whether every import is known, outside the files that are left out.
    pub complete: bool,
    /// Whether there were too many names to know which ones are taken like this.
    pub cut: bool,
}

impl Rust {
    pub fn new(projects: &Projects, excludes: &[String]) -> Self {
        let mut rust = Self::default();
        let graph = &projects.report["graph"];
        let list = |v: &'_ Value| v.as_array().cloned().unwrap_or_default();
        let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let files = projects.report["files"].as_object().into_iter().flatten();
        let files = files.filter(|(file, _)| !path_excluded(file, excludes));
        rust.files = files.map(|(file, sha)| (file.clone(), text(sha))).collect();
        let mut ids = Map::new();
        for m in list(&graph["modules"]) {
            let file = text(&m["path"]);
            if !path_excluded(&file, excludes) {
                let id = file_id(&file);
                ids.insert(text(&m["id"]), id.clone());
                let loc = m["loc"].as_u64().unwrap_or(0);
                rust.modules.insert(file, (id, loc));
            }
        }
        for mut e in list(&graph["edges"]) {
            let ends = [&e["from"], &e["to"]].map(|id| ids.get(id.as_str().unwrap_or("")).cloned());
            if let [Some(from), Some(to)] = ends {
                e["from"] = json!(from);
                e["to"] = json!(to);
                rust.edges.push((from, to, e));
            }
        }
        rust.complete = !rust.modules.is_empty();
        let items = graph["unresolved"]["items"].as_array();
        for i in items.into_iter().flatten() {
            let file = text(&i["file"]);
            if path_excluded(&file, excludes) {
                continue;
            }
            let gap = i["kind"].is_null();
            let reason = i["reason"].as_str().unwrap_or_default();
            rust.complete &= !(i["kind"] == "import" || gap && limits_imports(reason));
            if gap {
                // Calls and macros without a target are only counted.
                if reason == "method_dispatch" {
                    *rust.calls.entry(file).or_default() += 1;
                }
                continue;
            }
            if i["kind"] == "import" {
                *rust.reasons.entry(reason.to_owned()).or_default() += 1;
            } else {
                rust.paths += 1;
            }
            if rust.unresolved.len() == MAX_UNRESOLVED {
                rust.unlisted = true;
                continue;
            }
            let path = text(&i["path"]);
            let mut item = json!({"file":file,"line":i["line"],"kind":i["kind"],
                "reason":i["reason"],"target_id":digest(&path)});
            if path.ends_with('*') {
                item["wildcard"] = json!(true);
            }
            rust.unresolved.push(item);
        }
        let holders = &projects.report["coverage"]["module_holders"];
        rust.cut = !projects.report.is_null() && holders.is_null();
        for file in rust.modules.keys() {
            let mut holder = holders[file].as_str();
            // One that is excluded gives way to the one above.
            while let Some(above) = holder.filter(|h| !rust.modules.contains_key(*h)) {
                holder = holders[above].as_str();
            }
            if let Some(holder) = holder {
                rust.holders.insert(file.clone(), holder.to_owned());
            }
        }
        let passed = projects.report["coverage"]["passed_names"].as_object();
        for (file, names) in passed.into_iter().flatten() {
            let names = names.as_object().into_iter().flatten();
            let known = |file: &str| rust.modules.contains_key(file);
            let names =
                names.filter(|(to, way)| known(to) && way["through"].as_str().is_some_and(known));
            let names: Map<_, _> = names.map(|(to, way)| (to.clone(), way.clone())).collect();
            if rust.modules.contains_key(file) && !names.is_empty() {
                rust.passed.insert(file.clone(), names);
            }
        }
        rust
    }
}
