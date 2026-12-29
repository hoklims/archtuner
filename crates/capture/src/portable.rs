//! Read-only, advisory source inventory for mixed repositories.
//! Outputs the Archify Code Analysis module-graph v1 contract (theshyfan and tt-a1i).
//! This profile cannot attest to compile-time bindings, tests, or public APIs.

use crate::fingerprint::digest;
use js_config::is_js_config_manifest;
pub use js_config::{extends_candidates, is_extends_root};
pub use lex::script;
use lex::{language, Lang};
use open::MAX_UNKNOWN;
use paths::skip;
pub use projects::{cargo_folders, read_with_cargo};
pub(crate) use projects::{within, Projects};
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use std::fs;
use std::io::Read;
use std::path::Path;

mod declarations;
mod extract;
mod js_config;
mod lex;
mod open;
mod paths;
mod projects;
mod resolve;
mod scan;
#[cfg(test)]
mod tests;

pub(crate) const MAX_FILE: u64 = 4 * 1024 * 1024;
/// Larger `tsconfig`, `jsconfig` and extended files are never parsed.
pub const MAX_CONFIG_FILE: usize = 512 * 1024;
pub(crate) const MAX_INPUT: u64 = 256 * 1024 * 1024;
pub(crate) const MAX_FILES: usize = 50_000;
pub(crate) const MAX_DEPTH: usize = 96;
const MAX_EVIDENCE: usize = 5;
/// Imported names, declarations and uses described for one project. Files that
/// do not fit keep only their links.
const MAX_DETAILS: usize = 200_000;

fn manifest(name: &str) -> bool {
    is_js_config_manifest(name)
        || matches!(
            name,
            "cargo.toml"
                | "cargo.lock"
                | "go.mod"
                | "go.sum"
                | "package-lock.json"
                | "pnpm-lock.yaml"
                | "yarn.lock"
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
        )
        || name.ends_with(".csproj")
}

/// Identifies the imports that could name this file, unless it holds no code.
pub fn asked_id(path: &str) -> Option<String> {
    let (stem, _) = path.rsplit('/').next()?.rsplit_once('.')?;
    let code = !stem.is_empty() && !open::asset(path) && !open::data(path);
    code.then(|| open::asked_id(path))
}

/// Apply the same source and manifest filters when reading Git objects.
pub fn accepts_path(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or("");
    !path.split('/').any(skip) && (language(name).is_some() || manifest(name))
}

/// Longest chain of `extends` followed from a `tsconfig` or `jsconfig` file.
pub const MAX_EXTENDS_DEPTH: usize = js_config::MAX_EXTENDS_DEPTH;

/// Whether a config with an arbitrary name may be read once another one extends it.
pub fn accepts_referenced_config(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    !path.split('/').any(skip)
        && path.ends_with(".json")
        && path.rsplit('/').next() != Some("package.json")
}

/// Whether a file could hold an import, in a language that is read or not. In one
/// that is not, a test is left out.
pub fn holds_code(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    if script(&name) == Some(true) || language(&name).is_some() {
        return true;
    }
    // `PageTest.kt` and `page_test.dart` are tests by their usual names.
    let stem = path.rsplit_once('.').map_or("", |(stem, _)| stem);
    if ["Test", "Tests", "Spec", "_test"]
        .iter()
        .any(|end| stem.ends_with(end))
    {
        return false;
    }
    let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
    matches!(
        ext,
        "kt" | "kts" | "scala" | "groovy" | "clj" | "cljs" | "cljc" | "swift" | "m" | "mm"
    ) || matches!(
        ext,
        "dart" | "lua" | "ex" | "exs" | "erl" | "hs" | "ml" | "mli" | "fsx" | "vb"
    ) || matches!(
        ext,
        "jl" | "r" | "pl" | "pm" | "zig" | "nim" | "cr" | "sol" | "elm" | "purs"
    ) || matches!(
        ext,
        "ipynb" | "pyx" | "pxd" | "cshtml" | "razor" | "erb" | "ejs" | "templ"
    )
}

/// Whether the name or the folder of a file makes it a test.
pub fn test_file(path: &str) -> bool {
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

/// Lines read at the top of a file when looking for a generation notice.
const MAX_HEADER: usize = 40;

/// Whether a comment line states that a tool wrote the file. Mentioning
/// generated code is not enough: the sentence must be about this file.
fn notice(line: &str) -> bool {
    let line = line.to_ascii_lowercase();
    let line = line.trim_matches(|c: char| c.is_whitespace() || "/*#!-=".contains(c));
    if line.starts_with("@generated") || line.starts_with("<auto-generated") {
        return true;
    }
    let mut line = line.to_owned();
    for form in [
        "@generated",
        "automatically generated",
        "auto generated",
        "auto-generated",
        "autogenerated",
    ] {
        line = line.replace(form, "generated");
    }
    if line.contains("do not edit") && line.contains("generated") {
        return true;
    }
    for mark in ["! ", ", ", " - ", " -- ", "note: ", "warning: "] {
        line = line.replace(mark, ". ");
    }
    line.split(". ").any(|sentence| {
        let mut words = sentence
            .split_whitespace()
            .map(|w| w.trim_end_matches(['.', ',', '!', ':', ';']))
            .peekable();
        let noun = |w: &&str| matches!(*w, "file" | "code" | "class" | "module");
        let this = words.next_if_eq(&"this").is_some();
        if words.next_if(noun).is_some() {
            if this {
                match words.next() {
                    Some("is" | "was") => {}
                    Some("has") if words.next() == Some("been") => {}
                    _ => return false,
                }
                return words.next() == Some("generated");
            }
        } else if this {
            let is = words.next() == Some("is");
            words.next_if(|w| matches!(*w, "a" | "an"));
            return is && words.next() == Some("generated") && words.next_if(noun).is_some();
        }
        if words.next() != Some("generated") {
            return false;
        }
        match words.next() {
            None => true,
            Some("by") => words.next().is_some_and(|w| w != "default"),
            Some("from" | "via" | "using" | "with") => true,
            Some("file" | "code") => words.next().is_none(),
            _ => false,
        }
    })
}

/// Whether a tool writes this file, judging by its name or its leading comment.
pub(crate) fn generated(path: &str, text: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    if name.contains(".gen.")
        || name.contains(".generated.")
        || name.starts_with("generated.")
        || folder.split('/').any(|s| s == "__generated__")
    {
        return true;
    }
    let mut block = false;
    for line in text
        .trim_start_matches('\u{feff}')
        .lines()
        .take(MAX_HEADER)
        .map(str::trim)
    {
        if !block {
            if ["<?php", "'use ", "\"use "]
                .iter()
                .any(|s| line.starts_with(s))
                || line.is_empty()
            {
                continue;
            }
            if !["//", "/*", "#"].iter().any(|s| line.starts_with(s)) {
                return false;
            }
            block = line.starts_with("/*");
        }
        if notice(line) {
            return true;
        }
        if block && line.contains("*/") {
            block = false;
        }
    }
    false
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
pub(crate) struct Inventory {
    pub(crate) files: Map<String, String>,
    sources: Map<String, (Lang, String)>,
    go_roots: Map<String, String>,
    json_configs: Map<String, String>,
    /// Settings files found but not read, such as links or very large files.
    unread_configs: Set<String>,
    pub(crate) excludes: Vec<String>,
    tests: Set<String>,
    /// Text of the JavaScript and TypeScript tests.
    test_sources: Map<String, (Lang, String)>,
    names: Set<String>,
    skipped: usize,
    bytes: u64,
}

fn relative_name(root: &Path, path: &Path) -> Result<String, String> {
    Ok(path
        .strip_prefix(root)
        .map_err(|_| "PORTABLE_OUTSIDE_ROOT")?
        .to_str()
        .ok_or("PORTABLE_NON_UTF8_PATH")?
        .replace('\\', "/"))
}

/// Whether a relative path, or a folder above it, matches an exclusion.
pub fn path_excluded(rel: &str, patterns: &[String]) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let rel_segs: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    for raw in patterns {
        let pat = raw.trim().trim_start_matches("./").trim_end_matches('/');
        if pat.is_empty() {
            continue;
        }
        if !pat.contains('*') {
            if rel == pat
                || (rel.len() > pat.len()
                    && rel.starts_with(pat)
                    && rel.as_bytes()[pat.len()] == b'/')
            {
                return true;
            }
        } else {
            let pat_segs: Vec<&str> = pat.split('/').filter(|s| !s.is_empty()).collect();
            // As with a literal pattern, excluding a directory covers its contents.
            if (1..=rel_segs.len())
                .any(|n| js_config::glob_match_segments(&pat_segs, &rel_segs[..n]))
            {
                return true;
            }
        }
    }
    false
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
        if depth > MAX_DEPTH {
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
                if is_extends_root(&name) {
                    self.unread_configs.insert(relative_name(root, &path)?);
                }
                continue;
            }
            if !self.excludes.is_empty() {
                let rel_check = relative_name(root, &path)?;
                if path_excluded(&rel_check, &self.excludes) {
                    self.skipped += 1;
                    if is_extends_root(&name) {
                        self.unread_configs.insert(rel_check);
                    }
                    continue;
                }
            }
            if meta.is_dir() {
                self.walk(root, &path, depth + 1)?;
                continue;
            }
            let lang = language(&name);
            if is_extends_root(&name) {
                // Removed below once its text is known.
                self.unread_configs.insert(relative_name(root, &path)?);
            }
            if !meta.is_file() || (lang.is_none() && !manifest(&name)) {
                continue;
            }
            let relative = relative_name(root, &path)?;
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
            if let Some(lang) = lang.filter(|_| test_file(&relative)) {
                if matches!(lang, "javascript" | "typescript") {
                    let text = String::from_utf8_lossy(&data).into_owned();
                    self.test_sources.insert(relative.clone(), (lang, text));
                }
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
                                    paths::dir(&relative).into(),
                                    module.trim_matches('"').into(),
                                );
                            }
                            break;
                        }
                    }
                }
            } else if is_js_config_manifest(&name) && data.len() <= MAX_CONFIG_FILE {
                if let Ok(txt) = std::str::from_utf8(&data) {
                    self.json_configs.insert(relative.clone(), txt.to_owned());
                    self.unread_configs.remove(&relative);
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

    fn load_referenced_json_config(&mut self, root: &Path, rel: &str) -> Result<bool, String> {
        if self.json_configs.contains_key(rel) {
            return Ok(true);
        }
        let lower = rel.to_ascii_lowercase();
        if rel.split('/').count() > 97
            || !accepts_referenced_config(rel)
            || path_excluded(rel, &self.excludes)
        {
            return Ok(false);
        }
        let mut cur = root.to_path_buf();
        let parts: Vec<&str> = rel.split('/').collect();
        for (idx, part) in parts.iter().enumerate() {
            cur.push(part);
            let Ok(meta) = fs::symlink_metadata(&cur) else {
                return Ok(false);
            };
            if linked(&meta) {
                self.skipped += 1;
                return Ok(false);
            }
            let is_last = idx + 1 == parts.len();
            if is_last {
                if !meta.is_file() {
                    return Ok(false);
                }
                if meta.len() > MAX_CONFIG_FILE as u64 || meta.len() > MAX_FILE {
                    self.skipped += 1;
                    return Ok(false);
                }
            } else if !meta.is_dir() {
                return Ok(false);
            }
        }
        if !self.names.insert(lower) {
            return Ok(false);
        }
        if self.files.len() >= MAX_FILES {
            return Err("PORTABLE_FILE_COUNT_LIMIT".into());
        }
        let mut data = Vec::new();
        fs::File::open(&cur)
            .and_then(|f| f.take(MAX_CONFIG_FILE as u64 + 1).read_to_end(&mut data))
            .map_err(|_| "PORTABLE_READ_FAILED")?;
        if data.len() > MAX_CONFIG_FILE || data.len() as u64 > MAX_FILE {
            self.skipped += 1;
            return Ok(false);
        }
        self.bytes += data.len() as u64;
        if self.bytes > MAX_INPUT {
            return Err("PORTABLE_INPUT_LIMIT".into());
        }
        if data.contains(&0) {
            self.skipped += 1;
            return Ok(false);
        }
        let Ok(text) = String::from_utf8(data) else {
            self.skipped += 1;
            return Ok(false);
        };
        self.files.insert(rel.to_owned(), digest(text.as_bytes()));
        self.json_configs.insert(rel.to_owned(), text);
        Ok(true)
    }

    fn load_extended_tsconfigs(&mut self, root: &Path) -> Result<(), String> {
        let mut queue = std::collections::VecDeque::new();
        let mut visited = Set::new();
        for path in self.json_configs.keys() {
            if is_extends_root(path) && visited.insert(path.clone()) {
                queue.push_back((path.clone(), 0usize));
            }
        }
        while let Some((cfg_path, depth)) = queue.pop_front() {
            if depth >= MAX_EXTENDS_DEPTH {
                continue;
            }
            let Some(text) = self.json_configs.get(&cfg_path).cloned() else {
                continue;
            };
            for candidates in extends_candidates(&cfg_path, &text) {
                for target in candidates {
                    if self.load_referenced_json_config(root, &target)? {
                        if visited.insert(target.clone()) {
                            queue.push_back((target, depth + 1));
                        }
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Evidence {
    count: usize,
    type_only: usize,
    examples: Vec<Value>,
}

type Links<'a> = Map<(&'a str, &'a str), Evidence>;

/// Files that can belong to a runtime cycle: peel off those that nothing
/// imports or that import nothing.
fn looping<'a>(links: &Links<'a>) -> Set<&'a str> {
    let mut near = Map::<&str, [Vec<&str>; 2]>::new();
    for ((a, b), _) in links.iter().filter(|(_, e)| e.count > e.type_only) {
        near.entry(a).or_default()[0].push(b);
        near.entry(b).or_default()[1].push(a);
    }
    let mut left: Map<_, _> = near
        .iter()
        .map(|(f, [o, i])| (*f, [o.len(), i.len()]))
        .collect();
    let mut open: Vec<_> = near.keys().copied().collect();
    while let Some(file) = open.pop() {
        if !left.get(file).is_some_and(|n| n.contains(&0)) {
            continue;
        }
        left.remove(file);
        for (side, others) in near[file].iter().enumerate() {
            for other in others {
                if let Some(n) = left.get_mut(other) {
                    n[1 - side] -= 1;
                    open.push(other);
                }
            }
        }
    }
    left.into_keys().collect()
}

/// The names one file takes from others and what its declarations need, with
/// the number of entries. `find` gives a module, nothing for code outside the
/// project, or an error.
fn describe<'a>(
    file: &str,
    found: &declarations::Declarations,
    links: &Links,
    mapping: &Map<String, String>,
    drops_inline_types: bool,
    find: impl Fn(&str, &'static str) -> Result<Option<&'a str>, ()>,
) -> (Value, usize) {
    let mut known = Map::new();
    let mut find = |path, kind| {
        *known
            .entry((path, kind))
            .or_insert_with(|| find(path, kind))
    };
    let mut imports = Vec::new();
    let mut unknown = Set::new();
    let mut locals = Set::new();
    // Whether every name of a statement is known.
    let mut statements = Map::<usize, (&str, bool)>::new();
    for b in &found.bindings {
        let erased = b.kind == "type" || b.inline_type && drops_inline_types;
        match find(b.path, b.kind) {
            Ok(Some(to)) => {
                let mut import = json!({"to":mapping[to],"symbol":b.symbol,"local":b.local});
                if erased {
                    import["type"] = json!(true);
                } else {
                    locals.extend(b.local);
                }
                // The map counts `export { type X } from` as a runtime link.
                if !erased || b.kind == "reexport" {
                    statements.entry(b.statement).or_insert((to, true)).1 &= b.symbol.is_some();
                }
                imports.push(import);
            }
            Err(()) if !erased => {
                unknown.extend(b.local);
                locals.extend(b.local);
            }
            _ => (),
        }
    }
    let mut named = Map::<&str, usize>::new();
    for (to, _) in statements.values().filter(|(_, named)| *named) {
        *named.entry(to).or_default() += 1;
    }
    let mut unnamed = Map::new();
    for ((_, to), e) in links
        .range((file, "")..)
        .take_while(|((from, _), _)| *from == file)
    {
        let count = named.get(to).copied().unwrap_or(0);
        let others = (e.count - e.type_only).saturating_sub(count);
        if others > 0 {
            unnamed.insert(&mapping[*to], others);
        }
    }
    let mut size = imports.len() + unknown.len() + found.items.len();
    let mut items = Map::new();
    for (name, item) in &found.items {
        let mut opaque = item.opaque;
        let mut paths = Map::<&str, usize>::new();
        for &(kind, path) in &item.paths {
            let inline = kind == declarations::INLINE_TYPE;
            if kind == "type" || inline && drops_inline_types {
                continue;
            }
            match find(path, if inline { "reexport" } else { kind }) {
                Ok(Some(to)) => *paths.entry(&mapping[to]).or_default() += 1,
                Ok(None) => (),
                Err(()) => opaque = true,
            }
        }
        let mut uses = item.uses.clone();
        uses.retain(|id| id != name && (found.items.contains_key(id) || locals.contains(id)));
        size += uses.len();
        items.insert(name, json!({"uses":uses,"paths":paths,"opaque":opaque}));
    }
    (
        json!({"items":items,"imports":imports,"unknown":unknown,"unnamed":unnamed}),
        size,
    )
}

/// The caller selects the root. No commands, interpreters or package managers
/// are invoked. Resolution uses only the already inventoried relative names.
pub fn capture(root: &Path) -> Result<Value, String> {
    capture_with_excludes(root, &[])
}

/// Portable capture with optional caller-configured relative path exclusions. It reads
/// all the Rust of the repository like the other languages, without its manifests.
pub fn capture_with_excludes(root: &Path, exclude_paths: &[String]) -> Result<Value, String> {
    Inventory::read(root, exclude_paths)?.report(Projects::default())
}

impl Inventory {
    pub(crate) fn read(root: &Path, exclude_paths: &[String]) -> Result<Self, String> {
        let mut inv = Self {
            excludes: exclude_paths.to_vec(),
            ..Self::default()
        };
        inv.walk(root, root, 0)?;
        inv.load_extended_tsconfigs(root)?;
        Ok(inv)
    }

    /// The Rust files of these projects keep the links of the Rust profile.
    pub(crate) fn report(mut self, projects: Projects) -> Result<Value, String> {
        let rust = projects::Rust::new(&projects, &self.excludes);
        self.sources
            .retain(|file, _| !read_with_cargo(&projects.roots, file));
        self.tests.retain(|file| !rust.modules.contains_key(file));
        // Code that no target of a project uses.
        let unused = |file: &&String| {
            let used = rust.modules.contains_key(*file) || self.tests.contains(*file);
            file.ends_with(".rs") && !used
        };
        self.skipped += rust.files.keys().filter(unused).count();
        report(self, &projects, rust)
    }
}

fn report(
    mut inv: Inventory,
    projects: &Projects,
    mut rust: projects::Rust,
) -> Result<Value, String> {
    if inv.sources.is_empty() && rust.modules.is_empty() {
        return Err("PORTABLE_NO_SUPPORTED_SOURCE".into());
    }
    let mut analyzed_sources = Map::new();
    let mut extracted = Vec::new();
    let mut unknown = Vec::new();
    let mut unknown_reasons = Map::<&str, usize>::new();
    let mut token_limit_files = 0usize;

    for (file, (lang, text)) in inv.sources {
        match extract::imports(&text, lang) {
            Ok(imports) => {
                extracted.push((file.clone(), lang, imports));
                analyzed_sources.insert(file, (lang, text));
            }
            Err(e) if e == "PORTABLE_TOKEN_LIMIT" => {
                inv.skipped += 1;
                token_limit_files += 1;
                *unknown_reasons.entry("token_limit_exceeded").or_insert(0) += 1;
                if unknown.len() < MAX_UNKNOWN {
                    let key = digest(&file);
                    unknown.push(json!({
                        "file": file,
                        "line": 1,
                        "kind": "file",
                        "reason": "token_limit_exceeded",
                        "target_id": key
                    }));
                }
            }
            Err(e) => return Err(e),
        }
    }

    if analyzed_sources.is_empty() && rust.modules.is_empty() {
        return Err(if token_limit_files > 0 {
            "PORTABLE_TOKEN_LIMIT".into()
        } else {
            "PORTABLE_NO_SUPPORTED_SOURCE".into()
        });
    }

    let js_resolver = js_config::JsResolver::build(&inv.json_configs, &inv.unread_configs);
    let mut mapping = Map::new();
    let mut ids = Set::new();
    let mut languages = Map::<Lang, usize>::new();
    let mut index = resolve::Index::default();
    for (file, (lang, text)) in &analyzed_sources {
        let id = file_id(file);
        if !ids.insert(id.clone()) {
            return Err("PORTABLE_ID_COLLISION".into());
        }
        mapping.insert(file.clone(), id);
        *languages.entry(*lang).or_default() += 1;
        index.add(file, lang, text)?;
    }
    for (file, (id, _)) in &rust.modules {
        if !ids.insert(id.clone()) {
            return Err("PORTABLE_ID_COLLISION".into());
        }
        mapping.insert(file.clone(), id.clone());
        *languages.entry("rust").or_default() += 1;
    }
    let mut links = Links::new();
    let mut resolved = 0usize;
    // Files with an import that can lead anywhere in the project.
    let mut unsettled = Set::new();
    let project = open::Project::new(
        &index,
        [&analyzed_sources, &inv.test_sources],
        &inv.files,
        &inv.go_roots,
        &js_resolver,
        js_config::Settings::new(&inv.json_configs, &inv.files),
    );
    let mut open = open::Open::default();
    // Those of types only cannot close a cycle, but they can break a rule.
    let mut types = open::Open::default();
    for (file, lang, imports) in &extracted {
        for import in imports {
            let result = index.resolve(
                file,
                lang,
                import,
                &analyzed_sources,
                &inv.go_roots,
                &js_resolver,
            );
            let type_only = !project.runs(file, import);
            let js = matches!(*lang, "javascript" | "typescript");
            // Even when it leads back to its own file.
            let list = if type_only { &mut types } else { &mut open };
            if let Some(target) = result.ok().filter(|_| js) {
                let others = project.others(file, import, target);
                if !others.is_empty() {
                    list.add(&project, file, lang, import, "several_targets", &others);
                }
            }
            match result {
                Ok(target) if target != file => {
                    resolved += 1;
                    let edge = links.entry((file.as_str(), target)).or_default();
                    edge.count += 1;
                    // Always keep the line of one import that exists at runtime.
                    if !type_only
                        && edge.type_only >= MAX_EVIDENCE
                        && edge.type_only + 1 == edge.count
                    {
                        edge.examples.pop();
                    }
                    edge.type_only += usize::from(type_only);
                    if edge.examples.len() < MAX_EVIDENCE {
                        let mut e = json!({"file":file,"line":import.line,"to":target,
                            "contexts":["portable",import.kind]});
                        if type_only {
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
                    let outside = match type_only {
                        true => project.outside_types(file, &import.path, reason),
                        false => project.outside(file, &import.path, reason),
                    };
                    if other.is_err() && js && !outside {
                        if !type_only {
                            unsettled.insert(&mapping[file]);
                        }
                        list.add(&project, file, lang, import, reason, &Set::new());
                    }
                    *unknown_reasons.entry(reason).or_insert(0usize) += 1;
                    if unknown.len() < MAX_UNKNOWN {
                        // Keep two opaque imports distinct when their line numbers move.
                        let key = digest(json!([import.path, import.member]).to_string());
                        unknown.push(json!({"file":file,"line":import.line,"kind":import.kind,"reason":reason,"target_id":key}));
                    }
                }
            }
        }
        if matches!(*lang, "javascript" | "typescript") {
            open.add_overlooked(&project, file, lang, imports);
        }
    }
    let runtime = links.iter().filter(|(_, e)| e.count > e.type_only);
    let mut open_imports = open.report(&project, runtime.map(|(link, _)| *link));
    if let Some(types) = types.listed() {
        open_imports["types"] = types;
    }
    let mut described = Map::new();
    let mut room = MAX_DETAILS;
    for file in looping(&links) {
        let (lang, text) = &analyzed_sources[file];
        if !matches!(*lang, "javascript" | "typescript") {
            continue;
        }
        let Some(found) = declarations::declarations(text, extract::may_hold_elements(file)) else {
            continue;
        };
        let find = |path: &str, kind| {
            let import = extract::Import {
                kind,
                line: 0,
                path: path.to_owned(),
                member: None,
                inline_types: false,
            };
            let roots = &inv.go_roots;
            match index.resolve(file, lang, &import, &analyzed_sources, roots, &js_resolver) {
                Ok(to) if to != file => Ok(Some(to)),
                Err(reason) if project.outside(file, path, reason) => Ok(None),
                _ => Err(()),
            }
        };
        let drops = js_resolver.drops_inline_types(file);
        let (facts, size) = describe(file, &found, &links, &mapping, drops, find);
        if size <= room {
            room -= size;
            described.insert(&mapping[file], facts);
        }
    }
    let mut degree = Map::<&str, (usize, usize)>::new();
    let mut edges = Vec::new();
    for ((a, b), e) in links {
        degree.entry(&mapping[a]).or_default().1 += 1;
        degree.entry(&mapping[b]).or_default().0 += 1;
        let mut kinds = json!({"import":e.count});
        if e.type_only > 0 {
            kinds["typeOnly"] = json!(e.type_only);
        }
        edges.push(json!({"from":mapping[a],"to":mapping[b],"weight":e.count,"kinds":kinds,"evidence":e.examples}));
    }
    for (from, to, edge) in &rust.edges {
        degree.entry(from).or_default().1 += 1;
        degree.entry(to).or_default().0 += 1;
        edges.push(edge.clone());
    }
    let mut modules = Vec::new();
    let mut generated_files = Vec::new();
    for (file, id) in &mapping {
        let (written, loc) = match analyzed_sources.get(file) {
            Some((_, text)) => (generated(file, text), text.lines().count() as u64),
            None => (projects.generated.contains(file), rust.modules[file].1),
        };
        if written {
            generated_files.push(file);
        }
        let (ins, outs) = degree.get(id.as_str()).copied().unwrap_or_default();
        let instability = (ins + outs > 0).then(|| outs as f64 / (ins + outs) as f64);
        modules.push(json!({"id":id,"label":file,"path":file,"files":1,"loc":loc,
            "fanIn":ins,"fanOut":outs,"instability":instability,"entry":[file]}));
    }
    let truncated = unknown_reasons.values().sum::<usize>() > MAX_UNKNOWN;
    // The Rust profile lists them all.
    for item in &rust.unresolved {
        if item["kind"] == "import" {
            let reason = item["reason"].as_str().unwrap_or_default();
            *unknown_reasons.entry(reason).or_default() += 1;
        }
    }
    unknown.extend(rust.unresolved.iter().cloned());
    let imports = rust.edges.iter().map(|(_, _, e)| &e["kinds"]["import"]);
    resolved += imports.filter_map(Value::as_u64).sum::<u64>() as usize;
    let unresolved = unknown_reasons.values().sum::<usize>();
    let mut files = inv.files;
    files.append(&mut rust.files);
    let revision = digest(serde_json::to_vec(&files).map_err(|_| "PORTABLE_DIGEST")?);
    let mut excluded_roles = vec![
        "tests",
        "fixtures",
        "generated",
        "build",
        "vendor",
        "hidden",
        "sensitive",
        "unsupported",
        "links",
    ];
    if !inv.excludes.is_empty() {
        excluded_roles.push("configured");
    }
    let mut limitations = vec![
        "advisory_only",
        "lexical_scan",
        "source_subset",
        "no_compiler",
        "no_runtime_resolution",
        "no_api_extraction",
        "bounded_evidence",
    ];
    if token_limit_files > 0 {
        limitations.push("token_limit_exceeded");
    }
    if !projects.unread.is_empty() {
        limitations.push("cargo_project_not_read");
    }
    let mut report = json!({
        "graph":{
            "schema_version":1,"repository":{"name":"local","revision":revision},
            "grouping":{"depth":1,"packageBoundaries":false,"groups":[]},
            "excluded":{"roles":excluded_roles,"files":inv.tests.len()+inv.skipped},
            "modules":modules,"fileModules":mapping,"edges":edges,
            "unresolved":{"items":unknown,"counts":unknown_reasons,"truncated":truncated,"advisory":true}
        },
        "files":files,"public_api":[],
        "coverage":{"profile":"portable-static-v1","languages":languages.keys().collect::<Vec<_>>(),
            "files_by_language":languages,"production_files":modules.len(),"test_files":inv.tests,
            "skipped_entries":inv.skipped,"imports":resolved+unresolved,"observed_imports":resolved,
            "observed_import_edges":edges.len(),"confirmed_imports":0,"confirmed_import_edges":0,
            "unresolved_imports":unresolved,"public_signatures":0,
            "complete":false,"imports_complete":false,"public_api_complete":false,
            "syntax_complete":false,"semantic_complete":false,
            "limitations":limitations,"open_imports":open_imports}
    });
    if !projects.roots.is_empty() || !projects.unread.is_empty() {
        report["coverage"]["rust"] = projects.coverage(&rust);
        let known = !rust.cut;
        report["coverage"]["module_holders"] = json!(known.then_some(rust.holders));
        report["coverage"]["passed_names"] = json!(known.then_some(rust.passed));
    }
    if !described.is_empty() {
        report["declarations"] = json!({"modules":described,"unsettled":unsettled});
    }
    if !generated_files.is_empty() {
        report["coverage"]["generated_files"] = json!(generated_files);
    }
    Ok(report)
}
