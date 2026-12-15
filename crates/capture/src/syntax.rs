//! Collecte syntaxique sans expansion de macros ni exécution de code du dépôt.
use super::fingerprint::digest;
use quote::ToTokens;
use std::collections::BTreeSet as Set;
use syn::{
    spanned::Spanned,
    visit::{self, Visit},
    Attribute, Item, Meta, UseTree, Visibility,
};

pub type Parts = Vec<String>;
pub type Line = usize;

#[derive(Default)]
pub struct Parsed {
    pub modules: Vec<Module>,
    pub refs: Vec<Reference>,
    pub symbols: Set<Parts>,
    pub externals: Set<Parts>,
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
    pub scope: Parts,
    pub path: Parts,
    pub line: Line,
    pub kind: &'static str,
    pub alias: Option<String>,
    pub exported: bool,
    pub absolute: bool,
}

fn name(i: &syn::Ident) -> String {
    i.to_string().trim_start_matches("r#").into()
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
}

impl Collector<'_> {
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
        self.facts.symbols.insert(path);
    }

    fn tree(&mut self, t: &UseTree, mut path: Parts, absolute: bool, exported: bool) {
        let alias = match t {
            UseTree::Group(g) => {
                for child in &g.items {
                    self.tree(child, path.clone(), absolute, exported)
                }
                return;
            }
            UseTree::Path(p) => {
                path.push(name(&p.ident));
                self.tree(&p.tree, path, absolute, exported);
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
        let alias = if self.block == 0 {
            alias
        } else {
            self.facts
                .gaps
                .push((t.span().start().line, "block_import"));
            None
        };
        self.facts.refs.push(Reference {
            scope: self.scope.clone(),
            path,
            line: t.span().start().line,
            kind: "import",
            alias,
            exported,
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
                self.tree(
                    &v.tree,
                    vec![],
                    v.leading_colon.is_some(),
                    matches!(v.vis, Visibility::Public(_)),
                );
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
                self.def(&v.ident, &v.vis, "struct", decl)
            }
            Item::Enum(v) => {
                let mut decl = v.clone();
                decl.attrs.clear();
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
                if matches!(
                    v.ident.to_string().as_str(),
                    "alloc" | "std" | "core" | "proc_macro"
                ) {
                    self.facts.externals.insert(symbol);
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
            Item::Macro(_) | Item::ForeignMod(_) | Item::Verbatim(_) => {
                self.facts.gaps.push((line, "opaque_item"))
            }
            _ => (),
        }
        visit::visit_item(self, item);
    }

    fn visit_block(&mut self, v: &'s syn::Block) {
        self.block += 1;
        visit::visit_block(self, v);
        self.block -= 1;
    }
    fn visit_attribute(&mut self, a: &'s Attribute) {
        // Les déclarations sont filtrées dans skip. Une configuration plus
        // fine inconnue (expression, champ, méthode) limite la couverture.
        if a.path().is_ident("cfg")
            && a.parse_args::<Meta>()
                .ok()
                .and_then(|m| enabled(&m, self.features))
                .is_none()
        {
            self.facts.gaps.push((a.span().start().line, "nested_cfg"));
        }
    }
    fn visit_macro(&mut self, m: &'s syn::Macro) {
        self.facts
            .gaps
            .push((m.span().start().line, "opaque_macro"));
    }
    fn visit_expr_method_call(&mut self, e: &'s syn::ExprMethodCall) {
        self.facts
            .gaps
            .push((e.method.span().start().line, "method_dispatch"));
        visit::visit_expr_method_call(self, e);
    }
    fn visit_path(&mut self, v: &'s syn::Path) {
        if v.segments.len() > 1 {
            self.facts.refs.push(Reference {
                scope: self.scope.clone(),
                path: v.segments.iter().map(|s| name(&s.ident)).collect(),
                line: v.span().start().line,
                kind: "path",
                alias: None,
                exported: false,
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
    c.facts
}
