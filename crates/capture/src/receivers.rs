//! Receiver evidence is captured at the binding site. The type name is
//! resolved against the module and block where it was written, not the call.
use std::collections::{BTreeMap, BTreeSet};
use syn::{Expr, Pat, Type};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Borrow {
    Owned,
    Shared,
    Mutable,
}

impl Borrow {
    pub fn of(receiver: &syn::Receiver) -> Self {
        if receiver.reference.is_none() {
            Self::Owned
        } else if receiver.mutability.is_some() {
            Self::Mutable
        } else {
            Self::Shared
        }
    }
}

#[derive(Clone, Debug)]
pub struct TypeName {
    pub segments: Vec<String>,
    // A Result<T, ()> still identifies T even when its full specialization is unknown.
    pub first_only: Option<Box<TypeName>>,
    pub arguments: Option<Vec<TypeName>>,
    pub absolute: bool,
    pub scope: Vec<String>,
    pub block: usize,
    pub borrow: Borrow,
}

#[derive(Clone, Debug)]
pub enum Step {
    Field(String),
    Bind(bool),
    Deref,
    Success(Option<(String, usize, bool)>),
    Method(String, usize),
    Borrow(Borrow),
}

#[derive(Clone, Debug)]
pub struct ParsedText {
    pub slots: usize,
    pub constant: Option<Vec<String>>,
}

#[derive(Clone, Debug)]
pub struct Receiver {
    pub ty: TypeName,
    pub steps: Vec<Step>,
    pub parsed_text: Option<ParsedText>,
    pub constructor: Option<(usize, Option<TypeName>)>,
    pub same_impl: Option<usize>,
}

impl Receiver {
    pub fn typed(ty: TypeName) -> Self {
        Self {
            ty,
            steps: vec![],
            parsed_text: None,
            constructor: None,
            same_impl: None,
        }
    }

    pub fn then(mut self, step: Step) -> Option<Self> {
        // Bound both long expressions and repeated let x = x.next() chains.
        if self.steps.len() >= 32 {
            return None;
        }
        self.steps.push(step);
        Some(self)
    }
}

// None hides a callable even if the binding has no known receiver type.
pub type Locals = BTreeMap<String, Option<Receiver>>;

pub fn ident(i: &syn::Ident) -> String {
    i.to_string().trim_start_matches("r#").into()
}

pub fn mutable(pat: &Pat) -> bool {
    match pat {
        Pat::Type(t) => mutable(&t.pat),
        Pat::Ident(p) => p.mutability.is_some(),
        _ => false,
    }
}

pub fn success(pat: &Pat, source: Option<Receiver>, block: usize) -> Option<(String, Receiver)> {
    let Pat::TupleStruct(p) = pat else {
        return None;
    };
    let variant = ident(p.path.get_ident()?);
    if p.elems.len() != 1 || !matches!(variant.as_str(), "Some" | "Ok") {
        return None;
    }
    let Pat::Ident(id) = p.elems.first()? else {
        return None;
    };
    if id.by_ref.is_some() || id.subpat.is_some() {
        return None;
    }
    Some((
        ident(&id.ident),
        source?
            .then(Step::Success(Some((
                variant,
                block,
                id.mutability.is_some(),
            ))))?
            .then(Step::Bind(id.mutability.is_some()))?,
    ))
}

pub fn variable(pat: &Pat) -> Option<String> {
    match pat {
        Pat::Ident(p) if p.subpat.is_none() => Some(ident(&p.ident)),
        Pat::Type(t) => variable(&t.pat),
        _ => None,
    }
}

pub fn string_reference(ty: &Type) -> bool {
    matches!(ty,Type::Reference(r) if r.mutability.is_none() &&
        matches!(&*r.elem,Type::Path(p) if p.qself.is_none() && p.path.is_ident("str")))
}

/// A type hole alone is not evidence. Accept the narrow, checked shape
/// let value: Local<_> = string.parse()?; and verify the impl after linking.
pub fn text_input(
    ty: &Type,
    init: &Expr,
    scope: &[String],
    bound: &BTreeSet<String>,
    locals: &Locals,
) -> Option<ParsedText> {
    let Type::Path(ty) = ty else {
        return None;
    };
    let syn::PathArguments::AngleBracketed(args) = &ty.path.segments.last()?.arguments else {
        return None;
    };
    if args.args.is_empty()
        || !args
            .args
            .iter()
            .all(|arg| matches!(arg, syn::GenericArgument::Type(Type::Infer(_))))
    {
        return None;
    }
    let Expr::Try(t) = init else {
        return None;
    };
    let Expr::MethodCall(m) = t.expr.as_ref() else {
        return None;
    };
    if m.method != "parse" || m.turbofish.is_some() || !m.args.is_empty() || !m.attrs.is_empty() {
        return None;
    }
    let constant = match m.receiver.as_ref() {
        Expr::Lit(l) if matches!(l.lit, syn::Lit::Str(_)) => None,
        Expr::Path(p) if p.qself.is_none() => {
            let id = ident(p.path.get_ident()?);
            // A parameter spelled &str can name a user-defined alias.
            // Require a known literal constant and reject local shadows.
            if locals.contains_key(&id) || bound.contains(&id) {
                return None;
            }
            let mut key = scope.to_vec();
            key.push(id);
            Some(key)
        }
        _ => return None,
    };
    Some(ParsedText {
        slots: args.args.len(),
        constant,
    })
}

/// Only an unconstrained implementation over distinct type parameters
/// applies independently of the concrete arguments at the call site.
pub fn uniform(item: &syn::ItemImpl) -> bool {
    let syn::Type::Path(p) = item.self_ty.as_ref() else {
        return false;
    };
    let Some(last) = p.path.segments.last() else {
        return false;
    };
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    if item.generics.where_clause.is_some()
        || item.generics.params.is_empty()
        || item.generics.params.len() != args.args.len()
    {
        return false;
    }
    let mut names = BTreeSet::new();
    for parameter in &item.generics.params {
        let syn::GenericParam::Type(ty) = parameter else {
            return false;
        };
        if !ty.bounds.is_empty() || ty.default.is_some() || !ty.attrs.is_empty() {
            return false;
        }
        names.insert(ident(&ty.ident));
    }
    args.args.iter().all(|arg| {
        let syn::GenericArgument::Type(Type::Path(ty)) = arg else {
            return false;
        };
        ty.qself.is_none()
            && ty
                .path
                .get_ident()
                .is_some_and(|id| names.remove(&ident(id)))
    }) && names.is_empty()
}

pub struct Scope<'a> {
    pub path: &'a [String],
    pub block: usize,
    pub generics: &'a BTreeSet<String>,
}

impl Scope<'_> {
    pub fn path(&self, path: &syn::Path) -> Option<TypeName> {
        let segments: Vec<_> = path.segments.iter().map(|s| ident(&s.ident)).collect();
        let absolute = path.leading_colon.is_some();
        if !absolute && (segments.first()? == "Self" || self.generics.contains(segments.first()?)) {
            return None;
        }
        let arguments = match &path.segments.last()?.arguments {
            syn::PathArguments::None => Some(vec![]),
            syn::PathArguments::AngleBracketed(args) => args
                .args
                .iter()
                .map(|arg| {
                    let syn::GenericArgument::Type(Type::Path(p)) = arg else {
                        return None;
                    };
                    if p.qself.is_some() || !p.path.segments.iter().all(|s| s.arguments.is_empty())
                    {
                        return None;
                    }
                    self.path(&p.path)
                })
                .collect(),
            _ => None,
        };
        let first_only = match &path.segments.last()?.arguments {
            syn::PathArguments::AngleBracketed(args) if arguments.is_none() => {
                match args.args.first() {
                    Some(syn::GenericArgument::Type(t)) => self.ty(t).map(Box::new),
                    _ => None,
                }
            }
            _ => None,
        };
        Some(TypeName {
            first_only,
            arguments,
            segments,
            absolute,
            scope: self.path.to_vec(),
            block: self.block,
            borrow: Borrow::Owned,
        })
    }

    pub fn ty(&self, ty: &Type) -> Option<TypeName> {
        match ty {
            Type::Reference(r) => {
                let mut ty = self.ty(&r.elem)?;
                ty.borrow = if r.mutability.is_some() && ty.borrow != Borrow::Shared {
                    Borrow::Mutable
                } else {
                    Borrow::Shared
                };
                Some(ty)
            }
            Type::Paren(p) => self.ty(&p.elem),
            Type::Group(g) => self.ty(&g.elem),
            Type::Path(p) if p.qself.is_none() => self.path(&p.path),
            _ => None,
        }
    }

    pub fn receiver(&self, expr: &Expr, locals: &Locals) -> Option<Receiver> {
        match expr {
            Expr::Path(p) if p.qself.is_none() => locals.get(&ident(p.path.get_ident()?))?.clone(),
            Expr::Try(t) => self.receiver(&t.expr, locals)?.then(Step::Success(None)),
            Expr::Unary(u) if matches!(u.op, syn::UnOp::Deref(_)) => {
                self.receiver(&u.expr, locals)?.then(Step::Deref)
            }
            Expr::Reference(r) => {
                self.receiver(&r.expr, locals)?
                    .then(Step::Borrow(if r.mutability.is_some() {
                        Borrow::Mutable
                    } else {
                        Borrow::Shared
                    }))
            }
            Expr::Paren(p) => self.receiver(&p.expr, locals),
            Expr::Group(g) => self.receiver(&g.expr, locals),
            Expr::Struct(s) if s.qself.is_none() => Some(Receiver::typed(self.path(&s.path)?)),
            Expr::Field(f) => self
                .receiver(&f.base, locals)?
                .then(Step::Field(match &f.member {
                    syn::Member::Named(n) => ident(n),
                    syn::Member::Unnamed(n) => n.index.to_string(),
                })),
            Expr::MethodCall(m) if m.attrs.is_empty() => self
                .receiver(&m.receiver, locals)?
                .then(Step::Method(ident(&m.method), m.args.len())),
            Expr::Call(c) => {
                let Expr::Path(p) = c.func.as_ref() else {
                    return None;
                };
                if p.qself.is_some()
                    || p.path
                        .get_ident()
                        .is_some_and(|id| locals.contains_key(&ident(id)))
                {
                    return None;
                }
                // A function named like a type is not enough. The global
                // resolver still has to verify a tuple constructor or an
                // accessible function with a known return type.
                let mut owner = Receiver::typed(self.path(&p.path)?);
                let mut prefix = p.path.clone();
                prefix.segments.pop();
                prefix.segments.pop_punct();
                owner.constructor = Some((c.args.len(), self.path(&prefix)));
                Some(owner)
            }
            _ => None,
        }
    }
}

/// Small, explicit set of inherent standard library APIs. These never
/// introduce dependencies between project files.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Standard {
    AtomicBool,
    Mutex,
    Condvar,
    Option,
    Result,
    Vec,
    String,
    Map,
    Set,
    OrderedMap,
    OrderedSet,
}

impl Standard {
    pub fn path(path: &str) -> Option<Self> {
        Some(match path {
            "std::sync::atomic::AtomicBool" | "core::sync::atomic::AtomicBool" => Self::AtomicBool,
            "std::sync::Mutex" => Self::Mutex,
            "std::sync::Condvar" => Self::Condvar,
            "Option" | "std::option::Option" | "core::option::Option" => Self::Option,
            "Result" | "std::result::Result" | "core::result::Result" => Self::Result,
            "Vec" | "std::vec::Vec" => Self::Vec,
            "String" | "std::string::String" => Self::String,
            "std::collections::HashMap" => Self::Map,
            "std::collections::BTreeMap" => Self::OrderedMap,
            "std::collections::HashSet" => Self::Set,
            "std::collections::BTreeSet" => Self::OrderedSet,
            _ => return None,
        })
    }

    pub fn constructs(self, name: &str, arity: usize) -> bool {
        matches!(
            (self, name, arity),
            (
                Self::Vec
                    | Self::String
                    | Self::Map
                    | Self::Set
                    | Self::OrderedMap
                    | Self::OrderedSet,
                "new",
                0
            ) | (
                Self::Vec | Self::String | Self::Map | Self::Set,
                "with_capacity",
                1
            )
        )
    }

    pub fn accepts(self, method: &str, arity: usize, borrow: Borrow, mutable: bool) -> bool {
        let family = match self {
            Self::OrderedMap => Self::Map,
            Self::OrderedSet => Self::Set,
            other => other,
        };
        match (family, method, arity) {
            (Self::AtomicBool, "load", 1)
            | (Self::AtomicBool, "store", 2)
            | (Self::Mutex, "lock" | "try_lock", 0)
            | (Self::Condvar, "notify_one" | "notify_all", 0)
            | (Self::Condvar, "wait", 1)
            | (Self::Vec | Self::String | Self::Map | Self::Set, "len" | "is_empty", 0)
            | (Self::Map, "get" | "contains_key", 1)
            | (Self::Set, "contains", 1)
            | (Self::Option, "is_some" | "is_none", 0)
            | (Self::Result, "is_ok" | "is_err", 0) => true,
            (Self::Option | Self::Result, "unwrap" | "unwrap_or_default", 0)
            | (Self::Option | Self::Result, "expect" | "unwrap_or" | "unwrap_or_else", 1) => {
                borrow == Borrow::Owned
            }
            (Self::Vec | Self::String, "push", 1)
            | (Self::String, "push_str", 1)
            | (Self::Map, "insert", 2)
            | (Self::Set, "insert", 1)
            | (Self::Vec | Self::String | Self::Map | Self::Set, "clear", 0) => {
                borrow == Borrow::Mutable || (borrow == Borrow::Owned && mutable)
            }
            _ => false,
        }
    }
}
