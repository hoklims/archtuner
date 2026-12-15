use super::{
    extract::{declared_package, Import},
    lex::{language, Lang},
};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

pub(super) fn dir(file: &str) -> &str {
    file.rsplit_once('/').map_or("", |t| t.0)
}

fn join(base: &str, path: &str) -> Option<String> {
    if path.starts_with('/') || path.contains([':', '\\', '\0', '\r', '\n', '?', '#']) {
        return None;
    }
    let mut parts = base
        .split('/')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>();
    for p in path.split('/') {
        match p {
            "" | "." => (),
            ".." => {
                parts.pop()?;
            }
            _ => parts.push(p),
        }
    }
    Some(parts.join("/"))
}

fn src_root(file: &str) -> Option<&str> {
    file.rmatch_indices("src/")
        .find(|(i, _)| *i == 0 || file.as_bytes()[i - 1] == b'/')
        .map(|(i, _)| &file[..i + 3])
}

type Outcome<'a> = Result<&'a str, &'static str>;

#[derive(Default)]
pub(super) struct Index<'a> {
    names: Map<(Lang, String), Vec<&'a str>>,
}

impl<'a> Index<'a> {
    pub fn add(&mut self, file: &'a str, lang: Lang, text: &str) -> Result<(), String> {
        let name = match lang {
            "java" | "csharp" => {
                let Some(mut pkg) = declared_package(text, lang)? else {
                    return Ok(());
                };
                if lang == "java" {
                    pkg.push('.');
                    pkg.push_str(
                        file.rsplit('/')
                            .next()
                            .unwrap_or("")
                            .trim_end_matches(".java"),
                    )
                }
                pkg
            }
            "go" => dir(file).to_owned(),
            _ => return Ok(()),
        };
        self.names.entry((lang, name)).or_default().push(file);
        Ok(())
    }

    fn named(&self, lang: Lang, name: &str) -> Outcome<'a> {
        match self.names.get(&(lang, name.into())).map(|v| v.as_slice()) {
            Some([one]) => Ok(one),
            Some(_) => Err("ambiguous_package"),
            None => Err("external_or_missing"),
        }
    }

    pub fn resolve(
        &self,
        file: &str,
        lang: Lang,
        import: &Import,
        sources: &'a Map<String, (Lang, String)>,
        go_roots: &Map<String, String>,
    ) -> Outcome<'a> {
        let spec = &import.path;
        if spec.is_empty() || spec.len() > 1024 {
            return Err("unsupported_or_dynamic");
        }
        let parent = dir(file);
        let mut candidates = Set::new();
        let mut check = |p: String| {
            if let Some((name, _)) = sources.get_key_value(&p) {
                candidates.insert(name.as_str());
            }
        };
        match lang {
            "typescript" | "javascript" => {
                if !spec.starts_with("./") && !spec.starts_with("../") {
                    return Err("package_or_alias");
                }
                let target = join(parent, spec).ok_or("invalid_relative_path")?;
                let ext = target
                    .rsplit('/')
                    .next()
                    .and_then(|n| n.rsplit_once('.'))
                    .map(|t| t.1);
                match ext {
                    Some(ext @ ("js" | "mjs" | "cjs" | "jsx")) => {
                        check(target.clone());
                        let base = &target[..target.len() - ext.len()];
                        for e in match ext {
                            "mjs" => &["mts"][..],
                            "cjs" => &["cts"][..],
                            "jsx" => &["tsx"][..],
                            _ => &["ts", "tsx"][..],
                        } {
                            check(format!("{base}{e}"))
                        }
                    }
                    Some("ts" | "tsx" | "mts" | "cts") => check(target),
                    _ => {
                        for e in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"] {
                            check(format!("{target}.{e}"));
                            check(format!("{target}/index.{e}"));
                        }
                    }
                }
            }
            "python" => {
                let dots = spec.bytes().take_while(|b| *b == b'.').count();
                let tail = spec[dots..].replace('.', "/");
                let mut roots = Set::new();
                if dots > 0 {
                    let mut base = parent;
                    for _ in 1..dots {
                        if base.is_empty() {
                            return Err("invalid_relative_path");
                        }
                        base = dir(base);
                    }
                    roots.insert(base);
                } else {
                    roots.extend(["", "src"]);
                    if let Some(local) = src_root(file) {
                        roots.insert(local);
                    }
                }
                for base in roots {
                    let m = join(base, &tail).ok_or("invalid_module")?;
                    let mut has_submodule = false;
                    if let Some(name) = import.member.as_ref().filter(|n| *n != "*") {
                        let child = join(&m, name).ok_or("invalid_module")?;
                        for candidate in [format!("{child}.py"), format!("{child}/__init__.py")] {
                            if sources.contains_key(&candidate) {
                                has_submodule = true;
                                check(candidate)
                            }
                        }
                    }
                    if !has_submodule && !tail.is_empty() {
                        check(format!("{m}.py"));
                        check(format!("{m}/__init__.py"))
                    }
                }
            }
            "go" => {
                let (base, module) = go_roots
                    .iter()
                    .filter(|(d, _)| d.is_empty() || file.starts_with(&(d.to_string() + "/")))
                    .max_by_key(|(d, _)| d.len())
                    .ok_or("go_module_unknown")?;
                let tail = if spec == module {
                    ""
                } else {
                    spec.strip_prefix(&(module.to_owned() + "/"))
                        .ok_or("external_or_missing")?
                };
                let directory = join(base, tail).ok_or("invalid_relative_path")?;
                return self.named(lang, &directory);
            }
            "java" | "csharp" => return self.named(lang, spec),
            "ruby" | "php" | "cpp" | "c" => {
                let path = join(parent, spec).ok_or("invalid_relative_path")?;
                match lang {
                    "ruby" if !path.ends_with(".rb") => check(format!("{path}.rb")),
                    "ruby" | "php" | "c" | "cpp"
                        if language(&path.to_ascii_lowercase()).is_some_and(|l| {
                            l == lang || matches!((lang, l), ("cpp", "c") | ("c", "cpp"))
                        }) =>
                    {
                        check(path)
                    }
                    _ => return Err("unsupported_include"),
                }
            }
            "rust" => {
                let mut module = match file.rsplit('/').next().unwrap_or("") {
                    "lib.rs" | "main.rs" | "mod.rs" => parent.to_string(),
                    _ => file.trim_end_matches(".rs").to_string(),
                };
                let mut names = spec.split("::").peekable();
                if import.kind == "use" {
                    match names.next() {
                        Some("crate") => module = src_root(file).unwrap_or("").into(),
                        Some("self") => (),
                        Some("super") => {
                            if module.is_empty() {
                                return Err("invalid_module");
                            }
                            module = dir(&module).into();
                            while names.peek() == Some(&"super") {
                                if module.is_empty() {
                                    return Err("invalid_module");
                                }
                                names.next();
                                module = dir(&module).into();
                            }
                        }
                        _ => return Err("unqualified_rust_path"),
                    }
                }
                let mut found = Vec::new();
                for segment in names {
                    if segment.is_empty() {
                        return Err("invalid_module");
                    }
                    module = join(&module, segment).ok_or("invalid_module")?;
                    let matches = [format!("{module}.rs"), format!("{module}/mod.rs")]
                        .into_iter()
                        .filter(|f| sources.contains_key(f))
                        .collect::<Vec<_>>();
                    if !matches.is_empty() {
                        found = matches
                    }
                }
                for f in found {
                    check(f)
                }
            }
            _ => return Err("unsupported_language"),
        }
        match candidates.len() {
            0 => Err("external_or_missing"),
            1 => Ok(candidates.into_iter().next().unwrap()),
            _ => Err("ambiguous_path"),
        }
    }
}
