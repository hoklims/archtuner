use super::{
    cargo::{parent, relative, Package},
    fingerprint::digest,
    syntax::{Parsed, Parts, Reference},
};
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

type Facts<'a> = Map<String, &'a Parsed>;
type Gap = (String, usize, &'static str);
#[derive(Default)]
struct Index {
    owners: Map<Parts, String>,
    files: Map<String, (String, Parts)>,
    symbols: Set<Parts>,
    externals: Set<Parts>,
    gaps: Set<Gap>,
}

fn joined(path: &Parts, tail: &[String]) -> Parts {
    path.iter().chain(tail).cloned().collect()
}

fn id(file: &str) -> String {
    let raw = file.strip_suffix(".rs").unwrap_or(file);
    let mut parts: Vec<_> = raw.split('/').collect();
    if let Some(i) = parts.iter().position(|&s| s == "src") {
        parts.remove(i);
    }
    let mut value = parts.join("__");
    if !value.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        || !value
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_' || c == b'-')
    {
        value = format!("rs_{}", digest(file));
    }
    value
}

impl Index {
    fn gap(&mut self, file: &str, line: usize, kind: &'static str) {
        self.gaps.insert((file.into(), line.max(1), kind));
    }

    fn discover(&mut self, package: &str, target: &str, facts: &Facts) {
        let mut queue = vec![(
            target.to_owned(),
            vec![target.to_owned()],
            parent(target).to_owned(),
        )];
        while let Some((file, scope, mod_dir)) = queue.pop() {
            let Some(parsed) = facts.get(&file) else {
                self.gap(&file, 1, "missing_target");
                continue;
            };
            if self.files.contains_key(&file) {
                self.gap(&file, 1, "shared_module");
                continue;
            }
            self.files
                .insert(file.clone(), (package.into(), scope.clone()));
            self.owners.insert(scope.clone(), file.clone());
            for path in &parsed.symbols {
                self.symbols.insert(joined(&scope, path));
            }
            for path in &parsed.externals {
                self.externals.insert(joined(&scope, path));
            }
            for &(line, kind) in &parsed.gaps {
                self.gap(&file, line, kind)
            }
            for m in &parsed.modules {
                let path = joined(&scope, &m.name);
                if m.inline {
                    if self.owners.insert(path, file.clone()).is_some() {
                        self.gap(&file, m.line, "duplicate_module")
                    }
                    continue;
                }
                let name = m.name.join("/");
                let candidates = if let Some(attr) = &m.path {
                    let base = if m.name.len() == 1 {
                        Some(parent(&file).to_owned())
                    } else {
                        relative(&mod_dir, parent(&name))
                    };
                    vec![base.and_then(|d| relative(&d, attr))]
                } else {
                    vec![
                        relative(&mod_dir, &format!("{name}.rs")),
                        relative(&mod_dir, &format!("{name}/mod.rs")),
                    ]
                };
                let found: Vec<_> = candidates
                    .into_iter()
                    .flatten()
                    .filter(|x| facts.contains_key(x))
                    .collect();
                if found.len() != 1 {
                    self.gap(&file, m.line, "missing_or_ambiguous_module");
                    continue;
                }
                let child = found[0].clone();
                let next = if child.ends_with("/mod.rs") || m.path.is_some() {
                    parent(&child).to_owned()
                } else {
                    child.trim_end_matches(".rs").to_owned()
                };
                queue.push((child, path, next));
            }
        }
    }

    /// Construit les alias par clôture monotone à partir des définitions réelles.
    /// Aucun arc n'est émis ici. Chaque alias ne peut être confirmé qu'une fois.
    fn bind_imports(
        &mut self,
        facts: &Facts,
        packages: &Map<String, Package>,
    ) -> Map<Parts, Option<Parts>> {
        let mut pending = Map::new();
        let mut aliases = Map::new();
        let mut conflicts = Vec::new();
        for (file, (package, base)) in &self.files {
            for r in &facts[file].refs {
                let Some(alias) = r.alias.as_deref().filter(|a| *a != "_") else {
                    continue;
                };
                let mut key = joined(base, &r.scope);
                key.push(alias.to_owned());
                if self.symbols.contains(&key)
                    || pending
                        .insert(key.clone(), (package.clone(), base.clone(), r))
                        .is_some()
                {
                    conflicts.push((file.clone(), r.line));
                    aliases.insert(key, None);
                }
            }
        }
        for (file, line) in conflicts {
            self.gap(&file, line, "ambiguous_alias");
        }
        pending.retain(|key, _| !aliases.contains_key(key));
        // Une chaîne de N réexportations requiert au plus N passages utiles.
        // Un cycle sans symbole à sa source reste non résolu au point fixe.
        for _ in 0..pending.len() {
            let mut found = Vec::new();
            for (key, (package, base, r)) in &pending {
                if let Ok(Some((_, dest))) =
                    self.resolve(base, r, &packages[package], packages, &aliases)
                {
                    found.push((key.clone(), dest, r.exported));
                }
            }
            if found.is_empty() {
                break;
            }
            for (key, dest, exported) in found {
                pending.remove(&key);
                if exported {
                    self.symbols.insert(key.clone());
                }
                aliases.insert(key, Some(dest));
            }
        }
        aliases
    }

    fn resolve<'a>(
        &'a self,
        base: &Parts,
        r: &Reference,
        p: &Package,
        packages: &Map<String, Package>,
        aliases: &Map<Parts, Option<Parts>>,
    ) -> Result<Option<(&'a str, Parts)>, &'static str> {
        let mut current = joined(base, &r.scope);
        let mut tail = &r.path[..];
        let first = tail.first().ok_or("empty_path")?;
        match first.as_str() {
            "crate" => {
                current.truncate(1);
                tail = &tail[1..]
            }
            "self" => tail = &tail[1..],
            "super" => {
                while tail.first().is_some_and(|s| s == "super") {
                    if current.len() <= 1 {
                        return Err("super_outside_crate");
                    }
                    current.pop();
                    tail = &tail[1..];
                }
            }
            _ => {
                let pref = joined(&current, &tail[..1]);
                if !r.absolute && self.owners.contains_key(&pref) {
                    if p.local.contains_key(first) || p.external.contains(first) {
                        return Err("ambiguous_root");
                    }
                } else if !r.absolute && aliases.contains_key(&pref) {
                    current = aliases[&pref].clone().ok_or("ambiguous_alias")?;
                    tail = &tail[1..];
                } else if let Some(package) = p.local.get(first) {
                    let root = packages
                        .get(package)
                        .and_then(|d| d.lib.as_ref())
                        .ok_or("unknown_dependency")?;
                    current = vec![root.clone()];
                    tail = &tail[1..];
                } else if p.external.contains(first) {
                    return Ok(None);
                } else if self.symbols.contains(&pref) && !r.absolute {
                    // Les types et fonctions du même module ne créent pas d'arc.
                    return Ok(None);
                } else {
                    return Err("unbound_path");
                }
            }
        }
        let mut owner = self.owners.get(&current).ok_or("unknown_module")?;
        for (i, s) in tail.iter().enumerate() {
            if s == "*" {
                return Err("wildcard_import");
            }
            current.push(s.clone());
            if let Some(f) = self.owners.get(&current) {
                owner = f;
            } else if self.externals.contains(&current) {
                return Ok(None);
            } else if self.symbols.contains(&current) {
                if i + 1 < tail.len() {
                    return Err("associated_path");
                }
                break;
            } else {
                return Err("unknown_symbol");
            }
        }
        Ok(Some((owner, current)))
    }
}

#[derive(Default)]
struct Edge {
    kinds: Map<&'static str, usize>,
    evidence: Vec<Value>,
}

pub(super) fn project(
    facts: &Facts,
    packages: &Map<String, Package>,
    files: Map<String, String>,
) -> Result<Value, String> {
    let mut index = Index::default();
    let mut profiles = vec![];
    for (dir, p) in packages {
        for target in p.lib.iter().chain(p.bins.iter()) {
            index.discover(dir, target, facts)
        }
        for &gap in &p.gaps {
            index.gap(&relative(dir, "Cargo.toml").unwrap(), 1, gap)
        }
        profiles.push(json!({"package":p.name,"dir":dir,"lib":p.lib,"bins":p.bins,"features":p.features,
            "dev_dependencies":p.dev,"build_dependencies":p.build,"local_dependencies":p.local.keys().collect::<Vec<_>>()}));
    }
    let mut mapping = Map::new();
    let mut taken = Set::new();
    let mut signatures = Set::new();
    let mut test_regions = vec![];
    let mut syntax_ok = true;
    let mut inactive = 0;
    for file in index.files.keys() {
        let mut key = id(file);
        if !taken.insert(key.clone()) {
            key = format!("rs_{}", digest(file));
            if !taken.insert(key.clone()) {
                return Err("Identifiants de module ambigus".into());
            }
        }
        mapping.insert(file.clone(), key);
        let source = facts[file];
        signatures.extend(source.api.iter().map(|s| format!("{file}::{s}")));
        inactive += source.inactive;
        for (from, to, sha) in &source.tests {
            test_regions.push(json!({"file":file,"line":from,"end":to,"sha256":sha}));
        }
        if source.gaps.iter().any(|g| g.1 == "parse_error") {
            syntax_ok = false
        }
    }
    let mut edges: Map<(String, String), Edge> = Map::new();
    let aliases = index.bind_imports(facts, packages);
    let mut resolved = 0;
    let mut external = 0;
    let mut imports = 0;
    let mut unknown_imports = 0;
    let mut unresolved = vec![];
    // Imports first, then paths. Bindings live in a concrete crate and module.
    for imports_pass in [true, false] {
        for (file, (package, base)) in &index.files {
            let p = &packages[package];
            for r in facts[file]
                .refs
                .iter()
                .filter(|r| (r.kind == "import") == imports_pass)
            {
                if imports_pass {
                    imports += 1
                }
                let result = index.resolve(base, r, p, packages, &aliases);
                match result {
                    Ok(Some((target, _))) => {
                        if imports_pass {
                            resolved += 1
                        }
                        if file == target {
                            continue;
                        }
                        let k = (mapping[file].clone(), mapping[target].clone());
                        let edge = edges.entry(k).or_default();
                        *edge.kinds.entry(r.kind).or_default() += 1;
                        if edge.evidence.len() < 5 {
                            edge.evidence.push(
                                json!({"file":file,"line":r.line,"to":target,"contexts":[r.kind]}),
                            );
                        }
                    }
                    Ok(None) => {
                        if imports_pass {
                            external += 1
                        }
                    }
                    Err(why) => {
                        if imports_pass {
                            unknown_imports += 1
                        }
                        unresolved.push(json!({"file":file,"line":r.line,"kind":r.kind,"reason":why,"path":r.path.join("::")}));
                    }
                }
            }
        }
    }
    let mut degree: Map<String, (usize, usize)> = Map::new();
    let mut arcs = vec![];
    for ((a, b), e) in edges {
        degree.entry(a.clone()).or_default().1 += 1;
        degree.entry(b.clone()).or_default().0 += 1;
        arcs.push(json!({"from":a,"to":b,"weight":e.kinds.values().sum::<usize>(),"kinds":e.kinds,"evidence":e.evidence}));
    }
    let mut modules = vec![];
    for (file, key) in &mapping {
        let (fan_in, fan_out) = degree.get(key).copied().unwrap_or_default();
        let instability =
            (fan_in + fan_out > 0).then(|| fan_out as f64 / (fan_in + fan_out) as f64);
        modules.push(
            json!({"id":key,"label":key,"path":file,"files":1,"loc":facts[file].loc,
            "fanIn":fan_in,"fanOut":fan_out,"instability":instability,"entry":[file]}),
        );
    }
    let import_edges = arcs
        .iter()
        .filter(|e| e["kinds"]["import"].is_number())
        .count();
    let mut limits = Set::new();
    let mut imports_scope = true;
    let mut api_scope = true;
    for (file, line, why) in &index.gaps {
        limits.insert(*why);
        if !matches!(
            *why,
            "method_dispatch" | "opaque_macro" | "block_import" | "nested_cfg"
        ) {
            imports_scope = false;
            api_scope = false;
        }
        if *why == "block_import" {
            imports_scope = false
        }
        unresolved.push(json!({"file":file,"line":line,"reason":why}));
    }
    let excluded: Vec<_> = facts.keys().filter(|s| !mapping.contains_key(*s)).collect();
    let test_files: Vec<_> = excluded
        .iter()
        .filter(|s| s.split('/').any(|p| p == "tests" || p == "tests.rs"))
        .collect();
    let syntax_complete = syntax_ok
        && !mapping.is_empty()
        && !limits.contains("missing_target")
        && !limits.contains("missing_or_ambiguous_module");
    let complete = syntax_complete && unresolved.is_empty();
    let unknown = if unresolved.is_empty() {
        json!({})
    } else {
        json!({"items":unresolved})
    };
    let revision = digest(serde_json::to_vec(&files).map_err(|_| "Empreintes invalides")?);
    Ok(json!({
        "graph":{
            "schema_version":1,
            "repository":{"name":packages.values().next().unwrap().name,"revision":revision},
            "grouping":{"depth":1,"packageBoundaries":true,"groups":[]},
            "excluded":{"roles":["test","build","bench","example","inactive","unreachable"],"files":excluded.len()},
            "fileModules":mapping,"modules":modules,"edges":arcs,"unresolved":unknown
        },
        "files":files,"public_api":signatures,
        "coverage":{"profile":"syn-rust-local-default-v1","complete":complete,
            "syntax_complete":syntax_complete,"semantic_complete":false,
            "imports_complete":syntax_complete && imports_scope && unknown_imports==0,
            "public_api_complete":syntax_complete && api_scope,
            "confirmed_imports":resolved,"confirmed_import_edges":import_edges,
            "unresolved_imports":unknown_imports,"external_imports":external,
            "imports":imports,"public_signatures":signatures.len(),"production_files":mapping.len(),
            "excluded_files":excluded,"inactive_regions":inactive,"test_files":test_files,
            "test_regions":test_regions,"limitations":limits,"packages":profiles
        }
    }))
}
