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
    pub arguments: Option<Vec<TypeName>>,
    pub absolute: bool,
    pub scope: Vec<String>,
    pub block: usize,
    pub borrow: Borrow,
}

#[derive(Clone, Debug)]
pub struct Receiver {
    pub ty: TypeName,
    pub field: Option<String>,
    pub constructor: Option<(usize, Option<TypeName>)>,
    pub same_impl: Option<usize>,
}

impl Receiver {
    pub fn typed(ty: TypeName) -> Self {
        Self {
            ty,
            field: None,
            constructor: None,
            same_impl: None,
        }
    }
}

pub type Locals = BTreeMap<String, Receiver>;

pub fn ident(i: &syn::Ident) -> String {
    i.to_string().trim_start_matches("r#").into()
}

pub fn variable(pat: &Pat) -> Option<String> {
    match pat {
        Pat::Ident(p) if p.subpat.is_none() => Some(ident(&p.ident)),
        Pat::Type(t) => variable(&t.pat),
        _ => None,
    }
}

pub struct Scope<'a> {
    pub path: &'a [String],
    pub block: usize,
    pub generics: &'a BTreeSet<String>,
}

impl Scope<'_> {
    fn path(&self, path: &syn::Path) -> Option<TypeName> {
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
        Some(TypeName {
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
            Expr::Path(p) if p.qself.is_none() => locals.get(&ident(p.path.get_ident()?)).cloned(),
            Expr::Reference(r) => {
                let mut owner = self.receiver(&r.expr, locals)?;
                owner.ty.borrow = if r.mutability.is_some() && owner.ty.borrow != Borrow::Shared {
                    Borrow::Mutable
                } else {
                    Borrow::Shared
                };
                Some(owner)
            }
            Expr::Paren(p) => self.receiver(&p.expr, locals),
            Expr::Group(g) => self.receiver(&g.expr, locals),
            Expr::Struct(s) if s.qself.is_none() => Some(Receiver::typed(self.path(&s.path)?)),
            Expr::Field(f) => {
                let mut owner = self.receiver(&f.base, locals)?;
                if owner.field.is_some() {
                    return None;
                }
                owner.field = Some(match &f.member {
                    syn::Member::Named(n) => ident(n),
                    syn::Member::Unnamed(n) => n.index.to_string(),
                });
                owner.same_impl = None;
                Some(owner)
            }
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
                // inherent associated function returning Self.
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
