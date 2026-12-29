use super::{
    cargo::{parent, relative, Package},
    fingerprint::digest,
    macro_args::Policy,
    receivers::{Borrow, Receiver, Selector, Step, TypeName},
    standard::{Output, Standard},
    syntax::{Access, Call, Kind, Method, Parsed, Parts, Reference, Symbol, Usage},
};
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::{BTreeMap as Map, BTreeSet as Set};

type Facts<'a> = Map<String, &'a Parsed>;
type Gap = (String, usize, &'static str);
type Aliases = Map<Parts, Option<Parts>>;
// (fichier, position dans refs) distingue aussi deux imports sur la même ligne.
type GlobErrors = Map<(String, usize), &'static str>;

fn visible(access: Access, module: &[String], from: &[String]) -> bool {
    match access {
        Access::Public => true,
        Access::Crate => module.first() == from.first(),
        Access::Parent => {
            module.first() == from.first() && from.starts_with(&module[..module.len() - 1])
        }
        Access::Private => from.starts_with(module),
    }
}

#[derive(Default)]
struct Index {
    owners: Map<Parts, String>,
    files: Map<String, (String, Parts)>,
    symbols: Map<Parts, Symbol>,
    externals: Map<Parts, Access>,
    /// Path behind each imported name that comes from another crate.
    sources: Map<Parts, Parts>,
    /// What an import takes inside the name that it leads to.
    inner: Map<Parts, Parts>,
    /// Path of an import as written, when it goes through another name.
    routes: Map<Parts, Parts>,
    /// Modules and names that could stand for something else as well.
    uncertain: Set<Parts>,
    macros: Map<Parts, Option<String>>,
    /// Path behind each name that a wildcard gives to a module, functions included.
    given: Map<Parts, Parts>,
    /// What each module imports with `as _`, such as a trait for its methods.
    unnamed: Map<Parts, Vec<Parts>>,
    variants: Map<Parts, Map<String, bool>>,
    no_std: Set<String>,
    no_prelude: Set<Parts>,
    explicit: Set<Parts>,
    opaque_globs: Set<Parts>,
    glob_sources: Map<Parts, Vec<(Access, Parts)>>,
    gaps: Set<Gap>,
}

fn joined(path: &Parts, tail: &[String]) -> Parts {
    path.iter().chain(tail).cloned().collect()
}

/// First-choice identifier for a repository-relative Rust source file.
pub fn rust_module_id(file: &str) -> String {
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

    fn discover(&mut self, package: &str, target: &str, facts: &Facts, manifest: &Package) {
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
            if parsed.no_std {
                self.no_std.insert(target.into());
            }
            self.no_prelude.extend(
                parsed
                    .no_prelude
                    .iter()
                    .map(|module| joined(&scope, module)),
            );
            let rivals = parsed.rivals.iter().map(|path| joined(&scope, path));
            self.uncertain.extend(rivals);
            // `use Kind::*` also brings in the names of its variants, even those
            // that a condition leaves out here.
            for i in &parsed.enum_globs {
                let mut path = joined(&scope, &parsed.refs[*i].scope);
                path.push("*".into());
                self.uncertain.insert(path);
            }
            for (path, variants) in &parsed.variants {
                self.variants.insert(joined(&scope, path), variants.clone());
            }
            for (path, &symbol) in &parsed.symbols {
                self.symbols.insert(joined(&scope, path), symbol);
            }
            for (path, dep, line, access) in &parsed.externals {
                if manifest.external.contains(dep) && !manifest.local.contains_key(dep) {
                    self.externals.insert(joined(&scope, path), *access);
                } else {
                    self.gap(&file, *line, "extern_alias");
                }
            }
            for (name, line) in &parsed.exported_macros {
                let key = vec![target.to_owned(), name.clone()];
                if self
                    .macros
                    .insert(key.clone(), Some(file.clone()))
                    .is_some()
                {
                    self.macros.insert(key, None);
                    self.gap(&file, *line, "ambiguous_macro");
                }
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
    ) -> (Aliases, GlobErrors) {
        let mut pending = Map::new();
        let mut aliases = Map::new();
        let mut conflicts = Vec::new();
        for (file, (package, base)) in &self.files {
            for r in facts[file].refs.iter().filter(|r| r.block == 0) {
                let Some(alias) = r.alias.as_deref().filter(|a| *a != "_") else {
                    continue;
                };
                let mut key = joined(base, &r.scope);
                key.push(alias.to_owned());
                if self.symbols.contains_key(&key)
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
        let explicit: Set<_> = pending.keys().chain(aliases.keys()).cloned().collect();
        let mut errors = GlobErrors::new();
        self.explicit = explicit.clone();
        let mut passes = [true, false].into_iter();
        loop {
            // Un cycle sans définition reste non résolu au point fixe.
            let mut found = Vec::new();
            for (key, (package, base, r)) in &pending {
                if let Ok(dest) = self.resolve(base, r, &packages[package], packages, &aliases) {
                    found.push((key.clone(), dest.map(|(_, path)| path), route(base, r), *r));
                }
            }
            if found.is_empty() {
                let Some(reexports) = passes.next() else {
                    return (aliases, errors);
                };
                // Les imports nommés priment. Un glob peut à son tour fournir
                // un préfixe de module à un import en attente (super::*).
                errors.extend(self.bind_globs(facts, packages, &explicit, &mut aliases, reexports));
            }
            for (key, dest, route, r) in found {
                pending.remove(&key);
                if dest.as_ref().is_some_and(|dest| *dest != route) {
                    self.routes.insert(key.clone(), route);
                }
                let access = r.access;
                if let Some(name) = dest.as_ref().and_then(|path| path.last()) {
                    match inside(&r.path, name) {
                        Some([]) => (),
                        Some(tail) if short(tail) => {
                            self.inner.insert(key.clone(), tail.to_vec());
                        }
                        _ => {
                            self.uncertain.insert(key.clone());
                        }
                    }
                }
                let kind = dest
                    .as_ref()
                    .and_then(|path| self.symbols.get(path))
                    .map_or(Kind::Unknown, |symbol| symbol.kind);
                self.symbols.insert(key.clone(), Symbol { access, kind });
                if let Some(dest) = dest {
                    aliases.insert(key, Some(dest));
                } else {
                    if short(&r.path) {
                        self.sources.insert(key.clone(), r.path.clone());
                    }
                    self.externals.insert(key, access);
                }
            }
        }
    }

    fn bind_globs(
        &mut self,
        facts: &Facts,
        packages: &Map<String, Package>,
        explicit: &Set<Parts>,
        aliases: &mut Aliases,
        reexports: bool,
    ) -> GlobErrors {
        let mut errors = GlobErrors::new();
        let mut bindings = Vec::new();
        // Tous les fournisseurs d'une portée sont comparés avant publication.
        // Les façades sont traitées avant les consommateurs, sans propagation
        // récursive. Tous les globs d'une même portée restent dans la même passe.
        for (file, (package, base)) in &self.files {
            let parsed = facts[file];
            let facades: Set<_> = parsed
                .refs
                .iter()
                .filter(|r| r.is_glob() && r.block == 0 && r.access != Access::Private)
                .map(|r| &r.scope)
                .collect();
            let mut candidates = Map::<Parts, Vec<_>>::new();
            let mut opaque = Set::new();
            for (i, r) in parsed.refs.iter().enumerate() {
                if !r.is_glob()
                    || parsed.enum_globs.contains(&i)
                    || facades.contains(&r.scope) != reexports
                {
                    continue;
                }
                let id = (file.clone(), i);
                if r.block != 0 {
                    continue;
                }
                let scope = joined(base, &r.scope);
                let target = match self.resolve(base, r, &packages[package], packages, aliases) {
                    Ok(Some((_, path))) => path,
                    other => {
                        if let Err(why) = other {
                            errors.insert(id, why);
                        }
                        self.opaque_globs.insert(scope.clone());
                        opaque.insert(scope);
                        continue;
                    }
                };
                self.glob_sources
                    .entry(scope.clone())
                    .or_default()
                    .push((r.access, target.clone()));
                errors.insert(id.clone(), "unproven_glob");
                for (symbol, &Symbol { access, kind }) in self
                    .symbols
                    .range(target.clone()..)
                    .take_while(|(path, _)| path.starts_with(&target))
                {
                    if symbol.len() != target.len() + 1 || !visible(access, &target, &scope) {
                        continue;
                    }
                    let name = symbol.last().unwrap();
                    // Ne jamais élargir une visibilité lors d'une réexportation.
                    let exported = match (r.access, access) {
                        (Access::Private, _) => None,
                        (requested, Access::Public) => Some(requested),
                        (Access::Crate | Access::Parent, Access::Crate) => Some(r.access),
                        _ => None,
                    };
                    let mut local = r.scope.clone();
                    local.push(name.clone());
                    let used = parsed.uses.get(&local).is_some_and(|uses| {
                        uses.iter().any(|&u| {
                            kind.matches(u)
                                || (u == Usage::Prefix && self.externals.contains_key(symbol))
                        })
                    });
                    if exported.is_none() && !used {
                        continue;
                    }
                    let mut key = scope.clone();
                    key.push(name.clone());
                    if !explicit.contains(&key) && !self.symbols.contains_key(&key) {
                        candidates
                            .entry(key)
                            .or_default()
                            .push((id.clone(), symbol, exported));
                    }
                }
            }
            for (key, providers) in candidates {
                if providers.len() != 1 || opaque.contains(&key[..key.len() - 1]) {
                    for (id, _, _) in providers {
                        errors.insert(id, "ambiguous_glob");
                    }
                    continue;
                }
                let (id, symbol, exported) = &providers[0];
                if errors.get(id) == Some(&"unproven_glob") {
                    errors.remove(id);
                }
                bindings.push((key, (*symbol).clone(), *exported));
            }
        }
        for (key, symbol, exported) in bindings {
            self.given.insert(key.clone(), symbol.clone());
            if let Some(access) = exported {
                let kind = self.symbols[&symbol].kind;
                self.symbols.insert(key.clone(), Symbol { access, kind });
            }
            if self.owners.contains_key(&symbol)
                || matches!(self.symbols[&symbol].kind, Kind::Type | Kind::Constructor)
                || self.externals.contains_key(&symbol)
            {
                aliases.insert(key, Some(symbol));
            }
        }
        errors
    }

    fn prelude(&self, scope: &Parts, name: &str, edition: &str) -> bool {
        if (1..=scope.len()).any(|n| self.no_prelude.contains(&scope[..n]))
            || self.opaque_globs.contains(scope)
        {
            return false;
        }
        match name {
            "Vec" | "Box" | "String" | "ToString" | "ToOwned" => !self.no_std.contains(&scope[0]),
            "bool" | "char" | "str" | "usize" | "isize" | "u8" | "i8" | "u16" | "i16" | "u32"
            | "i32" | "u64" | "i64" | "u128" | "i128" | "f32" | "f64" | "Option" | "Result"
            | "Default" | "Iterator" | "IntoIterator" | "From" | "Into" | "AsRef" | "AsMut"
            | "Clone" | "PartialEq" | "PartialOrd" | "Ord" => true,
            "TryFrom" | "TryInto" | "FromIterator" => matches!(edition, "2021" | "2024"),
            "Future" | "IntoFuture" => edition == "2024",
            _ => false,
        }
    }

    /// Follow re-exports to inspect variants, but keep the caller's dependency
    /// on the public facade. Never resolve a name by searching other targets.
    fn enum_variants<'a>(
        &'a self,
        path: &Parts,
        aliases: &Aliases,
    ) -> Option<&'a Map<String, bool>> {
        let mut current = path;
        for _ in 0..=aliases.len() {
            if let Some(variants) = self.variants.get(current) {
                return Some(variants);
            }
            current = aliases.get(current)?.as_ref()?;
        }
        None
    }

    fn member(&self, path: &Parts, tail: &[String], r: &Reference, aliases: &Aliases) -> bool {
        if tail.len() != 1
            || !self
                .symbols
                .get(path)
                .is_some_and(|s| matches!(s.kind, Kind::Type | Kind::Constructor))
        {
            return false;
        }
        // A type establishes the dependency owner, not the existence of
        // every associated method. A use item needs an actual enum variant.
        r.kind == "path"
            || self
                .enum_variants(path, aliases)
                .is_some_and(|v| v.contains_key(&tail[0]))
    }

    fn follow_unnamed(
        &mut self,
        facts: &Facts,
        packages: &Map<String, Package>,
        aliases: &Aliases,
    ) {
        let mut found = Vec::new();
        for (file, (package, base)) in &self.files {
            for r in &facts[file].refs {
                if r.block == 0 && r.kind == "import" && r.alias.as_deref() == Some("_") {
                    let path = self.resolve(base, r, &packages[package], packages, aliases);
                    if let Ok(Some((_, path))) = path {
                        found.push((joined(base, &r.scope), path));
                    }
                }
            }
        }
        for (module, path) in found {
            self.unnamed.entry(module).or_default().push(path);
        }
    }

    /// Where a name is defined, behind the modules that only pass it on.
    fn definition(&self, name: &Parts, aliases: &Aliases) -> Parts {
        let mut path = name.clone();
        // One that turns back on itself must end.
        for _ in 0..MAX_FOLLOWED {
            let next = |n: usize| {
                let alias = aliases.get(&path[..n]).and_then(Option::as_ref);
                let to = alias.or_else(|| self.given.get(&path[..n]))?;
                Some(joined(to, &path[n..]))
            };
            let Some(next) = (1..=path.len()).rev().find_map(next) else {
                break;
            };
            path = next;
        }
        path
    }

    fn owner(&self, path: &Parts) -> Option<&String> {
        (1..=path.len())
            .rev()
            .find_map(|n| self.owners.get(&path[..n]))
    }

    fn kind(&self, name: &Parts) -> Option<Kind> {
        self.symbols.get(name).map(|symbol| symbol.kind)
    }

    /// What a name is when its module defines it or imports it by name.
    fn own_kind(&self, name: &Parts, aliases: &Aliases) -> Option<Kind> {
        let named = self.explicit.contains(name) || !aliases.contains_key(name);
        let kind = self.kind(name).filter(|_| named);
        kind.filter(|_| !self.given.contains_key(name))
    }

    /// The names that `use module::*` can bring in without their definition being
    /// there, with that definition. A private import counts, as the modules inside see it.
    fn passing(
        &self,
        facts: &Facts,
        module: &Parts,
        aliases: &Aliases,
        left: &mut usize,
    ) -> Option<Passing> {
        let mut found = Map::new();
        let mut seen = Set::from([module.clone()]);
        let mut open = vec![module.clone()];
        // Names that are read, even when they are left out.
        let read = Cell::new(0);
        while let Some(from) = open.pop().filter(|_| seen.len() <= MAX_PASSING) {
            let inside = |key: &&Parts| {
                read.set(read.get() + 1);
                key.starts_with(&from)
            };
            let direct = |key: &&Parts| key.len() == from.len() + 1;
            let imported = aliases.range(from.clone()..).map(|(key, _)| key);
            let given = self.given.range(from.clone()..).map(|(key, _)| key);
            let own = self.symbols.range(from.clone()..).map(|(key, _)| key);
            let own = own.take_while(inside).filter(direct);
            let own = own.filter(|key| visible(self.symbols[*key].access, &from, module));
            let keys = imported.take_while(inside).filter(direct);
            let keys = keys.chain(given.take_while(inside).filter(direct));
            for key in keys.chain(own.filter(|_| from != *module)) {
                spend(left, read.take())?;
                let name = key[from.len()].clone();
                // What the module defines or imports by name comes before its wildcards.
                let first = joined(module, std::slice::from_ref(&name));
                let first = self.own_kind(&first, aliases).filter(|_| from != *module);
                if first.is_some_and(|kind| !apart(Some(kind), self.kind(key))) {
                    continue;
                }
                found
                    .entry(name)
                    .or_insert_with(|| self.definition(key, aliases));
            }
            spend(left, read.take())?;
            for path in self.unnamed.get(&from).into_iter().flatten() {
                spend(left, 1)?;
                let path = self.definition(path, aliases);
                // No word is written like this: only its members can show a use.
                found.insert(format!("_ {}", path.join("::")), path);
            }
            for name in self.variants.get(&from).into_iter().flat_map(Map::keys) {
                spend(left, 1)?;
                found.entry(name.clone()).or_insert_with(|| from.clone());
            }
            for (_, to) in self.glob_sources.get(&from).into_iter().flatten() {
                spend(left, 1)?;
                let to = self.definition(to, aliases);
                if seen.insert(to.clone()) {
                    open.push(to);
                }
            }
        }
        let mut traits = Map::<String, Vec<String>>::new();
        for (name, path) in &found {
            let members = self.owner(path).and_then(|owner| {
                let local = path[self.files[owner].1.len()..].to_vec();
                facts[owner].trait_members.get(&local)
            });
            for member in members.into_iter().flatten() {
                spend(left, 1)?;
                traits.entry(member.clone()).or_default().push(name.clone());
            }
        }
        Some(Passing {
            names: found,
            traits,
        })
    }

    /// The other files that define what a file takes through a module above its own,
    /// and whether it is certain. A wildcard leaves a doubt on every word that it could
    /// explain, as nothing here checks types, macros or patterns. Nothing is known once
    /// too much work was done.
    fn passed_on(
        &self,
        facts: &Facts,
        file: &str,
        r: &Reference,
        symbol: &Parts,
        aliases: &Aliases,
        followed: &mut Followed,
    ) -> Option<Vec<(&String, bool)>> {
        let base = &self.files[file].1;
        let mut found = vec![(self.definition(symbol, aliases), true)];
        if r.is_glob() {
            let parsed = facts[file];
            let scope = joined(base, &r.scope);
            if !followed.modules.contains_key(symbol) {
                let passing = self.passing(facts, symbol, aliases, &mut followed.left)?;
                followed.modules.insert(symbol.clone(), passing);
            }
            let Followed { modules, left } = followed;
            let passing = &modules[symbol];
            spend(left, parsed.written.len())?;
            // What the wildcard gives for a name, unless the file has its own.
            let given = |name: &String| {
                let path = passing.names.get(name)?;
                let name = std::slice::from_ref(name);
                let local = joined(&scope, name);
                let kind = self.kind(&joined(symbol, name));
                let own = self.own_kind(&local, aliases);
                let hidden = own.is_some() || self.explicit.contains(&local);
                // Inside a function, a wildcard comes before the names of the file.
                if r.block == 0 && hidden && !apart(own, kind) {
                    return None;
                }
                let used = parsed.uses.get(&joined(&r.scope, name));
                let sure = r.block == 0
                    && !hidden
                    && kind.is_some_and(|k| used.is_some_and(|u| u.iter().any(|&u| k.matches(u))));
                Some((path.clone(), sure))
            };
            for word in &parsed.written {
                let member = word.strip_prefix('.');
                found.extend(member.is_none().then(|| given(word)).flatten());
                // A trait works without its name.
                let traits = passing.traits.get(member.unwrap_or(word));
                for name in traits.into_iter().flatten() {
                    spend(left, 1)?;
                    found.extend(given(name).map(|(path, _)| (path, false)));
                }
            }
        }
        let files = found
            .iter()
            .filter_map(|(path, sure)| Some((self.owner(path)?, *sure)));
        Some(files.collect())
    }

    fn proves_glob(
        &self,
        scope: &Parts,
        target: &Parts,
        used: &Set<(String, Usage)>,
        aliases: &Aliases,
    ) -> bool {
        let variants = self.enum_variants(target, aliases);
        used.iter().any(|(id, usage)| {
            let mut local = scope.clone();
            local.push(id.clone());
            if self.symbols.contains_key(&local)
                || self.explicit.contains(&local)
                || aliases.contains_key(&local)
            {
                return false;
            }
            if let Some(v) = variants {
                return v.get(id).is_some_and(|unit| match usage {
                    Usage::UnitArm => *unit,
                    Usage::Variant => true,
                    _ => false,
                });
            }
            let mut key = target.clone();
            key.push(id.clone());
            self.owners.contains_key(target)
                && self
                    .symbols
                    .get(&key)
                    .is_some_and(|s| visible(s.access, target, scope) && s.kind.matches(*usage))
        })
    }

    /// Find a single enum behind module globs, keeping the outer provider
    /// for the graph. Visit each module once, including diamond-shaped
    /// re-exports. An opaque source or two definitions prevent a proof.
    fn glob_enum<'a>(
        &'a self,
        scope: &Parts,
        name: &str,
        aliases: &Aliases,
    ) -> Option<(&'a str, Parts)> {
        let mut stack = vec![(scope, None)];
        let mut seen = Set::new();
        let mut found = None;
        while let Some((module, provider)) = stack.pop() {
            // A parent facade often re-exports this consumer. Its private
            // imports are only in scope at the initial lookup.
            if provider.is_some() && module == scope {
                continue;
            }
            if !seen.insert(module) {
                continue;
            }
            if self.opaque_globs.contains(module) {
                return None;
            }
            let mut key = module.clone();
            key.push(name.to_owned());
            if let Some(symbol) = self.symbols.get(&key) {
                if self.explicit.contains(&key) || !aliases.contains_key(&key) {
                    if !visible(symbol.access, module, scope) {
                        continue;
                    }
                    if found.is_some() {
                        return None;
                    }
                    self.enum_variants(&key, aliases)?;
                    found = Some((provider?, key));
                    continue;
                }
            }
            if let Some(sources) = self.glob_sources.get(module) {
                for (access, target) in sources {
                    if module == scope
                        || (*access != Access::Private && visible(*access, module, scope))
                    {
                        let outer = provider.unwrap_or(self.owners.get(target)?.as_str());
                        stack.push((target, Some(outer)));
                    }
                }
            }
        }
        let (owner, key) = found?;
        let mut local = scope.clone();
        local.push(name.to_owned());
        // Keep the already bound direct facade when the same enum can
        // also be reached through a longer chain.
        if let Some(Some(dest)) = aliases.get(&local) {
            let provider = self.owners.get(&dest[..dest.len() - 1])?;
            return Some((provider.as_str(), key));
        }
        Some((owner, key))
    }

    fn block_globs<'a>(
        &'a self,
        parsed: &Parsed,
        base: &Parts,
        p: &Package,
        packages: &Map<String, Package>,
        aliases: &Aliases,
    ) -> BlockGlobs<'a> {
        let mut result = BlockGlobs::default();
        for (block_id, block) in parsed
            .blocks
            .iter()
            .enumerate()
            .filter(|(_, b)| !b.globs.is_empty())
        {
            let mut candidates = Vec::new();
            let mut variants = Set::new();
            for i in &block.globs {
                let r = &parsed.refs[*i];
                let scope = joined(base, &r.scope);
                let target = expand(parsed, *i, &p.edition, &result)
                    .ok()
                    .and_then(|mut scoped| {
                        scoped.to_mut().path.pop();
                        if scoped.path.len() == 2 && scoped.path[0] == "self" {
                            let key = joined(&scope, &scoped.path[1..]);
                            if !self.explicit.contains(&key) && !self.symbols.contains_key(&key) {
                                return self.glob_enum(&scope, &scoped.path[1], aliases);
                            }
                            if let Some(Some(dest)) = aliases.get(&key) {
                                let owner = self.owners.get(&dest[..dest.len() - 1])?;
                                return Some((owner.as_str(), dest.clone()));
                            }
                        }
                        self.resolve(base, &scoped, p, packages, aliases)
                            .ok()
                            .flatten()
                    });
                let Some((owner, key)) = target else {
                    break;
                };
                // Competing globs are only decidable here when every
                // provider is a known enum with distinct active variants.
                if block.globs.len() > 1 {
                    let Some(names) = self.enum_variants(&key, aliases) else {
                        break;
                    };
                    if names.keys().any(|name| !variants.insert(name)) {
                        break;
                    }
                }
                candidates.push((i, owner, key, scope));
            }
            if candidates.len() != block.globs.len() {
                result.uncertain.insert(block_id);
                continue;
            }
            for (i, owner, key, scope) in candidates {
                let r = &parsed.refs[*i];
                if r.access != Access::Private
                    || !self.proves_glob(&scope, &key, &block.uses, aliases)
                {
                    continue;
                }
                // Bind a module or type exposed by the wildcard only in this
                // block and descendants. Its members may belong to another file.
                if self.owners.contains_key(&key) {
                    for (id, usage) in &block.uses {
                        if *usage != Usage::Prefix {
                            continue;
                        }
                        let mut member = key.clone();
                        member.push(id.clone());
                        if self.symbols.get(&member).is_some_and(|s| {
                            visible(s.access, &key, &scope) && s.kind.matches(*usage)
                        }) {
                            result
                                .prefixes
                                .entry(block_id)
                                .or_default()
                                .insert(id.clone(), *i);
                        }
                    }
                }
                result.targets.insert(*i, (owner, key));
            }
        }
        result
    }

    fn resolve<'a>(
        &'a self,
        base: &Parts,
        r: &Reference,
        p: &Package,
        packages: &Map<String, Package>,
        aliases: &Aliases,
    ) -> Result<Option<(&'a str, Parts)>, &'static str> {
        let scope = joined(base, &r.scope);
        if r.lexical_type {
            return Ok(None);
        }
        let mut current = scope.clone();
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
                // Rust 2015 use paths start at the target root. In newer
                // editions a leading :: requests a crate from the extern prelude.
                let classic = p.edition == "2015";
                if classic && (r.kind == "import" || r.absolute) {
                    current.truncate(1);
                }
                let relative = !r.absolute || classic;
                let pref = joined(&current, &tail[..1]);
                if relative
                    && (self.owners.contains_key(&pref)
                        || (r.kind == "import"
                            && tail.len() == 1
                            && self.macros.contains_key(&pref)))
                {
                    if p.edition == "unknown"
                        && (p.local.contains_key(first) || p.external.contains(first))
                    {
                        return Err("ambiguous_root");
                    }
                } else if relative && aliases.contains_key(&pref) {
                    current = aliases[&pref].clone().ok_or("ambiguous_alias")?;
                    tail = &tail[1..];
                    if tail.is_empty() && r.kind == "import" {
                        if let Some(definition) = self.macros.get(&current) {
                            return Ok(Some((
                                definition.as_deref().ok_or("ambiguous_macro")?,
                                current,
                            )));
                        }
                    }
                    if !tail.is_empty() && self.member(&current, tail, r, aliases) {
                        if r.kind == "path" {
                            // The named type import already accounts for this dependency.
                            return Ok(None);
                        }
                        let owner = self
                            .owners
                            .get(&current[..current.len() - 1])
                            .ok_or("unknown_module")?;
                        current.extend_from_slice(tail);
                        return Ok(Some((owner, current)));
                    }
                    if r.kind == "path"
                        && self.externals.contains_key(&current)
                        && !self.symbols.contains_key(&pref)
                    {
                        return Ok(None);
                    }
                    if (tail.is_empty() || self.externals.contains_key(&current))
                        && !self.owners.contains_key(&current)
                    {
                        let owner = self
                            .owners
                            .get(&current[..current.len() - 1])
                            .ok_or("unknown_module")?;
                        return Ok(Some((owner, current)));
                    }
                } else if let Some(package) = p.local.get(first) {
                    let root = packages
                        .get(package)
                        .and_then(|d| d.lib.as_ref())
                        .ok_or("unknown_dependency")?;
                    current = vec![root.clone()];
                    tail = &tail[1..];
                } else if p.external.contains(first)
                    || (relative && self.externals.contains_key(&pref))
                {
                    return Ok(None);
                } else if self.symbols.contains_key(&pref) && relative {
                    // Les types et fonctions du même module ne créent pas d'arc.
                    if r.is_glob() {
                        return Err("unsupported_glob_target");
                    }
                    if tail.len() > 1 && !self.member(&pref, &tail[1..], r, aliases) {
                        return Err("associated_path");
                    }
                    return Ok(Some((
                        self.owners.get(&current).ok_or("unknown_module")?,
                        pref,
                    )));
                } else if r.kind == "path"
                    && !r.absolute
                    && !self.explicit.contains(&pref)
                    && self.prelude(&scope, first, &p.edition)
                {
                    return Ok(None);
                } else {
                    return Err("unbound_path");
                }
            }
        }
        let mut owner = self.owners.get(&current).ok_or("unknown_module")?;
        let mut facade = None;
        for (i, s) in tail.iter().enumerate() {
            if s == "*" {
                return Ok(Some((facade.unwrap_or(owner), current)));
            }
            current.push(s.clone());
            if r.kind == "import" && i + 1 == tail.len() {
                if let Some(definition) = self.macros.get(&current) {
                    if self.symbols.contains_key(&current) || self.owners.contains_key(&current) {
                        return Err("ambiguous_macro");
                    }
                    return Ok(Some((
                        definition.as_deref().ok_or("ambiguous_macro")?,
                        current,
                    )));
                }
            }
            if self
                .symbols
                .get(&current)
                .is_some_and(|s| !visible(s.access, &current[..current.len() - 1], &scope))
            {
                return Err("private_symbol");
            }
            if let Some(f) = self.owners.get(&current) {
                owner = f;
            } else if let Some(access) = self.externals.get(&current) {
                if !visible(*access, &current[..current.len() - 1], &scope) {
                    return Err("private_symbol");
                }
                // A re-export belongs to its local facade. An extern crate
                // declaration only names the external dependency.
                if self.symbols.contains_key(&current) && self.owners.get(&scope) != Some(owner) {
                    return Ok(Some((facade.unwrap_or(owner), current)));
                }
                return Ok(None);
            } else if self.symbols.contains_key(&current) {
                if i + 1 < tail.len() {
                    // Chercher les noms dans le module d'origine, mais compter
                    // le lien vers la façade qui expose cet alias.
                    if let Some(module) = aliases
                        .get(&current)
                        .and_then(Option::as_ref)
                        .filter(|m| self.owners.contains_key(*m))
                    {
                        facade.get_or_insert(owner);
                        current = module.clone();
                        continue;
                    }
                    if !self.member(&current, &tail[i + 1..], r, aliases) {
                        return Err("associated_path");
                    }
                    if r.kind == "path" && r.imported_prefix {
                        return Ok(None);
                    }
                    if r.kind == "import" {
                        current.extend_from_slice(&tail[i + 1..]);
                    }
                }
                break;
            } else {
                return Err("unknown_symbol");
            }
        }
        Ok(Some((facade.unwrap_or(owner), current)))
    }
}

/// Path of an import or a use from the root of its crate, as written.
fn route(base: &Parts, r: &Reference) -> Parts {
    let mut path = joined(base, &r.scope);
    for s in &r.path {
        match s.as_str() {
            "crate" => path.truncate(1),
            "self" => (),
            "super" => drop(path.pop()),
            _ => path.push(s.clone()),
        }
    }
    path
}

/// What a path takes inside this name. Nothing when the name is not in the path,
/// because of an alias, or is there twice.
fn inside<'a>(path: &'a [String], name: &str) -> Option<&'a [String]> {
    let mut found = (0..path.len()).filter(|&i| path[i] == name);
    let i = found.next()?;
    found.next().is_none().then(|| &path[i + 1..])
}

/// Modules, or macros, followed to compare the names of one module.
const MAX_FOLLOWED: usize = 64;

/// Modules whose wildcards are followed to know the names that one passes on.
const MAX_PASSING: usize = 1024;

/// Words and names compared to know what the modules of a project pass on, a few
/// seconds of work.
pub(super) const MAX_COMPARED: usize = 20_000_000;

/// Count some work, and give nothing when too much was done.
pub(super) fn spend(left: &mut usize, steps: usize) -> Option<()> {
    *left = left.saturating_sub(steps);
    (*left > 0).then_some(())
}

/// What the wildcards of others can take from a module without its definition there.
struct Passing {
    /// Each name, with the path of its definition.
    names: Map<String, Parts>,
    /// Names of the traits, by member.
    traits: Map<String, Vec<String>>,
}

struct Followed {
    modules: Map<Parts, Passing>,
    left: usize,
}

/// Whether two names can live side by side: a function, and a type or a module.
fn apart(a: Option<Kind>, b: Option<Kind>) -> bool {
    let value = |kind| matches!(kind, Some(Kind::Value));
    let place = |kind| matches!(kind, Some(Kind::Type | Kind::Module));
    value(a) && place(b) || place(a) && value(b)
}

/// Longest path to an outside element that is reported.
const MAX_SOURCE: usize = 256;

/// A name as code writes it: `r#type` for `type`. `gen` is only reserved in
/// recent editions, but takes this form in all of them.
fn written(name: &str) -> String {
    if name == "gen" || syn::parse_str::<syn::Ident>(name).is_err() {
        return format!("r#{name}");
    }
    name.to_owned()
}

/// Every use of a name copies its path, so never keep a long one.
fn short(path: &[String]) -> bool {
    path.iter().map(|s| s.len() + 2).sum::<usize>() <= MAX_SOURCE
}

/// Uses of a link that only reach elements from outside the project.
#[derive(Default)]
struct Outside {
    imports: usize,
    paths: usize,
    /// Where each name comes from. Nothing when it has two meanings.
    names: Map<String, Option<String>>,
}

impl Index {
    /// Whether something on the way could stand for something else as well.
    fn doubtful(&self, path: &[String]) -> bool {
        (1..=path.len()).any(|n| self.uncertain.contains(&path[..n]))
    }

    /// Whether a module declares or imports this name.
    fn has(&self, module: &[String], name: &str) -> bool {
        let mut key = module.to_vec();
        key.push(name.to_owned());
        self.symbols.contains_key(&key)
            || self.explicit.contains(&key)
            || self.externals.contains_key(&key)
            // Under another condition, it may.
            || self.uncertain.contains(&key)
    }

    /// Names that a module imports, wildcards included.
    fn imported<'a>(
        &'a self,
        scope: &'a Parts,
        aliases: &'a Aliases,
    ) -> impl Iterator<Item = &'a Parts> {
        let within = move |key: &&Parts| key.starts_with(scope);
        let explicit = self.explicit.range(scope.clone()..).take_while(within);
        let given = aliases.range(scope.clone()..).map(|(key, _)| key);
        explicit
            .chain(given.take_while(within))
            .filter(move |key| key.len() == scope.len() + 1)
    }

    /// A macro can declare the same name as an import. Its text tells, or the
    /// words given to it when the project does not define it.
    fn follow_macros(&mut self, facts: &Facts, aliases: &Aliases) {
        // An import can give a macro another name. It then stands for a macro whose
        // text only calls the first one.
        let imports = facts.values().flat_map(|parsed| &parsed.refs);
        let renamed: Set<(&str, &str)> = imports
            .filter_map(|r| Some((r.alias.as_deref()?, r.path.last()?.as_str())))
            .filter(|(alias, name)| alias != name)
            .collect();
        let declares = facts.values().flat_map(|parsed| &parsed.macro_declares);
        let known: Set<&str> = declares
            .map(|(id, _)| id.as_str())
            .chain(renamed.iter().map(|(alias, _)| *alias))
            .collect();
        // Macros of the project called there. One more than the limit is enough.
        let called = |words: &'_ Set<String>| -> Vec<&str> {
            let calls = words.iter().filter_map(|word| word.strip_suffix('!'));
            let calls = calls.filter_map(|id| known.get(id).copied());
            calls.take(MAX_FOLLOWED + 1).collect()
        };
        let mut declared = Map::<&str, Vec<(&Set<String>, Vec<&str>)>>::new();
        for (id, words) in facts.values().flat_map(|parsed| &parsed.macro_declares) {
            declared.entry(id).or_default().push((words, called(words)));
        }
        let nothing = Set::new();
        for (alias, name) in &renamed {
            let text = (&nothing, vec![*name]);
            declared.entry(alias).or_default().push(text);
        }
        let mut found = Vec::new();
        for (file, (_, base)) in &self.files {
            let given = &facts[file].macro_words;
            let inner = called(given);
            let mut calls = Map::<&Parts, Vec<&str>>::new();
            for (scope, id) in &facts[file].macro_calls {
                calls.entry(scope).or_default().push(id);
            }
            for (scope, mut open) in calls {
                let scope = joined(base, scope);
                open.extend(&inner);
                // Each macro, and the texts of all those that share its name.
                let mut macros = Map::new();
                while let Some(id) = open.pop().filter(|_| macros.len() <= MAX_FOLLOWED) {
                    let Some(texts) = declared.get(id) else {
                        continue;
                    };
                    if macros.insert(id, texts).is_none() {
                        let texts = texts.iter().take(MAX_FOLLOWED + 1);
                        open.extend(texts.flat_map(|(_, calls)| calls));
                    }
                }
                let texts = macros.values().flat_map(|texts| texts.iter());
                let texts: Vec<_> = texts.take(MAX_FOLLOWED + 1).collect();
                let declares = |name: &str| {
                    given.contains(name) || texts.iter().any(|(words, _)| words.contains(name))
                };
                if texts.len() > MAX_FOLLOWED || declares("*") {
                    found.push(joined(&scope, &["*".into()]));
                    continue;
                }
                let imported = self.imported(&scope, aliases);
                found.extend(imported.filter(|key| declares(&key[scope.len()])).cloned());
            }
        }
        self.uncertain.extend(found);
    }

    /// Follow every `use x::*`. One can give an imported name a second meaning, as
    /// when a trait and the macro that derives it come from two places.
    fn follow_wildcards(&mut self, facts: &Facts, aliases: &Aliases) {
        // A wildcard can also go through a name that is in doubt.
        let mut found = Vec::new();
        for (file, (_, base)) in &self.files {
            for r in facts[file]
                .refs
                .iter()
                .filter(|r| r.block == 0 && r.is_glob())
            {
                if self.doubtful(&route(base, r)) {
                    found.push(joined(&joined(base, &r.scope), &["*".into()]));
                }
            }
        }
        self.uncertain.extend(found);
        // Modules that each one reaches. Nothing when some are unknown.
        let conditional = self.uncertain.iter().filter_map(|path| {
            let (last, scope) = path.split_last()?;
            (last == "*").then(|| scope.to_vec())
        });
        let mut wildcards: Map<Parts, Option<Vec<Parts>>> =
            conditional.map(|scope| (scope, None)).collect();
        for scope in self.glob_sources.keys().chain(&self.opaque_globs) {
            if wildcards.contains_key(scope) {
                continue;
            }
            let mut sources = Set::from([scope]);
            let mut open = vec![scope];
            let mut known = true;
            while let Some(from) = open.pop().filter(|_| known) {
                known = !self.opaque_globs.contains(from)
                    && wildcards.get(from) != Some(&None)
                    && sources.len() <= MAX_FOLLOWED;
                for (_, to) in self.glob_sources.get(from).into_iter().flatten() {
                    if sources.insert(to) {
                        open.push(to);
                    }
                }
            }
            sources.remove(scope);
            let sources = known.then(|| sources.into_iter().cloned().collect());
            wildcards.insert(scope.clone(), sources);
        }
        let mut found = Vec::new();
        for (scope, sources) in &wildcards {
            let doubtful = |key: &&Parts| {
                sources.as_ref().is_none_or(|sources| {
                    // A name that only a wildcard gives has no rival there.
                    let name = &key[scope.len()];
                    self.explicit.contains(*key) && sources.iter().any(|from| self.has(from, name))
                })
            };
            found.extend(self.imported(scope, aliases).filter(doubtful).cloned());
        }
        self.uncertain.extend(found);
    }

    /// Follow an element that files of this crate only pass on to each other, up
    /// to the import that brings it in. Returns that name and the whole path.
    fn source<'a>(
        &'a self,
        mut symbol: &'a Parts,
        aliases: &'a Aliases,
    ) -> Option<(&'a Parts, Parts)> {
        let mut inner = Vec::new();
        // A name can go through several files before it gets here.
        for _ in 0..16 {
            let route = self.routes.get(symbol);
            if self.doubtful(symbol) || route.is_some_and(|path| self.doubtful(path)) {
                return None;
            }
            inner.extend(self.inner.get(symbol));
            if let Some(path) = self.sources.get(symbol) {
                let tail = inner.into_iter().rev().flatten();
                return Some((symbol, path.iter().chain(tail).cloned().collect()));
            }
            symbol = aliases.get(symbol)?.as_ref()?;
        }
        None
    }

    /// Name and path of an outside element, for a file of the same crate. The path
    /// starts with `::`, so that nothing in that file can hide the crate.
    fn outside(
        &self,
        base: &Parts,
        r: &Reference,
        symbol: &Parts,
        p: &Package,
        aliases: &Aliases,
    ) -> Option<(String, String)> {
        // Another crate can have other dependencies, or other versions.
        if symbol.first() != base.first() {
            return None;
        }
        let (first, mut source) = self.source(symbol, aliases)?;
        let root = source.first()?;
        // Before edition 2018, such a path starts from the root of the project.
        let recent = matches!(p.edition.as_str(), "2018" | "2021" | "2024");
        if !recent || !p.external.contains(root) || self.has(&first[..first.len() - 1], root) {
            return None;
        }
        // A use that follows an import of its own file changes with it.
        let mut local = joined(base, &r.scope);
        local.extend(r.path.first().cloned());
        let follows = aliases.get(&local).and_then(Option::as_ref) == Some(symbol);
        if !(r.kind == "path" && follows) && self.doubtful(&route(base, r)) {
            return None;
        }
        let mut name = symbol.last()?;
        if r.kind == "import" {
            source.extend_from_slice(inside(&r.path, name)?);
            name = r.path.last()?;
        }
        short(&source).then(|| {
            let source = source.iter().map(|s| format!("::{}", written(s)));
            (name.clone(), source.collect())
        })
    }
}

#[derive(Default)]
struct BlockGlobs<'a> {
    targets: Map<usize, (&'a str, Parts)>,
    prefixes: Map<usize, Map<String, usize>>,
    uncertain: Set<usize>,
}

/// Expand only block-local names. Module aliases and visibility are then
/// checked by the ordinary resolver. Jump to the declaring scope at each
/// substitution so a nested binding cannot change an outer import.
fn expand<'a>(
    parsed: &'a Parsed,
    index: usize,
    edition: &str,
    globs: &BlockGlobs,
) -> Result<std::borrow::Cow<'a, Reference>, &'static str> {
    expand_ref(parsed, index, &parsed.refs[index], edition, globs)
}

fn expand_ref<'a>(
    parsed: &Parsed,
    index: usize,
    original: &'a Reference,
    edition: &str,
    globs: &BlockGlobs,
) -> Result<std::borrow::Cow<'a, Reference>, &'static str> {
    use std::borrow::Cow;
    let mut r = Cow::Borrowed(original);
    let mut block = r.block;
    if block == 0 {
        return Ok(r);
    }
    if let Some(local) = r.alias.as_ref().filter(|name| name.as_str() != "_") {
        if parsed.blocks[block].names.get(local) != Some(&Some(index)) {
            return Err("ambiguous_alias");
        }
    }
    let mut visited = Set::new();
    let mut declaration = index;
    while block != 0 && !r.absolute && !(r.kind == "import" && edition == "2015") {
        let first = r.path.first().ok_or("empty_path")?;
        if matches!(first.as_str(), "self" | "crate" | "super") {
            break;
        }
        let scope = &parsed.blocks[block];
        let binding = scope.names.get(first).copied();
        let via_glob = globs
            .prefixes
            .get(&block)
            .and_then(|m| m.get(first))
            .copied();
        let opaque = globs.uncertain.contains(&block);
        block = scope.parent;
        let (next, glob) = match (binding, via_glob) {
            (Some(None), _) => return Err("ambiguous_alias"),
            (Some(Some(next)), _) => (next, false),
            (None, Some(next)) => (next, true),
            (None, None) if opaque && !r.lexical_type => return Err("ambiguous_glob"),
            _ => continue,
        };
        let import = &parsed.refs[next];
        if next == declaration && (glob || import.path.len() == 1) {
            continue;
        }
        if !visited.insert(next) {
            return Err("ambiguous_alias");
        }
        block = import.block;
        declaration = next;
        let out = r.to_mut();
        out.absolute = import.absolute || edition == "2015";
        out.lexical_type = false;
        if glob {
            out.path
                .splice(..0, import.path[..import.path.len() - 1].iter().cloned());
        } else {
            out.imported_prefix |= out.path.len() == 2;
            out.path.splice(..1, import.path.iter().cloned());
        }
    }
    Ok(r)
}

#[derive(Default)]
struct Edge {
    kinds: Map<&'static str, usize>,
    evidence: Vec<Value>,
}

/// Standard macro syntax is safe to inspect only with a known namespace.
/// Ambiguous names in the same target conservatively block bare calls.
pub(super) fn macro_policies(
    facts: &Facts,
    packages: &Map<String, Package>,
) -> Map<String, Policy> {
    let mut index = Index::default();
    for (dir, p) in packages {
        for target in p.lib.iter().chain(p.bins.iter()) {
            index.discover(dir, target, facts, p);
        }
    }
    let mut targets = Map::<String, Policy>::new();
    let mut delegates = Map::<String, Map<String, Set<String>>>::new();
    let mut definitions = Map::new();
    for (file, (package, base)) in &index.files {
        let parsed = facts[file];
        let policy = targets.entry(base[0].clone()).or_default();
        policy.no_implicit |= parsed.macro_use;
        policy.binders.extend(parsed.binders.iter().cloned());
        let callers = delegates.entry(base[0].clone()).or_default();
        for (callee, wrapper) in &parsed.macro_delegates {
            callers
                .entry(callee.clone())
                .or_default()
                .insert(wrapper.clone());
        }
        for (id, method) in &parsed.forwarders {
            definitions
                .entry((&base[0], id))
                .and_modify(|m| *m = None)
                .or_insert(method.as_ref());
        }
        policy.legacy = matches!(packages[package].edition.as_str(), "2015" | "unknown");
        policy.no_std |= parsed.no_std;
        policy
            .shadowed_crates
            .extend(packages[package].shadowed_crates.iter().cloned());
        for root in ["std", "core"] {
            if packages[package].local.contains_key(root)
                || parsed.externals.iter().any(|(path, dep, _, _)| {
                    path.last().is_some_and(|id| id == root) && dep != root
                })
            {
                policy.shadowed_crates.insert(root.to_owned());
            }
        }
        policy.hidden.extend(parsed.macro_rules.iter().cloned());
        for r in &parsed.refs {
            if let Some(id) = &r.alias {
                if r.kind == "import" && id != "_" {
                    if let Some(from) = r.path.last().filter(|n| *n != id) {
                        callers.entry(from.clone()).or_default().insert(id.clone());
                    }
                }
                if r.kind == "import" && super::macro_args::standard(id) {
                    policy.hidden.insert(id.clone());
                }
            }
        }
    }
    for (target, callers) in delegates {
        let policy = targets.get_mut(&target).expect("known macro target");
        let mut pending: Vec<_> = policy.binders.iter().cloned().collect();
        while let Some(callee) = pending.pop() {
            for name in callers.get(&callee).into_iter().flatten() {
                if policy.binders.insert(name.clone()) {
                    pending.push(name.clone());
                }
            }
        }
    }
    let mut result = Map::new();
    for (file, (_, base)) in &index.files {
        let parsed = facts[file];
        if !parsed.macro_candidates {
            continue;
        }
        let mut policy = targets[&base[0]].clone();
        for ((target, id), method) in &definitions {
            let Some(method) = method else { continue };
            if *target != &base[0] || super::macro_args::standard(id) {
                continue;
            }
            let mut bindings = parsed
                .refs
                .iter()
                .filter(|r| r.kind == "import" && r.alias.as_ref() == Some(*id));
            let visible = match bindings.next() {
                None => base.len() == 1,
                Some(r) => {
                    r.scope.is_empty()
                        && r.block == 0
                        && !r.absolute
                        && r.path == ["crate", id.as_str()]
                        && bindings.next().is_none()
                }
            };
            if visible && !parsed.uncertain_import {
                policy.forwarders.insert((*id).clone(), (*method).clone());
            }
        }
        policy.no_implicit |= !parsed.no_prelude.is_empty()
            || (1..=base.len()).any(|n| index.no_prelude.contains(&base[..n]));
        for r in &parsed.refs {
            if r.block == 0 && r.is_glob() {
                policy.wildcards.insert(r.scope.clone());
            }
            if let Some(alias) = &r.alias {
                if matches!(alias.as_str(), "std" | "core") {
                    policy.hidden.insert(alias.clone());
                }
            }
        }
        for module in &parsed.modules {
            if let Some(id) = module
                .name
                .last()
                .filter(|n| matches!(n.as_str(), "std" | "core"))
            {
                policy.hidden.insert(id.clone());
            }
        }
        result.insert(file.clone(), policy);
    }
    result
}

enum Destination<'a> {
    Local(&'a str, Option<Parts>),
    Standard,
}

type TypedSlot<'a> = (&'a str, &'a TypeName);

#[derive(Clone, Copy)]
enum Payload<'a> {
    Item(&'a str, &'a TypeName),
    Builtin(Standard, Borrow),
    // A substituted slot lives at the use site. Its sibling lives at the
    // declaration site, where the same identifier can mean another type.
    Pair([TypedSlot<'a>; 2]),
    MapPair([TypedSlot<'a>; 2]),
}

impl<'a> Payload<'a> {
    fn item(self) -> Option<TypedSlot<'a>> {
        match self {
            Self::Item(f, t) => Some((f, t)),
            Self::Pair(_) | Self::MapPair(_) | Self::Builtin(..) => None,
        }
    }

    fn slot(self, index: usize, arity: Option<usize>) -> Option<TypedSlot<'a>> {
        let (len, item) = match self {
            Self::Item(owner, tuple) => {
                if arity.is_some() && tuple.layered {
                    return None;
                }
                let slots = tuple.arguments.as_ref()?;
                (slots.len(), (owner, slots.get(index)?))
            }
            Self::Pair(slots) | Self::MapPair(slots) => (slots.len(), *slots.get(index)?),
            Self::Builtin(..) => return None,
        };
        arity.is_none_or(|n| n == len).then_some(item)
    }
}

enum ValueType<'a> {
    Local(ReceiverType),
    Library(Standard, Borrow, Option<Payload<'a>>),
}

impl ValueType<'_> {
    fn borrow(&mut self) -> &mut Borrow {
        match self {
            Self::Local(t) => &mut t.borrow,
            Self::Library(_, b, _) => b,
        }
    }
}

struct ReceiverType {
    layered: bool,
    reference: bool,
    mutable: bool,
    key: Parts,
    args: Option<Vec<Parts>>,
    borrow: Borrow,
    same_impl: Option<usize>,
}

struct Provider<'a> {
    file: &'a str,
    method: &'a Method,
    arguments: Option<Vec<Parts>>,
}

type Extensions<'a> = Map<Parts, Map<usize, Set<(&'a str, Parts)>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Targets {
    RawPointers,
    LocalTypes,
    Unknown,
}

struct Dispatch<'a> {
    targets: Map<Parts, Targets>,
    index: &'a Index,
    facts: &'a Facts<'a>,
    aliases: &'a Aliases,
    packages: &'a Map<String, Package>,
    globs: &'a Map<&'a str, BlockGlobs<'a>>,
    providers: Map<(Parts, String), Vec<Provider<'a>>>,
    raw_providers: Map<(bool, String), Vec<Provider<'a>>>,
    conversions: Map<Parts, Option<Vec<Parts>>>,
    traits: Set<(&'a str, &'a str)>,
    pointer_methods: Set<(&'a str, &'a str)>,
    nonshared_traits: Set<(&'a str, &'a str)>,
    iterator_candidates: Set<Parts>,
    extensions: Extensions<'a>,
}

impl<'a> Dispatch<'a> {
    fn scoped(&self, file: &str, ty: &TypeName) -> Option<Reference> {
        if ty.intrinsic.is_some() {
            return None;
        }
        let (package, _) = &self.index.files[file];
        let p = &self.packages[package];
        let reference = Reference {
            path: ty.segments.clone(),
            scope: ty.scope.clone(),
            absolute: ty.absolute,
            kind: "receiver",
            site: None,
            declaration: None,
            alias: None,
            access: Access::Private,
            block: ty.block,
            lexical_type: false,
            imported_prefix: false,
            line: 0,
        };
        let scoped = expand_ref(
            self.facts[file],
            usize::MAX,
            &reference,
            &p.edition,
            &self.globs[file],
        )
        .ok()?;
        Some(scoped.into_owned())
    }

    fn reference_key(&self, file: &str, ty: &TypeName) -> Option<Parts> {
        let (package, base) = &self.index.files[file];
        let p = &self.packages[package];
        let scoped = self.scoped(file, ty)?;
        let (_, key) = self
            .index
            .resolve(base, &scoped, p, self.packages, self.aliases)
            .ok()??;
        self.canonical(key)
    }

    fn canonical(&self, mut key: Parts) -> Option<Parts> {
        // A re-export is not a new nominal type. Type aliases and external
        // types are deliberately not inferred from the last path segment.
        for _ in 0..=self.aliases.len() {
            if let Some(dest) = self.aliases.get(&key) {
                key = dest.clone()?;
            } else {
                return Some(key);
            }
        }
        None
    }

    fn type_key(
        &self,
        mut file: &'a str,
        mut ty: &'a TypeName,
    ) -> Option<(Parts, Option<Vec<Parts>>)> {
        let mut visited = Set::new();
        loop {
            if ty.dynamic {
                return None;
            }
            let key = self.reference_key(file, ty)?;
            let (owner, local) = self.local(&key)?;
            let parsed = self.facts[owner];
            if parsed.nominals.contains_key(local) {
                let arguments = ty.arguments.as_ref().and_then(|args| {
                    args.iter()
                        .map(|arg| {
                            let param = self.reference_key(file, arg)?;
                            let (p, l) = self.local(&param)?;
                            self.facts[p].nominals.contains_key(l).then_some(param)
                        })
                        .collect()
                });
                return Some((key, arguments));
            }
            if !ty.arguments.as_ref().is_some_and(Vec::is_empty) || !visited.insert(key.clone()) {
                return None;
            }
            ty = parsed.type_aliases.get(local)?;
            file = owner;
        }
    }

    fn local<'b>(&self, key: &'b Parts) -> Option<(&'a str, &'b [String])> {
        let owner = self.index.owners.get(&key[..key.len().checked_sub(1)?])?;
        let base = &self.index.files[owner].1;
        Some((owner, &key[base.len()..]))
    }

    fn standard_conversion(&self, file: &str, conversion: &super::syntax::Conversion) -> bool {
        let (package, base) = &self.index.files[file];
        let p = &self.packages[package];
        let scope = &conversion.owner.scope;
        let (path, absolute) = if let [alias] = conversion.path.as_slice() {
            if conversion.absolute {
                return false;
            }
            let mut matching = self.facts[file].refs.iter().filter(|r| {
                r.kind == "import"
                    && r.block == 0
                    && &r.scope == scope
                    && r.alias.as_ref() == Some(alias)
            });
            let Some(r) = matching.next() else {
                return false;
            };
            if matching.next().is_some() {
                return false;
            }
            (&r.path, r.absolute)
        } else {
            (&conversion.path, conversion.absolute)
        };
        let [root, namespace, trait_name] = path.as_slice() else {
            return false;
        };
        let full = joined(base, scope);
        let mut prefix = full.clone();
        prefix.push(root.clone());
        matches!(root.as_str(), "core" | "std")
            && namespace == "str"
            && trait_name == "FromStr"
            && !p.local.contains_key(root)
            && !p.shadowed_crates.contains(root)
            && !self.index.externals.contains_key(&prefix)
            && (absolute
                || (!self.index.owners.contains_key(&prefix)
                    && !self.aliases.contains_key(&prefix)
                    && !self.index.opaque_globs.contains(&full)))
    }

    // Resolve imports to the declaring trait, including anonymous imports
    // and re-exports. Unrelated names cannot put a trait in scope.
    fn collect_extensions(&mut self) {
        let mut declarations = Map::new();
        for (file, (_, base)) in &self.index.files {
            for ((local, block), methods) in &self.facts[file].traits {
                let key = joined(base, local);
                let scope = key[..key.len() - 1].to_vec();
                let names = self
                    .extensions
                    .entry(scope)
                    .or_default()
                    .entry(*block)
                    .or_default();
                for method in methods {
                    self.traits.insert((&base[0], method));
                    if self.facts[file].nonshared_traits.contains(method) {
                        self.nonshared_traits.insert((&base[0], method));
                    }
                    names.insert((
                        method.as_str(),
                        if *block == 0 {
                            key.clone()
                        } else {
                            Parts::new()
                        },
                    ));
                }
                if *block == 0 {
                    declarations.insert(key.clone(), (key, methods));
                }
            }
        }
        if declarations.is_empty() {
            return;
        }
        for (file, (package, base)) in &self.index.files {
            let parsed = self.facts[file];
            let p = &self.packages[package];
            for (i, r) in parsed
                .refs
                .iter()
                .enumerate()
                .filter(|(_, r)| r.kind == "import")
            {
                let scope = joined(base, &r.scope);
                let resolved =
                    expand(parsed, i, &p.edition, &self.globs[file.as_str()]).and_then(|path| {
                        self.index
                            .resolve(base, &path, p, self.packages, self.aliases)
                    });
                let mut methods = Set::new();
                match resolved {
                    Ok(None) => continue,
                    Ok(Some((_, key))) if r.is_glob() => {
                        // Anonymous reexports are not ordinary symbols.
                        // A glob can import them even without a usable name.
                        if self.index.owners.get(&key).is_some_and(|owner| {
                            let base = &self.index.files[owner].1;
                            self.facts[owner].refs.iter().any(|r| {
                                r.block == 0
                                    && r.kind == "import"
                                    && (r.alias.as_deref() == Some("_") || r.is_glob())
                                    && joined(base, &r.scope) == key
                                    && visible(r.access, &key, &scope)
                            })
                        }) {
                            methods.extend(self.traits.iter().map(|(_, n)| (*n, Parts::new())));
                        }
                        // Inspect visible members, including facade exports,
                        // even when a trait is imported only for its methods.
                        for (symbol, def) in &self.index.symbols {
                            if symbol.len() == key.len() + 1
                                && symbol.starts_with(&key)
                                && visible(def.access, &key, &scope)
                            {
                                if let Some((origin, items)) = self
                                    .canonical(symbol.clone())
                                    .and_then(|k| declarations.get(&k))
                                {
                                    methods
                                        .extend(items.iter().map(|n| (n.as_str(), origin.clone())));
                                }
                            }
                        }
                    }
                    Ok(Some((_, key))) => {
                        if let Some((origin, items)) =
                            self.canonical(key).and_then(|k| declarations.get(&k))
                        {
                            methods.extend(items.iter().map(|n| (n.as_str(), origin.clone())));
                        }
                    }
                    Err(_) => {
                        // The import could not be resolved. Keep possible
                        // competitors from this target and its local dependencies.
                        for &(target, name) in &self.traits {
                            if target == base[0]
                                || p.local.values().any(|d| {
                                    self.packages.get(d).and_then(|p| p.lib.as_deref())
                                        == Some(target)
                                })
                            {
                                methods.insert((name, Parts::new()));
                            }
                        }
                    }
                }
                if !methods.is_empty() {
                    self.extensions
                        .entry(scope)
                        .or_default()
                        .entry(r.block)
                        .or_default()
                        .extend(methods);
                }
            }
        }
    }

    fn collect(&mut self) {
        self.collect_extensions();
        for (file, (_, base)) in &self.index.files {
            let parsed = self.facts[file];
            // Only disjoint receiver families can rule out a visible trait.
            // A blanket impl or a mixture of families cancels this proof.
            for (path, raw, owner) in &parsed.impl_targets {
                let Some(key) = self.reference_key(file, path) else {
                    continue;
                };
                let kind = if *raw {
                    Targets::RawPointers
                } else if owner
                    .as_ref()
                    .and_then(|ty| self.type_key(file, ty))
                    .is_some()
                {
                    Targets::LocalTypes
                } else {
                    Targets::Unknown
                };
                self.targets
                    .entry(key)
                    .and_modify(|k| {
                        if *k != kind {
                            *k = Targets::Unknown
                        }
                    })
                    .or_insert(kind);
            }
            for ty in &parsed.iterator_candidates {
                if let Some((key, _)) = self.type_key(file, ty) {
                    self.iterator_candidates.insert(key);
                }
            }
            for conversion in &parsed.conversions {
                let Some((key, args)) = self.type_key(file, &conversion.owner) else {
                    continue;
                };
                if key.first() != base.first() {
                    continue;
                }
                let concrete = args.filter(|args| {
                    !args.is_empty()
                        && conversion.eligible
                        && self.standard_conversion(file, conversion)
                });
                // Even an ambiguous or conditional competitor prevents the
                // inference. A method name cannot select a specialization.
                self.conversions
                    .entry(key)
                    .and_modify(|slot| *slot = None)
                    .or_insert(concrete);
            }
            for method in &parsed.methods {
                let Some((key, arguments)) = self.type_key(file, &method.owner) else {
                    if let Some(api @ (Standard::ConstPtr | Standard::MutPtr)) =
                        method.owner.intrinsic
                    {
                        if method.extension.is_some() {
                            self.raw_providers
                                .entry((api == Standard::MutPtr, method.name.clone()))
                                .or_default()
                                .push(Provider {
                                    file,
                                    method,
                                    arguments: None,
                                });
                        }
                    }
                    if !method.factory
                        && matches!(
                            self.value(file, &method.owner),
                            Some(ValueType::Library(
                                Standard::SharedPointer | Standard::Boxed | Standard::RefMut,
                                _,
                                _
                            ))
                        )
                    {
                        self.pointer_methods.insert((&base[0], &method.name));
                    }
                    continue;
                };
                if key.first() != base.first() {
                    continue;
                }
                self.providers
                    .entry((key, method.name.clone()))
                    .or_default()
                    .push(Provider {
                        file,
                        method,
                        arguments,
                    });
            }
        }
    }

    fn typed(&self, file: &'a str, ty: &'a TypeName) -> Option<ReceiverType> {
        let (key, args) = self.type_key(file, ty)?;
        Some(ReceiverType {
            layered: ty.layered,
            reference: ty.borrow != Borrow::Owned,
            mutable: false,
            key,
            args,
            borrow: ty.borrow,
            same_impl: None,
        })
    }

    // Resolve the visible trait independently of the receiver. An unknown
    // import or two distinct traits with this method are both vetoes.
    fn trait_origin(
        &self,
        file: &str,
        source: &Parts,
        mut block: usize,
        name: &str,
    ) -> Result<Option<&Parts>, ()> {
        let scopes = self.extensions.get(source);
        let mut selected = None;
        loop {
            if block != 0 && self.facts[file].blocks[block].uncertain_values {
                return Err(());
            }
            for &(n, ref origin) in scopes.and_then(|s| s.get(&block)).into_iter().flatten() {
                if n == name {
                    if origin.is_empty() || selected.is_some_and(|k| k != origin) {
                        return Err(());
                    }
                    selected = Some(origin);
                }
            }
            if block == 0 {
                return Ok(selected);
            }
            block = self.facts[file].blocks[block].parent;
        }
    }

    fn implements(&self, provider: &Provider<'a>, key: &Parts) -> bool {
        let m = provider.method;
        let Some(path) = &m.extension else {
            return false;
        };
        let Some((file, local)) = self.local(key) else {
            return false;
        };
        m.callable
            && self.reference_key(provider.file, path).as_ref() == Some(key)
            && self.facts[file]
                .signatures
                .get(&(local.to_vec(), m.name.clone()))
                == Some(&(m.borrow, m.args))
    }

    fn lookup(
        &self,
        ty: &ReceiverType,
        name: &str,
        arity: usize,
        block: Option<usize>,
        file: &str,
        source: &Parts,
    ) -> Option<&Provider<'a>> {
        let factory = block.is_none();
        // An enum variant shadows an identically named associated
        // function. A reference can itself implement Clone before autoderef.
        if (factory
            && self
                .index
                .variants
                .get(&ty.key)
                .is_some_and(|v| v.contains_key(name)))
            || (ty.layered
                && matches!(
                    name,
                    "clone" | "to_owned" | "into" | "try_into" | "into_iter"
                ))
        {
            return None;
        }
        let candidates = self.providers.get(&(ty.key.clone(), name.into()))?;
        let scoped = block.map_or(Ok(None), |b| self.trait_origin(file, source, b, name));
        let extension = scoped.ok().flatten();
        let mut viable = candidates.iter().filter(|p| {
            if let Some(path) = &p.method.extension {
                // Inherent methods still compete. Ignore only a different
                // trait proven to be outside the active set.
                if let (Some(key), Some(candidate)) = (extension, self.reference_key(p.file, path))
                {
                    if *key != candidate {
                        return false;
                    }
                }
            }
            // Different proven specializations do not compete. Unknown
            // parameters must never be treated as a wildcard match.
            p.arguments.is_none() || ty.args.is_none() || p.arguments == ty.args
        });
        let entry = viable.next()?;
        if viable.next().is_some() {
            return None;
        }
        let method = entry.method;
        let key = (ty.key[0].as_str(), name);
        // An inherent shared method on a borrowed place precedes other
        // shared candidates. A by-value trait can win before auto-borrow.
        if !factory
            && method.extension.is_none()
            && self.traits.contains(&key)
            && (scoped != Ok(None)
                || self.index.opaque_globs.contains(source)
                || self.facts[file].uncertain_import)
            && extension.and_then(|k| self.targets.get(k)) != Some(&Targets::RawPointers)
            && (ty.reference
                || ty.borrow == Borrow::Owned
                || method.borrow != Borrow::Shared
                || self.nonshared_traits.contains(&key))
        {
            return None;
        }
        if !factory
            && (!ty.reference || (ty.borrow == Borrow::Mutable && method.borrow == Borrow::Shared))
            && method.borrow != Borrow::Owned
            && (matches!(name, "into" | "try_into" | "into_iter")
                || self.iterator_candidates.contains(&ty.key)
                    && (name == "step_by"
                        || Standard::SliceIter
                            .operation(name, arity, true, false)
                            .is_some()))
        {
            return None;
        }
        // A shared trait candidate can precede a mutable autoref, including
        // after dereferencing a mutable reference. Do not select by name.
        if !ty.reference
            && method.borrow == Borrow::Mutable
            && matches!(
                name,
                "clone"
                    | "to_owned"
                    | "to_string"
                    | "as_ref"
                    | "eq"
                    | "ne"
                    | "cmp"
                    | "partial_cmp"
                    | "lt"
                    | "le"
                    | "gt"
                    | "ge"
            )
        {
            return None;
        }
        let same_impl = entry.file == file && ty.same_impl == Some(method.implementation);
        let same_bound = || -> Option<bool> {
            let from = self.facts[file].impl_bounds.get(&ty.same_impl?)?;
            let to = self.facts[entry.file]
                .impl_bounds
                .get(&method.implementation)?;
            let (owner, local) = self.local(&ty.key)?;
            Some(
                self.facts[owner].nominal_arity.get(local) == Some(&1)
                    && self.reference_key(file, from)? == self.reference_key(entry.file, to)?,
            )
        };
        let uniform = method.uniform_arity.is_some_and(|n| {
            // An omitted default type or const parameter narrows the impl.
            self.local(&ty.key)
                .is_some_and(|(file, local)| self.facts[file].nominal_arity.get(local) == Some(&n))
        });
        if !method.callable
            || method.factory != factory
            || method.args != arity
            || (!factory
                && method.borrow != Borrow::Shared
                && method.borrow != ty.borrow
                && !(method.borrow == Borrow::Mutable && ty.borrow == Borrow::Owned && ty.mutable))
            || (!same_impl
                && !uniform
                && (method.restricted || ty.args.is_none() || ty.args != entry.arguments)
                && same_bound() != Some(true))
        {
            return None;
        }
        if method.extension.is_some() {
            let (owner, local) = self.local(&ty.key)?;
            if self.facts[owner].nominal_arity.get(local) != Some(&0)
                || ty.layered
                || self.iterator_candidates.contains(&ty.key)
                || matches!(
                    name,
                    "min"
                        | "max"
                        | "clamp"
                        | "ne"
                        | "lt"
                        | "le"
                        | "gt"
                        | "ge"
                        | "into"
                        | "try_into"
                        | "into_iter"
                        | "clone"
                        | "to_owned"
                        | "to_string"
                        | "as_ref"
                        | "as_mut"
                        | "eq"
                        | "cmp"
                        | "partial_cmp"
                        | "type_id"
                )
            {
                return None;
            }
            return self.implements(entry, extension?).then_some(entry);
        }
        if let Some(path) = &method.clone_trait {
            let (package, _) = &self.index.files[file];
            if !self
                .index
                .prelude(source, "Clone", &self.packages[package].edition)
                || !matches!(
                    self.standard_path(entry.file, path)?.as_str(),
                    "Clone" | "std::clone::Clone" | "core::clone::Clone"
                )
            {
                return None;
            }
            return Some(entry);
        }
        let namespace = joined(&self.index.files[entry.file].1, &method.owner.scope);
        visible(method.access, &namespace, source).then_some(entry)
    }

    fn standard(&self, file: &str, ty: &TypeName) -> Option<Standard> {
        ty.intrinsic
            .or_else(|| Standard::path(&self.standard_path(file, ty)?))
    }

    fn standard_path(&self, file: &str, ty: &TypeName) -> Option<String> {
        self.standard_reference(file, self.scoped(file, ty)?)
    }

    fn standard_reference(&self, file: &str, mut r: Reference) -> Option<String> {
        let (package, base) = &self.index.files[file];
        let p = &self.packages[package];
        let scope = joined(base, &r.scope);
        let first = r.path.first()?;
        if !r.absolute {
            if self.facts[file]
                .conditional_uses
                .get(&r.scope)
                .is_some_and(|names| names.contains(first) || names.contains("*"))
            {
                return None;
            }
            let mut matching = self.facts[file].refs.iter().filter(|x| {
                x.kind == "import"
                    && x.block == 0
                    && x.scope == r.scope
                    && x.alias.as_ref() == Some(first)
            });
            if let Some(binding) = matching.next() {
                if matching.next().is_some() {
                    return None;
                }
                r.absolute = binding.absolute;
                r.path.splice(..1, binding.path.iter().cloned());
            }
        }
        let root = r.path.first()?;
        if r.absolute && matches!(p.edition.as_str(), "2015" | "unknown") {
            // In these editions a leading :: can designate a crate module.
            return None;
        }
        let key = joined(&scope, std::slice::from_ref(root));
        if p.shadowed_crates.contains(root)
            || p.local.contains_key(root)
            || (root == "std" && self.index.no_std.contains(&base[0]))
            || (!r.absolute
                && (self.index.opaque_globs.contains(&scope)
                    || self.index.glob_sources.contains_key(&scope)
                    || self.index.explicit.contains(&key)
                    || self.index.symbols.contains_key(&key)
                    || self.index.owners.contains_key(&key)
                    || self.index.externals.contains_key(&key)
                    || self.aliases.contains_key(&key)))
        {
            return None;
        }
        if r.path.len() == 1 && (r.absolute || !self.index.prelude(&scope, root, &p.edition)) {
            return None;
        }
        Some(r.path.join("::"))
    }

    fn library_function(&self, file: &str, ty: &TypeName, arity: usize) -> Option<ValueType<'a>> {
        let path = self.standard_path(file, ty)?;
        let (api, payload) = match (path.as_str(), arity) {
            ("std::io::stdout", 0) => (Standard::Writer, None),
            ("std::fs::symlink_metadata" | "std::fs::metadata", 1) => (
                Standard::Result,
                Some(Payload::Builtin(Standard::Metadata, Borrow::Owned)),
            ),
            (
                "std::fs::create_dir_all"
                | "std::fs::File::create"
                | "std::fs::File::open"
                | "std::fs::read_to_string"
                | "std::fs::read"
                | "std::fs::read_dir",
                1,
            ) => (Standard::Result, None),
            ("std::env::args" | "std::env::args_os", 0) => (Standard::Iterator, None),
            _ => return None,
        };
        Some(ValueType::Library(api, Borrow::Owned, payload))
    }

    fn named_value(&self, file: &'a str, ty: &TypeName, source: &Parts) -> Option<ValueType<'a>> {
        let parsed = self.facts[file];
        let mut block = ty.block;
        while block != 0 {
            let frame = &parsed.blocks[block];
            if frame.uncertain_values || !frame.globs.is_empty() {
                return None;
            }
            block = frame.parent;
        }
        if parsed.uncertain_import {
            return None;
        }
        if ty.segments == ["None"]
            && !ty.absolute
            && self.prelude_variant(file, source, ty.block, "None")
        {
            return Some(ValueType::Library(Standard::Option, Borrow::Owned, None));
        }
        let key = self.reference_key(file, ty)?;
        let (owner, local) = self.local(&key)?;
        let (declared, access) = self.facts[owner].named_values.get(local)?;
        if !visible(*access, &key[..key.len() - 1], source) {
            return None;
        }
        let value = self.value(owner, declared)?;
        if !matches!(
            value,
            ValueType::Library(
                Standard::Integer
                    | Standard::SignedInteger
                    | Standard::Float
                    | Standard::Float32
                    | Standard::AtomicCount
                    | Standard::AtomicBool,
                Borrow::Owned,
                _
            )
        ) {
            return None;
        }
        Some(value)
    }

    fn standard_trait_in_scope(&self, file: &str, scope: &Parts, block: usize, path: &str) -> bool {
        let parsed = self.facts[file];
        let package = &self.packages[&self.index.files[file].0];
        parsed.refs.iter().enumerate().any(|(i, r)| {
            if r.kind != "import"
                || &r.scope != scope
                || r.path.last().map(String::as_str) != path.rsplit("::").next()
            {
                return false;
            }
            let mut active = block;
            while active != r.block {
                if active == 0 {
                    return false;
                }
                let frame = &parsed.blocks[active];
                if r.alias
                    .as_ref()
                    .is_some_and(|n| frame.names.contains_key(n))
                {
                    return false;
                }
                active = frame.parent;
            }
            expand(parsed, i, &package.edition, &self.globs[file])
                .ok()
                .and_then(|path| self.standard_reference(file, path.into_owned()))
                .as_deref()
                == Some(path)
        })
    }

    fn value(&self, mut file: &'a str, mut ty: &'a TypeName) -> Option<ValueType<'a>> {
        if let Some(t) = self.typed(file, ty) {
            return Some(ValueType::Local(t));
        }
        let mut seen = Set::new();
        let mut borrow = ty.borrow;
        loop {
            if ty.dynamic {
                if ty.layered || (borrow == Borrow::Owned && !ty.impl_bound) {
                    return None;
                }
                let api = if !ty.impl_bound
                    && matches!(
                        self.standard_path(file, ty).as_deref(),
                        Some("std::any::Any" | "core::any::Any")
                    ) {
                    Standard::Any
                } else {
                    Standard::Dynamic
                };
                return Some(ValueType::Library(
                    api,
                    borrow,
                    Some(Payload::Item(file, ty)),
                ));
            }
            let first = ty
                .arguments
                .as_ref()
                .and_then(|a| a.first())
                .or(ty.first_only.as_deref());
            if let Some(api) = self.standard(file, ty) {
                let item = match api {
                    Standard::Tuple => Some(ty),
                    Standard::Map | Standard::OrderedMap => ty
                        .arguments
                        .as_ref()
                        .and_then(|a| a.get(1))
                        .or(ty.second_only.as_deref()),
                    _ => first,
                };
                let payload = match (api, first, item) {
                    (Standard::Map | Standard::OrderedMap, Some(key), Some(value)) => {
                        Some(Payload::MapPair([(file, key), (file, value)]))
                    }
                    _ => item.map(|t| Payload::Item(file, t)),
                };
                return Some(ValueType::Library(api, borrow, payload));
            }
            let key = self.reference_key(file, ty)?;
            let (owner, local) = self.local(&key)?;
            if !ty.arguments.as_ref().is_some_and(Vec::is_empty) {
                let facts = self.facts[owner];
                let family = facts.alias_families.get(local);
                let api = match family {
                    Some(t) => self.standard(owner, t)?,
                    None if facts.pair_aliases.contains_key(local) => Standard::Tuple,
                    _ => return None,
                };
                if !matches!(api, Standard::Tuple | Standard::Option | Standard::Result) {
                    return None;
                }
                let payload =
                    facts
                        .pair_aliases
                        .get(local)
                        .zip(first)
                        .map(|((slot, sibling), argument)| {
                            let mut slots = [(owner, sibling); 2];
                            slots[*slot] = (file, argument);
                            Payload::Pair(slots)
                        });
                return Some(ValueType::Library(api, borrow, payload));
            }
            ty = self.facts[owner].type_aliases.get(local)?;
            if !seen.insert(key) {
                return None;
            }
            file = owner;
            if borrow == Borrow::Owned {
                borrow = ty.borrow;
            }
        }
    }

    fn returned(&self, mut ty: ReceiverType, entry: &Provider<'a>) -> Option<ValueType<'a>> {
        match entry.method.output.as_ref()? {
            super::syntax::Output::This(borrow) => {
                ty.borrow = *borrow;
                ty.layered = false;
                ty.mutable = false;
                Some(ValueType::Local(ty))
            }
            super::syntax::Output::Named(out) => self.value(entry.file, out),
        }
    }

    fn function(
        &self,
        file: &str,
        ty: &TypeName,
        arity: usize,
        source: &Parts,
    ) -> Option<ValueType<'a>> {
        let key = self.reference_key(file, ty)?;
        if !matches!(self.index.symbols.get(&key)?.kind, Kind::Value) {
            return None;
        }
        let (owner, local) = self.local(&key)?;
        let (out, n, access, generic) = self.facts[owner].functions.get(local)?;
        // A generic parameter is a hole, even if a local type has its name.
        // The declared outer type and concrete payloads remain useful.
        if *generic
            && (out.dynamic
                || !matches!(
                    self.standard(owner, out),
                    Some(
                        Standard::Vec
                            | Standard::Option
                            | Standard::Result
                            | Standard::String
                            | Standard::Integer
                            | Standard::SignedInteger
                            | Standard::Float
                            | Standard::Float32
                    )
                ))
        {
            return None;
        }
        if *n != arity || !visible(*access, &key[..key.len() - 1], source) {
            return None;
        }
        self.value(owner, out)
    }

    // A pattern spelling alone does not establish a variant. For example
    // an import of Result::Err as Ok binds the error payload, not success.
    fn prelude_variant(&self, file: &str, scope: &Parts, mut block: usize, name: &str) -> bool {
        let parsed = self.facts[file];
        while block != 0 {
            let frame = &parsed.blocks[block];
            if frame.names.contains_key(name) || !frame.globs.is_empty() {
                return false;
            }
            block = frame.parent;
        }
        let mut key = scope.clone();
        key.push(name.into());
        let package = &self.index.files[file].0;
        self.index
            .prelude(scope, "Result", &self.packages[package].edition)
            && !self.index.symbols.contains_key(&key)
            && !self.index.explicit.contains(&key)
            && !self.aliases.contains_key(&key)
            && !self.index.externals.contains_key(&key)
            && !self.index.glob_sources.contains_key(scope)
            && !parsed.refs.iter().any(|r| {
                r.kind == "import"
                    && r.block == 0
                    && r.alias.as_deref() == Some(name)
                    && joined(&self.index.files[file].1, &r.scope) == *scope
            })
    }

    fn shared_item(&self, owner: &'a str, item: &'a TypeName) -> Option<ValueType<'a>> {
        let mut ty = self.value(owner, item)?;
        if *ty.borrow() != Borrow::Owned {
            return None;
        }
        *ty.borrow() = Borrow::Shared;
        Some(ty)
    }

    // Resolve only concrete local pointees. A method on the wrapper
    // itself must never be redirected to a homonym on the target.
    fn project_pointer(
        &self,
        file: &str,
        source: &Parts,
        ty: ValueType<'a>,
        call: Option<(&str, usize)>,
        mutable: bool,
    ) -> Option<ValueType<'a>> {
        let ValueType::Library(
            wrapper @ (Standard::SharedPointer
            | Standard::RefGuard
            | Standard::Boxed
            | Standard::RefMut),
            borrow,
            payload,
        ) = ty
        else {
            return Some(ty);
        };
        let target = source[0].as_str();
        let method = call.map(|(name, _)| name);
        if method.is_some_and(|id| self.pointer_methods.contains(&(target, id))) {
            return None;
        }
        if wrapper == Standard::Boxed && matches!(method, Some("as_ref" | "as_mut")) {
            return Some(ty);
        }
        if wrapper == Standard::Boxed {
            if let Some((name, block)) = call {
                // A default method needs no body in the wrapper impl.
                // Do not dereference past an applicable blanket implementation.
                if matches!(name, "source" | "description" | "cause" | "provide") {
                    return None;
                }
                if let Some(key) = self.trait_origin(file, source, block, name).ok()? {
                    if self.targets.get(key) != Some(&Targets::LocalTypes) {
                        return None;
                    }
                }
            }
        }
        if method == Some("clone") {
            return (wrapper == Standard::SharedPointer).then_some(ty);
        }
        if wrapper == Standard::SharedPointer
            && matches!(method, Some("borrow" | "borrow_mut" | "replace"))
        {
            let (owner, item) = payload?.item()?;
            let inner = self.shared_item(owner, item)?;
            return matches!(inner, ValueType::Library(Standard::RefCell, _, _)).then_some(inner);
        }
        if method.is_some_and(|id| {
            matches!(
                id,
                "clone_from"
                    | "as_mut"
                    | "deref_mut"
                    | "into_raw"
                    | "downcast"
                    | "borrow"
                    | "borrow_mut"
                    | "as_ref"
                    | "deref"
                    | "to_owned"
                    | "to_string"
                    | "into"
                    | "try_into"
                    | "eq"
                    | "ne"
                    | "cmp"
                    | "partial_cmp"
                    | "hash"
                    | "fmt"
                    | "type_id"
                    | "drop"
                    | "lt"
                    | "le"
                    | "gt"
                    | "ge"
                    | "max"
                    | "min"
                    | "clamp"
                    | "into_iter"
                    | "downgrade"
                    | "strong_count"
                    | "weak_count"
            )
        }) {
            return None;
        }
        let (owner, item) = payload?.item()?;
        if wrapper != Standard::Boxed
            && method.is_some_and(|id| self.traits.contains(&(target, id)))
        {
            return None;
        }
        let writable = matches!(wrapper, Standard::RefMut | Standard::Boxed)
            && (borrow == Borrow::Mutable || (borrow == Borrow::Owned && mutable));
        let access = if writable {
            Borrow::Mutable
        } else {
            Borrow::Shared
        };
        let ValueType::Local(t) = self.unpack(Payload::Item(owner, item), access)? else {
            return None;
        };
        if wrapper == Standard::Boxed && self.iterator_candidates.contains(&t.key) {
            return None;
        }
        Some(ValueType::Local(t))
    }

    fn unpack(&self, payload: Payload<'a>, access: Borrow) -> Option<ValueType<'a>> {
        let mut value = match payload {
            Payload::Item(file, ty) => self.value(file, ty)?,
            Payload::Builtin(api, b) => ValueType::Library(api, b, None),
            Payload::Pair(_) | Payload::MapPair(_) => {
                ValueType::Library(Standard::Tuple, Borrow::Owned, Some(payload))
            }
        };
        if access != Borrow::Owned {
            if *value.borrow() != Borrow::Owned {
                return None;
            }
            *value.borrow() = access;
        }
        Some(value)
    }

    fn library_return(
        &self,
        api: Standard,
        payload: Option<Payload<'a>>,
        output: Output,
    ) -> Option<ValueType<'a>> {
        // An iterator yields (&K, &V). A lookup, values() or entry
        // uses only V, even if a key type is available.
        let payload = match (api, payload) {
            (Standard::Map | Standard::OrderedMap, Some(Payload::MapPair([_, (owner, value)])))
                if !matches!(output, Output::Carry(Standard::MapIter)) =>
            {
                Some(Payload::Item(owner, value))
            }
            _ => payload,
        };
        match output {
            Output::Stop => None,
            Output::Nested(api, item, shared) => Some(ValueType::Library(
                api,
                Borrow::Owned,
                Some(Payload::Builtin(
                    item,
                    if shared {
                        Borrow::Shared
                    } else {
                        Borrow::Owned
                    },
                )),
            )),
            Output::Guard => Some(ValueType::Library(
                Standard::RefGuard,
                Borrow::Owned,
                payload,
            )),
            Output::Carry(result) => Some(ValueType::Library(result, Borrow::Owned, payload)),
            Output::Known(result) => Some(ValueType::Library(result, Borrow::Owned, None)),
            Output::Mutable(result) => Some(ValueType::Library(result, Borrow::Mutable, None)),
            Output::MutablePayload => self.unpack(payload?, Borrow::Mutable),
            Output::Shared(result) => Some(ValueType::Library(result, Borrow::Shared, None)),
            Output::Items => Some(ValueType::Library(
                Standard::SliceIter,
                Borrow::Owned,
                payload,
            )),
            Output::First => Some(ValueType::Library(
                Standard::SharedOption,
                Borrow::Owned,
                payload,
            )),
            Output::Preserve => Some(ValueType::Library(api, Borrow::Owned, payload)),
            Output::Payload => {
                let access = if matches!(api, Standard::SharedOption | Standard::SharedResult) {
                    Borrow::Shared
                } else {
                    Borrow::Owned
                };
                self.unpack(payload?, access)
            }
        }
    }

    // A single, unambiguous chain of local supertraits can supply a
    // declaration. An unresolved parent or competing declaration cannot.
    fn trait_return(
        &self,
        mut key: Parts,
        name: &str,
    ) -> Option<(Parts, &'a str, &'a super::syntax::TraitReturn)> {
        let mut seen = Set::new();
        let mut found = None;
        while seen.insert(key.clone()) {
            let (owner, local) = self.local(&key)?;
            let parsed = self.facts[owner];
            if parsed
                .traits
                .get(&(local.to_vec(), 0))
                .is_some_and(|methods| methods.contains(name))
            {
                let method = parsed
                    .object_returns
                    .get(&(local.to_vec(), name.to_owned()))?;
                if found.is_some() {
                    return None;
                }
                found = Some((key.clone(), owner, method));
            }
            let parent = match parsed.supertraits.get(local)?.as_slice() {
                [] => return found,
                [parent] => parent,
                _ => return None,
            };
            // Any contributes only type_id. Other external parents are opaque.
            if name != "type_id"
                && matches!(
                    self.standard_path(owner, parent).as_deref(),
                    Some("std::any::Any" | "core::any::Any")
                )
            {
                return found;
            }
            key = self.reference_key(owner, parent)?;
        }
        None
    }

    fn resolve(&self, file: &'a str, call: &'a Call) -> Option<Destination<'a>> {
        let receiver = call.receiver.as_ref()?;
        let source = joined(&self.index.files[file].1, &call.scope);
        let parsed = self.facts[file];
        let competing = |name: &str, mut block: usize, except: Option<&Parts>| {
            let Some(scopes) = self.extensions.get(&source) else {
                return false;
            };
            loop {
                if scopes.get(&block).is_some_and(|methods| {
                    methods
                        .iter()
                        .any(|(n, origin)| *n == name && Some(origin) != except)
                }) {
                    return true;
                }
                if block == 0 {
                    return false;
                }
                block = parsed.blocks[block].parent;
            }
        };
        let clash = |name: &str, block| competing(name, block, None);
        let prelude = !(1..=source.len()).any(|n| self.index.no_prelude.contains(&source[..n]));
        let operation = |api: Standard,
                         name: &str,
                         arity: usize,
                         b: Borrow,
                         mutable: bool,
                         block: usize,
                         payload: Option<Payload<'a>>| {
            if api == Standard::Writer
                && name == "flush"
                && arity == 0
                && (b == Borrow::Mutable || (b == Borrow::Owned && mutable))
                && (!clash(name, block)
                    || self
                        .trait_origin(file, &source, block, name)
                        .ok()
                        .flatten()
                        .and_then(|k| self.targets.get(k))
                        == Some(&Targets::LocalTypes))
                && self.standard_trait_in_scope(file, &call.scope, block, "std::io::Write")
            {
                return Some(Output::Known(Standard::Result));
            }
            let intrinsic =
                matches!(api, Standard::ConstPtr | Standard::MutPtr) && b == Borrow::Owned;
            if (!intrinsic && clash(name, block))
                || (matches!(
                    api,
                    Standard::Integer | Standard::SignedInteger | Standard::IndexValue
                ) && matches!(name, "min" | "max" | "clamp")
                    && !prelude)
                || (api == Standard::RefCell
                    && matches!(name, "borrow" | "borrow_mut")
                    && parsed.refs.iter().any(|r| {
                        r.kind == "import"
                            && (r.is_glob()
                                || r.path
                                    .last()
                                    .is_some_and(|s| matches!(s.as_str(), "Borrow" | "BorrowMut")))
                    }))
                || (!prelude
                    && (matches!(
                        api,
                        Standard::Iterator
                            | Standard::SliceIter
                            | Standard::MapIter
                            | Standard::VecIter
                            | Standard::Enumerated { .. }
                            | Standard::Peekable
                            | Standard::Boxed
                    ) || matches!(
                        name,
                        "clone" | "extend" | "into_iter" | "to_string" | "to_owned"
                    )))
                || (self.index.no_std.contains(&source[0])
                    && matches!(name, "to_string" | "to_owned" | "to_vec" | "repeat"))
            {
                return None;
            }
            if matches!(api, Standard::Vec | Standard::Slice) && name == "join" && arity == 1 {
                let (owner, item) = payload?.item()?;
                return matches!(
                    self.standard(owner, item)?,
                    Standard::String | Standard::Text
                )
                .then_some(Output::Known(Standard::String));
            }
            if api == Standard::Metadata
                && arity == 0
                && matches!(
                    name,
                    "mode"
                        | "ino"
                        | "dev"
                        | "nlink"
                        | "uid"
                        | "gid"
                        | "rdev"
                        | "size"
                        | "blocks"
                        | "blksize"
                        | "atime"
                        | "mtime"
                        | "ctime"
                )
                && self.standard_trait_in_scope(
                    file,
                    &call.scope,
                    block,
                    "std::os::unix::fs::MetadataExt",
                )
            {
                return Some(Output::Known(Standard::Integer));
            }
            api.operation(
                name,
                arity,
                b == Borrow::Owned,
                b == Borrow::Mutable || (b == Borrow::Owned && mutable),
            )
        };
        let (ty, mutable, reference) =
            self.walk(file, receiver, &source, &operation, &competing)?;
        match self.project_pointer(file, &source, ty, Some((&call.name, call.block)), mutable)? {
            ValueType::Local(mut t) => {
                t.reference = reference;
                t.mutable = mutable;
                let method =
                    self.lookup(&t, &call.name, call.args, Some(call.block), file, &source)?;
                Some(Destination::Local(method.file, Some(t.key)))
            }
            ValueType::Library(
                api @ (Standard::ConstPtr | Standard::MutPtr),
                Borrow::Owned,
                Some(Payload::Item(owner, element)),
            ) if matches!(call.name.as_str(), "as_usize" | "distance") => {
                // Only extension names distinct from intrinsic pointer operations.
                // A blanket impl<T> requires a sized element; never assume that
                // for a generic, erased, or unsized pointee.
                if !matches!(
                    self.standard(owner, element)?,
                    Standard::Integer
                        | Standard::SignedInteger
                        | Standard::Float
                        | Standard::Float32
                ) {
                    return None;
                }
                let key = self
                    .trait_origin(file, &source, call.block, &call.name)
                    .ok()??;
                let mut providers = self
                    .raw_providers
                    .get(&(api == Standard::MutPtr, call.name.clone()))?
                    .iter()
                    .filter(|p| self.implements(p, key));
                let provider = providers.next()?;
                if providers.next().is_some()
                    || provider.method.borrow != Borrow::Owned
                    || provider.method.args != call.args
                {
                    return None;
                }
                Some(Destination::Local(provider.file, None))
            }
            ValueType::Library(api, b, payload) => {
                operation(api, &call.name, call.args, b, mutable, call.block, payload)
                    .map(|_| Destination::Standard)
            }
        }
    }

    fn walk(
        &self,
        file: &'a str,
        receiver: &'a Receiver,
        source: &Parts,
        operation: &impl Fn(
            Standard,
            &str,
            usize,
            Borrow,
            bool,
            usize,
            Option<Payload<'a>>,
        ) -> Option<Output>,
        competing: &impl Fn(&str, usize, Option<&Parts>) -> bool,
    ) -> Option<(ValueType<'a>, bool, bool)> {
        let clash = |name: &str, block| competing(name, block, None);
        let prelude = !(1..=source.len()).any(|n| self.index.no_prelude.contains(&source[..n]));
        let scalar = |selector: &'a Selector| match selector {
            Selector::Literal => true,
            Selector::Variable(ty) => self.standard(file, ty) == Some(Standard::Integer),
            Selector::Proven(v) => matches!(
                self.walk(file, v, source, operation, competing),
                Some((
                    ValueType::Library(Standard::IndexValue, Borrow::Owned, _),
                    _,
                    false
                ))
            ),
            Selector::Range => false,
        };
        let initial = if receiver.named_value {
            Some(self.named_value(file, &receiver.ty, source)?)
        } else {
            self.value(file, &receiver.ty)
        };
        let mut ty = match initial {
            Some(ValueType::Local(mut ty)) => {
                if receiver.constructor.is_some()
                    && !matches!(self.index.symbols.get(&ty.key)?.kind, Kind::Constructor)
                {
                    return None;
                }
                ty.same_impl = receiver.same_impl;
                if let Some(input) = &receiver.parsed_text {
                    if let Some(key) = &input.constant {
                        if !self.facts[file].string_constants.contains(key) {
                            return None;
                        }
                        let mut block = receiver.ty.block;
                        while block != 0 {
                            let local = &self.facts[file].blocks[block];
                            if local.names.contains_key(key.last()?) || !local.globs.is_empty() {
                                return None;
                            }
                            block = local.parent;
                        }
                    }
                    let concrete = self.conversions.get(&ty.key)?.as_ref()?;
                    if concrete.len() != input.slots {
                        return None;
                    }
                    ty.args = Some(concrete.clone());
                }
                ValueType::Local(ty)
            }
            Some(lib) if receiver.constructor.is_none() => lib,
            Some(_) => return None,
            None => {
                let (arity, prefix) = receiver.constructor.as_ref()?;
                if let Some(result) = self
                    .function(file, &receiver.ty, *arity, source)
                    .or_else(|| self.library_function(file, &receiver.ty, *arity))
                {
                    result
                } else {
                    let name = receiver.ty.segments.last()?;
                    match self.value(file, prefix.as_ref()?)? {
                        ValueType::Local(initial) => {
                            let ctor = self.lookup(&initial, name, *arity, None, file, source)?;
                            self.returned(initial, ctor)?
                        }
                        value @ ValueType::Library(
                            Standard::Float | Standard::Float32,
                            Borrow::Owned,
                            _,
                        ) if *arity == 1
                            && name == "from"
                            && self.index.prelude(
                                source,
                                "From",
                                &self.packages[&self.index.files[file].0].edition,
                            )
                            && !clash(name, receiver.ty.block) =>
                        {
                            value
                        }
                        ValueType::Library(
                            Standard::Integer | Standard::SignedInteger,
                            Borrow::Owned,
                            _,
                        ) if *arity == 1
                            && matches!(name.as_str(), "from" | "try_from")
                            && self.index.prelude(
                                source,
                                if name == "try_from" {
                                    "TryFrom"
                                } else {
                                    "From"
                                },
                                &self.packages[&self.index.files[file].0].edition,
                            )
                            && !clash(name, receiver.ty.block) =>
                        {
                            let result = if name == "try_from" {
                                Standard::Result
                            } else {
                                Standard::Integer
                            };
                            ValueType::Library(result, Borrow::Owned, None)
                        }
                        value @ ValueType::Library(api, _, _)
                            if api.constructs(name, *arity)
                                && (name != "from"
                                    || prelude && !clash(name, receiver.ty.block)) =>
                        {
                            value
                        }
                        _ => return None,
                    }
                }
            }
        };
        // Nested calls have their own Call records and are counted once.
        // Walking their signatures here only propagates the receiver type.
        let mut mutable = receiver.constructor.is_some()
            && matches!(
                ty,
                ValueType::Library(
                    Standard::Writer | Standard::Boxed | Standard::RefMut,
                    Borrow::Owned,
                    _
                )
            );
        // A borrowed projection restricts mutation without turning an owned
        // field into a reference. Only consume an actual reference once.
        let mut reference = *ty.borrow() != Borrow::Owned;
        for step in &receiver.steps {
            match step {
                Step::SelfFactory(name, arity) => {
                    let ValueType::Local(initial) = ty else {
                        return None;
                    };
                    let ctor = self.lookup(&initial, name, *arity, None, file, source)?;
                    ty = self.returned(initial, ctor)?;
                    reference = *ty.borrow() != Borrow::Owned;
                }
                Step::SharedBinding => {
                    if reference || *ty.borrow() != Borrow::Owned {
                        return None;
                    }
                    *ty.borrow() = Borrow::Shared;
                    reference = true;
                    mutable = false;
                }
                Step::Bind(binding) => {
                    // A borrowed place (e.g. *x or x.field) can be read into
                    // a fresh owned binding. Its mutability is then local.
                    if !reference {
                        *ty.borrow() = Borrow::Owned;
                    }
                    mutable = *binding;
                }
                Step::Deref => {
                    if !reference {
                        let ValueType::Library(guard, Borrow::Owned, Some(item)) = ty else {
                            return None;
                        };
                        let access = match guard {
                            Standard::RefGuard => Borrow::Shared,
                            Standard::RefMut if mutable => Borrow::Mutable,
                            _ => return None,
                        };
                        ty = self.unpack(item, access)?;
                    }
                    reference = false;
                }
                Step::Borrow(borrow) => {
                    if let ValueType::Local(t) = &mut ty {
                        t.layered |= reference;
                    }
                    reference = true;
                    let b = ty.borrow();
                    if *b != Borrow::Shared {
                        *b = *borrow;
                    }
                }
                Step::FloatNeg | Step::FloatBinary(_) => {
                    let ValueType::Library(mut kind, _, _) = ty else {
                        return None;
                    };
                    if !matches!(
                        kind,
                        Standard::Float | Standard::Float32 | Standard::FloatLiteral
                    ) {
                        return None;
                    }
                    if let Step::FloatBinary(rhs) = step {
                        let (ValueType::Library(other, _, _), _, _) =
                            self.walk(file, rhs, source, operation, competing)?
                        else {
                            return None;
                        };
                        if !matches!(
                            other,
                            Standard::Float | Standard::Float32 | Standard::FloatLiteral
                        ) {
                            return None;
                        }
                        if kind == Standard::FloatLiteral {
                            kind = other;
                        } else if kind != other && other != Standard::FloatLiteral {
                            return None;
                        }
                    }
                    ty = ValueType::Library(kind, Borrow::Owned, None);
                    reference = false;
                    mutable = false;
                }
                Step::IntegerRange => {
                    if reference
                        || !matches!(
                            ty,
                            ValueType::Library(Standard::Integer | Standard::SignedInteger, _, _)
                        )
                    {
                        return None;
                    }
                    ty = ValueType::Library(Standard::Iterator, Borrow::Owned, None);
                    mutable = true;
                }
                Step::NumericCast => {
                    if !matches!(
                        ty,
                        ValueType::Library(
                            Standard::Integer
                                | Standard::SignedInteger
                                | Standard::Float
                                | Standard::Float32,
                            Borrow::Owned,
                            _
                        )
                    ) {
                        return None;
                    }
                }
                Step::Index(selector) => {
                    let ValueType::Library(Standard::Slice | Standard::Vec, b, payload) = ty else {
                        return None;
                    };
                    let access = if b == Borrow::Mutable || (b == Borrow::Owned && mutable) {
                        Borrow::Mutable
                    } else {
                        Borrow::Shared
                    };
                    if matches!(selector, Selector::Range) {
                        ty = ValueType::Library(Standard::Slice, access, payload);
                    } else {
                        if !scalar(selector) {
                            return None;
                        }
                        let (owner, item) = payload?.item()?;
                        ty = self.value(owner, item)?;
                        if *ty.borrow() != Borrow::Owned {
                            return None;
                        }
                        *ty.borrow() = access;
                    }
                    // Indexing yields a place, not a reference. It does not
                    // prove the item can be moved out of the collection.
                    reference = false;
                    mutable = false;
                }
                Step::IterationBound(path) => {
                    if !matches!(
                        self.standard_path(file, path)?.as_str(),
                        "IntoIterator" | "std::iter::IntoIterator" | "core::iter::IntoIterator"
                    ) {
                        return None;
                    }
                }
                Step::FoldSeed(iterator, block) => {
                    // The surrounding result can coerce a borrowed seed or
                    // smart pointer to another receiver type.
                    if reference
                        || matches!(
                            ty,
                            ValueType::Library(
                                Standard::Boxed
                                    | Standard::SharedPointer
                                    | Standard::RefGuard
                                    | Standard::RefMut,
                                _,
                                _
                            )
                        )
                    {
                        return None;
                    }
                    let (ValueType::Library(api, b, payload), writable, _) =
                        self.walk(file, iterator, source, operation, competing)?
                    else {
                        return None;
                    };
                    operation(api, "fold", 2, b, writable, *block, payload)?;
                }
                Step::ClosureItem(_, _) | Step::IterItem => {
                    let ValueType::Library(api, b, payload) = ty else {
                        return None;
                    };
                    if let Step::ClosureItem(name, block) = step {
                        let arity = if matches!(name.as_str(), "fold" | "map_or" | "map_or_else") {
                            2
                        } else {
                            1
                        };
                        operation(api, name, arity, b, mutable, *block, payload)?;
                        if matches!(
                            api,
                            Standard::Option
                                | Standard::Result
                                | Standard::SharedOption
                                | Standard::SharedResult
                        ) {
                            ty = self.library_return(api, payload, Output::Payload)?;
                            reference = *ty.borrow() != Borrow::Owned;
                            mutable = false;
                            continue;
                        }
                    }
                    ty = match (api, b) {
                        (Standard::Iterator | Standard::Peekable, Borrow::Owned)
                            if matches!(payload, Some(Payload::Builtin(..))) =>
                        {
                            self.unpack(payload?, Borrow::Owned)?
                        }
                        (Standard::MapIter, Borrow::Owned) => {
                            self.unpack(payload?, Borrow::Owned)?
                        }
                        (
                            Standard::VecIter | Standard::Vec | Standard::BoundItems,
                            Borrow::Owned,
                        ) => self.unpack(payload?, Borrow::Owned)?,
                        (Standard::SliceIter, Borrow::Owned) => {
                            let (owner, element) = payload?.item()?;
                            self.shared_item(owner, element)?
                        }
                        (Standard::Slice | Standard::Vec, Borrow::Shared) if reference => {
                            let (owner, element) = payload?.item()?;
                            self.shared_item(owner, element)?
                        }
                        (Standard::Enumerated { shared }, Borrow::Owned) => ValueType::Library(
                            Standard::IndexedPair { shared },
                            Borrow::Owned,
                            payload,
                        ),
                        _ => return None,
                    };
                    reference = *ty.borrow() != Borrow::Owned;
                    mutable = false;
                }
                Step::TupleSlot(index, 2, _)
                    if matches!(
                        ty,
                        ValueType::Library(Standard::IndexedPair { .. }, Borrow::Owned, _)
                    ) =>
                {
                    let ValueType::Library(Standard::IndexedPair { shared }, _, item) = ty else {
                        return None;
                    };
                    let access = if shared {
                        Borrow::Shared
                    } else {
                        Borrow::Owned
                    };
                    ty = match index {
                        0 => ValueType::Library(Standard::IndexValue, Borrow::Owned, None),
                        1 => self.unpack(item?, access)?,
                        _ => return None,
                    };
                    reference = *ty.borrow() != Borrow::Owned;
                }
                Step::TupleSlot(0 | 1, 2, _)
                    if matches!(
                        ty,
                        ValueType::Library(Standard::SplitSlice, Borrow::Owned, _)
                    ) =>
                {
                    let ValueType::Library(_, _, item) = ty else {
                        return None;
                    };
                    ty = ValueType::Library(Standard::Slice, Borrow::Shared, item);
                    reference = true;
                    mutable = false;
                }
                Step::TupleSlot(index, len, explicit_mut) => {
                    let ValueType::Library(Standard::Tuple, b, Some(payload)) = ty else {
                        return None;
                    };
                    let (owner, slot) = payload.slot(*index, Some(*len))?;
                    ty = if matches!(payload, Payload::MapPair(_)) {
                        self.shared_item(owner, slot)?
                    } else {
                        self.value(owner, slot)?
                    };
                    if reference {
                        if *explicit_mut || *ty.borrow() != Borrow::Owned {
                            return None;
                        }
                        *ty.borrow() = b;
                    }
                    reference = *ty.borrow() != Borrow::Owned;
                }
                Step::Field(field) if matches!(ty, ValueType::Library(Standard::Tuple, _, _)) => {
                    let ValueType::Library(_, b, Some(payload)) = ty else {
                        return None;
                    };
                    let index: usize = field.parse().ok()?;
                    let (owner, slot) = payload.slot(index, None)?;
                    ty = if matches!(payload, Payload::MapPair(_)) {
                        self.shared_item(owner, slot)?
                    } else {
                        self.value(owner, slot)?
                    };
                    reference = *ty.borrow() != Borrow::Owned;
                    if b == Borrow::Shared || !reference {
                        *ty.borrow() = b;
                    }
                }
                Step::IndexField(field) | Step::PatternField(_, field) | Step::Field(field) => {
                    if let Step::PatternField(path, _) = step {
                        let ValueType::Local(parent) = &ty else {
                            return None;
                        };
                        if parent.borrow != Borrow::Owned
                            || parent.layered
                            || self.type_key(file, path)?.0 != parent.key
                        {
                            return None;
                        }
                    }
                    let ValueType::Local(parent) =
                        self.project_pointer(file, source, ty, None, mutable)?
                    else {
                        return None;
                    };
                    let (owner, local) = self.local(&parent.key)?;
                    let (child, access) = self.facts[owner].nominals.get(local)?.get(field)?;
                    if !visible(*access, &parent.key[..parent.key.len() - 1], source) {
                        return None;
                    }
                    if matches!(step, Step::IndexField(_)) {
                        if child.layered
                            || child.borrow != Borrow::Owned
                            || self.standard_path(owner, child)? != "usize"
                        {
                            return None;
                        }
                        ty = ValueType::Library(Standard::IndexValue, Borrow::Owned, None);
                        reference = false;
                        mutable = false;
                        continue;
                    }
                    ty = self.value(owner, child)?;
                    reference = *ty.borrow() != Borrow::Owned;
                    if parent.borrow == Borrow::Shared || *ty.borrow() == Borrow::Owned {
                        *ty.borrow() = parent.borrow;
                    }
                }
                Step::Variant {
                    owner: path,
                    name: variant,
                    index,
                    len,
                    mutable: explicit_mut,
                } => {
                    let ValueType::Local(parent) = ty else {
                        return None;
                    };
                    if parent.layered || self.type_key(file, path)?.0 != parent.key {
                        return None;
                    }
                    let (owner, local) = self.local(&parent.key)?;
                    let slots = self.facts[owner]
                        .variant_fields
                        .get(&(local.to_vec(), variant.clone()))?;
                    if slots.len() != *len {
                        return None;
                    }
                    let out = slots.get(*index)?.as_ref()?;
                    if out.layered {
                        return None;
                    }
                    ty = self.value(owner, out)?;
                    if parent.borrow != Borrow::Owned {
                        if !reference || *explicit_mut || *ty.borrow() != Borrow::Owned {
                            return None;
                        }
                        *ty.borrow() = parent.borrow;
                    }
                    reference = *ty.borrow() != Borrow::Owned;
                    mutable = false;
                }
                Step::Success(pattern) => {
                    let ValueType::Library(api, borrow, Some(payload)) = ty else {
                        return None;
                    };
                    // Match ergonomics apply to the scrutinee type. An
                    // explicitly dereferenced Option is an owned place.
                    let borrow = if reference { borrow } else { Borrow::Owned };
                    let expected = match api {
                        Standard::Option | Standard::SharedOption => "Some",
                        Standard::Result | Standard::SharedResult => "Ok",
                        _ => return None,
                    };
                    if pattern.as_ref().is_some_and(|(id, block, _)| {
                        id != expected || !self.prelude_variant(file, source, *block, id)
                    }) || (pattern.is_none() && borrow != Borrow::Owned)
                    {
                        return None;
                    }
                    ty = self.library_return(api, Some(payload), Output::Payload)?;
                    if borrow != Borrow::Owned {
                        // Only model the default binding mode over an owned
                        // payload. An explicit mut can reset binding mode in
                        // older editions, and layered borrows cannot be
                        // represented by a single Borrow.
                        let (_, _, explicit_mut) = pattern.as_ref()?;
                        if *explicit_mut || *ty.borrow() != Borrow::Owned {
                            return None;
                        }
                        *ty.borrow() = borrow;
                    }
                    reference = *ty.borrow() != Borrow::Owned;
                    mutable = false;
                }
                Step::Method(name, arity, block, selector) => {
                    ty = match self.project_pointer(
                        file,
                        source,
                        ty,
                        Some((name, *block)),
                        mutable,
                    )? {
                        ValueType::Local(mut t) => {
                            t.reference = reference;
                            t.mutable = mutable;
                            let previous =
                                self.lookup(&t, name, *arity, Some(*block), file, source)?;
                            self.returned(t, previous)?
                        }
                        ValueType::Library(
                            Standard::Dynamic,
                            b,
                            Some(Payload::Item(origin, object)),
                        ) => {
                            // Trace only the later result, never resolve the
                            // dynamic invocation to an implementation file.
                            let contract = self.reference_key(origin, object)?;
                            let (key, owner, signature) = self.trait_return(contract, name)?;
                            if signature.args != *arity
                                || (signature.receiver != Borrow::Shared && signature.receiver != b)
                                || (signature.receiver == Borrow::Owned && !object.impl_bound)
                            {
                                return None;
                            }
                            // A by-value trait can win before auto-borrow. Two
                            // unrelated shared contracts may coexist in scope.
                            if signature.receiver == Borrow::Shared
                                && b != Borrow::Shared
                                && matches!(name.as_str(), "into" | "try_into" | "into_iter")
                            {
                                return None;
                            }
                            if competing(name, *block, Some(&key))
                                && (b != Borrow::Shared
                                    || signature.receiver != Borrow::Shared
                                    || self
                                        .nonshared_traits
                                        .contains(&(source[0].as_str(), name.as_str())))
                            {
                                return None;
                            }
                            self.value(owner, &signature.output)?
                        }
                        ValueType::Library(api, b, payload) => {
                            let mut output =
                                operation(api, name, *arity, b, mutable, *block, payload)?;
                            if matches!(api, Standard::Slice | Standard::Vec)
                                && name == "get"
                                && selector.as_ref().is_some_and(&scalar)
                            {
                                output = Output::First;
                            }
                            self.library_return(api, payload, output)?
                        }
                    };
                    reference = *ty.borrow() != Borrow::Owned;
                    mutable = matches!(ty, ValueType::Library(_, Borrow::Owned, _));
                }
            }
        }
        Some((ty, mutable, reference))
    }
}

/// Whether this gap can hide an import.
pub(super) fn limits_imports(gap: &str) -> bool {
    !matches!(
        gap,
        "method_dispatch" | "opaque_macro" | "data_include" | "nested_cfg"
    )
}

pub(super) fn project(
    facts: &Facts,
    packages: &Map<String, Package>,
    files: Map<String, String>,
    limit: usize,
) -> Result<Value, String> {
    let mut index = Index::default();
    let mut profiles = vec![];
    for (dir, p) in packages {
        for target in p.lib.iter().chain(p.bins.iter()) {
            index.discover(dir, target, facts, p)
        }
        for &gap in &p.gaps {
            index.gap(&relative(dir, "Cargo.toml").unwrap(), 1, gap)
        }
        profiles.push(json!({"package":p.name,"edition":p.edition,"dir":dir,"lib":p.lib,"bins":p.bins,"features":p.features,
            "dev_dependencies":p.dev,"build_dependencies":p.build,"local_dependencies":p.local.keys().collect::<Vec<_>>()}));
    }
    let mut mapping = Map::new();
    let mut taken = Set::new();
    let mut signatures = Set::new();
    let mut test_regions = vec![];
    let mut syntax_ok = true;
    let mut inactive = 0;
    for file in index.files.keys() {
        let mut key = rust_module_id(file);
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
    let mut passed = Map::<&String, Map<&String, (usize, &str, bool)>>::new();
    let mut followed = Followed {
        modules: Map::new(),
        left: limit,
    };
    let mut edges: Map<(String, String), Edge> = Map::new();
    // The exported module graph deliberately samples five lines per edge.
    // Keep complete relocation facts separately for source-backed planning.
    let mut bindings = Map::<String, Vec<Value>>::new();
    let mut paths = Map::<String, Map<String, Map<String, usize>>>::new();
    let mut outside = Map::<String, Map<String, Outside>>::new();
    let mut local_paths = Map::<(String, String), Set<String>>::new();
    let mut opaque = Set::new();
    let (aliases, mut glob_errors) = index.bind_imports(facts, packages);
    index.follow_unnamed(facts, packages, &aliases);
    index.follow_macros(facts, &aliases);
    index.follow_wildcards(facts, &aliases);
    let mut unknown_bindings = Map::<String, Set<String>>::new();
    let mut resolved = 0;
    let mut external = 0;
    let mut imports = 0;
    let mut unknown_imports = 0;
    let mut unresolved = vec![];
    let mut qualified_paths = 0;
    let mut unresolved_paths = 0;
    let mut block_imports = 0;
    let mut unresolved_block_imports = 0;
    let mut block_gaps = Set::new();
    // Keep per-occurrence fingerprints outside the public graph. A single
    // diagnostic line can contain several method calls or macros.
    let mut site_keys = vec![];
    let mut definitions = Map::new();
    let mut macro_imports = Set::new();
    for file in index.files.keys() {
        if !facts[file].macro_definitions.is_empty() {
            definitions.insert(file, &facts[file].macro_definitions);
        }
        for r in &facts[file].refs {
            if let Some(id) = r
                .alias
                .as_ref()
                .filter(|id| facts[file].macro_names.contains(*id))
            {
                macro_imports.insert((file, &r.scope, r.block, id, r.absolute, &r.path));
            }
        }
    }
    let block_globs: Map<_, _> = index
        .files
        .iter()
        .map(|(file, (package, base))| {
            (
                file.as_str(),
                index.block_globs(facts[file], base, &packages[package], packages, &aliases),
            )
        })
        .collect();
    let mut dispatch = Dispatch {
        index: &index,
        facts,
        aliases: &aliases,
        packages,
        globs: &block_globs,
        providers: Map::new(),
        raw_providers: Map::new(),
        targets: Map::new(),
        conversions: Map::new(),
        traits: Set::new(),
        pointer_methods: Set::new(),
        nonshared_traits: Set::new(),
        iterator_candidates: Set::new(),
        extensions: Map::new(),
    };
    dispatch.collect();
    // Imports first, then paths. Bindings live in a concrete crate and module.
    for imports_pass in [true, false] {
        for (file, (package, base)) in &index.files {
            let p = &packages[package];
            for (i, r) in facts[file]
                .refs
                .iter()
                .enumerate()
                .filter(|(_, r)| (r.kind == "import") == imports_pass)
            {
                if imports_pass {
                    imports += 1;
                    if r.block != 0 {
                        block_imports += 1;
                    }
                } else {
                    qualified_paths += 1;
                }
                let result = if r.block != 0 {
                    let globs = &block_globs[file.as_str()];
                    if r.is_glob() {
                        globs
                            .targets
                            .get(&i)
                            .cloned()
                            .map(Some)
                            .ok_or("block_import")
                    } else {
                        expand(facts[file], i, &p.edition, globs)
                            .and_then(|scoped| index.resolve(base, &scoped, p, packages, &aliases))
                    }
                } else if facts[file].enum_globs.contains(&i) {
                    if matches!(p.edition.as_str(), "2015" | "unknown")
                        && r.path.len() == 2
                        && (base.len() > 1 || !r.scope.is_empty())
                    {
                        Err("unproven_glob")
                    } else {
                        Ok(Some((file.as_str(), base.clone())))
                    }
                } else if r.is_glob() {
                    glob_errors
                        .remove(&(file.clone(), i))
                        .map_or_else(|| index.resolve(base, r, p, packages, &aliases), Err)
                } else {
                    index.resolve(base, r, p, packages, &aliases)
                };
                match result {
                    Ok(Some((target, symbol))) => {
                        if imports_pass {
                            resolved += 1
                        }
                        if file == target {
                            if let Some(owner) = &r.declaration {
                                if let Some(local) = symbol
                                    .last()
                                    .filter(|n| facts[file].declarations.contains_key(*n))
                                {
                                    local_paths
                                        .entry((mapping[file].clone(), owner.clone()))
                                        .or_default()
                                        .insert(local.clone());
                                }
                            }
                            continue;
                        }
                        // Through a module above this file, which can only pass a name on.
                        let above = base.len() > 1 && base.starts_with(&index.files[target].1);
                        if above && followed.left > 0 {
                            let names =
                                index.passed_on(facts, file, r, &symbol, &aliases, &mut followed);
                            for (definition, sure) in names.into_iter().flatten() {
                                if definition == file || definition == target {
                                    continue;
                                }
                                let names = passed.entry(file).or_default();
                                let known =
                                    names.entry(definition).or_insert((r.line, target, sure));
                                if sure && !known.2 {
                                    *known = (r.line, target, true);
                                }
                            }
                        }
                        let k = (mapping[file].clone(), mapping[target].clone());
                        let source = index.outside(base, r, &symbol, p, &aliases);
                        if imports_pass || source.is_some() {
                            // An import from the project counts as another meaning.
                            let (name, source) = match source {
                                Some((name, source)) => (name, Some(source)),
                                None => (r.path.last().cloned().unwrap_or_default(), None),
                            };
                            let found = outside.entry(k.0.clone()).or_default();
                            let found = found.entry(k.1.clone()).or_default();
                            let known = found.names.entry(name).or_insert_with(|| source.clone());
                            if *known != source {
                                *known = None;
                            } else if source.is_some() && imports_pass {
                                found.imports += 1;
                            } else if source.is_some() {
                                found.paths += 1;
                            }
                        }
                        if imports_pass {
                            let local = r
                                .alias
                                .as_ref()
                                .filter(|_| r.scope.is_empty() && r.block == 0);
                            let root = &index.files[target].1;
                            let owned_type = symbol.starts_with(root)
                                && symbol.len() == root.len() + 1
                                && facts[target].nominals.contains_key(&symbol[root.len()..])
                                && r.path.last() == symbol.last();
                            bindings.entry(k.0.clone()).or_default().push(json!({
                                "to":k.1,"symbol":r.path.last(),"local":local,"line":r.line,
                                "owned_type":owned_type,
                                "retain":r.access!=Access::Private || local.is_none_or(|key|facts[file].other_uses.contains(key))
                            }));
                        } else if let Some(owner) = &r.declaration {
                            *paths
                                .entry(k.0.clone())
                                .or_default()
                                .entry(owner.clone())
                                .or_default()
                                .entry(k.1.clone())
                                .or_default() += 1;
                        }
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
                        if let Some(alias) = r
                            .alias
                            .as_ref()
                            .filter(|_| r.scope.is_empty() && r.block == 0)
                        {
                            unknown_bindings
                                .entry(mapping[file].clone())
                                .or_default()
                                .insert(alias.clone());
                        }
                        if let Some(owner) = &r.declaration {
                            opaque.insert((mapping[file].clone(), owner.clone()));
                        }
                        if imports_pass {
                            unknown_imports += 1;
                            if r.block != 0 {
                                unresolved_block_imports += 1;
                                block_gaps.insert((file.clone(), r.line, "block_import"));
                            }
                        } else {
                            unresolved_paths += 1;
                        }
                        unresolved.push(json!({"file":file,"line":r.line,"kind":r.kind,"reason":why,"path":r.path.join("::")}));
                        site_keys.push(r.site.as_slice());
                    }
                }
            }
        }
    }
    // Count every occurrence independently of the five public examples.
    // Only top-level types declared and implemented by the provider are
    // eligible for port extraction. The consumer may use a re-export.
    let mut clients = Map::<String, Map<String, Map<String, usize>>>::new();
    let mut method_calls = 0;
    let mut impl_sites = Map::<String, Map<String, Set<String>>>::new();
    let mut resolved_method_calls = 0;
    let mut standard_method_calls = 0;
    let mut macro_calls = 0;
    let mut analyzed_macro_calls = 0;
    let mut forwarded_macro_calls = 0;
    let mut method_keys = Map::<(&str, usize), Vec<String>>::new();
    for file in index.files.keys() {
        let parsed = facts[file];
        macro_calls += parsed.macro_count;
        analyzed_macro_calls += parsed.analyzed_macros;
        forwarded_macro_calls += parsed.forwarded_macros;
        let mut record = |provider: &str, key: Option<&Parts>, kind: &'static str, line: usize| {
            if file == provider {
                return;
            }
            let from = &mapping[file];
            let to = &mapping[provider];
            if let Some((owner, [symbol])) = key.and_then(|k| dispatch.local(k)) {
                if owner == provider {
                    *clients
                        .entry(to.clone())
                        .or_default()
                        .entry(symbol.clone())
                        .or_default()
                        .entry(from.clone())
                        .or_default() += 1;
                }
            }
            let edge = edges.entry((from.clone(), to.clone())).or_default();
            *edge.kinds.entry(kind).or_default() += 1;
            if edge.evidence.len() < 5 {
                edge.evidence
                    .push(json!({"file":file,"line":line,"to":provider,"contexts":[kind]}));
            }
        };
        for call in &parsed.calls {
            method_calls += 1;
            let Some(dest) = dispatch.resolve(file, call) else {
                if let Some(name) = &call.enclosing_type {
                    impl_sites
                        .entry(mapping[file].clone())
                        .or_default()
                        .entry(name.clone())
                        .or_default()
                        .insert(call.hash.clone());
                }
                block_gaps.insert((file.clone(), call.line, "method_dispatch"));
                method_keys
                    .entry((file, call.line))
                    .or_default()
                    .push(call.hash.clone());
                continue;
            };
            resolved_method_calls += 1;
            match dest {
                Destination::Local(provider, key) => {
                    record(provider, key.as_ref(), "method", call.line)
                }
                Destination::Standard => standard_method_calls += 1,
            }
        }
        for f in &parsed.factories {
            let Some(ty) = dispatch.typed(file, &f.owner) else {
                continue;
            };
            let scope = joined(&index.files[file].1, &f.owner.scope);
            if let Some(ctor) = dispatch.lookup(&ty, &f.name, f.args, None, file, &scope) {
                record(ctor.file, Some(&ty.key), "factory", f.line);
            }
        }
    }
    let mut relocation = Map::new();
    for (file, id) in &mapping {
        let mut declarations = Map::new();
        for (name, item) in &facts[file].declarations {
            let mut uses = local_paths
                .remove(&(id.clone(), name.clone()))
                .unwrap_or_default();
            uses.extend(item.names.iter().cloned());
            declarations.insert(
                name,
                json!({
                    "line":item.line,"uses":uses,"plain_struct":item.plain_struct,"types":item.concrete_types,
                    "opaque":item.opaque || opaque.contains(&(id.clone(),name.clone())),
                    "paths":paths.get(id).and_then(|m|m.get(name)).cloned().unwrap_or_default()
                }),
            );
        }
        let outside: Map<_, _> = outside
            .remove(id)
            .unwrap_or_default()
            .into_iter()
            .filter(|(_, o)| o.imports + o.paths > 0)
            .map(|(to, o)| {
                let names: Map<_, _> = o
                    .names
                    .into_iter()
                    .filter_map(|(name, source)| Some((name, source?)))
                    .collect();
                (
                    to,
                    json!({"imports":o.imports,"paths":o.paths,"names":names}),
                )
            })
            .collect();
        relocation.insert(
            id,
            json!({"items":declarations,"imports":bindings.remove(id).unwrap_or_default(),"outside":outside,
                "method_clients":clients.remove(id).unwrap_or_default(),
                "impl_sites":impl_sites.remove(id).unwrap_or_default(),
                "unknown":unknown_bindings.remove(id).unwrap_or_default(),
                "wildcard":facts[file].refs.iter().any(|r| r.is_glob() && r.block==0 && r.scope.is_empty())}),
        );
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
    let mut import_limits = Set::new();
    let mut api_scope = true;
    for (file, line, why) in index.gaps.union(&block_gaps) {
        limits.insert(*why);
        if limits_imports(why) {
            import_limits.insert(*why);
            api_scope &= *why == "block_import";
        }
        unresolved.push(json!({"file":file,"line":line,"reason":why}));
        if *why == "method_dispatch" {
            site_keys.push(method_keys[&(file.as_str(), *line)].as_slice());
            continue;
        }
        site_keys.push(
            facts
                .get(file)
                .and_then(|f| f.sites.get(&(*line, *why)))
                .map(Vec::as_slice)
                .unwrap_or_default(),
        );
    }
    // The file that holds the module of each file, such as `a.rs` for `a/b.rs`.
    let holders: Map<_, _> = index
        .files
        .iter()
        .filter_map(|(file, (_, scope))| {
            let (_, above) = scope.split_last()?;
            Some((file, index.owners.get(above)?))
        })
        .collect();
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
    let targets: Set<_> = facts.values().flat_map(|f| &f.target_os).collect();
    let passed_names = passed.into_iter().map(|(file, names)| {
        let name =
            |(to, (line, through, sure))| (to, json!({"line":line,"through":through,"sure":sure}));
        (file, names.into_iter().map(name).collect::<Map<_, _>>())
    });
    let passed_names: Map<_, _> = passed_names.collect();
    // Without all of these names, nothing tells which cycles stay inside a module.
    let known = followed.left > 0;
    let (holders, passed_names) = (known.then_some(holders), known.then_some(passed_names));
    let revision = digest(serde_json::to_vec(&files).map_err(|_| "Empreintes invalides")?);
    Ok(json!({
        "graph":{
            "schema_version":1,
            "repository":{"name":packages.values().next().unwrap().name,"revision":revision},
            "grouping":{"depth":1,"packageBoundaries":true,"groups":[]},
            "excluded":{"roles":["test","build","bench","example","inactive","unreachable"],"files":excluded.len()},
            "fileModules":mapping,"modules":modules,"edges":arcs,"unresolved":unknown
        },
        "files":files,"public_api":signatures,"relocation":relocation,
        "uncertainty":{"target_os":targets,"keys":site_keys,"macro_definitions":definitions,"macro_imports":macro_imports,"contexts":index.files},
        "coverage":{"profile":"syn-rust-local-default-v1","complete":complete,
            "syntax_complete":syntax_complete,"semantic_complete":false,
            "imports_complete":syntax_complete && import_limits.is_empty() && unknown_imports==0,
            "import_limitations":import_limits,
            "public_api_complete":syntax_complete && api_scope,
            "confirmed_imports":resolved,"confirmed_import_edges":import_edges,
            "unresolved_imports":unknown_imports,"external_imports":external,
            "method_calls":method_calls,"resolved_method_calls":resolved_method_calls,
            "local_method_calls":resolved_method_calls-standard_method_calls,
            "standard_method_calls":standard_method_calls,
            "unresolved_method_calls":method_calls-resolved_method_calls,
            "macro_calls":macro_calls,"analyzed_macro_calls":analyzed_macro_calls,
            "forwarded_macro_calls":forwarded_macro_calls,
            "opaque_macro_calls":macro_calls-analyzed_macro_calls,
            "qualified_paths":qualified_paths,"unresolved_paths":unresolved_paths,
            "block_imports":block_imports,"unresolved_block_imports":unresolved_block_imports,
            "imports":imports,"public_signatures":signatures.len(),"production_files":mapping.len(),
            "module_holders":holders,"passed_names":passed_names,
            "excluded_files":excluded,"inactive_regions":inactive,"test_files":test_files,
            "test_regions":test_regions,"limitations":limits,"packages":profiles
        }
    }))
}
