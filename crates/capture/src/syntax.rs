//! Collecte syntaxique sans expansion de macros ni exécution de code du dépôt.
use super::fingerprint::digest;
use quote::ToTokens;
use std::collections::{BTreeMap as Map, BTreeSet as Set};
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Attribute, Item, Meta, UseTree, Visibility,
};

pub type Parts = Vec<String>;
pub type Line = usize;

/// Portée minimale connue. Une restriction plus complexe reste privée.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Public,
    Crate,
    Parent,
    Private,
}

impl From<&Visibility> for Access {
    fn from(vis: &Visibility) -> Self {
        match vis {
            Visibility::Public(_) => Self::Public,
            Visibility::Restricted(r) if r.path.is_ident("crate") => Self::Crate,
            Visibility::Restricted(r) if r.path.is_ident("super") => Self::Parent,
            _ => Self::Private,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Usage {
    Value,
    Type,
    Prefix,
    Variant,
    UnitArm,
}

#[derive(Clone, Copy)]
pub enum Kind {
    Module,
    Type,
    Value,
    Constructor,
    Unknown,
}

impl Kind {
    pub fn matches(self, usage: Usage) -> bool {
        match usage {
            Usage::Value => matches!(self, Self::Value | Self::Constructor),
            Usage::Type => matches!(self, Self::Type | Self::Constructor),
            Usage::Prefix => matches!(self, Self::Module | Self::Type | Self::Constructor),
            Usage::Variant | Usage::UnitArm => false,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Symbol {
    pub access: Access,
    pub kind: Kind,
}

#[derive(Default)]
pub struct Declaration {
    pub line: Line,
    pub names: Set<String>,
    pub parameters: Set<String>,
    pub plain_struct: bool,
    pub concrete_types: Set<String>,
    pub opaque: bool,
}

/// A block is identified by its position in the parsed file, never by its
/// nesting depth. None is a conflicting binding or a block-local item.
#[derive(Default)]
pub struct Block {
    pub parent: usize,
    pub names: Map<String, Option<usize>>,
    pub globs: Vec<usize>,
    pub uses: Set<(String, Usage)>,
}

#[derive(Default)]
pub struct Parsed {
    pub blocks: Vec<Block>,
    pub variants: Map<Parts, Map<String, bool>>,
    pub no_std: bool,
    pub no_prelude: Set<Parts>,
    pub modules: Vec<Module>,
    pub refs: Vec<Reference>,
    pub symbols: Map<Parts, Symbol>,
    pub uses: Map<Parts, Set<Usage>>,
    pub enum_globs: Set<usize>,
    pub declarations: Map<String, Declaration>,
    pub other_uses: Set<String>,
    pub externals: Vec<(Parts, String, Line, Access)>,
    pub exported_macros: Vec<(String, Line)>,
    pub macro_definitions: Vec<String>,
    pub macro_names: Set<String>,
    pub sites: Map<(Line, &'static str), Vec<String>>,
    pub api: Set<String>,
    pub gaps: Vec<(Line, &'static str)>,
    pub tests: Vec<(Line, Line, String)>,
    pub inactive: usize,
    pub loc: usize,
}
pub struct Module {
    pub name: Parts,
    pub line: Line,
    pub inline: bool,
    pub path: Option<String>,
}
#[derive(Clone)]
pub struct Reference {
    pub site: Option<String>,
    pub declaration: Option<String>,
    pub scope: Parts,
    pub path: Parts,
    pub line: Line,
    pub kind: &'static str,
    pub alias: Option<String>,
    pub access: Access,
    pub block: usize,
    pub lexical_type: bool,
    pub imported_prefix: bool,
    pub absolute: bool,
}

impl Reference {
    pub fn is_glob(&self) -> bool {
        self.kind == "import" && self.path.last().is_some_and(|s| s == "*")
    }
}

fn name(i: &syn::Ident) -> String {
    i.to_string().trim_start_matches("r#").into()
}

fn inclusion(id: &str) -> Option<&'static str> {
    match id {
        "include" => Some("source_include"),
        "include_str" | "include_bytes" => Some("data_include"),
        _ => None,
    }
}

fn item_attrs(i: &Item) -> &[Attribute] {
    match i {
        Item::Const(v) => &v.attrs,
        Item::Enum(v) => &v.attrs,
        Item::ExternCrate(v) => &v.attrs,
        Item::Fn(v) => &v.attrs,
        Item::ForeignMod(v) => &v.attrs,
        Item::Impl(v) => &v.attrs,
        Item::Macro(v) => &v.attrs,
        Item::Mod(v) => &v.attrs,
        Item::Static(v) => &v.attrs,
        Item::Struct(v) => &v.attrs,
        Item::Trait(v) => &v.attrs,
        Item::TraitAlias(v) => &v.attrs,
        Item::Type(v) => &v.attrs,
        Item::Union(v) => &v.attrs,
        Item::Use(v) => &v.attrs,
        _ => &[],
    }
}

fn string_value(m: &Meta) -> Option<String> {
    if let Meta::NameValue(pair) = m {
        if let syn::Expr::Lit(expr) = &pair.value {
            if let syn::Lit::Str(s) = &expr.lit {
                return Some(s.value());
            }
        }
    }
    None
}

fn enabled(m: &Meta, features: &Set<String>) -> Option<bool> {
    let p = m.path();
    if p.is_ident("test") {
        return Some(false);
    }
    if p.is_ident("feature") {
        return Some(features.contains(&string_value(m)?));
    }
    let Meta::List(args) = m else { return None };
    let nested = args
        .parse_args_with(syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated)
        .ok()?;
    if p.is_ident("not") && nested.len() == 1 {
        return enabled(&nested[0], features).map(|v| !v);
    }
    let and = p.is_ident("all");
    if !and && !p.is_ident("any") {
        return None;
    }
    let mut result = Some(and);
    for arg in nested {
        match enabled(&arg, features) {
            Some(val) if val != and => return Some(val),
            None => result = None,
            _ => (),
        }
    }
    result
}

struct Collector<'a> {
    facts: Parsed,
    features: &'a Set<String>,
    scope: Parts,
    block: usize,
    used: Set<(String, Usage)>,
    bound: Set<String>,
    block_glob: bool,
    type_names: Set<String>,
    enclosing: Parts,
    expression: Option<String>,
    declaration: Option<String>,
}

impl Collector<'_> {
    fn fingerprint(&self, tokens: &impl ToTokens) -> String {
        digest(format!(
            "{:?}|{:?}|{:?}|{:?}|{}",
            self.scope,
            self.enclosing,
            self.declaration,
            self.expression,
            tokens.to_token_stream()
        ))
    }

    fn site(&mut self, line: Line, kind: &'static str, hash: String) {
        self.facts.gaps.push((line, kind));
        self.facts.sites.entry((line, kind)).or_default().push(hash);
    }

    fn uncertain_declaration(&mut self) {
        if let Some(item) = self
            .declaration
            .as_ref()
            .and_then(|id| self.facts.declarations.get_mut(id))
        {
            item.opaque = true;
        }
    }

    // Only module-level local enum globs can be settled before indexing
    // other files. Resolve block globs after all their providers are known.
    fn finish_globs(&mut self) {
        let mut explicit = Set::new();
        let mut globs = Map::<&Parts, usize>::new();
        for r in self.facts.refs.iter().filter(|r| r.block == 0) {
            if let Some(alias) = &r.alias {
                let mut key = r.scope.clone();
                key.push(alias.clone());
                explicit.insert(key);
            } else if r.is_glob() {
                *globs.entry(&r.scope).or_default() += 1;
            }
        }
        for (i, r) in self
            .facts
            .refs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.block == 0 && r.is_glob())
        {
            let id = match r.path.as_slice() {
                [id, _] => id,
                [root, id, _] if root == "self" => id,
                _ => continue,
            };
            let mut key = r.scope.clone();
            key.push(id.clone());
            if r.absolute
                || r.access != Access::Private
                || globs.get(&r.scope) != Some(&1)
                || explicit.contains(&key)
            {
                continue;
            }
            if self.facts.variants.get(&key).is_some_and(|variants| {
                variants.keys().any(|name| {
                    let mut local = r.scope.clone();
                    local.push(name.clone());
                    !explicit.contains(&local)
                        && !self.facts.symbols.contains_key(&local)
                        && self
                            .facts
                            .uses
                            .get(&local)
                            .is_some_and(|s| s.contains(&Usage::Variant))
                })
            }) {
                self.facts.enum_globs.insert(i);
            }
        }
    }

    fn arm_pattern(&mut self, pat: &syn::Pat) {
        match pat {
            syn::Pat::TupleStruct(p) if p.qself.is_none() && p.attrs.is_empty() => {
                self.bare(&p.path, Usage::Variant);
                self.visit_path(&p.path);
                for child in &p.elems {
                    self.arm_pattern(child);
                }
            }
            syn::Pat::Or(p) if p.attrs.is_empty() => {
                for case in &p.cases {
                    self.arm_pattern(case);
                }
            }
            syn::Pat::Ident(p)
                if p.by_ref.is_none()
                    && p.mutability.is_none()
                    && p.subpat.is_none()
                    && p.attrs.is_empty() =>
            {
                // A bare identifier may instead be a binding. The graph
                // resolver must check it against an active unit variant.
                self.used.insert((name(&p.ident), Usage::UnitArm));
            }
            _ => self.visit_pat(pat),
        }
    }

    fn skip(&mut self, attrs: &[Attribute], item: &impl ToTokens, span: proc_macro2::Span) -> bool {
        for attr in attrs {
            let p = attr.path();
            let condition = attr.parse_args::<Meta>().ok();
            if p.is_ident("test")
                || (p.is_ident("cfg")
                    && condition
                        .as_ref()
                        .is_some_and(|m| m.path().is_ident("test")))
            {
                self.facts.tests.push((
                    span.start().line,
                    span.end().line,
                    digest(item.to_token_stream().to_string()),
                ));
                return true;
            }
            if p.is_ident("cfg") {
                match condition.as_ref().and_then(|m| enabled(m, self.features)) {
                    Some(true) => (),
                    Some(false) => {
                        self.facts.inactive += 1;
                        return true;
                    }
                    None => {
                        self.facts.gaps.push((span.start().line, "cfg_unknown"));
                        return true;
                    }
                }
            }
            if p.is_ident("cfg_attr") {
                let args = attr.parse_args_with(
                    syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
                );
                let harmless = args.is_ok_and(|args| {
                    args.first()
                        .and_then(|predicate| enabled(predicate, self.features))
                        == Some(false)
                        || (args.first().is_some_and(|p| p.path().is_ident("docsrs"))
                            && args
                                .iter()
                                .skip(1)
                                .all(|m| m.path().is_ident("feature") || m.path().is_ident("doc")))
                });
                if !harmless {
                    self.facts
                        .gaps
                        .push((span.start().line, "conditional_attribute"));
                }
            }
        }
        false
    }

    fn def(&mut self, id: &syn::Ident, vis: &Visibility, kind: &str, signature: impl ToTokens) {
        if self.block > 0 {
            self.bound.insert(name(id));
            self.facts.blocks[self.block].names.insert(name(id), None);
            return;
        }
        let mut path = self.scope.clone();
        path.push(name(id));
        if matches!(vis, Visibility::Public(_)) {
            self.facts.api.insert(format!(
                "{}:{}:{}",
                path.join("::"),
                kind,
                digest(signature.to_token_stream().to_string())
            ));
        }
        let kind = match kind {
            "mod" => Kind::Module,
            "fn" | "const" | "static" => Kind::Value,
            _ => Kind::Type,
        };
        self.facts.symbols.insert(
            path,
            Symbol {
                access: vis.into(),
                kind,
            },
        );
    }

    fn record(&mut self, ident: String, usage: Usage) {
        let mut path = self.scope.clone();
        path.push(ident);
        self.facts.uses.entry(path).or_default().insert(usage);
    }

    fn bare(&mut self, path: &syn::Path, usage: Usage) {
        if path.leading_colon.is_none() && path.segments.len() == 1 {
            self.used.insert((name(&path.segments[0].ident), usage));
        }
    }

    fn tree(&mut self, t: &UseTree, mut path: Parts, absolute: bool, access: Access) {
        let alias = match t {
            UseTree::Group(g) => {
                for child in &g.items {
                    self.tree(child, path.clone(), absolute, access)
                }
                return;
            }
            UseTree::Path(p) => {
                path.push(name(&p.ident));
                self.tree(&p.tree, path, absolute, access);
                return;
            }
            UseTree::Rename(r) => {
                if r.ident != "self" || path.is_empty() {
                    path.push(name(&r.ident))
                }
                Some(name(&r.rename))
            }
            UseTree::Name(n) => {
                if n.ident != "self" || path.is_empty() {
                    path.push(name(&n.ident))
                }
                path.last().cloned()
            }
            UseTree::Glob(_) => {
                path.push("*".into());
                None
            }
        };
        if let Some(reason) = path.last().and_then(|id| inclusion(id)) {
            self.facts.gaps.push((t.span().start().line, reason));
        }
        if self.block == 0 {
            if !absolute && path.len() > 1 {
                self.record(path[0].clone(), Usage::Prefix);
            }
        } else {
            let i = self.facts.refs.len();
            let block = &mut self.facts.blocks[self.block];
            if let Some(local) = &alias {
                if local != "_" {
                    block
                        .names
                        .entry(local.clone())
                        .and_modify(|slot| *slot = None)
                        .or_insert(Some(i));
                }
            } else {
                block.globs.push(i);
            }
            if alias.is_some() && !absolute && path.len() > 1 {
                let root = if path[0] == "self" {
                    &path[1]
                } else {
                    &path[0]
                };
                self.used.insert((root.clone(), Usage::Prefix));
            }
        }
        self.facts.refs.push(Reference {
            site: None,
            declaration: None,
            scope: self.scope.clone(),
            path,
            line: t.span().start().line,
            kind: "import",
            alias,
            access,
            block: self.block,
            lexical_type: false,
            imported_prefix: false,
            absolute,
        });
    }
}

impl<'s> Visit<'s> for Collector<'_> {
    fn visit_item(&mut self, item: &'s Item) {
        if self.skip(item_attrs(item), item, item.span()) {
            return;
        }
        let line = item.span().start().line;
        match item {
            Item::Mod(v) if self.block != 0 => {
                self.facts.blocks[self.block]
                    .names
                    .insert(name(&v.ident), None);
                self.facts.gaps.push((line, "block_module"));
                return;
            }
            Item::Mod(v) => {
                let mut scope = self.scope.clone();
                scope.push(name(&v.ident));
                if v.attrs
                    .iter()
                    .any(|a| a.path().is_ident("no_implicit_prelude"))
                {
                    self.facts.no_prelude.insert(scope.clone());
                }
                let path = v
                    .attrs
                    .iter()
                    .find(|a| a.path().is_ident("path"))
                    .and_then(|a| string_value(&a.meta));
                self.facts.modules.push(Module {
                    name: scope.clone(),
                    line,
                    inline: v.content.is_some(),
                    path,
                });
                self.def(&v.ident, &v.vis, "mod", &v.ident);
                if let Some((_, children)) = &v.content {
                    self.scope = scope;
                    for child in children {
                        self.visit_item(child)
                    }
                    self.scope.pop();
                }
                return;
            }
            Item::Use(v) => {
                self.tree(&v.tree, vec![], v.leading_colon.is_some(), (&v.vis).into());
                if matches!(v.vis, Visibility::Public(_)) {
                    self.facts.api.insert(format!(
                        "{}:use:{}",
                        self.scope.join("::"),
                        digest(v.tree.to_token_stream().to_string())
                    ));
                }
                return;
            }
            Item::Fn(v) => self.def(&v.sig.ident, &v.vis, "fn", &v.sig),
            Item::Struct(v) => {
                let mut decl = v.clone();
                decl.attrs.clear();
                self.def(&v.ident, &v.vis, "struct", decl);
                if self.block == 0 && !matches!(v.fields, syn::Fields::Named(_)) {
                    let mut path = self.scope.clone();
                    path.push(name(&v.ident));
                    if let Some(symbol) = self.facts.symbols.get_mut(&path) {
                        symbol.kind = Kind::Constructor;
                    }
                }
            }
            Item::Enum(v) => {
                let mut decl = v.clone();
                decl.attrs.clear();
                if self.block == 0 {
                    let mut key = self.scope.clone();
                    key.push(name(&v.ident));
                    let active = v
                        .variants
                        .iter()
                        .filter(|variant| {
                            variant.attrs.iter().all(|a| {
                                !a.path().is_ident("cfg_attr")
                                    && (!a.path().is_ident("cfg")
                                        || a.parse_args::<Meta>()
                                            .ok()
                                            .and_then(|m| enabled(&m, self.features))
                                            == Some(true))
                            })
                        })
                        .map(|variant| {
                            (
                                name(&variant.ident),
                                matches!(variant.fields, syn::Fields::Unit),
                            )
                        })
                        .collect();
                    self.facts.variants.insert(key, active);
                }
                self.def(&v.ident, &v.vis, "enum", decl)
            }
            Item::Union(v) => self.def(&v.ident, &v.vis, "union", v),
            Item::Type(v) => self.def(&v.ident, &v.vis, "type", v),
            Item::Trait(v) => {
                let mut decl = v.clone();
                decl.attrs.clear();
                for m in &mut decl.items {
                    if let syn::TraitItem::Fn(f) = m {
                        f.default = None;
                        f.attrs.clear()
                    }
                }
                self.def(&v.ident, &v.vis, "trait", decl);
            }
            Item::Const(v) => self.def(&v.ident, &v.vis, "const", &v.ty),
            Item::Static(v) => self.def(&v.ident, &v.vis, "static", v),
            Item::ExternCrate(v) => {
                let mut symbol = self.scope.clone();
                symbol.push(name(v.rename.as_ref().map_or(&v.ident, |(_, n)| n)));
                if self.block == 0 {
                    if matches!(v.vis, Visibility::Public(_)) {
                        self.facts.api.insert(format!(
                            "{}:extern:{}",
                            symbol.join("::"),
                            digest(v.to_token_stream().to_string())
                        ));
                    }
                    self.facts
                        .externals
                        .push((symbol, name(&v.ident), line, (&v.vis).into()));
                } else {
                    self.facts.gaps.push((line, "extern_alias"))
                }
            }
            Item::Impl(v) => {
                let mut decl = v.clone();
                decl.attrs.clear();
                decl.items.retain(|i| {
                    v.trait_.is_some()
                        || match i {
                            syn::ImplItem::Fn(m) => matches!(m.vis, Visibility::Public(_)),
                            syn::ImplItem::Const(m) => matches!(m.vis, Visibility::Public(_)),
                            syn::ImplItem::Type(m) => matches!(m.vis, Visibility::Public(_)),
                            _ => false,
                        }
                });
                for i in &mut decl.items {
                    if let syn::ImplItem::Fn(f) = i {
                        f.block.stmts.clear();
                        f.attrs.clear()
                    }
                }
                if !decl.items.is_empty() || decl.trait_.is_some() {
                    self.facts.api.insert(format!(
                        "{}:impl:{}",
                        self.scope.join("::"),
                        digest(decl.to_token_stream().to_string())
                    ));
                }
            }
            Item::Macro(v) if v.mac.path.is_ident("macro_rules") && v.ident.is_some() => {
                // A definition alone cannot import anything. Its call sites
                // remain opaque. Exported names live at their target root.
                let signature = self.fingerprint(v);
                self.facts.macro_definitions.push(signature.clone());
                if self.block == 0
                    && v.attrs.iter().any(|a| a.path().is_ident("macro_export"))
                    && !v.attrs.iter().any(|a| a.path().is_ident("cfg_attr"))
                {
                    let id = name(v.ident.as_ref().unwrap());
                    self.facts.exported_macros.push((id.clone(), line));
                    self.facts.api.insert(format!("{id}:macro:{signature}"));
                }
                return;
            }
            Item::Macro(v) => self.site(line, "opaque_item", self.fingerprint(v)),
            Item::ForeignMod(_) | Item::Verbatim(_) => self.facts.gaps.push((line, "opaque_item")),
            _ => (),
        }
        // Only a top-level data declaration moves. Inherent and trait
        // implementations, including their imports, stay in the provider.
        let data = match item {
            Item::Struct(v) => Some((&v.ident, &v.generics)),
            Item::Enum(v) => Some((&v.ident, &v.generics)),
            Item::Union(v) => Some((&v.ident, &v.generics)),
            Item::Type(v) => Some((&v.ident, &v.generics)),
            _ => None,
        };
        let previous = self.declaration.take();
        if self.block == 0 && self.scope.is_empty() {
            if let Some((id, generics)) = data {
                let key = name(id);
                self.facts.declarations.insert(
                    key.clone(),
                    Declaration {
                        line,
                        parameters: generics.type_params().map(|p| name(&p.ident)).collect(),
                        plain_struct: matches!(item, Item::Struct(_)) && generics.params.is_empty(),
                        ..Declaration::default()
                    },
                );
                self.declaration = Some(key);
            }
        }
        let context = match item {
            Item::Fn(f) => Some(f.sig.to_token_stream().to_string()),
            Item::Impl(i) => Some(format!(
                "impl {:?} for {}",
                i.trait_.as_ref().map(|t| t.1.to_token_stream().to_string()),
                i.self_ty.to_token_stream()
            )),
            Item::Trait(t) => Some(format!("trait {}", t.ident)),
            Item::Const(c) => Some(format!("const {}", c.ident)),
            Item::Static(s) => Some(format!("static {}", s.ident)),
            _ => None,
        };
        let previous_types = std::mem::take(&mut self.type_names);
        if matches!(item, Item::Impl(_) | Item::Trait(_)) {
            self.type_names.insert("Self".into());
        }
        let depth = self.enclosing.len();
        self.enclosing.extend(context);
        visit::visit_item(self, item);
        self.enclosing.truncate(depth);
        self.type_names = previous_types;
        self.declaration = previous;
        // Une liaison locale peut masquer un import. Écarter le nom dans
        // l'élément entier, sans contaminer les fonctions voisines.
        if self.block == 0 {
            for (ident, usage) in std::mem::take(&mut self.used) {
                if !self.block_glob && !self.bound.contains(&ident) {
                    self.record(ident, usage);
                }
            }
            self.bound.clear();
            self.block_glob = false;
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'s syn::ImplItemFn) {
        self.enclosing.push(f.sig.to_token_stream().to_string());
        let previous_types = self.type_names.clone();
        let previous_bound = self.bound.clone();
        visit::visit_impl_item_fn(self, f);
        self.type_names = previous_types;
        self.bound = previous_bound;
        self.enclosing.pop();
    }
    fn visit_trait_item_fn(&mut self, f: &'s syn::TraitItemFn) {
        self.enclosing.push(f.sig.to_token_stream().to_string());
        let previous_types = self.type_names.clone();
        let previous_bound = self.bound.clone();
        visit::visit_trait_item_fn(self, f);
        self.type_names = previous_types;
        self.bound = previous_bound;
        self.enclosing.pop();
    }
    fn visit_expr(&mut self, e: &'s syn::Expr) {
        // Hash each outer expression once, even for long chains of calls.
        let outer = self.expression.is_none();
        if outer {
            self.expression = Some(digest(e.to_token_stream().to_string()));
        }
        visit::visit_expr(self, e);
        if outer {
            self.expression = None;
        }
    }
    fn visit_arm(&mut self, arm: &'s syn::Arm) {
        if arm.attrs.iter().any(|a| {
            a.path().is_ident("cfg")
                && a.parse_args::<Meta>()
                    .ok()
                    .and_then(|m| enabled(&m, self.features))
                    == Some(false)
        }) {
            self.facts.inactive += 1;
            return;
        }
        let mut block = self.block;
        while block != 0 && self.facts.blocks[block].globs.is_empty() {
            block = self.facts.blocks[block].parent;
        }
        if block == 0 {
            visit::visit_arm(self, arm);
            return;
        }
        for attr in &arm.attrs {
            self.visit_attribute(attr);
        }
        let previous = std::mem::take(&mut self.used);
        self.arm_pattern(&arm.pat);
        let mut pattern = std::mem::take(&mut self.used);
        let bindings: Set<_> = pattern
            .iter()
            .filter(|(_, usage)| *usage == Usage::UnitArm)
            .map(|(id, _)| id.clone())
            .collect();
        let inherited = self.bound.clone();
        self.bound.extend(bindings.iter().cloned());
        if let Some((_, guard)) = &arm.guard {
            self.visit_expr(guard);
        }
        self.visit_expr(&arm.body);
        self.used.retain(|(id, _)| !bindings.contains(id));
        self.used.append(&mut pattern);
        self.used.extend(previous);
        self.bound = inherited;
    }
    fn visit_pat_ident(&mut self, p: &'s syn::PatIdent) {
        self.bound.insert(name(&p.ident));
        visit::visit_pat_ident(self, p);
    }
    fn visit_type_param(&mut self, p: &'s syn::TypeParam) {
        self.bound.insert(name(&p.ident));
        self.type_names.insert(name(&p.ident));
        visit::visit_type_param(self, p);
    }
    fn visit_const_param(&mut self, p: &'s syn::ConstParam) {
        self.bound.insert(name(&p.ident));
        visit::visit_const_param(self, p);
    }
    fn visit_block(&mut self, v: &'s syn::Block) {
        let parent = self.block;
        self.block = self.facts.blocks.len();
        self.facts.blocks.push(Block {
            parent,
            ..Block::default()
        });
        let outer = std::mem::take(&mut self.used);
        let inherited = self.bound.clone();
        let opaque = self.block_glob;
        // use items are visible even before the statement. Visit them first,
        // keeping each item and each path in exactly one lexical scope.
        for stmt in &v.stmts {
            if let syn::Stmt::Item(item @ Item::Use(_)) = stmt {
                self.visit_item(item);
            }
        }
        // The provider of a block glob can itself come from a module
        // glob. Do not mark the latter as used when a local alias wins.
        for i in self.facts.blocks[self.block].globs.clone() {
            let r = &self.facts.refs[i];
            if r.absolute || r.path.len() < 2 {
                continue;
            }
            let explicit = r.path[0] == "self";
            let name = &r.path[usize::from(explicit)];
            let mut scope = self.block;
            while scope != 0 && !self.facts.blocks[scope].names.contains_key(name) {
                scope = self.facts.blocks[scope].parent;
            }
            if explicit || (scope == 0 && !self.bound.contains(name)) {
                self.record(name.clone(), Usage::Prefix);
            }
        }
        for stmt in &v.stmts {
            if !matches!(stmt, syn::Stmt::Item(Item::Use(_))) {
                self.visit_stmt(stmt);
            }
        }
        let block = &mut self.facts.blocks[self.block];
        let mut used = std::mem::replace(&mut self.used, outer);
        used.retain(|(id, _)| !self.bound.contains(id) && !block.names.contains_key(id));
        if !self.block_glob {
            if block.globs.is_empty() {
                self.used.extend(used);
            } else if block.globs.iter().all(|i| {
                !self.facts.refs[*i]
                    .path
                    .iter()
                    .any(|p| self.bound.contains(p))
            }) {
                block.uses = used;
            }
        }
        self.bound = inherited;
        self.block_glob = opaque;
        self.block = parent;
    }
    fn visit_attribute(&mut self, a: &'s Attribute) {
        if a.path().is_ident("no_implicit_prelude") || a.path().is_ident("no_core") {
            self.facts.no_prelude.insert(self.scope.clone());
        }
        self.facts.no_std |= a.path().is_ident("no_std");
        if a.path().is_ident("cfg_attr") {
            let nested = a.parse_args_with(
                syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
            );
            if !nested.is_ok_and(|args| {
                args.iter()
                    .skip(1)
                    .all(|m| !m.path().is_ident("cfg") && !m.path().is_ident("cfg_attr"))
            }) {
                self.block_glob = true;
                self.uncertain_declaration();
            }
        }
        // Les déclarations sont filtrées dans skip. Une configuration plus
        // fine inconnue (expression, champ, méthode) limite la couverture.
        if a.path().is_ident("cfg") {
            let active = a
                .parse_args::<Meta>()
                .ok()
                .and_then(|m| enabled(&m, self.features));
            if active.is_none() {
                self.facts.gaps.push((a.span().start().line, "nested_cfg"));
            }
            // Une expression inactive ou inconnue ne prouve aucun usage.
            if active != Some(true) {
                self.block_glob = true;
                self.uncertain_declaration();
            }
        }
    }
    fn visit_macro(&mut self, m: &'s syn::Macro) {
        self.uncertain_declaration();
        let line = m.span().start().line;
        if let Some(first) = m.path.segments.first() {
            self.facts.macro_names.insert(name(&first.ident));
        }
        if let Some(reason) = m
            .path
            .segments
            .last()
            .and_then(|s| inclusion(&name(&s.ident)))
        {
            self.facts.gaps.push((line, reason));
        }
        // syn does not visit the contents of a macro invocation. Walk token
        // groups without interpreting literals or expanding any macros.
        use proc_macro2::TokenTree;
        let mut pending = vec![m.tokens.clone()];
        while let Some(group) = pending.pop() {
            let mut tokens = group.into_iter().peekable();
            while let Some(token) = tokens.next() {
                match token {
                    TokenTree::Group(g) => pending.push(g.stream()),
                    TokenTree::Ident(id) if matches!(tokens.peek(),Some(TokenTree::Punct(p)) if p.as_char()=='!') =>
                    {
                        let nested = name(&id);
                        if let Some(reason) = inclusion(&nested) {
                            self.facts.gaps.push((line, reason));
                        }
                        self.facts.macro_names.insert(nested);
                    }
                    _ => (),
                }
            }
        }
        self.site(line, "opaque_macro", self.fingerprint(m));
    }
    fn visit_expr_method_call(&mut self, e: &'s syn::ExprMethodCall) {
        self.site(
            e.method.span().start().line,
            "method_dispatch",
            self.fingerprint(&e.method),
        );
        visit::visit_expr_method_call(self, e);
    }
    fn visit_expr_path(&mut self, v: &'s syn::ExprPath) {
        if v.qself.is_none() {
            self.bare(&v.path, Usage::Value);
            self.bare(&v.path, Usage::Variant);
        }
        visit::visit_expr_path(self, v);
    }
    fn visit_expr_struct(&mut self, v: &'s syn::ExprStruct) {
        if v.qself.is_none() {
            self.bare(&v.path, Usage::Type);
            self.bare(&v.path, Usage::Variant);
        }
        visit::visit_expr_struct(self, v);
    }
    fn visit_pat_struct(&mut self, v: &'s syn::PatStruct) {
        if v.qself.is_none() {
            self.bare(&v.path, Usage::Variant);
        }
        visit::visit_pat_struct(self, v);
    }
    fn visit_pat_tuple_struct(&mut self, v: &'s syn::PatTupleStruct) {
        if v.qself.is_none() {
            self.bare(&v.path, Usage::Variant);
        }
        visit::visit_pat_tuple_struct(self, v);
    }
    fn visit_type_path(&mut self, v: &'s syn::TypePath) {
        if v.qself.is_none() {
            self.bare(&v.path, Usage::Type);
            if let Some(owner) = self
                .declaration
                .as_ref()
                .and_then(|k| self.facts.declarations.get_mut(k))
            {
                if let Some(id) = v.path.get_ident() {
                    owner.concrete_types.insert(name(id));
                }
            }
        }
        visit::visit_type_path(self, v);
    }
    fn visit_trait_bound(&mut self, v: &'s syn::TraitBound) {
        self.bare(&v.path, Usage::Type);
        visit::visit_trait_bound(self, v);
    }
    fn visit_path(&mut self, v: &'s syn::Path) {
        if v.leading_colon.is_none() && self.scope.is_empty() {
            if let Some(first) = v.segments.first() {
                let part = if first.ident == "self" {
                    v.segments.get(1).unwrap_or(first)
                } else {
                    first
                };
                let id = name(&part.ident);
                if let Some(owner) = self
                    .declaration
                    .as_ref()
                    .and_then(|k| self.facts.declarations.get_mut(k))
                {
                    if !owner.parameters.contains(&id) {
                        owner.names.insert(id);
                    }
                } else {
                    self.facts.other_uses.insert(id);
                }
            }
        }
        if v.segments.len() > 1 {
            if v.leading_colon.is_none() {
                self.used
                    .insert((name(&v.segments[0].ident), Usage::Prefix));
            }
            self.facts.refs.push(Reference {
                site: Some(self.fingerprint(v)),
                declaration: self.declaration.clone(),
                scope: self.scope.clone(),
                path: v.segments.iter().map(|s| name(&s.ident)).collect(),
                line: v.span().start().line,
                kind: "path",
                alias: None,
                access: Access::Private,
                block: self.block,
                imported_prefix: false,
                lexical_type: v.leading_colon.is_none()
                    && self.type_names.contains(&name(&v.segments[0].ident)),
                absolute: v.leading_colon.is_some(),
            });
        }
        visit::visit_path(self, v);
    }
}

pub fn parse(source: &str, features: &Set<String>) -> Parsed {
    let mut c = Collector {
        facts: Parsed {
            loc: source.lines().count(),
            blocks: vec![Block::default()],
            ..Parsed::default()
        },
        features,
        scope: vec![],
        block: 0,
        used: Set::new(),
        bound: Set::new(),
        block_glob: false,
        type_names: Set::new(),
        enclosing: vec![],
        expression: None,
        declaration: None,
    };
    match syn::parse_file(source) {
        Ok(f) => {
            if !c.skip(&f.attrs, &f, f.span()) {
                c.visit_file(&f)
            }
        }
        Err(e) => c
            .facts
            .gaps
            .push((e.span().start().line.max(1), "parse_error")),
    }
    c.finish_globs();
    c.facts
}
