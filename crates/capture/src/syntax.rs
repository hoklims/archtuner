//! Collecte syntaxique sans expansion de macros ni exécution de code du dépôt.
use super::{
    fingerprint::digest,
    macro_args::{self, Policy},
    receivers::{ident as name, mutable, variable, Locals, Receiver, Scope, Step, TypeName},
};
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
    pub uncertain_values: bool,
    pub parent: usize,
    pub names: Map<String, Option<usize>>,
    pub globs: Vec<usize>,
    pub uses: Set<(String, Usage)>,
}

pub enum Output {
    This(super::receivers::Borrow),
    Named(TypeName),
}

pub struct Conversion {
    pub owner: TypeName,
    pub path: Parts,
    pub absolute: bool,
    pub eligible: bool,
}

pub struct FactoryCall {
    pub owner: TypeName,
    pub name: String,
    pub args: usize,
    pub line: Line,
}

pub struct Method {
    pub extension: Option<TypeName>,
    pub uniform_arity: Option<usize>,
    pub output: Option<Output>,
    pub borrow: super::receivers::Borrow,
    pub factory: bool,
    pub owner: TypeName,
    pub name: String,
    pub access: Access,
    pub args: usize,
    pub restricted: bool,
    pub implementation: usize,
    pub callable: bool,
    pub clone_trait: Option<TypeName>,
}

pub struct Call {
    pub block: usize,
    pub enclosing_type: Option<String>,
    pub receiver: Option<Receiver>,
    pub scope: Parts,
    pub line: Line,
    pub name: String,
    pub args: usize,
    pub hash: String,
}

pub struct TraitReturn {
    pub args: usize,
    pub receiver: super::receivers::Borrow,
    pub output: TypeName,
}

#[derive(Default)]
pub struct Parsed {
    pub functions: Map<Parts, (TypeName, usize, Access, bool)>,
    pub target_os: Set<String>,
    pub string_constants: Set<Parts>,
    pub conversions: Vec<Conversion>,
    pub factories: Vec<FactoryCall>,
    pub type_aliases: Map<Parts, TypeName>,
    pub alias_families: Map<Parts, TypeName>,
    pub pair_aliases: Map<Parts, (usize, TypeName)>,
    pub impl_targets: Vec<(TypeName, bool, Option<TypeName>)>,
    pub conditional_uses: Map<Parts, Set<String>>,
    pub signatures: Map<(Parts, String), (super::receivers::Borrow, usize)>,
    pub object_returns: Map<(Parts, String), TraitReturn>,
    pub supertraits: Map<Parts, Vec<TypeName>>,
    pub variant_fields: Map<(Parts, String), Vec<Option<TypeName>>>,
    pub named_values: Map<Parts, (TypeName, Access)>,
    pub impl_bounds: Map<usize, TypeName>,
    pub nominals: Map<Parts, Map<String, (TypeName, Access)>>,
    pub methods: Vec<Method>,
    pub calls: Vec<Call>,
    pub traits: Map<(Parts, usize), Set<String>>,
    pub nonshared_traits: Set<String>,
    pub iterator_candidates: Vec<TypeName>,
    pub nominal_arity: Map<Parts, usize>,
    pub macro_count: usize,
    pub analyzed_macros: usize,
    pub macro_policy: Option<Policy>,
    pub macro_candidates: bool,
    pub macro_rules: Set<String>,
    pub binders: Set<String>,
    pub macro_delegates: Vec<(String, String)>,
    pub forwarders: Vec<(String, Option<String>)>,
    pub forwarded_macros: usize,
    pub uncertain_import: bool,
    pub macro_use: bool,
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
    /// Modules and imports that could stand for something else as well: under
    /// another condition, or because a macro uses the same name.
    pub rivals: Set<Parts>,
    /// Names that each macro could declare, those given to the calls, and the
    /// modules that call one.
    pub macro_declares: Map<String, Set<String>>,
    pub macro_words: Set<String>,
    /// Every word of the code outside tests, when a wildcard could give it a meaning.
    /// Those that follow `.` or `::` keep a dot in front, except after `super::`.
    pub written: Set<String>,
    /// Functions, constants and types of each trait.
    pub trait_members: Map<Parts, Set<String>>,
    pub macro_calls: Set<(Parts, String)>,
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

#[derive(Clone, Copy)]
struct Profile<'a> {
    features: &'a Set<String>,
    target_os: Option<&'a str>,
}

// Enumerate literals before pruning, including conditions nested inside
// currently inactive modules. Unknown predicates remain unknown on replay.
struct Targets<'a>(&'a mut Set<String>);
impl Targets<'_> {
    fn collect(&mut self, m: &Meta) {
        if m.path().is_ident("target_os") {
            if let Some(value) = string_value(m) {
                self.0.insert(value);
            }
        } else if let Meta::List(args) = m {
            if let Ok(nested) = args.parse_args_with(
                syn::punctuated::Punctuated::<Meta, syn::Token![,]>::parse_terminated,
            ) {
                for arg in nested {
                    self.collect(&arg);
                }
            }
        }
    }
}
impl<'s> Visit<'s> for Targets<'_> {
    fn visit_attribute(&mut self, attr: &'s Attribute) {
        if attr.path().is_ident("cfg") {
            if let Ok(m) = attr.parse_args::<Meta>() {
                self.collect(&m);
            }
        }
    }
}

fn enabled(m: &Meta, features: Profile<'_>) -> Option<bool> {
    let p = m.path();
    if p.is_ident("test") {
        return Some(false);
    }
    if p.is_ident("feature") {
        return Some(features.features.contains(&string_value(m)?));
    }
    if p.is_ident("target_os") {
        return Some(features.target_os? == string_value(m)?);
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

fn inactive(attrs: &[Attribute], features: Profile<'_>) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("test")
            || (a.path().is_ident("cfg")
                && a.parse_args::<Meta>()
                    .ok()
                    .and_then(|m| enabled(&m, features))
                    == Some(false))
    })
}

/// Names that a `use` brings in, `*` included.
fn leaves(t: &UseTree, parent: Option<&syn::Ident>, out: &mut Vec<String>) {
    match t {
        UseTree::Group(g) => {
            for child in &g.items {
                leaves(child, parent, out)
            }
        }
        UseTree::Path(p) => leaves(&p.tree, Some(&p.ident), out),
        UseTree::Name(n) if n.ident == "self" => out.extend(parent.map(name)),
        UseTree::Name(n) => out.push(name(&n.ident)),
        UseTree::Rename(r) => out.push(name(&r.rename)),
        UseTree::Glob(_) => out.push("*".into()),
    }
}

/// Names that a macro could declare: all those given to it, and in its own
/// text those that follow a word such as `fn`. `name!` stands for a call.
fn words(tokens: proc_macro2::TokenStream, definition: bool, out: &mut Set<String>) {
    use proc_macro2::TokenTree;
    // Groups can be nested deeper than the call stack allows. The flag tells
    // whether every name in the group counts.
    let mut open = vec![(tokens.into_iter(), !definition)];
    // Depth of the `use` being read: it can rename, and hold several names.
    let mut import = None;
    let (mut declares, mut last, mut call) = (false, None, None);
    while let Some((tokens, all)) = open.last_mut() {
        let all = *all;
        let token = tokens.next();
        let before = (
            std::mem::take(&mut declares),
            last.take(),
            Option::<String>::take(&mut call),
        );
        match token {
            Some(TokenTree::Ident(id)) => {
                let id = name(&id);
                declares = matches!(
                    id.as_str(),
                    "fn" | "struct"
                        | "enum"
                        | "union"
                        | "trait"
                        | "type"
                        | "const"
                        | "static"
                        | "mod"
                );
                if id == "use" {
                    import = Some(open.len());
                } else if all || before.0 || import.is_some() {
                    out.insert(id.clone());
                }
                last = Some(id);
            }
            Some(TokenTree::Punct(p)) => match p.as_char() {
                ';' if import == Some(open.len()) => import = None,
                '*' if import.is_some() => {
                    out.insert("*".into());
                }
                '!' => call = before.1,
                _ => (),
            },
            Some(TokenTree::Group(g)) => {
                let given = before.2.is_some();
                // The text of another file can declare anything.
                let any = before.2.as_ref().is_some_and(|id| id == "include");
                out.extend(any.then(|| "*".into()));
                out.extend(before.2.map(|id| id + "!"));
                open.push((g.stream().into_iter(), all || given));
            }
            Some(_) => (),
            None => {
                open.pop();
                import = import.filter(|depth| *depth <= open.len());
            }
        }
    }
}

/// Words of a source, outside these lines, with the names in its format strings.
fn written(source: &str, tests: &[(Line, Line, String)]) -> Set<String> {
    use proc_macro2::TokenTree;
    let mut out = Set::new();
    // A first line for the shell is not Rust.
    let shell = source.starts_with("#!") && !source.starts_with("#![");
    let source = if shell { "//" } else { "" }.to_owned() + source.trim_start_matches('\u{feff}');
    let Ok(tokens) = source.parse::<proc_macro2::TokenStream>() else {
        return out;
    };
    let mut open = vec![tokens.into_iter()];
    let mut tests: Vec<_> = tests.iter().map(|(from, to, _)| (*from, *to)).collect();
    tests.sort_unstable();
    let mut tests = tests.into_iter().peekable();
    // Marks just before the token, such as `..` or `::`, and the word before them.
    let (mut marks, mut last) = (String::new(), String::new());
    while let Some(tokens) = open.last_mut() {
        let Some(token) = tokens.next() else {
            open.pop();
            continue;
        };
        let before = std::mem::take(&mut marks);
        // Both follow the order of the file.
        let line = token.span().start().line;
        while tests.peek().is_some_and(|(_, to)| *to < line) {
            tests.next();
        }
        if tests.peek().is_some_and(|(from, _)| *from <= line) {
            continue;
        }
        match token {
            TokenTree::Ident(id) => {
                let id = name(&id);
                let above = matches!(last.as_str(), "super" | "self" | "crate");
                // A word after `fn` names a new element rather than using one, but not
                // in `*const T`.
                let new = before.is_empty()
                    && matches!(
                        last.as_str(),
                        "fn" | "struct"
                            | "enum"
                            | "union"
                            | "trait"
                            | "type"
                            | "const"
                            | "static"
                            | "mod"
                    );
                if before == "." || before == "::" {
                    out.insert(format!(".{id}"));
                }
                if before != "." && (before != "::" || above) && !new {
                    out.insert(id.clone());
                }
                let label = before == "'" || before == "*" && id == "const";
                last = if label { String::new() } else { id };
            }
            TokenTree::Punct(p) => {
                let mark = p.as_char();
                if matches!(mark, '.' | ':' | '*' | '\'') {
                    marks = before.chars().filter(|c| *c == mark).collect();
                    marks.push(mark);
                } else {
                    last.clear();
                }
            }
            // The names of a format: `{name}`, and `WIDTH` in `{name:WIDTH$}`.
            TokenTree::Literal(text) => {
                last.clear();
                let text = text.to_string();
                for part in text.split('{').skip(1) {
                    let words = part.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                    out.extend(words.clone().next().map(str::to_owned));
                    let sized = part.split('$').rev().skip(1);
                    let sized = sized.filter_map(|s| {
                        s.rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
                            .next()
                    });
                    out.extend(sized.map(str::to_owned));
                }
            }
            TokenTree::Group(g) => {
                last.clear();
                open.push(g.stream().into_iter());
            }
        }
    }
    out
}

fn conditional(attrs: &[Attribute], features: Profile<'_>) -> bool {
    attrs.iter().any(|a| {
        a.path().is_ident("cfg_attr")
            || (a.path().is_ident("cfg")
                && a.parse_args::<Meta>()
                    .ok()
                    .and_then(|m| enabled(&m, features))
                    != Some(true))
    })
}

struct Collector<'a> {
    facts: Parsed,
    locals: Locals,
    matched: Option<Receiver>,
    implementation: Option<(TypeName, usize)>,
    impl_count: usize,
    macro_depth: usize,
    features: Profile<'a>,
    scope: Parts,
    block: usize,
    used: Set<(String, Usage)>,
    bound: Set<String>,
    block_glob: bool,
    opaque_statement: bool,
    type_names: Set<String>,
    enclosing: Parts,
    expression: Option<String>,
    declaration: Option<String>,
}

impl Collector<'_> {
    fn macro_context(&self) -> Option<(&Policy, bool)> {
        if self.macro_depth >= 16 || self.declaration.is_some() {
            return None;
        }
        let policy = self.facts.macro_policy.as_ref()?;
        let mut block = self.block;
        while block != 0 && self.facts.blocks[block].globs.is_empty() {
            block = self.facts.blocks[block].parent;
        }
        Some((policy, block != 0))
    }

    fn receiver_scope(&self) -> Scope<'_> {
        Scope {
            implementation: self.implementation.as_ref(),
            macros: self.macro_context(),
            path: &self.scope,
            block: self.block,
            generics: &self.type_names,
        }
    }

    fn nominal(&mut self, id: &syn::Ident, generics: &syn::Generics, fields: Option<&syn::Fields>) {
        if self.block != 0 {
            return;
        }
        let parameters = generics.type_params().map(|t| name(&t.ident)).collect();
        let scope = Scope {
            implementation: None,
            macros: None,
            path: &self.scope,
            block: 0,
            generics: &parameters,
        };
        let mut types = Map::new();
        if let Some(fields) = fields {
            for (i, f) in fields
                .iter()
                .filter(|f| !inactive(&f.attrs, self.features))
                .enumerate()
            {
                if conditional(&f.attrs, self.features) {
                    if f.ident.is_none() {
                        break;
                    }
                    continue;
                }
                if let Some(ty) = scope.ty(&f.ty) {
                    types.insert(
                        f.ident.as_ref().map(name).unwrap_or_else(|| i.to_string()),
                        (ty, (&f.vis).into()),
                    );
                }
            }
        }
        let mut key = self.scope.clone();
        key.push(name(id));
        self.facts
            .nominal_arity
            .insert(key.clone(), generics.params.len());
        self.facts.nominals.insert(key, types);
    }

    fn register_conversion(&mut self, item: &syn::ItemImpl) {
        let Some((_, path, _)) = &item.trait_ else {
            return;
        };
        if self.block != 0 || inactive(&item.attrs, self.features) {
            return;
        }
        let function = item.items.iter().find_map(|i| match i {
            syn::ImplItem::Fn(f) if f.sig.ident == "from_str" => Some(f),
            _ => None,
        });
        if function.is_none() && !path.segments.last().is_some_and(|s| s.ident == "FromStr") {
            return;
        }
        let Some(owner) = self.receiver_scope().ty(&item.self_ty) else {
            return;
        };
        let eligible=item.generics.params.is_empty() && item.generics.where_clause.is_none()
            && !conditional(&item.attrs,self.features)
            && function.is_some_and(|f|!conditional(&f.attrs,self.features)
                && f.sig.asyncness.is_none() && f.sig.inputs.len()==1
                && matches!(f.sig.inputs.first(),Some(syn::FnArg::Typed(a)) if super::receivers::string_reference(&a.ty)));
        self.facts.conversions.push(Conversion {
            owner,
            eligible,
            absolute: path.leading_colon.is_some(),
            path: path.segments.iter().map(|s| name(&s.ident)).collect(),
        });
    }

    fn register_impl(&mut self, item: &syn::ItemImpl) -> Option<(TypeName, usize)> {
        if self.block != 0 {
            return None;
        }
        self.impl_count += 1;
        let id = self.impl_count;
        let parameters = item
            .generics
            .type_params()
            .map(|p| name(&p.ident))
            .collect();
        let scope = Scope {
            implementation: None,
            macros: None,
            path: &self.scope,
            block: 0,
            generics: &parameters,
        };
        let ty = scope.ty(&item.self_ty)?;
        // Iterator aliases need not spell the trait name. The required
        // next method is enough to veto unsafe default-method inference.
        if item.trait_.is_some()
            && item.items.iter().any(|entry| {
                let syn::ImplItem::Fn(f) = entry else {
                    return false;
                };
                f.sig.ident == "next"
                    && f.sig.receiver().is_some()
                    && !inactive(&f.attrs, self.features)
            })
        {
            self.facts.iterator_candidates.push(ty.clone());
        }
        // Preserve the single bound of impl<T: Bound> Container<T>.
        // The linker compares the declaring trait, never the spelling.
        if let Some(bound) = super::receivers::single_bound(item) {
            if let Some(path) = scope.path(bound) {
                self.facts.impl_bounds.insert(id, path);
            }
        }
        let uniform = super::receivers::uniform(item);
        let restricted = !item.generics.params.is_empty()
            || item.generics.where_clause.is_some()
            || ty.arguments.is_none();
        for entry in &item.items {
            let syn::ImplItem::Fn(f) = entry else {
                continue;
            };
            if inactive(&f.attrs, self.features) {
                continue;
            }
            let recv = f.sig.receiver();
            let factory = recv.is_none();
            let output = match &f.sig.output {
                syn::ReturnType::Type(_, out) if f.sig.asyncness.is_none() => {
                    use super::receivers::Borrow;
                    let (inner, borrow) = match out.as_ref() {
                        syn::Type::Reference(r) => (
                            r.elem.as_ref(),
                            if r.mutability.is_some() {
                                Borrow::Mutable
                            } else {
                                Borrow::Shared
                            },
                        ),
                        t => (t, Borrow::Owned),
                    };
                    if matches!(inner,syn::Type::Path(p) if p.qself.is_none() && p.path.is_ident("Self"))
                    {
                        Some(Output::This(borrow))
                    } else {
                        let mut params = parameters.clone();
                        params.extend(f.sig.generics.type_params().map(|p| name(&p.ident)));
                        Scope {
                            generics: &params,
                            ..scope
                        }
                        .ty(out)
                        .map(|mut result| {
                            // The implementation defines Self, including
                            // when caller and provider use different aliases.
                            if !restricted && super::receivers::first_is_self(inner) {
                                result.first_only = Some(Box::new(ty.clone()));
                            }
                            Output::Named(result)
                        })
                    }
                }
                _ => None,
            };
            let clone_trait = item.trait_.as_ref().and_then(|(neg, path, _)| {
                (neg.is_none()
                    && !restricted
                    && f.sig.ident == "clone"
                    && f.sig.inputs.len() == 1
                    && f.sig.generics.params.is_empty()
                    && f.sig.generics.where_clause.is_none()
                    && recv.is_some_and(|r| r.reference.is_some() && r.mutability.is_none())
                    && matches!(output, Some(Output::This(super::receivers::Borrow::Owned)))
                    && path.segments.iter().all(|s| s.arguments.is_none()))
                .then(|| scope.path(path))
                .flatten()
            });
            let extension = item.trait_.as_ref().and_then(|(neg, path, _)| {
                (neg.is_none()
                    && !factory
                    && clone_trait.is_none()
                    && ty.borrow == super::receivers::Borrow::Owned
                    && !ty.layered
                    && ((!restricted && ty.arguments.as_ref().is_some_and(Vec::is_empty))
                        || super::receivers::uniform_pointer(item))
                    && f.sig.generics.params.is_empty()
                    && f.sig.generics.where_clause.is_none()
                    && f.sig.asyncness.is_none()
                    && f.sig.variadic.is_none()
                    && f.sig.inputs.iter().all(|arg| {
                        matches!(arg, syn::FnArg::Receiver(r) if r.attrs.is_empty())
                            || matches!(arg,syn::FnArg::Typed(a) if a.attrs.is_empty())
                    })
                    && path.segments.iter().all(|s| s.arguments.is_none()))
                .then(|| scope.path(path))
                .flatten()
            });
            let callable = (item.trait_.is_none() || clone_trait.is_some() || extension.is_some())
                && recv.is_none_or(|r| r.colon_token.is_none())
                && (!factory
                    || matches!(
                        output,
                        Some(Output::This(super::receivers::Borrow::Owned))
                            | Some(Output::Named(_))
                    ))
                && !conditional(&f.attrs, self.features)
                && !conditional(&item.attrs, self.features);
            self.facts.methods.push(Method {
                uniform_arity: uniform.then_some(item.generics.params.len()),
                output,
                factory,
                borrow: recv
                    .map(super::receivers::Borrow::of)
                    .unwrap_or(super::receivers::Borrow::Owned),
                owner: ty.clone(),
                name: name(&f.sig.ident),
                access: (&f.vis).into(),
                implementation: id,
                args: f.sig.inputs.len() - usize::from(!factory),
                restricted,
                callable,
                clone_trait,
                extension,
            });
        }
        Some((ty, id))
    }

    fn function_body(&mut self, sig: &syn::Signature, body: &syn::Block, method: bool) {
        let saved = std::mem::take(&mut self.locals);
        self.locals
            .extend(self.bound.iter().cloned().map(|name| (name, None)));
        for input in &sig.inputs {
            match input {
                syn::FnArg::Receiver(r) if method && r.colon_token.is_none() => {
                    if let Some((ty, id)) = &self.implementation {
                        let mut receiver = Receiver::typed(ty.clone());
                        receiver.ty.layered |=
                            r.reference.is_some() && ty.borrow != super::receivers::Borrow::Owned;
                        receiver.ty.borrow = super::receivers::Borrow::of(r);
                        receiver.same_impl = Some(*id);
                        self.locals.insert("self".into(), Some(receiver));
                    }
                }
                syn::FnArg::Typed(a) if !conditional(&a.attrs, self.features) => {
                    let scope = self.receiver_scope();
                    if let (Some(key), Some(mut value)) = (
                        variable(&a.pat),
                        scope
                            .iteration_parameter(&a.ty, sig)
                            .or_else(|| scope.ty(&a.ty).map(Receiver::typed)),
                    ) {
                        if mutable(&a.pat) {
                            value.steps.push(Step::Bind(true));
                        }
                        self.locals.insert(key, Some(value));
                    }
                }
                _ => (),
            }
        }
        self.visit_block(body);
        self.locals = saved;
    }

    fn enclosing_type(&self) -> Option<String> {
        self.implementation
            .as_ref()
            .and_then(|(ty, _)| match ty.segments.as_slice() {
                [id] if ty.scope.is_empty() => Some(id.clone()),
                _ => None,
            })
    }

    fn argument_macro(&mut self, m: &syn::Macro) {
        self.facts.macro_candidates |= macro_args::candidate(m);
        let args = self
            .macro_context()
            .and_then(|(p, glob)| p.arguments(m, &self.scope, glob))
            .filter(|args| args.forwarded.is_none() || !self.opaque_statement);
        let Some(args) = args else {
            self.visit_macro(m);
            return;
        };
        self.facts.macro_count += 1;
        self.facts.analyzed_macros += 1;
        if let Some(method) = args.forwarded {
            self.facts.forwarded_macros += 1;
            let receiver = self
                .receiver_scope()
                .receiver(&args.values[0], &self.locals);
            self.facts.calls.push(Call {
                block: self.block,
                enclosing_type: self.enclosing_type(),
                scope: self.scope.clone(),
                hash: self.fingerprint(m),
                line: m.span().start().line,
                receiver,
                name: method,
                args: 2,
            });
        }
        self.facts
            .macro_names
            .insert(name(&m.path.segments[0].ident));
        self.macro_depth += 1;
        let saved = self.locals.clone();
        let bound = self.bound.clone();
        for arg in &args.values {
            self.visit_expr(arg);
        }
        if let Some((pat, guard)) = &args.pattern {
            self.visit_pat(pat);
            if let Some(expr) = guard {
                self.visit_expr(expr);
            }
        }
        self.bound = bound;
        self.locals = saved;
        self.macro_depth -= 1;
    }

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

    fn possible_use(&mut self, t: &UseTree) {
        let mut names = Vec::new();
        leaves(t, None, &mut names);
        self.facts
            .conditional_uses
            .entry(self.scope.clone())
            .or_default()
            .extend(names);
    }

    /// Record what can give a second meaning to a name of this module, even when
    /// the condition is not met here.
    fn rival(&mut self, item: &Item) {
        let mut names = Vec::new();
        match item {
            _ if self.block != 0 => (),
            Item::Macro(m) => {
                let tokens = m.mac.tokens.clone();
                if let Some(id) = &m.ident {
                    let found = self.facts.macro_declares.entry(name(id)).or_default();
                    words(tokens, true, found);
                    return;
                }
                words(tokens, false, &mut self.facts.macro_words);
                let call = m.mac.path.segments.last().map(|s| name(&s.ident));
                let calls = call.map(|id| (self.scope.clone(), id));
                self.facts.macro_calls.extend(calls);
                if m.mac.path.is_ident("include") {
                    names.push("*".into());
                }
            }
            Item::ForeignMod(f) => {
                for item in &f.items {
                    match item {
                        syn::ForeignItem::Fn(v) => names.push(name(&v.sig.ident)),
                        syn::ForeignItem::Static(v) => names.push(name(&v.ident)),
                        syn::ForeignItem::Type(v) => names.push(name(&v.ident)),
                        _ => (),
                    }
                }
            }
            _ if !item_attrs(item)
                .iter()
                .any(|a| a.path().is_ident("cfg") || a.path().is_ident("cfg_attr")) => {}
            Item::Use(u) => leaves(&u.tree, None, &mut names),
            Item::Const(v) => names.push(name(&v.ident)),
            Item::Enum(v) => names.push(name(&v.ident)),
            Item::ExternCrate(v) => {
                names.push(name(v.rename.as_ref().map_or(&v.ident, |(_, id)| id)))
            }
            Item::Fn(v) => names.push(name(&v.sig.ident)),
            Item::Mod(v) => names.push(name(&v.ident)),
            Item::Static(v) => names.push(name(&v.ident)),
            Item::Struct(v) => names.push(name(&v.ident)),
            Item::Trait(v) => names.push(name(&v.ident)),
            Item::Type(v) => names.push(name(&v.ident)),
            Item::Union(v) => names.push(name(&v.ident)),
            _ => (),
        }
        for name in names {
            let mut path = self.scope.clone();
            path.push(name);
            self.facts.rivals.insert(path);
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

fn invalidate_bindings(tokens: proc_macro2::TokenStream, locals: &mut Locals) {
    for token in tokens {
        match token {
            proc_macro2::TokenTree::Ident(id) => {
                if let Some(value) = locals.get_mut(&name(&id)) {
                    *value = None;
                }
            }
            proc_macro2::TokenTree::Group(g) => invalidate_bindings(g.stream(), locals),
            _ => {}
        }
    }
}

impl<'s> Visit<'s> for Collector<'_> {
    fn visit_item(&mut self, item: &'s Item) {
        self.rival(item);
        if let Item::Impl(i) = item {
            self.register_conversion(i);
            if let Some((_, path, _)) = &i.trait_ {
                if let Some(trait_name) = self.receiver_scope().path(path) {
                    let concrete = i
                        .generics
                        .params
                        .is_empty()
                        .then(|| self.receiver_scope().ty(&i.self_ty))
                        .flatten();
                    self.facts.impl_targets.push((
                        trait_name,
                        super::receivers::uniform_pointer(i),
                        concrete,
                    ));
                }
            }
        }
        // An unknown condition may expose a competing method. Collect its
        // name before pruning the item, but never activate its body here.
        if let Item::Trait(v) = item {
            if !inactive(&v.attrs, self.features) {
                let members = v.items.iter().filter_map(|member| match member {
                    syn::TraitItem::Fn(f) => Some(name(&f.sig.ident)),
                    syn::TraitItem::Const(c) => Some(name(&c.ident)),
                    syn::TraitItem::Type(t) => Some(name(&t.ident)),
                    _ => None,
                });
                let mut path = self.scope.clone();
                path.push(name(&v.ident));
                self.facts.trait_members.insert(path, members.collect());
                for member in &v.items {
                    if let syn::TraitItem::Fn(f) = member {
                        if (f.sig.receiver().is_some()
                            || matches!(name(&f.sig.ident).as_str(), "from" | "try_from"))
                            && !inactive(&f.attrs, self.features)
                        {
                            if f.sig.receiver().is_some_and(|r| {
                                r.colon_token.is_some()
                                    || r.reference.is_none()
                                    || r.mutability.is_some()
                            }) {
                                self.facts.nonshared_traits.insert(name(&f.sig.ident));
                            }
                            let mut path = self.scope.clone();
                            path.push(name(&v.ident));
                            self.facts
                                .traits
                                .entry((path, self.block))
                                .or_default()
                                .insert(name(&f.sig.ident));
                        }
                    }
                }
            }
        }
        if let Item::Macro(def) = item {
            if def.mac.path.is_ident("macro_rules") && !inactive(&def.attrs, self.features) {
                if let Some(id) = &def.ident {
                    let method = (self.block == 0 && self.scope.is_empty())
                        .then(|| macro_args::forwarder(def))
                        .flatten()
                        .map(|method| name(&method));
                    for delegate in macro_args::delegates(def.mac.tokens.clone()) {
                        self.facts.macro_delegates.push((delegate, name(id)));
                    }
                    if macro_args::binds_pattern(def.mac.tokens.clone()) {
                        self.facts.binders.insert(name(id));
                    }
                    self.facts.forwarders.push((name(id), method));
                }
            }
        }
        if let Item::Use(u) = item {
            if conditional(&u.attrs, self.features) && !inactive(&u.attrs, self.features) {
                self.possible_use(&u.tree);
                if self.block == 0 {
                    self.facts.uncertain_import = true;
                } else {
                    self.opaque_statement = true;
                }
            }
        }
        if self.block != 0
            && matches!(item, Item::Const(_) | Item::Static(_) | Item::Use(_))
            && conditional(item_attrs(item), self.features)
            && !inactive(item_attrs(item), self.features)
        {
            self.facts.blocks[self.block].uncertain_values = true;
        }
        if self.skip(item_attrs(item), item, item.span()) {
            return;
        }
        let line = item.span().start().line;
        if self.block == 0 && !conditional(item_attrs(item), self.features) {
            let named = match item {
                Item::Const(v) => Some((&v.ident, &v.ty, &v.vis)),
                Item::Static(v) if matches!(v.mutability, syn::StaticMutability::None) => {
                    Some((&v.ident, &v.ty, &v.vis))
                }
                _ => None,
            };
            if let Some((id, ty, vis)) = named {
                if let Some(ty) = self.receiver_scope().ty(ty) {
                    let mut key = self.scope.clone();
                    key.push(name(id));
                    self.facts.named_values.insert(key, (ty, vis.into()));
                }
            }
        }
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
            Item::Fn(v) => {
                self.def(&v.sig.ident, &v.vis, "fn", &v.sig);
                if self.block == 0
                    && v.sig.asyncness.is_none()
                    && v.sig.variadic.is_none()
                    && v.sig
                        .generics
                        .params
                        .iter()
                        .all(|p| !matches!(p, syn::GenericParam::Const(_)))
                    && !conditional(&v.attrs, self.features)
                    && v.sig
                        .inputs
                        .iter()
                        .all(|arg| matches!(arg,syn::FnArg::Typed(a) if a.attrs.is_empty()))
                {
                    if let syn::ReturnType::Type(_, out) = &v.sig.output {
                        let parameters: Set<_> = v
                            .sig
                            .generics
                            .type_params()
                            .map(|t| name(&t.ident))
                            .collect();
                        let scope = Scope {
                            generics: &parameters,
                            ..self.receiver_scope()
                        };
                        if let Some(output) = scope.ty(out) {
                            let mut key = self.scope.clone();
                            key.push(name(&v.sig.ident));
                            self.facts.functions.insert(
                                key,
                                (
                                    output,
                                    v.sig.inputs.len(),
                                    (&v.vis).into(),
                                    !parameters.is_empty(),
                                ),
                            );
                        }
                    }
                }
            }
            Item::Struct(v) => {
                self.nominal(&v.ident, &v.generics, Some(&v.fields));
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
                self.nominal(&v.ident, &v.generics, None);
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
                    if !conditional(&v.attrs, self.features) {
                        let parameters = v.generics.type_params().map(|t| name(&t.ident)).collect();
                        let scope = Scope {
                            generics: &parameters,
                            ..self.receiver_scope()
                        };
                        let mut variants = Map::new();
                        for variant in &v.variants {
                            let syn::Fields::Unnamed(fields) = &variant.fields else {
                                continue;
                            };
                            if inactive(&variant.attrs, self.features)
                                || conditional(&variant.attrs, self.features)
                                || fields.unnamed.iter().any(|f| {
                                    inactive(&f.attrs, self.features)
                                        || conditional(&f.attrs, self.features)
                                })
                            {
                                continue;
                            }
                            // Preserve holes. A generic slot does not shift its siblings.
                            let slots = fields.unnamed.iter().map(|f| scope.ty(&f.ty)).collect();
                            variants.insert((key.clone(), name(&variant.ident)), slots);
                        }
                        self.facts.variant_fields.extend(variants);
                    }
                    self.facts.variants.insert(key, active);
                }
                self.def(&v.ident, &v.vis, "enum", decl)
            }
            Item::Union(v) => self.def(&v.ident, &v.vis, "union", v),
            Item::Type(v) => {
                if self.block == 0
                    && v.generics.type_params().count() == 1
                    && v.generics.const_params().next().is_none()
                    && !conditional(&v.attrs, self.features)
                {
                    let mut parameters = self.type_names.clone();
                    parameters.extend(v.generics.type_params().map(|t| name(&t.ident)));
                    let scope = Scope {
                        generics: &parameters,
                        ..self.receiver_scope()
                    };
                    let family = scope.ty(&v.ty);
                    if let Some(shape) = scope
                        .pair_alias(v)
                        .filter(|_| family.is_some() || matches!(&*v.ty, syn::Type::Tuple(_)))
                    {
                        let mut key = self.scope.clone();
                        key.push(name(&v.ident));
                        self.facts.pair_aliases.insert(key, shape);
                    }
                    if let Some(ty) = family.filter(|t| t.borrow == super::receivers::Borrow::Owned)
                    {
                        let mut key = self.scope.clone();
                        key.push(name(&v.ident));
                        self.facts.alias_families.insert(key, ty);
                    }
                }
                if self.block == 0
                    && v.generics.params.is_empty()
                    && !conditional(&v.attrs, self.features)
                {
                    if let Some(ty) = self
                        .receiver_scope()
                        .ty(&v.ty)
                        .filter(|ty| ty.borrow == super::receivers::Borrow::Owned)
                    {
                        let mut key = self.scope.clone();
                        key.push(name(&v.ident));
                        self.facts.type_aliases.insert(key, ty);
                    }
                }
                self.def(&v.ident, &v.vis, "type", v)
            }
            Item::Trait(v) => {
                if self.block == 0
                    && v.generics.where_clause.is_none()
                    && v.generics
                        .params
                        .iter()
                        .all(|p| matches!(p, syn::GenericParam::Type(_)))
                    && !conditional(&v.attrs, self.features)
                {
                    let mut key = self.scope.clone();
                    key.push(name(&v.ident));
                    let mut parameters = self.type_names.clone();
                    parameters.extend(v.generics.type_params().map(|t| name(&t.ident)));
                    let scope = Scope {
                        generics: &parameters,
                        ..self.receiver_scope()
                    };
                    let parents = v
                        .supertraits
                        .iter()
                        .map(|p| {
                            let syn::TypeParamBound::Trait(parent) = p else {
                                return None;
                            };
                            if parent.lifetimes.is_some()
                                || !parent.path.segments.iter().all(|s| s.arguments.is_none())
                            {
                                return None;
                            }
                            scope.path(&parent.path)
                        })
                        .collect::<Option<Vec<_>>>();
                    let mut methods = Vec::new();
                    let mut signatures = Map::new();
                    for member in &v.items {
                        let syn::TraitItem::Fn(f) = member else {
                            continue;
                        };
                        let sig = &f.sig;
                        let Some(r) = sig.receiver() else { continue };
                        if r.colon_token.is_some()
                            || sig.asyncness.is_some()
                            || sig.variadic.is_some()
                            || !sig.generics.params.is_empty()
                            || sig.generics.where_clause.is_some()
                            || conditional(&f.attrs, self.features)
                            || inactive(&f.attrs, self.features)
                            || sig
                                .inputs
                                .iter()
                                .any(|a| matches!(a,syn::FnArg::Typed(t) if !t.attrs.is_empty()))
                        {
                            continue;
                        }
                        if v.generics.params.is_empty() && r.attrs.is_empty() {
                            signatures.insert(
                                (key.clone(), name(&sig.ident)),
                                (super::receivers::Borrow::of(r), sig.inputs.len() - 1),
                            );
                        }
                        let syn::ReturnType::Type(_, out) = &sig.output else {
                            continue;
                        };
                        if let Some(output) = scope.ty(out).filter(|t| !t.layered && !t.impl_bound)
                        {
                            methods.push((
                                (key.clone(), name(&sig.ident)),
                                TraitReturn {
                                    receiver: super::receivers::Borrow::of(r),
                                    args: sig.inputs.len() - 1,
                                    output,
                                },
                            ));
                        }
                    }
                    if let Some(parents) = parents {
                        self.facts.supertraits.insert(key, parents);
                    }
                    self.facts.object_returns.extend(methods);
                    self.facts.signatures.extend(signatures);
                }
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
            Item::Const(v) => {
                if self.block == 0
                    && super::receivers::string_reference(&v.ty)
                    && !conditional(&v.attrs, self.features)
                    && matches!(v.expr.as_ref(),syn::Expr::Lit(l) if matches!(l.lit,syn::Lit::Str(_)))
                {
                    let mut key = self.scope.clone();
                    key.push(name(&v.ident));
                    self.facts.string_constants.insert(key);
                }
                self.def(&v.ident, &v.vis, "const", &v.ty)
            }
            Item::Static(v) => self.def(&v.ident, &v.vis, "static", v),
            Item::ExternCrate(v) => {
                self.facts.macro_use |= v.attrs.iter().any(|a| a.path().is_ident("macro_use"));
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
                // Exported names live at their target root. Only a verified
                // forwarder can contribute a method at an invocation.
                self.facts
                    .macro_rules
                    .insert(name(v.ident.as_ref().unwrap()));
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
        let previous_impl = self.implementation.take();
        if let Item::Impl(i) = item {
            self.implementation = self.register_impl(i);
        }
        let previous_types = std::mem::take(&mut self.type_names);
        if matches!(item, Item::Impl(_) | Item::Trait(_)) {
            self.type_names.insert("Self".into());
        }
        let depth = self.enclosing.len();
        self.enclosing.extend(context);
        visit::visit_item(self, item);
        self.enclosing.truncate(depth);
        self.implementation = previous_impl;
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

    fn visit_item_fn(&mut self, f: &'s syn::ItemFn) {
        for attr in &f.attrs {
            self.visit_attribute(attr);
        }
        self.visit_visibility(&f.vis);
        self.visit_signature(&f.sig);
        let enclosing = self.implementation.take();
        self.function_body(&f.sig, &f.block, false);
        self.implementation = enclosing;
    }

    fn visit_impl_item_fn(&mut self, f: &'s syn::ImplItemFn) {
        if inactive(&f.attrs, self.features) && self.skip(&f.attrs, f, f.span()) {
            return;
        }
        self.enclosing.push(f.sig.to_token_stream().to_string());
        let previous_types = self.type_names.clone();
        let previous_bound = self.bound.clone();
        for attr in &f.attrs {
            self.visit_attribute(attr);
        }
        self.visit_visibility(&f.vis);
        self.visit_signature(&f.sig);
        self.function_body(&f.sig, &f.block, true);
        self.type_names = previous_types;
        self.bound = previous_bound;
        self.enclosing.pop();
    }
    fn visit_trait_item_fn(&mut self, f: &'s syn::TraitItemFn) {
        if inactive(&f.attrs, self.features) && self.skip(&f.attrs, f, f.span()) {
            return;
        }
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
    fn visit_expr_closure(&mut self, closure: &'s syn::ExprClosure) {
        let saved = self.locals.clone();
        visit::visit_expr_closure(self, closure);
        self.locals = saved;
    }

    fn visit_expr_for_loop(&mut self, expr: &'s syn::ExprForLoop) {
        let saved = self.locals.clone();
        for attr in &expr.attrs {
            self.visit_attribute(attr);
        }
        let bindings = self
            .receiver_scope()
            .receiver(&expr.expr, &self.locals)
            .and_then(|value| value.then(Step::IterItem))
            .map(|value| {
                super::receivers::iteration_bindings(&self.receiver_scope(), &expr.pat, value)
            })
            .unwrap_or_default();
        self.visit_expr(&expr.expr);
        self.visit_pat(&expr.pat);
        for (id, value) in bindings {
            self.locals.insert(id, Some(value));
        }
        self.visit_block(&expr.body);
        self.locals = saved;
    }
    fn visit_expr_if(&mut self, expr: &'s syn::ExprIf) {
        let saved = self.locals.clone();
        for attr in &expr.attrs {
            self.visit_attribute(attr);
        }
        self.visit_expr(&expr.cond);
        self.visit_block(&expr.then_branch);
        self.locals = saved;
        if let Some((_, other)) = &expr.else_branch {
            self.visit_expr(other);
        }
    }
    fn visit_expr_while(&mut self, expr: &'s syn::ExprWhile) {
        let saved = self.locals.clone();
        visit::visit_expr_while(self, expr);
        self.locals = saved;
    }

    fn visit_expr_let(&mut self, expr: &'s syn::ExprLet) {
        let scope = self.receiver_scope();
        let receiver = scope.receiver(&expr.expr, &self.locals);
        let bindings = scope.pattern_bindings(&expr.pat, receiver);
        for attr in &expr.attrs {
            self.visit_attribute(attr);
        }
        self.visit_expr(&expr.expr);
        self.visit_pat(&expr.pat);
        for (id, value) in bindings {
            self.locals.insert(id, Some(value));
        }
    }

    fn visit_expr_match(&mut self, expr: &'s syn::ExprMatch) {
        let source = self.receiver_scope().receiver(&expr.expr, &self.locals);
        let saved = std::mem::replace(&mut self.matched, source);
        visit::visit_expr_match(self, expr);
        self.matched = saved;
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
        let saved = self.locals.clone();
        if block == 0 {
            for attr in &arm.attrs {
                self.visit_attribute(attr);
            }
            self.visit_pat(&arm.pat);
            for (id, value) in self
                .receiver_scope()
                .pattern_bindings(&arm.pat, self.matched.clone())
            {
                self.locals.insert(id, Some(value));
            }
            if let Some((_, guard)) = &arm.guard {
                self.visit_expr(guard);
            }
            self.visit_expr(&arm.body);
            self.locals = saved;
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
        self.locals
            .extend(bindings.iter().cloned().map(|id| (id, None)));
        self.bound.extend(bindings.iter().cloned());
        if let Some((_, guard)) = &arm.guard {
            self.visit_expr(guard);
        }
        self.visit_expr(&arm.body);
        self.used.retain(|(id, _)| !bindings.contains(id));
        self.used.append(&mut pattern);
        self.used.extend(previous);
        self.locals = saved;
        self.bound = inherited;
    }
    fn visit_pat_ident(&mut self, p: &'s syn::PatIdent) {
        self.bound.insert(name(&p.ident));
        self.locals.insert(name(&p.ident), None);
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
    fn visit_local(&mut self, local: &'s syn::Local) {
        // A conditional local is not a conditional module. Unknown
        // predicates retain the nested_cfg diagnostic via visit_attribute.
        if inactive(&local.attrs, self.features) {
            self.facts.inactive += 1;
            return;
        }
        let binding = variable(&local.pat).and_then(|id| {
            if conditional(&local.attrs, self.features) {
                return None;
            }
            let scope = self.receiver_scope();
            let receiver = match &local.pat {
                syn::Pat::Type(t) => {
                    let mut value = Receiver::typed(scope.ty(&t.ty)?);
                    value.parsed_text = local.init.as_ref().and_then(|init| {
                        super::receivers::text_input(
                            &t.ty,
                            &init.expr,
                            &self.scope,
                            &self.bound,
                            &self.locals,
                        )
                    });
                    value
                }
                _ => scope.receiver(&local.init.as_ref()?.expr, &self.locals)?,
            };
            Some((id, receiver.then(Step::Bind(mutable(&local.pat)))?))
        });
        let tuple = local
            .init
            .as_ref()
            .filter(|_| {
                matches!(local.pat, syn::Pat::Tuple(_)) && !conditional(&local.attrs, self.features)
            })
            .and_then(|init| self.receiver_scope().receiver(&init.expr, &self.locals))
            .map(|r| super::receivers::tuple_bindings(&local.pat, r))
            .unwrap_or_default();
        let guarded = local
            .init
            .as_ref()
            .filter(|init| init.diverge.is_some() && !conditional(&local.attrs, self.features))
            .map(|init| {
                let scope = self.receiver_scope();
                let source = scope.receiver(&init.expr, &self.locals);
                scope.pattern_bindings(&local.pat, source)
            })
            .unwrap_or_default();
        // The new binding is not in scope in its own initializer.
        for attr in &local.attrs {
            self.visit_attribute(attr);
        }
        if let Some(init) = &local.init {
            self.visit_local_init(init);
        }
        self.visit_pat(&local.pat);
        for (key, value) in binding.into_iter().chain(tuple).chain(guarded) {
            self.locals.insert(key, Some(value));
        }
    }

    fn visit_block(&mut self, v: &'s syn::Block) {
        let saved_locals = self.locals.clone();
        let parent = self.block;
        self.block = self.facts.blocks.len();
        self.facts.blocks.push(Block {
            parent,
            ..Block::default()
        });
        let outer = std::mem::take(&mut self.used);
        let inherited = self.bound.clone();
        let opaque = self.block_glob;
        let outer_statement = self.opaque_statement;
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
        self.opaque_statement = outer_statement;
        self.block = parent;
        self.locals = saved_locals;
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
    fn visit_expr_macro(&mut self, expr: &'s syn::ExprMacro) {
        if inactive(&expr.attrs, self.features) {
            self.facts.inactive += 1;
            return;
        }
        for attr in &expr.attrs {
            self.visit_attribute(attr);
        }
        if conditional(&expr.attrs, self.features) {
            self.visit_macro(&expr.mac);
        } else {
            self.argument_macro(&expr.mac);
        }
    }
    fn visit_stmt_macro(&mut self, stmt: &'s syn::StmtMacro) {
        if inactive(&stmt.attrs, self.features) {
            self.facts.inactive += 1;
            return;
        }
        for attr in &stmt.attrs {
            self.visit_attribute(attr);
        }
        let analyzed = self.facts.analyzed_macros;
        if conditional(&stmt.attrs, self.features) {
            self.visit_macro(&stmt.mac);
        } else {
            self.argument_macro(&stmt.mac);
        }
        if self.facts.analyzed_macros == analyzed {
            // A statement macro can introduce a binding with a name
            // supplied by the caller, or shadow a later macro import.
            self.opaque_statement = true;
            self.facts.blocks[self.block].uncertain_values = true;
            if self.facts.macro_policy.as_ref().is_some_and(|p| {
                stmt.mac
                    .path
                    .segments
                    .last()
                    .is_some_and(|s| p.binders.contains(&name(&s.ident)))
            }) {
                invalidate_bindings(stmt.mac.tokens.clone(), &mut self.locals);
            }
        }
    }
    fn visit_macro(&mut self, m: &'s syn::Macro) {
        self.facts.macro_count += 1;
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
    fn visit_expr_call(&mut self, e: &'s syn::ExprCall) {
        if inactive(&e.attrs, self.features) {
            self.facts.inactive += 1;
            return;
        }
        if let syn::Expr::Path(p) = e.func.as_ref() {
            if p.qself.is_none()
                && p.path.segments.len() > 1
                && !conditional(&e.attrs, self.features)
            {
                let mut path = p.path.clone();
                let function = path.segments.pop().unwrap().into_value();
                path.segments.pop_punct();
                let owner = if path.is_ident("Self") {
                    self.implementation.as_ref().map(|(ty, _)| ty.clone())
                } else {
                    self.receiver_scope().path(&path)
                };
                if let Some(owner) = owner {
                    self.facts.factories.push(FactoryCall {
                        owner,
                        name: name(&function.ident),
                        args: e.args.len(),
                        line: function.ident.span().start().line,
                    });
                }
            }
        }
        visit::visit_expr_call(self, e);
    }
    fn visit_expr_method_call(&mut self, e: &'s syn::ExprMethodCall) {
        if inactive(&e.attrs, self.features) {
            self.facts.inactive += 1;
            return;
        }
        let receiver = self.receiver_scope().receiver(&e.receiver, &self.locals);
        // An unannotated, single-parameter closure inherits an item only
        // after the graph has verified the receiver and its adapter.
        let binding = receiver.as_ref().and_then(|value| {
            let arity = match name(&e.method).as_str() {
                "map" | "filter_map" | "for_each" | "is_ok_and" | "is_some_and" | "is_none_or" => 1,
                "fold" | "map_or" | "map_or_else" => 2,
                _ => return None,
            };
            if e.args.len() != arity || !e.attrs.is_empty() {
                return None;
            }
            let syn::Expr::Closure(c) = e.args.last()? else {
                return None;
            };
            let fold = e.method == "fold";
            if !c.attrs.is_empty()
                || c.asyncness.is_some()
                || c.lifetimes.is_some()
                || c.inputs.len() != 1 + usize::from(fold)
                || !matches!(c.output, syn::ReturnType::Default)
            {
                return None;
            }
            let item = value
                .clone()
                .then(Step::ClosureItem(name(&e.method), self.block))?;
            let scope = self.receiver_scope();
            let mut bindings = super::receivers::iteration_bindings(&scope, c.inputs.last()?, item);
            if fold && e.turbofish.is_none() {
                // Check the iterator and the seed independently, including
                // after a map that may have changed the item type.
                if let Some(seed) = scope
                    .receiver(e.args.first()?, &self.locals)
                    .and_then(|seed| seed.then(Step::FoldSeed(Box::new(value.clone()), self.block)))
                {
                    bindings.extend(super::receivers::iteration_bindings(
                        &scope,
                        c.inputs.first()?,
                        seed,
                    ));
                }
            }
            (!bindings.is_empty()).then_some((c, bindings))
        });
        self.facts.calls.push(Call {
            block: self.block,
            enclosing_type: self.enclosing_type(),
            hash: self.fingerprint(&e.method),
            line: e.method.span().start().line,
            scope: self.scope.clone(),
            receiver,
            name: name(&e.method),
            args: e.args.len(),
        });
        if let Some((closure, bindings)) = binding {
            self.visit_expr(&e.receiver);
            if let Some(args) = &e.turbofish {
                self.visit_angle_bracketed_generic_arguments(args);
            }
            // The default argument never receives the success payload.
            for arg in e.args.iter().take(e.args.len() - 1) {
                self.visit_expr(arg);
            }
            let saved = self.locals.clone();
            for pat in &closure.inputs {
                self.visit_pat(pat);
            }
            for (id, value) in bindings {
                self.locals.insert(id, Some(value));
            }
            self.visit_expr(&closure.body);
            self.locals = saved;
        } else {
            visit::visit_expr_method_call(self, e);
        }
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

pub fn parse(
    source: &str,
    features: &Set<String>,
    macro_policy: Option<Policy>,
    target_os: Option<&str>,
) -> Parsed {
    let mut c = Collector {
        facts: Parsed {
            macro_policy,
            loc: source.lines().count(),
            blocks: vec![Block::default()],
            ..Parsed::default()
        },
        features: Profile {
            features,
            target_os,
        },
        locals: Map::new(),
        matched: None,
        implementation: None,
        impl_count: 0,
        macro_depth: 0,
        scope: vec![],
        block: 0,
        used: Set::new(),
        bound: Set::new(),
        block_glob: false,
        opaque_statement: false,
        type_names: Set::new(),
        enclosing: vec![],
        expression: None,
        declaration: None,
    };
    match syn::parse_file(source) {
        Ok(f) => {
            if target_os.is_none() && source.contains("target_os") {
                Targets(&mut c.facts.target_os).visit_file(&f);
            }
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
    if c.facts.refs.iter().any(Reference::is_glob) {
        c.facts.written = written(source, &c.facts.tests);
    }
    c.facts
}
