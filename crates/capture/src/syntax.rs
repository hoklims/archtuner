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
            Usage::Variant => false,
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

#[derive(Default)]
pub struct Parsed {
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
pub struct Reference {
    pub site: Option<String>,
    pub declaration: Option<String>,
    pub scope: Parts,
    pub path: Parts,
    pub line: Line,
    pub kind: &'static str,
    pub alias: Option<String>,
    pub access: Access,
    pub in_block: bool,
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
    variants: Map<Parts, Map<String, bool>>,
    enclosing: Parts,
    expression: Option<String>,
    block_uses: Map<usize, Set<String>>,
    block_candidates: Vec<(usize, usize)>,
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

    // Rust permits `use Enum::*` inside a block. Only confirm a local enum
    // when an active, unshadowed variant is used in that very scope.
    fn finish_globs(&mut self) {
        let mut explicit = Set::new();
        let mut globs = Map::<&Parts, usize>::new();
        for r in &self.facts.refs {
            if let Some(alias) = &r.alias {
                let mut key = r.scope.clone();
                key.push(alias.clone());
                explicit.insert(key);
            } else if r.is_glob() && !r.in_block {
                *globs.entry(&r.scope).or_default() += 1;
            }
        }
        for (i, r) in self
            .facts
            .refs
            .iter()
            .enumerate()
            .filter(|(_, r)| r.is_glob())
        {
            let path = match &r.path[..] {
                [id, _] => Some(id),
                [root, id, _] if root == "self" => Some(id),
                _ => None,
            };
            let available =
                |p: &Parts| !explicit.contains(p) && !self.facts.symbols.contains_key(p);
            let proven = !r.absolute
                && r.access == Access::Private
                && globs.get(&r.scope).copied().unwrap_or_default() == usize::from(!r.in_block)
                && path.is_some_and(|id| {
                    let mut key = r.scope.clone();
                    key.push(id.clone());
                    !explicit.contains(&key)
                        && self.variants.get(&key).is_some_and(|variants| {
                            variants.keys().any(|name| {
                                let mut local = r.scope.clone();
                                local.push(name.clone());
                                available(&local)
                                    && if r.in_block {
                                        self.block_uses.get(&i).is_some_and(|s| s.contains(name))
                                    } else {
                                        self.facts
                                            .uses
                                            .get(&local)
                                            .is_some_and(|s| s.contains(&Usage::Variant))
                                    }
                            })
                        })
                });
            if proven {
                self.facts.enum_globs.insert(i);
            } else if r.in_block {
                self.facts.gaps.push((r.line, "block_import"));
            }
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
        let alias = if self.block == 0 {
            if !absolute && path.len() > 1 {
                self.record(path[0].clone(), Usage::Prefix);
            }
            alias
        } else {
            if let Some(local) = alias {
                self.bound.insert(local);
                self.facts
                    .gaps
                    .push((t.span().start().line, "block_import"));
            } else {
                self.block_candidates
                    .push((self.facts.refs.len(), self.block));
            }
            None
        };
        self.facts.refs.push(Reference {
            site: None,
            declaration: None,
            scope: self.scope.clone(),
            path,
            line: t.span().start().line,
            kind: "import",
            alias,
            access,
            in_block: self.block != 0,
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
            Item::Mod(v) => {
                let mut scope = self.scope.clone();
                scope.push(name(&v.ident));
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
                    self.variants.insert(key, active);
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
        let depth = self.enclosing.len();
        self.enclosing.extend(context);
        visit::visit_item(self, item);
        self.enclosing.truncate(depth);
        self.declaration = previous;
        // Une liaison locale peut masquer un import. Écarter le nom dans
        // l'élément entier, sans contaminer les fonctions voisines.
        if self.block == 0 {
            for (ident, usage) in std::mem::take(&mut self.used) {
                if !self.block_glob
                    && self.block_candidates.is_empty()
                    && !self.bound.contains(&ident)
                {
                    self.record(ident, usage);
                }
            }
            self.bound.clear();
            self.block_glob = false;
            self.block_candidates.clear();
        }
    }

    fn visit_impl_item_fn(&mut self, f: &'s syn::ImplItemFn) {
        self.enclosing.push(f.sig.to_token_stream().to_string());
        visit::visit_impl_item_fn(self, f);
        self.enclosing.pop();
    }
    fn visit_trait_item_fn(&mut self, f: &'s syn::TraitItemFn) {
        self.enclosing.push(f.sig.to_token_stream().to_string());
        visit::visit_trait_item_fn(self, f);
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
        // syn also uses PatIdent for a bare unit variant. Only disambiguate
        // direct arms under a known block glob. Retain the normal shadow
        // checks for let, ref, mut, @, cfg and competing imports.
        if let syn::Pat::Ident(p) = &arm.pat {
            let id = name(&p.ident);
            if p.by_ref.is_none()
                && p.mutability.is_none()
                && p.subpat.is_none()
                && p.attrs.is_empty()
                && arm.attrs.is_empty()
                && self.block_candidates.last().is_some_and(|(i, depth)| {
                    let r = &self.facts.refs[*i];
                    let mut key = self.scope.clone();
                    match r.path.as_slice() {
                        [ty, _] => key.push(ty.clone()),
                        [root, ty, _] if root == "self" => key.push(ty.clone()),
                        _ => return false,
                    }
                    *depth == self.block
                        && self.variants.get(&key).and_then(|v| v.get(&id)) == Some(&true)
                })
            {
                self.used.insert((id, Usage::Variant));
                if let Some((_, guard)) = &arm.guard {
                    self.visit_expr(guard);
                }
                self.visit_expr(&arm.body);
                return;
            }
        }
        visit::visit_arm(self, arm);
    }
    fn visit_pat_ident(&mut self, p: &'s syn::PatIdent) {
        self.bound.insert(name(&p.ident));
        visit::visit_pat_ident(self, p);
    }
    fn visit_type_param(&mut self, p: &'s syn::TypeParam) {
        self.bound.insert(name(&p.ident));
        visit::visit_type_param(self, p);
    }
    fn visit_const_param(&mut self, p: &'s syn::ConstParam) {
        self.bound.insert(name(&p.ident));
        visit::visit_const_param(self, p);
    }
    fn visit_block(&mut self, v: &'s syn::Block) {
        let outer = std::mem::take(&mut self.used);
        let start = self.block_candidates.len();
        self.block += 1;
        visit::visit_block(self, v);
        self.block -= 1;
        if !self.block_glob {
            let candidates = &self.block_candidates[start..];
            if let [(i, depth)] = candidates {
                let r = &self.facts.refs[*i];
                // Include descendants but never another method or an enclosing block.
                if *depth == self.block + 1 && !r.path.iter().any(|p| self.bound.contains(p)) {
                    self.block_uses.entry(*i).or_insert_with(|| {
                        self.used
                            .iter()
                            .filter_map(|(id, usage)| {
                                (*usage == Usage::Variant && !self.bound.contains(id))
                                    .then_some(id.clone())
                            })
                            .collect()
                    });
                }
            } else if candidates.iter().any(|(_, depth)| *depth == self.block + 1) {
                for (i, _) in candidates {
                    self.block_uses.remove(i);
                }
            }
        }
        self.used.extend(outer);
    }
    fn visit_attribute(&mut self, a: &'s Attribute) {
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
                in_block: self.block != 0,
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
            ..Parsed::default()
        },
        features,
        scope: vec![],
        block: 0,
        used: Set::new(),
        bound: Set::new(),
        block_glob: false,
        variants: Map::new(),
        enclosing: vec![],
        expression: None,
        block_uses: Map::new(),
        block_candidates: Vec::new(),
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
