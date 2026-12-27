//! Pure static resolution of JavaScript/TypeScript `tsconfig.json`, `jsconfig.json`,
//! and `package.json` manifests inside the scanned root.
//! Never executes code or reads outside the inventoried tree.

use super::lex::Lang;
use super::paths::{dir, join, skip};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

pub(super) const MAX_EXTENDS_DEPTH: usize = 4;
const MAX_CONDITION_DEPTH: usize = 8;

const SOURCE_EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"];
/// Usual places for compiled files.
const BUILD_DIRS: &[&str] = &["dist", "build", "out", "lib", "esm", "cjs"];
/// Folders and suffixes that only tell published formats apart. `es` is also a
/// language, so it counts only inside a build folder.
const FORMAT_DIRS: &[&str] = &["esm", "cjs", "es", "commonjs", "types", "src"];
const FORMAT_SUFFIXES: &[&str] = &[".esm", ".cjs"];
/// React Native reads `x.ios.ts` before `x.ts`.
const PLATFORMS: &[&str] = &["ios", "android", "native", "web", "windows", "macos"];

const ESM_CONDITIONS: &[&str] = &[
    "source",
    "development",
    "bun",
    "typescript",
    "import",
    "module",
    "default",
    "node",
    "browser",
    "require",
    "types",
];

const CJS_CONDITIONS: &[&str] = &[
    "source",
    "development",
    "bun",
    "typescript",
    "require",
    "default",
    "node",
    "browser",
    "import",
    "module",
    "types",
];

fn export_conditions(import_kind: &str) -> &'static [&'static str] {
    if import_kind == "require" {
        CJS_CONDITIONS
    } else {
        ESM_CONDITIONS
    }
}

#[derive(Clone, Debug)]
struct PathRule {
    prefix: String,
    suffix: String,
    wildcard: bool,
    targets: Vec<String>,
}

/// Settings followed from one `tsconfig.json` through `references`.
const MAX_REFERENCES: usize = 256;

/// Options that keep `import { type X } from` in the compiled program.
const KEEPS_TYPES: [&str; 3] = [
    "verbatimModuleSyntax",
    "preserveValueImports",
    "importsNotUsedAsValues",
];

#[derive(Clone, Debug, Default)]
struct RawTsConfig {
    extends: Vec<String>,
    references: Vec<String>,
    keeps_types: [Option<bool>; 3],
    base_url: Option<String>,
    paths: Option<Vec<PathRule>>,
    out_dir: Option<String>,
    root_dir: Option<String>,
    declaration_dir: Option<String>,
}

#[derive(Clone, Debug, Default)]
struct EffectiveTsConfig {
    /// Whether each of `KEEPS_TYPES` is on.
    keeps_types: [Option<bool>; 3],
    /// Some inherited settings could not be read.
    partial: bool,
    base_url: Option<String>,
    paths_base: String,
    paths: Vec<PathRule>,
    out_dir: Option<String>,
    root_dir: Option<String>,
    declaration_dir: Option<String>,
}

#[derive(Clone, Debug)]
struct PackageInfo {
    dir: String,
    name: Option<String>,
    exports: Option<Value>,
    imports: Option<Value>,
    main: Option<String>,
    module: Option<String>,
    types: Option<String>,
    /// Replaces the entry, or some files and packages, in a browser.
    browser: Option<Value>,
    /// The same for React Native.
    native: Option<Value>,
    /// Packages it installs from a registry.
    dependencies: Set<String>,
    in_workspace: bool,
}

/// One import being resolved against a manifest.
#[derive(Clone, Copy)]
struct Request<'r> {
    file: &'r str,
    subpath: &'r str,
    kind: &'r str,
    /// Look for the source of any published form. Tried only once the exact
    /// forms found nothing, so it never displaces them.
    published: bool,
    /// The manifest names declarations and no code for this import.
    types_only: bool,
    /// Follow every condition and entry that can run, not only the first one.
    every: bool,
    /// Set when an alias led to a package only through a published form.
    guessed: &'r Cell<bool>,
    /// With `every`, the code that a manifest names and that is no source.
    missed: &'r RefCell<Set<String>>,
}

impl Request<'_> {
    /// What the import itself names is not a mere format.
    fn names(&self, segment: &str) -> bool {
        let asked = strip_js_extension(self.subpath).unwrap_or(self.subpath);
        asked.split(['/', '#']).any(|part| part == segment)
    }
}

#[derive(Default)]
pub(super) struct JsResolver {
    tsconfigs: Map<String, EffectiveTsConfig>,
    packages_by_dir: Map<String, PackageInfo>,
    packages_by_name: Map<String, Vec<String>>,
    tsconfig_dirs: Map<String, (Option<String>, Option<String>)>,
    /// For each directory with settings, whether `import { type X } from` disappears.
    drops_types: Map<String, bool>,
    /// Directories whose main settings could not be read.
    unread: Set<String>,
    /// Scopes such as `@acme` that name packages of this repository.
    scopes: Set<String>,
    /// Names of packages of this repository that are not read.
    local: Set<String>,
    /// Whether the repository holds several packages.
    several: bool,
    /// Packages declared with any version, and never with a real one.
    unversioned: Set<String>,
    /// Packages that a manifest declares with a real version.
    versioned: Set<String>,
}

/// The settings files, to tell which ones decide where an import leads.
pub(super) struct Settings<'a> {
    digests: &'a Map<String, String>,
    /// Each `package.json`, without its content if it could not be read.
    packages: Map<&'a str, Option<Value>>,
    /// Compiler settings and the files each one extends or references.
    configs: Map<&'a str, Vec<String>>,
}

impl<'a> Settings<'a> {
    pub fn new(manifests: &'a Map<String, String>, digests: &'a Map<String, String>) -> Self {
        let mut packages = Map::new();
        let mut configs = Map::new();
        for path in digests.keys() {
            let text = manifests.get(path);
            let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
            if name == "package.json" {
                packages.insert(path.as_str(), text.and_then(|t| parse_package(t)));
            } else if text.is_some() || is_extends_root(path) {
                let text = text.map_or("", String::as_str);
                let mut next: Vec<_> = extends_candidates(path, text).flatten().collect();
                let raw = parse_jsonc(text).map(|v| parse_raw_tsconfig(&v));
                for reference in raw.into_iter().flat_map(|raw| raw.references) {
                    if let Some(target) = join(dir(path), &reference) {
                        next.extend(join(&target, "tsconfig.json"));
                        next.push(target);
                    }
                }
                configs.insert(path.as_str(), next);
            }
        }
        Self {
            digests,
            packages,
            configs,
        }
    }

    /// What can replace the file that a relative import of `file` names, or give
    /// the entry of the folder `target`.
    pub fn replacements(&self, file: &str, target: &str) -> Map<&str, Value> {
        let mut seen = Map::new();
        for (path, manifest) in &self.packages {
            let folder = dir(path);
            let above = |f: &str| folder.is_empty() || strip_dir_prefix(f, folder).is_some();
            if folder != target && !above(file) && !above(target) {
                continue;
            }
            let Some(manifest) = manifest else {
                seen.insert(*path, json!(self.digests[*path]));
                continue;
            };
            let entries = ["main", "module"].iter().filter(|_| folder == target);
            let maps = ["browser", "react-native"].iter();
            let maps = maps.filter(|key| folder == target || manifest[key].is_object());
            let entries = entries.chain(maps).map(|key| (*key, &manifest[key]));
            let entries: Map<_, _> = entries.filter(|(_, value)| !value.is_null()).collect();
            if !entries.is_empty() {
                seen.insert(*path, json!(entries));
            }
        }
        seen
    }

    /// What decides where this file finds a package or an alias. A release of
    /// the project or another dependency does not count.
    pub fn context(&self, file: &str, spec: &str) -> Map<&str, Value> {
        let above = |path: &str| {
            let folder = dir(path);
            folder.is_empty() || strip_dir_prefix(file, folder).is_some()
        };
        let (package, _) = split_package_spec(spec);
        let mut seen = Map::new();
        for (path, manifest) in &self.packages {
            let Some(manifest) = manifest else {
                if above(path) {
                    seen.insert(*path, json!(self.digests[*path]));
                }
                continue;
            };
            // An alias such as `#core` can lead to any package.
            if above(path) || manifest["name"] == package || spec.starts_with('#') {
                let entry = ["name", "exports", "imports", "main", "module", "types"]
                    .iter()
                    .chain(&["typings", "browser", "react-native", "workspaces"])
                    .map(|key| &manifest[key])
                    .chain(DEPENDENCIES.iter().map(|key| &manifest[key][package]));
                seen.insert(*path, entry.cloned().collect());
            }
        }
        let roots = self.configs.keys().filter(|path| above(path));
        let mut queue: Vec<_> = roots.filter(|path| is_extends_root(path)).collect();
        while let Some(path) = queue.pop() {
            if seen.insert(*path, json!(self.digests[*path])).is_none() {
                let next = self.configs[path].iter();
                queue.extend(next.filter_map(|p| Some(self.configs.get_key_value(p.as_str())?.0)));
            }
        }
        seen
    }
}

pub(super) fn is_js_config_manifest(name: &str) -> bool {
    name == "package.json"
        || name == "tsconfig.json"
        || name == "jsconfig.json"
        || (name.starts_with("tsconfig.") && name.ends_with(".json"))
        || (name.starts_with("jsconfig.") && name.ends_with(".json"))
}

/// Whether capture starts following `extends` from this file.
pub fn is_extends_root(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    name != "package.json" && is_js_config_manifest(&name)
}

/// Candidate files for each relative `extends` entry, in lookup order.
/// Lazy because joined paths can be far larger than the config that lists them.
pub fn extends_candidates<'a>(
    path: &'a str,
    text: &str,
) -> impl Iterator<Item = Vec<String>> + use<'a> {
    let base = dir(path);
    extract_extends(text)
        .into_iter()
        .filter(|spec| spec.starts_with("./") || spec.starts_with("../"))
        .filter_map(move |spec| join(base, &spec))
        .map(|target| {
            if target.ends_with(".json") {
                vec![target]
            } else if target.is_empty() {
                vec![".json".to_owned(), "tsconfig.json".to_owned()]
            } else {
                vec![format!("{target}.json"), format!("{target}/tsconfig.json")]
            }
        })
}

/// Strip JSONC comments (`//`, `/* ... */`) and trailing commas before `}` or `]`.
pub(super) fn strip_jsonc(input: &str) -> String {
    let b = input.as_bytes();
    let mut no_comments = Vec::with_capacity(b.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        if in_str {
            no_comments.push(b[i]);
            if b[i] == b'\\' && i + 1 < b.len() {
                i += 1;
                no_comments.push(b[i]);
            } else if b[i] == b'"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b[i] == b'"' {
            in_str = true;
            no_comments.push(b[i]);
            i += 1;
        } else if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'/' {
            i += 2;
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if i + 1 < b.len() && b[i] == b'/' && b[i + 1] == b'*' {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                if b[i] == b'\n' {
                    no_comments.push(b'\n');
                }
                i += 1;
            }
            i = (i + 2).min(b.len());
        } else {
            no_comments.push(b[i]);
            i += 1;
        }
    }

    // Second pass: remove trailing commas before `}` or `]` outside strings.
    let mut out = Vec::with_capacity(no_comments.len());
    let mut j = 0;
    let mut in_str = false;
    while j < no_comments.len() {
        let c = no_comments[j];
        if in_str {
            out.push(c);
            if c == b'\\' && j + 1 < no_comments.len() {
                j += 1;
                out.push(no_comments[j]);
            } else if c == b'"' {
                in_str = false;
            }
            j += 1;
            continue;
        }
        if c == b'"' {
            in_str = true;
            out.push(c);
            j += 1;
            continue;
        }
        if c == b',' {
            let mut k = j + 1;
            while k < no_comments.len() && no_comments[k].is_ascii_whitespace() {
                k += 1;
            }
            if k < no_comments.len() && matches!(no_comments[k], b'}' | b']') {
                j += 1;
                continue;
            }
        }
        out.push(c);
        j += 1;
    }
    String::from_utf8(out).unwrap_or_default()
}

/// Some editors start a file with an invisible mark, which tools ignore.
fn unmarked(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

fn parse_jsonc(text: &str) -> Option<Value> {
    serde_json::from_str(&strip_jsonc(unmarked(text))).ok()
}

fn parse_package(text: &str) -> Option<Value> {
    serde_json::from_str(unmarked(text)).ok()
}

pub(super) fn extract_extends(text: &str) -> Vec<String> {
    let Some(val) = parse_jsonc(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(ext) = val.get("extends") {
        if let Some(s) = ext.as_str() {
            out.push(s.to_owned());
        } else if let Some(arr) = ext.as_array() {
            for item in arr.iter().filter_map(Value::as_str) {
                out.push(item.to_owned());
            }
        }
    }
    out
}

fn parse_path_rule(pattern: &str, targets: &Value) -> Option<PathRule> {
    let list: Vec<String> = targets
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 512)
        .map(ToOwned::to_owned)
        .collect();
    if list.is_empty() {
        return None;
    }
    if let Some((prefix, suffix)) = pattern.split_once('*') {
        if suffix.contains('*') {
            return None;
        }
        Some(PathRule {
            prefix: prefix.to_owned(),
            suffix: suffix.to_owned(),
            wildcard: true,
            targets: list,
        })
    } else {
        Some(PathRule {
            prefix: pattern.to_owned(),
            suffix: String::new(),
            wildcard: false,
            targets: list,
        })
    }
}

fn parse_raw_tsconfig(val: &Value) -> RawTsConfig {
    let mut cfg = RawTsConfig::default();
    if let Some(ext) = val.get("extends") {
        if let Some(s) = ext.as_str() {
            cfg.extends.push(s.to_owned());
        } else if let Some(arr) = ext.as_array() {
            for item in arr.iter().filter_map(Value::as_str) {
                cfg.extends.push(item.to_owned());
            }
        }
    }
    if let Some(list) = val.get("references").and_then(Value::as_array) {
        cfg.references = list
            .iter()
            .filter_map(|r| r.get("path").and_then(Value::as_str))
            .map(ToOwned::to_owned)
            .collect();
    }
    if let Some(co) = val.get("compilerOptions").and_then(Value::as_object) {
        cfg.keeps_types = KEEPS_TYPES.map(|name| {
            let value = co.get(name).filter(|v| !v.is_null())?;
            Some(*value != Value::Bool(false) && value.as_str() != Some("remove"))
        });
        cfg.base_url = co
            .get("baseUrl")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        cfg.out_dir = co
            .get("outDir")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        cfg.root_dir = co
            .get("rootDir")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        cfg.declaration_dir = co
            .get("declarationDir")
            .and_then(Value::as_str)
            .map(ToOwned::to_owned);
        if let Some(paths_obj) = co.get("paths").and_then(Value::as_object) {
            let mut rules = Vec::new();
            for (pat, targets) in paths_obj {
                if let Some(rule) = parse_path_rule(pat, targets) {
                    rules.push(rule);
                }
            }
            cfg.paths = Some(rules);
        }
    }
    cfg
}

fn is_test_or_fixture_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    lower.split('/').any(|s| {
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
    })
}

fn matches_workspace_glob(pattern: &str, pkg_dir: &str) -> bool {
    let pat = pattern
        .trim()
        .trim_start_matches("./")
        .trim_end_matches('/');
    if pat.is_empty() || pat.starts_with('!') {
        return false;
    }
    glob_match_segments(
        &pat.split('/').collect::<Vec<_>>(),
        &pkg_dir
            .split('/')
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>(),
    )
}

pub(super) fn glob_match_segments(pat: &[&str], path: &[&str]) -> bool {
    match (pat.first(), path.first()) {
        (None, None) => true,
        (Some(&"**"), _) => {
            glob_match_segments(&pat[1..], path)
                || (!path.is_empty() && glob_match_segments(pat, &path[1..]))
        }
        (Some(p), Some(s)) => glob_match_part(p, s) && glob_match_segments(&pat[1..], &path[1..]),
        _ => false,
    }
}

fn glob_match_part(pat: &str, text: &str) -> bool {
    if pat == "*" {
        return true;
    }
    if !pat.contains('*') {
        return pat == text;
    }
    let parts: Vec<&str> = pat.split('*').collect();
    let mut rest = text;
    if !parts[0].is_empty() {
        let Some(after) = rest.strip_prefix(parts[0]) else {
            return false;
        };
        rest = after;
    }
    let last = *parts.last().unwrap();
    if !last.is_empty() {
        let Some(before) = rest.strip_suffix(last) else {
            return false;
        };
        rest = before;
    }
    for mid in &parts[1..parts.len() - 1] {
        if mid.is_empty() {
            continue;
        }
        let Some(pos) = rest.find(mid) else {
            return false;
        };
        rest = &rest[pos + mid.len()..];
    }
    true
}

fn resolve_extends_target(
    base_file: &str,
    spec: &str,
    raw_configs: &Map<String, RawTsConfig>,
) -> Option<String> {
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return None;
    }
    let base_dir = dir(base_file);
    let candidate = join(base_dir, spec)?;
    if raw_configs.contains_key(&candidate) {
        return Some(candidate);
    }
    if !candidate.ends_with(".json") {
        let with_ext = format!("{candidate}.json");
        if raw_configs.contains_key(&with_ext) {
            return Some(with_ext);
        }
        let nested = if candidate.is_empty() {
            "tsconfig.json".to_owned()
        } else {
            format!("{candidate}/tsconfig.json")
        };
        if raw_configs.contains_key(&nested) {
            return Some(nested);
        }
    }
    None
}

fn resolve_effective_tsconfig(
    path: &str,
    raw_configs: &Map<String, RawTsConfig>,
    depth: usize,
    visited: &mut Set<String>,
) -> EffectiveTsConfig {
    let unread = EffectiveTsConfig {
        partial: true,
        ..Default::default()
    };
    let Some(raw) = raw_configs.get(path) else {
        return unread;
    };
    if depth > MAX_EXTENDS_DEPTH || !visited.insert(path.to_owned()) {
        return unread;
    }
    let cfg_dir = dir(path);
    let mut effective = EffectiveTsConfig {
        paths_base: cfg_dir.to_owned(),
        ..Default::default()
    };

    // In TS 5+, extends can be a list; earlier entries have lower precedence than later entries.
    for ext in &raw.extends {
        if let Some(parent_path) = resolve_extends_target(path, ext, raw_configs) {
            let parent = resolve_effective_tsconfig(&parent_path, raw_configs, depth + 1, visited);
            if parent.base_url.is_some() {
                effective.base_url = parent.base_url;
            }
            if !parent.paths.is_empty() {
                effective.paths = parent.paths;
                effective.paths_base = parent.paths_base;
            }
            if parent.out_dir.is_some() {
                effective.out_dir = parent.out_dir;
            }
            if parent.root_dir.is_some() {
                effective.root_dir = parent.root_dir;
            }
            if parent.declaration_dir.is_some() {
                effective.declaration_dir = parent.declaration_dir;
            }
            for (own, inherited) in effective.keeps_types.iter_mut().zip(parent.keeps_types) {
                *own = inherited.or(*own);
            }
            // The compiler never looks for `<name>/tsconfig.json`.
            let exact = join(cfg_dir, ext)
                .is_some_and(|p| parent_path == p || parent_path == format!("{p}.json"));
            effective.partial |= parent.partial || !exact;
        } else {
            effective.partial = true;
        }
    }
    for (own, set) in effective.keeps_types.iter_mut().zip(raw.keeps_types) {
        *own = set.or(*own);
    }

    if let Some(base_url) = &raw.base_url {
        if let Some(joined) = join(cfg_dir, base_url) {
            effective.base_url = Some(joined);
        }
    }
    if let Some(out_dir) = &raw.out_dir {
        if let Some(joined) = join(cfg_dir, out_dir) {
            effective.out_dir = Some(joined);
        }
    }
    if let Some(root_dir) = &raw.root_dir {
        if let Some(joined) = join(cfg_dir, root_dir) {
            effective.root_dir = Some(joined);
        }
    }
    if let Some(declaration_dir) = &raw.declaration_dir {
        if let Some(joined) = join(cfg_dir, declaration_dir) {
            effective.declaration_dir = Some(joined);
        }
    }
    if let Some(paths) = &raw.paths {
        effective.paths = paths.clone();
        effective.paths_base = effective
            .base_url
            .clone()
            .unwrap_or_else(|| cfg_dir.to_owned());
    } else if raw.base_url.is_some() {
        if let Some(b) = &effective.base_url {
            effective.paths_base = b.clone();
        }
    }

    visited.remove(path);
    effective
}

/// Whether `import { type X } from` disappears under the settings in `path`.
/// Often an empty `tsconfig.json` points to the settings really used, so those
/// `beside` it and every reference must agree. Any doubt means no.
fn drops_types(
    path: &str,
    beside: &[&String],
    raw_configs: &Map<String, RawTsConfig>,
    drops_alone: &Map<&String, bool>,
) -> bool {
    if !is_tsconfig(path) {
        return false;
    }
    let mut seen = Set::new();
    let mut queue: Vec<String> = beside.iter().map(|p| (*p).clone()).collect();
    while let Some(path) = queue.pop() {
        if seen.contains(&path) {
            continue;
        }
        if seen.len() == MAX_REFERENCES || drops_alone.get(&path) != Some(&true) {
            return false;
        }
        for reference in &raw_configs[&path].references {
            let target = join(dir(&path), reference).and_then(|t| {
                if t.ends_with(".json") {
                    Some(t)
                } else {
                    join(&t, "tsconfig.json")
                }
            });
            let Some(target) = target else {
                return false;
            };
            queue.push(target);
        }
        seen.insert(path);
    }
    true
}

const DEPENDENCIES: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// The packages from a registry that a manifest declares, with their version.
fn installed(manifest: &Value) -> impl Iterator<Item = (&str, &str)> {
    DEPENDENCIES
        .iter()
        .filter_map(|key| manifest.get(key)?.as_object())
        .flatten()
        .filter_map(|(name, version)| Some((name.as_str(), version.as_str()?)))
        .filter(|(_, version)| {
            // The others point to local folders.
            !["workspace:", "file:", "link:", "portal:", ".", "/", "~/"]
                .iter()
                .any(|p| version.starts_with(p))
        })
}

/// Modules that ship with Node.js, besides the `node:` prefix.
fn builtin(name: &str) -> bool {
    let subpath = matches!(
        name,
        "assert/strict" | "dns/promises" | "fs/promises" | "path/posix" | "path/win32"
    ) || matches!(
        name,
        "readline/promises" | "stream/consumers" | "stream/promises" | "stream/web"
    ) || matches!(name, "timers/promises" | "util/types");
    if subpath {
        return true;
    }
    matches!(
        name,
        "assert" | "async_hooks" | "buffer" | "child_process" | "cluster" | "console" | "crypto"
    ) || matches!(
        name,
        "dns" | "events" | "fs" | "http" | "http2" | "https" | "module" | "net" | "os" | "path"
    ) || matches!(
        name,
        "perf_hooks" | "process" | "querystring" | "readline" | "stream" | "string_decoder"
    ) || matches!(
        name,
        "timers" | "tls" | "tty" | "url" | "util" | "v8" | "vm" | "worker_threads" | "zlib"
    )
}

/// Whether a package of this name is likely in a folder that is never read,
/// such as `keys`. `dotenv` is a common package of the registry.
fn unread_folder(name: &str) -> bool {
    !name.starts_with("dotenv") && !name.contains('/') && skip(&name.to_ascii_lowercase())
}

fn is_tsconfig(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    name.starts_with("tsconfig.") && name.ends_with(".json")
}

impl JsResolver {
    /// `unread` names the settings files found but not read.
    pub fn build(manifests: &Map<String, String>, unread: &Set<String>) -> Self {
        let mut unread = unread.clone();
        let mut raw_tsconfigs = Map::new();
        let mut raw_packages = Vec::new();
        let mut workspace_globs = Vec::new();
        let mut resolver = Self::default();

        for (path, text) in manifests {
            let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
            if name == "package.json" {
                let folder = dir(path).rsplit('/').next().unwrap_or("");
                let Some(val) = parse_package(text) else {
                    resolver.local.insert(folder.to_owned());
                    continue;
                };
                if is_test_or_fixture_path(path) {
                    let name = val["name"].as_str();
                    resolver.local.extend(name.map(ToOwned::to_owned));
                    continue;
                }
                for (name, version) in installed(&val) {
                    if matches!(version.trim(), "" | "*") {
                        resolver.unversioned.insert(name.to_owned());
                    } else {
                        resolver.versioned.insert(name.to_owned());
                    }
                }
                if path == "package.json" {
                    if let Some(ws) = val.get("workspaces") {
                        if let Some(arr) = ws.as_array() {
                            workspace_globs
                                .extend(arr.iter().filter_map(Value::as_str).map(String::from));
                        } else if let Some(arr) = ws.get("packages").and_then(Value::as_array) {
                            workspace_globs
                                .extend(arr.iter().filter_map(Value::as_str).map(String::from));
                        }
                    }
                }
                let pkg_dir = dir(path).to_owned();
                let pkg_name = val
                    .get("name")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 214)
                    .map(ToOwned::to_owned);
                raw_packages.push(PackageInfo {
                    dir: pkg_dir,
                    name: pkg_name,
                    exports: val.get("exports").cloned(),
                    imports: val.get("imports").cloned(),
                    main: val
                        .get("main")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    module: val
                        .get("module")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    types: val
                        .get("types")
                        .or_else(|| val.get("typings"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned),
                    browser: val.get("browser").cloned(),
                    native: val.get("react-native").cloned(),
                    dependencies: installed(&val).map(|(n, _)| n.to_owned()).collect(),
                    in_workspace: false,
                });
            } else if name.ends_with(".json") {
                if let Some(val) = parse_jsonc(text) {
                    raw_tsconfigs.insert(path.clone(), parse_raw_tsconfig(&val));
                } else {
                    unread.insert(path.clone());
                }
            }
        }

        resolver.unversioned = &resolver.unversioned - &resolver.versioned;

        // Resolve primary tsconfig.json / jsconfig.json per directory (prefer tsconfig.json).
        let mut primary_by_dir: Map<String, String> = Map::new();
        for path in raw_tsconfigs.keys() {
            let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
            if name == "tsconfig.json" {
                primary_by_dir.insert(dir(path).to_owned(), path.clone());
            } else if name == "jsconfig.json" {
                primary_by_dir
                    .entry(dir(path).to_owned())
                    .or_insert_with(|| path.clone());
            }
        }
        let drops_alone: Map<&String, bool> = raw_tsconfigs
            .keys()
            .map(|path| {
                let eff = resolve_effective_tsconfig(path, &raw_tsconfigs, 0, &mut Set::new());
                (path, !eff.partial && !eff.keeps_types.contains(&Some(true)))
            })
            .collect();
        let mut beside: Map<&str, Vec<&String>> = Map::new();
        for path in raw_tsconfigs.keys().filter(|p| is_tsconfig(p)) {
            beside.entry(dir(path)).or_default().push(path);
        }
        for (cfg_dir, path) in primary_by_dir {
            let beside = beside.get(cfg_dir.as_str()).map_or(&[][..], Vec::as_slice);
            let drops = drops_types(&path, beside, &raw_tsconfigs, &drops_alone);
            resolver.drops_types.insert(cfg_dir.clone(), drops);
            let mut visited = Set::new();
            let eff = resolve_effective_tsconfig(&path, &raw_tsconfigs, 0, &mut visited);
            resolver
                .tsconfig_dirs
                .insert(cfg_dir.clone(), (eff.out_dir.clone(), eff.root_dir.clone()));
            resolver.tsconfigs.insert(cfg_dir, eff);
        }

        for path in &unread {
            resolver.drops_types.insert(dir(path).to_owned(), false);
            let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
            if name == "tsconfig.json" || name == "jsconfig.json" {
                resolver.unread.insert(dir(path).to_owned());
            }
        }

        for mut pkg in raw_packages {
            pkg.in_workspace = workspace_globs
                .iter()
                .any(|glob| matches_workspace_glob(glob, &pkg.dir));
            if let Some(name) = &pkg.name {
                // A repository of several packages can hold others in folders
                // that are not read.
                let several = !workspace_globs.is_empty() || !pkg.dir.is_empty();
                resolver.several |= several;
                if let Some((scope, _)) = name.split_once('/').filter(|_| several) {
                    resolver.scopes.insert(scope.to_owned());
                }
                resolver
                    .packages_by_name
                    .entry(name.clone())
                    .or_default()
                    .push(pkg.dir.clone());
            }
            resolver.packages_by_dir.insert(pkg.dir.clone(), pkg);
        }

        resolver
    }

    pub fn resolve<'a>(
        &self,
        file: &str,
        spec: &str,
        import_kind: &str,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) -> Result<(), &'static str> {
        self.find(file, spec, import_kind, None, sources, candidates)
    }

    /// Other files that this import loads on another platform or by another
    /// entry of a manifest. `target` is the one that `resolve` found. `unread`
    /// gives the file behind a path that is no source, if there can be one.
    pub fn others(
        &self,
        file: &str,
        spec: &str,
        import_kind: &str,
        target: &str,
        sources: &Map<String, (Lang, String)>,
        unread: impl Fn(&str) -> Option<String>,
    ) -> Set<String> {
        let mut found = Set::new();
        let missed = RefCell::default();
        let relative = spec.starts_with('.');
        if !relative {
            let _ = self.find(file, spec, import_kind, Some(&missed), sources, &mut found);
        }
        let stem = target.rsplit_once('.').map_or(target, |(stem, _)| stem);
        let index = |path: &str| path.rsplit('/').next() == Some("index");
        let folder = stem.strip_suffix("/index");
        let asked = spec.rsplit('/').next().unwrap_or("");
        // `./index` names the file, unless its folder is also called `index`.
        let named = asked.split('.').next() == Some("index") && !folder.is_some_and(index);
        // For `./b`, `b.ios.ts` also comes before `b/index.ts`.
        let folder = folder.filter(|_| !named);
        for stem in [stem].into_iter().chain(folder) {
            let beside = format!("{stem}.");
            for (name, _) in sources.range(beside.clone()..) {
                let Some(rest) = name.strip_prefix(&beside) else {
                    break;
                };
                let (platform, ext) = rest.split_once('.').unwrap_or((rest, ""));
                if PLATFORMS.contains(&platform) && SOURCE_EXTENSIONS.contains(&ext) {
                    found.insert(name.as_str());
                }
            }
        }
        // A file `b` that is not read also does.
        missed.borrow_mut().extend(folder.map(str::to_owned));
        let guessed = Cell::new(false);
        let request = Request {
            file,
            subpath: ".",
            kind: import_kind,
            published: false,
            types_only: true,
            every: true,
            guessed: &guessed,
            missed: &missed,
        };
        // A folder can name its entry, unless the import names the file.
        let folder = self.packages_by_dir.get(dir(target)).filter(|pkg| {
            index(stem)
                && !named
                && !spec.starts_with('#')
                && pkg.name.as_deref() != Some(split_package_spec(spec).0)
        });
        if let Some(pkg) = folder {
            self.resolve_entry(request, pkg, sources, &mut found);
        }
        // The manifest of the importer can replace a package by its name.
        if let Some(pkg) = self.nearest_package(file).filter(|_| !relative) {
            let maps = [&pkg.browser, &pkg.native].into_iter().flatten();
            for to in maps.filter_map(|map| map.get(spec)?.as_str()) {
                found.extend(self.pkg_targets(request, pkg, to, sources));
            }
        }
        // The one of the importer or of the target can replace a file.
        let packages = [file, target].map(|f| self.nearest_package(f));
        let mut packages: Vec<_> = packages.into_iter().flatten().collect();
        packages.dedup_by_key(|pkg| &pkg.dir);
        for pkg in packages {
            let maps = [&pkg.browser, &pkg.native].into_iter().flatten();
            for (from, to) in maps.filter_map(Value::as_object).flatten() {
                let key = Request {
                    missed: &RefCell::default(),
                    ..request
                };
                let from = self.pkg_targets(key, pkg, from, sources);
                if let Some(to) = to.as_str().filter(|_| from.contains(target)) {
                    found.extend(self.pkg_targets(request, pkg, to, sources));
                }
            }
        }
        // An alias can name a folder with a manifest.
        let folders: Vec<_> = missed.borrow().iter().cloned().collect();
        for pkg in folders.iter().filter_map(|f| self.packages_by_dir.get(f)) {
            self.resolve_entry(request, pkg, sources, &mut found);
        }
        found.remove(target);
        let missed = missed.into_inner();
        let missed = missed.iter().filter_map(|path| unread(path));
        let missed = missed.filter(|f| !sources.contains_key(f));
        let found = found.into_iter().map(str::to_owned);
        found.chain(missed).filter(|f| f != file).collect()
    }

    fn find<'a>(
        &self,
        file: &str,
        spec: &str,
        import_kind: &str,
        // To follow every condition. See `Request`.
        missed: Option<&RefCell<Set<String>>>,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) -> Result<(), &'static str> {
        let every = missed.is_some();
        let unused = RefCell::default();
        let missed = missed.unwrap_or(&unused);
        if spec.starts_with('#') {
            // Some repos also alias `#*` in tsconfig paths. A published form is
            // only a guess and comes last.
            for published in [false, true] {
                let guessed = Cell::new(false);
                let pkg = self.nearest_package(file);
                if let Some((pkg, imports)) = pkg.and_then(|p| Some((p, p.imports.as_ref()?))) {
                    let request = Request {
                        file,
                        subpath: spec,
                        kind: import_kind,
                        published,
                        types_only: true,
                        every,
                        guessed: &guessed,
                        missed,
                    };
                    if self.resolve_subpath_map(request, pkg, imports, true, sources, candidates)
                        && !guessed.get()
                        && !every
                    {
                        return Ok(());
                    }
                }
                let ts = self.nearest_tsconfig(file).filter(|_| !published);
                if every {
                    if let Some(ts) = ts {
                        self.resolve_ts_paths(ts, spec, missed, sources, candidates);
                    }
                    continue;
                }
                let guess = std::mem::take(candidates);
                if let Some(ts) = ts {
                    if self.resolve_ts_paths(ts, spec, missed, sources, candidates) {
                        return Ok(());
                    }
                }
                if !guess.is_empty() {
                    *candidates = guess;
                    return Ok(());
                }
            }
            return Err("package_or_alias");
        }

        // Not every tool reads the compiler settings, so with `every` the manifests
        // count too.
        // 1. Check nearest tsconfig.json / jsconfig.json `paths`.
        if let Some(ts) = self.nearest_tsconfig(file) {
            if self.resolve_ts_paths(ts, spec, missed, sources, candidates) && !every {
                return Ok(());
            }
        }

        // 2. Check nearest tsconfig.json / jsconfig.json `baseUrl` before workspace packages.
        if let Some(ts) = self.nearest_tsconfig(file) {
            if let Some(base_url) = &ts.base_url {
                if let Some(target) = join(base_url, spec) {
                    let mut found = Set::new();
                    resolve_ts_target(&target, sources, &mut found);
                    if found.is_empty() {
                        missed.borrow_mut().insert(target);
                    } else {
                        candidates.extend(found);
                        if !every {
                            return Ok(());
                        }
                    }
                }
            }
        }

        // 3. Check workspace and self `package.json` definitions.
        let guessed = Cell::new(false);
        let request = Request {
            file,
            subpath: spec,
            kind: import_kind,
            published: false,
            types_only: true,
            every,
            guessed: &guessed,
            missed,
        };
        if self.resolve_package_spec(request, spec, sources, candidates) {
            return Ok(());
        }

        Err("package_or_alias")
    }

    /// Whether `import { type X } from` in this file disappears before it runs.
    pub fn drops_inline_types(&self, file: &str) -> bool {
        let mut cur = dir(file);
        loop {
            if let Some(drops) = self.drops_types.get(cur) {
                return *drops;
            }
            if cur.is_empty() {
                return false;
            }
            cur = dir(cur);
        }
    }

    /// Whether the settings may give this name another meaning. The pattern
    /// `*` alone does not count.
    fn aliases(&self, file: &str, spec: &str) -> bool {
        let mut cur = dir(file);
        while !self.tsconfigs.contains_key(cur) && !cur.is_empty() && !self.unread.contains(cur) {
            cur = dir(cur);
        }
        if self.unread.contains(cur) {
            return true;
        }
        let rules = self.tsconfigs.get(cur).map_or(&[][..], |ts| &ts.paths);
        rules.iter().any(|rule| {
            if !rule.wildcard {
                return spec == rule.prefix;
            }
            rule.prefix.len() + rule.suffix.len() > 0
                && spec.len() >= rule.prefix.len() + rule.suffix.len()
                && spec.starts_with(&rule.prefix)
                && spec.ends_with(&rule.suffix)
        })
    }

    /// Whether a manifest puts a file of the project in place of a package.
    fn replaces(&self, file: &str, spec: &str) -> bool {
        self.nearest_package(file).is_some_and(|p| {
            let mut maps = [&p.browser, &p.native].into_iter().flatten();
            maps.any(|map| map[spec].is_string())
        })
    }

    /// The folder where names are looked up before packages.
    pub fn base_url(&self, file: &str) -> Option<&str> {
        self.nearest_tsconfig(file)?.base_url.as_deref()
    }

    /// Whether code of the project may stand behind this package name.
    fn local(&self, file: &str, spec: &str, name: &str) -> bool {
        let scope = name.split_once('/').map_or("", |(scope, _)| scope);
        self.packages_by_name.contains_key(name)
            || self.scopes.contains(scope)
            || self.local.contains(name)
            || self.several && (self.unversioned.contains(name) || unread_folder(name))
            || self.aliases(file, spec)
            || self.replaces(file, spec)
    }

    /// Whether an unresolved package name belongs to an installed package, and
    /// not to an alias that could not be read.
    pub fn installs(&self, file: &str, spec: &str) -> bool {
        if spec.starts_with("node:") {
            return true;
        }
        let (name, _) = split_package_spec(spec);
        if self.local(file, spec, name) {
            return false;
        }
        let mut cur = dir(file);
        loop {
            let package = self.packages_by_dir.get(cur);
            if package.is_some_and(|p| p.dependencies.contains(name)) {
                return true;
            }
            if cur.is_empty() {
                return builtin(spec);
            }
            cur = dir(cur);
        }
    }

    /// Whether the types of this name come from elsewhere: a declared `@types`
    /// package, or a tool or the runtime for a name such as `virtual:icons`.
    pub fn describes(&self, file: &str, spec: &str) -> bool {
        let (name, _) = split_package_spec(spec);
        let types = name.trim_start_matches('@').replace('/', "__");
        !self.local(file, spec, name)
            && (spec.contains(':') || self.installs(file, &format!("@types/{types}")))
    }

    /// Whether only another package of the repository declares this one. Most
    /// package managers put it within reach, but nothing says so.
    pub fn borrows(&self, file: &str, spec: &str) -> bool {
        let (name, _) = split_package_spec(spec);
        self.versioned.contains(name) && !self.local(file, spec, name)
    }

    fn nearest_tsconfig(&self, file: &str) -> Option<&EffectiveTsConfig> {
        let mut cur = dir(file);
        loop {
            if let Some(ts) = self.tsconfigs.get(cur) {
                return Some(ts);
            }
            if cur.is_empty() {
                return None;
            }
            cur = dir(cur);
        }
    }

    fn nearest_package(&self, file: &str) -> Option<&PackageInfo> {
        let mut cur = dir(file);
        loop {
            if let Some(pkg) = self.packages_by_dir.get(cur) {
                return Some(pkg);
            }
            if cur.is_empty() {
                return None;
            }
            cur = dir(cur);
        }
    }

    /// `missed` takes the targets that come before and are no source.
    fn resolve_ts_paths<'a>(
        &self,
        ts: &EffectiveTsConfig,
        spec: &str,
        missed: &RefCell<Set<String>>,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) -> bool {
        let mut best: Option<(&PathRule, &str)> = None;
        for rule in &ts.paths {
            if !rule.wildcard {
                if spec == rule.prefix {
                    best = Some((rule, ""));
                    break;
                }
            } else if spec.len() >= rule.prefix.len() + rule.suffix.len()
                && spec.starts_with(&rule.prefix)
                && spec.ends_with(&rule.suffix)
            {
                let stem = &spec[rule.prefix.len()..spec.len() - rule.suffix.len()];
                let better = match best {
                    None => true,
                    Some((prev, _)) => {
                        (rule.prefix.len(), rule.suffix.len())
                            > (prev.prefix.len(), prev.suffix.len())
                    }
                };
                if better {
                    best = Some((rule, stem));
                }
            }
        }

        let Some((rule, stem)) = best else {
            return false;
        };

        for raw_target in &rule.targets {
            let expanded = if rule.wildcard {
                raw_target.replacen('*', stem, 1)
            } else {
                raw_target.clone()
            };
            if let Some(target) = join(&ts.paths_base, &expanded) {
                let mut found = Set::new();
                resolve_ts_target(&target, sources, &mut found);
                // Handle wildcard `*.ts` target when specifier carried `.js`/`.mjs`/`.cjs`/`.jsx`.
                if rule.wildcard && found.is_empty() {
                    if let Some(alt_stem) = strip_js_extension(stem) {
                        let alt_expanded = raw_target.replacen('*', alt_stem, 1);
                        if let Some(alt_target) = join(&ts.paths_base, &alt_expanded) {
                            resolve_ts_target(&alt_target, sources, &mut found);
                        }
                    }
                }
                if !found.is_empty() {
                    candidates.extend(found);
                    return true;
                }
                missed.borrow_mut().insert(target);
            }
        }
        false
    }

    fn resolve_package_spec<'a>(
        &self,
        from: Request,
        spec: &str,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) -> bool {
        let (pkg_name, subpath) = split_package_spec(spec);
        let Some(dirs) = self.packages_by_name.get(pkg_name) else {
            return false;
        };

        let enclosing_dir = self.nearest_package(from.file).map(|p| p.dir.as_str());
        let selected_dirs: Vec<&String> = if dirs.len() == 1 {
            dirs.iter().collect()
        } else if enclosing_dir.is_some_and(|enc| dirs.iter().any(|d| d == enc)) {
            let enc = enclosing_dir.unwrap();
            dirs.iter().filter(|d| d.as_str() == enc).collect()
        } else {
            let ws: Vec<&String> = dirs
                .iter()
                .filter(|d| self.packages_by_dir.get(*d).is_some_and(|p| p.in_workspace))
                .collect();
            if ws.is_empty() {
                dirs.iter().collect()
            } else {
                ws
            }
        };

        let mut exact = false;
        for pkg_dir in selected_dirs {
            let Some(pkg) = self.packages_by_dir.get(pkg_dir) else {
                continue;
            };
            // Apart, so that a match in one package cannot hide another one.
            let mut found = Set::new();
            for published in [false, true] {
                let request = Request {
                    subpath: &subpath,
                    published,
                    types_only: true,
                    ..from
                };
                if found.is_empty() || from.every {
                    self.resolve_in_package(request, pkg, sources, &mut found);
                    exact |= !published && !found.is_empty();
                }
            }
            candidates.extend(found);
        }
        from.guessed.set(!exact && !candidates.is_empty());
        !candidates.is_empty()
    }

    fn resolve_in_package<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        if let Some(exports) = &pkg.exports {
            self.resolve_exports(request, pkg, exports, sources, candidates);
            return;
        }
        if request.subpath != "." {
            self.resolve_pkg_target(request, pkg, request.subpath, sources, candidates);
            return;
        }
        self.resolve_entry(request, pkg, sources, candidates);
    }

    /// The file that stands for a whole package or folder.
    fn resolve_entry<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        if request.every {
            let platforms = [&pkg.browser, &pkg.native].into_iter().flatten();
            let fields = [&pkg.main, &pkg.module].into_iter().flatten();
            let fields = fields.map(String::as_str);
            for field in fields.chain(platforms.filter_map(Value::as_str)) {
                candidates.extend(self.pkg_targets(request, pkg, field, sources));
            }
            return;
        }
        let fields = if request.kind == "require" {
            [&pkg.main, &pkg.module, &pkg.types]
        } else {
            [&pkg.module, &pkg.main, &pkg.types]
        };
        let request = Request {
            types_only: ![&pkg.main, &pkg.module]
                .into_iter()
                .flatten()
                .any(|target| names_code(target)),
            ..request
        };
        for field in fields.into_iter().flatten() {
            self.resolve_pkg_target(request, pkg, field, sources, candidates);
            if !candidates.is_empty() {
                break;
            }
        }
        // A bundle is named after its source or after the package, so the usual
        // entry settles several sources but only competes with a single one.
        if request.published {
            let exact = Request {
                published: false,
                ..request
            };
            for fallback in ["src/index", "index"] {
                let mut found = Set::new();
                self.resolve_pkg_target(exact, pkg, fallback, sources, &mut found);
                if !found.is_empty() {
                    if found.is_subset(candidates) {
                        candidates.clear();
                    }
                    candidates.extend(found);
                    return;
                }
            }
        }
    }

    fn resolve_exports<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        exports: &Value,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        match exports {
            Value::String(_) | Value::Array(_) => {
                if request.subpath == "." {
                    self.resolve_condition_value(
                        request, pkg, exports, None, false, sources, candidates, 0,
                    );
                }
            }
            Value::Object(map) => {
                let is_subpath_map = map.keys().any(|k| k.starts_with('.'));
                if !is_subpath_map {
                    if request.subpath == "." {
                        self.resolve_condition_value(
                            request, pkg, exports, None, false, sources, candidates, 0,
                        );
                    }
                    return;
                }
                self.resolve_subpath_map(request, pkg, exports, false, sources, candidates);
            }
            _ => (),
        }
    }

    fn resolve_subpath_map<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        map_val: &Value,
        allow_package_targets: bool,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) -> bool {
        let subpath = request.subpath;
        let Some(map) = map_val.as_object() else {
            return false;
        };
        if let Some(exact) = map.get(subpath) {
            if exact.is_null() {
                return false;
            }
            self.resolve_condition_value(
                request,
                pkg,
                exact,
                None,
                allow_package_targets,
                sources,
                candidates,
                0,
            );
            return !candidates.is_empty();
        }

        // Pattern match: single `*` wildcard or legacy trailing `/` directory mapping.
        let mut best: Option<(&Value, String, usize, usize)> = None;
        for (key, val) in map {
            if let Some((prefix, suffix)) = key.split_once('*') {
                if suffix.contains('*') {
                    continue;
                }
                if subpath.len() >= prefix.len() + suffix.len()
                    && subpath.starts_with(prefix)
                    && subpath.ends_with(suffix)
                {
                    let stem = &subpath[prefix.len()..subpath.len() - suffix.len()];
                    let better = match &best {
                        None => true,
                        Some((_, _, p_len, s_len)) => {
                            (prefix.len(), suffix.len()) > (*p_len, *s_len)
                        }
                    };
                    if better {
                        best = Some((val, stem.to_owned(), prefix.len(), suffix.len()));
                    }
                }
            } else if key.ends_with('/') && subpath.starts_with(key) {
                let tail = &subpath[key.len()..];
                let better = match &best {
                    None => true,
                    Some((_, _, p_len, s_len)) => (key.len(), 0) > (*p_len, *s_len),
                };
                if better {
                    best = Some((val, tail.to_owned(), key.len(), 0));
                }
            }
        }

        let Some((target_val, matched, _, _)) = best else {
            return false;
        };
        if target_val.is_null() {
            return false;
        }
        self.resolve_condition_value(
            request,
            pkg,
            target_val,
            Some(&matched),
            allow_package_targets,
            sources,
            candidates,
            0,
        );
        !candidates.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve_condition_value<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        val: &Value,
        matched: Option<&str>,
        allow_package_targets: bool,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
        depth: usize,
    ) {
        if depth > MAX_CONDITION_DEPTH {
            return;
        }
        let request = Request {
            types_only: request.types_only && (depth > 0 || only_declarations(val)),
            ..request
        };
        // An alias that can mean another package is not surely this file.
        if request.published && allow_package_targets && depth == 0 && names_package(val) {
            return;
        }
        match val {
            Value::String(s) => {
                let target = match matched {
                    Some(stem) if s.contains('*') => s.replace('*', stem),
                    Some(tail) if s.ends_with('/') => format!("{s}{tail}"),
                    _ => s.clone(),
                };
                if allow_package_targets && !target.starts_with("./") {
                    if !target.starts_with("../")
                        && !target.starts_with('/')
                        && !target.starts_with('#')
                        && !target.is_empty()
                    {
                        self.resolve_package_spec(request, &target, sources, candidates);
                    }
                    return;
                }
                self.resolve_pkg_target(request, pkg, &target, sources, candidates);
                if candidates.is_empty() {
                    if let Some(stem) = matched {
                        if s.contains('*') {
                            if let Some(alt_stem) = strip_js_extension(stem) {
                                let alt = s.replace('*', alt_stem);
                                self.resolve_pkg_target(request, pkg, &alt, sources, candidates);
                            }
                        }
                    }
                }
            }
            Value::Array(arr) => {
                for item in arr {
                    self.resolve_condition_value(
                        request,
                        pkg,
                        item,
                        matched,
                        allow_package_targets,
                        sources,
                        candidates,
                        depth + 1,
                    );
                    if !candidates.is_empty() {
                        return;
                    }
                }
            }
            Value::Object(obj) if request.every => {
                for (_, sub) in obj.iter().filter(|(k, _)| !k.starts_with("types")) {
                    let mut found = Set::new();
                    self.resolve_condition_value(
                        request,
                        pkg,
                        sub,
                        matched,
                        allow_package_targets,
                        sources,
                        &mut found,
                        depth + 1,
                    );
                    candidates.extend(found);
                }
            }
            Value::Object(obj) => {
                let conditions = export_conditions(request.kind);
                for cond in conditions {
                    if let Some(sub) = obj.get(*cond) {
                        self.resolve_condition_value(
                            request,
                            pkg,
                            sub,
                            matched,
                            allow_package_targets,
                            sources,
                            candidates,
                            depth + 1,
                        );
                        // Two platforms can have two sources: keep both.
                        if let Some(other) = obj
                            .get("browser")
                            .filter(|_| request.published && *cond == "node")
                        {
                            let mut found = Set::new();
                            self.resolve_condition_value(
                                request,
                                pkg,
                                other,
                                matched,
                                allow_package_targets,
                                sources,
                                &mut found,
                                depth + 1,
                            );
                            candidates.extend(found);
                        }
                        if !candidates.is_empty() {
                            return;
                        }
                    }
                }
                for (k, sub) in obj {
                    if !conditions.contains(&k.as_str()) {
                        self.resolve_condition_value(
                            request,
                            pkg,
                            sub,
                            matched,
                            allow_package_targets,
                            sources,
                            candidates,
                            depth + 1,
                        );
                        if !candidates.is_empty() {
                            return;
                        }
                    }
                }
            }
            _ => (),
        }
    }

    /// The sources of a manifest target, exact or behind a published form.
    fn pkg_targets<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        target: &str,
        sources: &'a Map<String, (Lang, String)>,
    ) -> Set<&'a str> {
        let mut found = Set::new();
        for published in [false, true] {
            let request = Request {
                published,
                ..request
            };
            self.resolve_pkg_target(request, pkg, target, sources, &mut found);
        }
        found
    }

    fn resolve_pkg_target<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        rel_target: &str,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        let Some(joined) = join(&pkg.dir, rel_target) else {
            return;
        };
        if request.published {
            let mut found = Set::new();
            self.resolve_published(request, pkg, &joined, sources, &mut found);
            if !found.is_empty() {
                request.missed.borrow_mut().remove(&joined);
            }
            candidates.extend(found);
            return;
        }
        self.resolve_exact(request, pkg, &joined, sources, candidates);
        if request.every && candidates.is_empty() && names_code(&joined) {
            request.missed.borrow_mut().insert(joined);
        }
    }

    fn resolve_exact<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        joined: &str,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        resolve_ts_target(joined, sources, candidates);
        if !candidates.is_empty() {
            return;
        }

        // With `rootDir`, the compiler settings say where a declaration comes
        // from. A bundler can ignore them, so code named beside it decides.
        if let Some(ts) = self.tsconfigs.get(&pkg.dir).filter(|_| request.types_only) {
            let out = ts.declaration_dir.as_ref().or(ts.out_dir.as_ref());
            let tail = out.and_then(|out| strip_dir_prefix(joined, out));
            let root = ts.root_dir.as_ref().zip(tail.filter(|t| t.contains(".d.")));
            // A `rootDir` shared by the repository can lead out of the package.
            let origin = root
                .and_then(|(root, tail)| join(root, tail))
                .filter(|o| pkg.dir.is_empty() || strip_dir_prefix(o, &pkg.dir).is_some());
            if let Some(origin) = origin {
                resolve_ts_target(&origin, sources, candidates);
                if !candidates.is_empty() {
                    return;
                }
            }
        }

        // If the target points into a compiled output directory (outDir or dist/build),
        // map it back to rootDir or src when the compiled file is absent from sources.
        let mut rewritten = None;
        if let Some((Some(out_dir), root_dir)) = self.tsconfig_dirs.get(&pkg.dir) {
            if let Some(tail) = strip_dir_prefix(joined, out_dir) {
                let src_base = root_dir
                    .clone()
                    .or_else(|| join(&pkg.dir, "src"))
                    .unwrap_or_else(|| pkg.dir.clone());
                rewritten = join(&src_base, tail);
            }
        }
        if rewritten.is_none() {
            for build_dir in ["dist", "build", "out"] {
                if let Some(out_dir) = join(&pkg.dir, build_dir) {
                    if let Some(tail) = strip_dir_prefix(joined, &out_dir) {
                        if let Some(src_dir) = join(&pkg.dir, "src") {
                            rewritten = join(&src_dir, tail);
                            break;
                        }
                    }
                }
            }
        }
        if let Some(alt) = rewritten {
            // `dist/types` usually holds the declarations of all of `src`.
            let types = join(&pkg.dir, "src/types").filter(|_| !request.names("types"));
            let whole = types
                .and_then(|types| strip_dir_prefix(&alt, &types))
                .filter(|_| alt.contains(".d."))
                .and_then(strip_js_extension)
                .zip(join(&pkg.dir, "src"));
            if whole.is_some_and(|(tail, src)| {
                !source_files(&src, tail, SOURCE_EXTENSIONS, sources).is_empty()
            }) {
                return;
            }
            resolve_ts_target(&alt, sources, candidates);
        }
    }

    /// Find the source of a compiled file whose extension, format folder or
    /// format suffix differs. Equally good sources are all kept as candidates.
    fn resolve_published<'a>(
        &self,
        request: Request,
        pkg: &PackageInfo,
        target: &str,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        let (Some(src), Some(stem)) = (join(&pkg.dir, "src"), strip_js_extension(target)) else {
            return;
        };
        let mut outputs = Vec::new();
        if let Some((Some(out_dir), root_dir)) = self.tsconfig_dirs.get(&pkg.dir) {
            // A `rootDir` above the package says nothing about this package.
            let root = root_dir.as_deref().filter(|root| {
                *root == pkg.dir || pkg.dir.is_empty() || strip_dir_prefix(root, &pkg.dir).is_some()
            });
            outputs.push((out_dir.clone(), root));
        }
        let usual = BUILD_DIRS.iter().filter_map(|d| join(&pkg.dir, d));
        outputs.extend(usual.map(|d| (d, None)));

        let find = |root: Option<&str>, tail: &str| {
            let mut found = source_files(&src, tail, SOURCE_EXTENSIONS, sources);
            if let Some(root) = root {
                // At the package root, a JavaScript file is often a mere stub.
                let exts = if root == pkg.dir {
                    &["ts", "tsx", "mts", "cts"][..]
                } else {
                    SOURCE_EXTENSIONS
                };
                found.extend(source_files(root, tail, exts, sources));
            }
            found
        };
        for (out_dir, root) in &outputs {
            let Some(tail) = strip_dir_prefix(stem, out_dir) else {
                continue;
            };
            let mut tails = vec![tail];
            let mut rival = None;
            if let Some((format, rest)) = tail.split_once('/') {
                let folder = format!("{src}/{format}/");
                let real = sources
                    .range(folder.clone()..)
                    .next()
                    .is_some_and(|(name, _)| name.starts_with(&folder));
                if FORMAT_DIRS.contains(&format) && !request.names(format) {
                    if real {
                        rival = Some(rest);
                    } else {
                        tails.push(rest);
                    }
                }
            }
            for suffix in FORMAT_SUFFIXES {
                tails.extend(tail.strip_suffix(suffix));
            }
            for tail in tails {
                let mut found = find(*root, tail);
                if !found.is_empty() {
                    // `types/x` can be a real folder or a mere format.
                    if let Some(rest) = rival {
                        found.extend(find(*root, rest));
                    }
                    candidates.extend(found);
                    return;
                }
            }
        }
    }
}

/// Every source that can stand behind a compiled file: a file before a folder.
fn source_files<'a>(
    root: &str,
    tail: &str,
    exts: &[&str],
    sources: &'a Map<String, (Lang, String)>,
) -> Set<&'a str> {
    let mut found = Set::new();
    for index in ["", "/index"] {
        for ext in exts {
            let file = join(root, &format!("{tail}{index}.{ext}"));
            let known = file.and_then(|file| sources.get_key_value(&file));
            found.extend(known.map(|(name, _)| name.as_str()));
        }
        if !found.is_empty() {
            break;
        }
    }
    found
}

/// Whether a manifest target is code, unlike declarations, styles or data.
fn names_code(target: &str) -> bool {
    let other = [".css", ".scss", ".sass", ".less", ".json"];
    !target.is_empty() && !target.contains(".d.") && !other.iter().any(|e| target.ends_with(e))
}

/// Whether a manifest value leads to declarations and never to code.
fn only_declarations(val: &Value) -> bool {
    match val {
        Value::String(target) => !names_code(target),
        Value::Array(items) => items.iter().all(only_declarations),
        Value::Object(conditions) => conditions.values().all(only_declarations),
        _ => true,
    }
}

/// Whether an `imports` value has a target outside its own package.
fn names_package(val: &Value) -> bool {
    match val {
        Value::String(target) => !target.starts_with("./"),
        Value::Array(items) => items.iter().any(names_package),
        Value::Object(conditions) => conditions.values().any(names_package),
        _ => false,
    }
}

fn strip_dir_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    if prefix.is_empty() {
        return None;
    }
    path.strip_prefix(prefix)?.strip_prefix('/')
}

fn split_package_spec(spec: &str) -> (&str, String) {
    if spec.starts_with('@') {
        let mut parts = spec.splitn(3, '/');
        let scope = parts.next().unwrap_or("");
        let name = parts.next();
        let rest = parts.next();
        if let Some(n) = name {
            let pkg_len = scope.len() + 1 + n.len();
            let pkg = &spec[..pkg_len];
            let sub = match rest {
                Some(r) if !r.is_empty() => format!("./{r}"),
                _ => ".".to_owned(),
            };
            return (pkg, sub);
        }
    }
    match spec.split_once('/') {
        Some((pkg, rest)) if !rest.is_empty() => (pkg, format!("./{rest}")),
        Some((pkg, _)) => (pkg, ".".to_owned()),
        None => (spec, ".".to_owned()),
    }
}

pub(super) fn strip_js_extension(s: &str) -> Option<&str> {
    for ext in [".js", ".mjs", ".cjs", ".jsx", ".d.ts", ".d.mts", ".d.cts"] {
        if let Some(stripped) = s.strip_suffix(ext) {
            return Some(stripped);
        }
    }
    None
}

pub(super) fn resolve_ts_target<'a>(
    target: &str,
    sources: &'a Map<String, (Lang, String)>,
    candidates: &mut Set<&'a str>,
) {
    fn check<'a>(
        p: String,
        sources: &'a Map<String, (Lang, String)>,
        candidates: &mut Set<&'a str>,
    ) {
        if let Some((name, _)) = sources.get_key_value(&p) {
            candidates.insert(name.as_str());
        }
    }
    if target.is_empty() {
        for e in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"] {
            check(format!("index.{e}"), sources, candidates);
        }
        return;
    }
    let file_name = target.rsplit('/').next().unwrap_or("");
    for (decl_ext, src_exts) in [
        (".d.ts", &["ts", "tsx"][..]),
        (".d.mts", &["mts"][..]),
        (".d.cts", &["cts"][..]),
    ] {
        if let Some(stem) = target.strip_suffix(decl_ext) {
            for e in src_exts {
                check(format!("{stem}.{e}"), sources, candidates);
            }
            if candidates.is_empty() {
                check(target.to_owned(), sources, candidates);
            }
            return;
        }
    }
    let ext = file_name.rsplit_once('.').map(|t| t.1);
    match ext {
        Some(ext @ ("js" | "mjs" | "cjs" | "jsx")) => {
            check(target.to_owned(), sources, candidates);
            let base = &target[..target.len() - ext.len()];
            for e in match ext {
                "mjs" => &["mts"][..],
                "cjs" => &["cts"][..],
                "jsx" => &["tsx"][..],
                _ => &["ts", "tsx"][..],
            } {
                check(format!("{base}{e}"), sources, candidates);
            }
            if candidates.is_empty() {
                let dir_base = base.trim_end_matches('.');
                for e in match ext {
                    "mjs" => &["mts"][..],
                    "cjs" => &["cts"][..],
                    "jsx" => &["tsx"][..],
                    _ => &["ts", "tsx"][..],
                } {
                    check(format!("{dir_base}/index.{e}"), sources, candidates);
                }
            }
        }
        Some("ts" | "tsx" | "mts" | "cts") => check(target.to_owned(), sources, candidates),
        _ => {
            for e in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"] {
                check(format!("{target}.{e}"), sources, candidates);
                check(format!("{target}/index.{e}"), sources, candidates);
            }
        }
    }
}
