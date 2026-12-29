//! Projection des manifestes locaux. Aucun appel à Cargo ou à un script du dépôt.
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use toml::{Table, Value};

#[derive(Default, Debug)]
pub struct Package {
    pub name: String,
    pub edition: String,
    pub lib: Option<String>,
    pub bins: Set<String>,
    pub features: Set<String>,
    pub local: Map<String, String>,
    pub external: Set<String>,
    pub shadowed_crates: Set<String>,
    pub dev: Set<String>,
    pub build: Set<String>,
    pub gaps: Set<&'static str>,
}

pub fn parent(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |x| x.0)
}

/// Résolution lexicale vers l’inventaire déjà capturé. Aucun chemin déclaré
/// dans un manifeste ou dans un attribut ne provoque une ouverture de fichier.
pub fn relative(dir: &str, tail: &str) -> Option<String> {
    if tail.starts_with(['/', '\\']) || tail.contains(':') {
        return None;
    }
    let mut parts: Vec<String> = dir
        .split('/')
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect();
    for p in tail.split(['/', '\\']) {
        match p {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p.into()),
        }
    }
    Some(parts.join("/"))
}
fn key(s: &str) -> String {
    s.replace('-', "_")
}
fn table<'a>(v: &'a Table, k: &str) -> Option<&'a Table> {
    v.get(k)?.as_table()
}
fn keys(v: &Table, k: &str) -> Set<String> {
    table(v, k)
        .into_iter()
        .flat_map(|t| t.keys().map(|n| key(n)))
        .collect()
}

/// Whether a manifest gives the name of its package, if it has one.
pub fn named(manifest: &Table) -> bool {
    table(manifest, "package").is_none_or(|p| p.get("name").is_some_and(Value::is_str))
}

pub fn packages(
    manifests: &Map<String, Table>,
    files: &Map<String, String>,
) -> Result<Map<String, Package>, String> {
    let mut out = Map::new();
    for (manifest, m) in manifests {
        let Some(info) = table(m, "package") else {
            continue;
        };
        let dir = parent(manifest);
        let mut p = Package {
            name: info
                .get("name")
                .and_then(Value::as_str)
                .ok_or("Cargo package.name absent")?
                .into(),
            dev: keys(m, "dev-dependencies"),
            build: keys(m, "build-dependencies"),
            ..Package::default()
        };
        let edition = match info.get("edition") {
            None => Some("2015"),
            Some(v) if v.get("workspace").and_then(Value::as_bool) == Some(true) => manifests
                .iter()
                .filter_map(|(path, doc)| {
                    let base = parent(path);
                    (base.is_empty() || dir == base || dir.starts_with(&format!("{base}/")))
                        .then(|| table(doc, "workspace").map(|ws| (base, ws)))
                        .flatten()
                })
                .max_by_key(|(base, _)| base.len())
                .and_then(|(_, ws)| table(ws, "package")?.get("edition")?.as_str()),
            Some(v) => v.as_str(),
        };
        p.edition = match edition {
            Some(e @ ("2015" | "2018" | "2021" | "2024")) => e.into(),
            _ => {
                p.gaps.insert("unknown_edition");
                "unknown".into()
            }
        };
        let lib = table(m, "lib");
        let lib_path = relative(
            dir,
            lib.and_then(|v| v.get("path"))
                .and_then(Value::as_str)
                .unwrap_or("src/lib.rs"),
        );
        let libname = key(lib
            .and_then(|v| v.get("name"))
            .and_then(Value::as_str)
            .unwrap_or(&p.name));
        if lib
            .and_then(|l| l.get("proc-macro"))
            .and_then(Value::as_bool)
            == Some(true)
        {
            p.gaps.insert("proc_macro_crate");
        } else if lib.is_some()
            || info.get("autolib").and_then(Value::as_bool) != Some(false)
                && lib_path.as_ref().is_some_and(|s| files.contains_key(s))
        {
            p.lib = lib_path;
            if p.lib.is_none() {
                p.gaps.insert("external_target");
            }
            p.local.insert(libname, dir.into());
        }
        let main = relative(dir, "src/main.rs").unwrap();
        if info.get("autobins").and_then(Value::as_bool) != Some(false) {
            if files.contains_key(&main) {
                p.bins.insert(main);
            }
            let prefix = relative(dir, "src/bin").unwrap() + "/";
            for f in files.keys() {
                if let Some(t) = f.strip_prefix(&prefix) {
                    if t.ends_with(".rs")
                        && (!t.contains('/')
                            || (t.matches('/').count() == 1 && t.ends_with("/main.rs")))
                    {
                        p.bins.insert(f.clone());
                    }
                }
            }
        }
        for bin in m.get("bin").and_then(Value::as_array).into_iter().flatten() {
            if let Some(path) = bin
                .get("path")
                .and_then(Value::as_str)
                .and_then(|v| relative(dir, v))
            {
                p.bins.insert(path);
            } else {
                p.gaps.insert("unspecified_bin");
            }
        }
        if let Some(features) = table(m, "features") {
            let mut queue = vec!["default".to_string()];
            while let Some(feature) = queue.pop() {
                if !p.features.insert(feature.clone()) {
                    continue;
                }
                for s in features
                    .get(&feature)
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                {
                    if s.contains('/') {
                        p.gaps.insert("forwarded_feature");
                    } else {
                        queue.push(s.trim_start_matches("dep:").into())
                    }
                }
            }
        }
        p.external
            .extend(["std", "core", "alloc", "proc_macro"].map(String::from));
        if let Some(deps) = table(m, "dependencies") {
            for (name, spec) in deps {
                if matches!(name.as_str(), "core" | "std") {
                    p.shadowed_crates.insert(name.clone());
                }
                let (base, spec) = if spec.get("workspace").and_then(Value::as_bool) == Some(true) {
                    let Some((base, v)) = manifests
                        .iter()
                        .filter(|(f, _)| {
                            let d = parent(f);
                            d.is_empty() || d == dir || dir.starts_with(&(d.to_owned() + "/"))
                        })
                        .filter_map(|(f, m)| {
                            Some((
                                parent(f),
                                table(table(m, "workspace")?, "dependencies")?.get(name)?,
                            ))
                        })
                        .max_by_key(|(base, _)| base.len())
                    else {
                        p.gaps.insert("workspace_dependency");
                        continue;
                    };
                    (base, v)
                } else {
                    (dir, spec)
                };
                if let Some(tail) = spec.get("path").and_then(Value::as_str) {
                    if let Some(d) = relative(base, tail) {
                        p.local.insert(key(name), d);
                    } else {
                        p.gaps.insert("external_path_dependency");
                    }
                    if spec.get("features").is_some()
                        || spec.get("default-features").and_then(Value::as_bool) == Some(false)
                    {
                        p.gaps.insert("dependency_features");
                    }
                } else {
                    p.external.insert(key(name));
                }
            }
        }
        for t in table(m, "target")
            .into_iter()
            .flat_map(|t| t.values())
            .filter_map(Value::as_table)
        {
            p.dev.extend(keys(t, "dev-dependencies"));
            p.build.extend(keys(t, "build-dependencies"));
            if let Some(deps) = table(t, "dependencies") {
                for (n, spec) in deps {
                    if matches!(n.as_str(), "core" | "std") {
                        p.shadowed_crates.insert(n.clone());
                    }
                    if spec.get("path").is_some() || spec.get("workspace").is_some() {
                        p.gaps.insert("conditional_dependency");
                    } else {
                        p.external.insert(key(n));
                    }
                }
            }
        }
        if info.get("build").and_then(Value::as_bool) != Some(false)
            && (info.get("build").is_some()
                || files.contains_key(&relative(dir, "build.rs").unwrap()))
        {
            p.gaps.insert("build_script");
        }
        if p.lib.is_none() && p.bins.is_empty() {
            p.gaps.insert("no_target");
        }
        out.insert(dir.into(), p);
    }
    if out.is_empty() {
        return Err("Aucun paquet Cargo local".into());
    }
    Ok(out)
}
