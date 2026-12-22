//! Receiver evidence is captured at the binding site. The type name is
//! resolved against the module and block where it was written, not the call.
use super::{macro_args::Policy, standard::Standard};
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
    pub intrinsic: Option<Standard>,
    pub dynamic: bool,
    pub impl_bound: bool,
    pub second_only: Option<Box<TypeName>>,
    pub layered: bool,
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
pub enum Selector {
    Literal,
    Variable(Box<TypeName>),
    Proven(Box<Receiver>),
    Range,
}

impl Selector {
    fn scalar(scope: &Scope<'_>, expr: &Expr, locals: &Locals) -> Option<Self> {
        match expr {
            Expr::Lit(x) if matches!(&x.lit,syn::Lit::Int(n) if matches!(n.suffix(),""|"usize")) => {
                Some(Self::Literal)
            }
            Expr::Path(p) if p.qself.is_none() => {
                let v = locals.get(&ident(p.path.get_ident()?))?.as_ref()?;
                if matches!(
                    v.steps.as_slice(),
                    [.., Step::TupleSlot(0, 2, _), Step::Bind(_)]
                ) {
                    return Some(Self::Proven(Box::new(v.clone())));
                }
                if v.constructor.is_some()
                    || v.ty.borrow != Borrow::Owned
                    || v.ty.segments != ["usize"]
                    || !v.steps.iter().all(|s| matches!(s, Step::Bind(_)))
                {
                    return None;
                }
                Some(Self::Variable(Box::new(v.ty.clone())))
            }
            Expr::Field(f) if f.attrs.is_empty() => {
                let syn::Member::Named(member) = &f.member else {
                    return None;
                };
                let index = scope
                    .receiver(&f.base, locals)?
                    .then(Step::IndexField(ident(member)))?;
                Some(Self::Proven(Box::new(index)))
            }
            Expr::Paren(p) => Self::scalar(scope, &p.expr, locals),
            _ => None,
        }
    }

    fn index(scope: &Scope<'_>, expr: &Expr, locals: &Locals) -> Option<Self> {
        if let Expr::Range(r) = expr {
            return r
                .start
                .iter()
                .chain(r.end.iter())
                .all(|e| matches!(Self::scalar(scope, e, locals), Some(Self::Literal)))
                .then_some(Self::Range);
        }
        Self::scalar(scope, expr, locals)
    }
}

#[derive(Clone, Debug)]
pub enum Step {
    Index(Selector),
    IndexField(String),
    NumericCast,
    FloatNeg,
    FloatBinary(Box<Receiver>),
    IntegerRange,
    Variant {
        owner: Box<TypeName>,
        name: String,
        index: usize,
        len: usize,
        mutable: bool,
    },
    FoldSeed(Box<Receiver>, usize),
    ClosureItem(String, usize),
    Field(String),
    PatternField(Box<TypeName>, String),
    IterationBound(Box<TypeName>),
    TupleSlot(usize, usize, bool),
    SelfFactory(String, usize),
    Bind(bool),
    SharedBinding,
    Deref,
    IterItem,
    Success(Option<(String, usize, bool)>),
    Method(String, usize, usize, Option<Selector>),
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
    nested_steps: usize,
    pub parsed_text: Option<ParsedText>,
    pub named_value: bool,
    pub constructor: Option<(usize, Option<TypeName>)>,
    pub same_impl: Option<usize>,
}

impl Receiver {
    pub fn typed(ty: TypeName) -> Self {
        Self {
            ty,
            steps: vec![],
            nested_steps: 0,
            parsed_text: None,
            named_value: false,
            constructor: None,
            same_impl: None,
        }
    }

    pub fn then(mut self, step: Step) -> Option<Self> {
        // Bound both long expressions and repeated let x = x.next() chains.
        // Count nested operands as well. A chain of let x = x + x must
        // never grow an exponential receiver tree.
        if let Step::FloatBinary(rhs)
        | Step::FoldSeed(rhs, _)
        | Step::Index(Selector::Proven(rhs))
        | Step::Method(_, _, _, Some(Selector::Proven(rhs))) = &step
        {
            self.nested_steps += 1 + rhs.steps.len() + rhs.nested_steps;
        }
        if self.steps.len() + self.nested_steps >= 32 {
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

pub fn iteration_bindings(
    scope: &Scope<'_>,
    pat: &Pat,
    source: Receiver,
) -> Vec<(String, Receiver)> {
    if let Pat::Ident(id) = pat {
        if id.by_ref.is_none() && id.subpat.is_none() && id.attrs.is_empty() {
            return source
                .then(Step::Bind(mutable(pat)))
                .map(|v| (ident(&id.ident), v))
                .into_iter()
                .collect();
        }
    }
    if let Pat::Struct(record) = pat {
        if record.qself.is_some() || !record.attrs.is_empty() {
            return vec![];
        }
        let Some(owner) = scope.path(&record.path) else {
            return vec![];
        };
        return record
            .fields
            .iter()
            .filter_map(|field| {
                let syn::Member::Named(member) = &field.member else {
                    return None;
                };
                if !field.attrs.is_empty()
                    || !matches!(&*field.pat,Pat::Ident(p) if p.attrs.is_empty())
                {
                    return None;
                }
                let key = variable(&field.pat)?;
                let value = source
                    .clone()
                    .then(Step::PatternField(Box::new(owner.clone()), ident(member)))?
                    .then(Step::Bind(mutable(&field.pat)))?;
                Some((key, value))
            })
            .collect();
    }
    tuple_bindings(pat, source)
}

pub fn tuple_bindings(pat: &Pat, source: Receiver) -> Vec<(String, Receiver)> {
    let Pat::Tuple(tuple) = pat else {
        return vec![];
    };
    if !tuple.attrs.is_empty() || tuple.elems.iter().any(|slot| {
        !matches!(slot, Pat::Wild(w) if w.attrs.is_empty())
        && !matches!(slot, Pat::Ident(i) if i.attrs.is_empty() && i.by_ref.is_none() && i.subpat.is_none())
        && !matches!(slot, Pat::Tuple(_))
    }) {
        return vec![];
    }
    let mut bindings = Vec::new();
    for (index, slot) in tuple.elems.iter().enumerate() {
        let Some(value) =
            source
                .clone()
                .then(Step::TupleSlot(index, tuple.elems.len(), mutable(slot)))
        else {
            continue;
        };
        if let Some(binding) = variable(slot) {
            if let Some(bound) = value.then(Step::Bind(mutable(slot))) {
                bindings.push((binding, bound));
            }
        } else if matches!(slot, Pat::Tuple(_)) {
            bindings.extend(tuple_bindings(slot, value));
        }
    }
    bindings
}

pub fn variable(pat: &Pat) -> Option<String> {
    match pat {
        Pat::Ident(p) if p.by_ref.is_none() && p.subpat.is_none() => Some(ident(&p.ident)),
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

/// Only an exact first argument of Self can refer to the current nominal.
/// A named parameter, an associated type and a nested expression are distinct.
pub fn first_is_self(ty: &Type) -> bool {
    let Type::Path(path) = ty else {
        return false;
    };
    let Some(last) = path.path.segments.last() else {
        return false;
    };
    let syn::PathArguments::AngleBracketed(args) = &last.arguments else {
        return false;
    };
    matches!(args.args.first(),Some(syn::GenericArgument::Type(Type::Path(t)))
        if t.qself.is_none() && t.path.is_ident("Self"))
}

/// A raw pointer blanket impl must cover every sized pointee.
pub fn uniform_pointer(item: &syn::ItemImpl) -> bool {
    let Type::Ptr(ptr) = &*item.self_ty else {
        return false;
    };
    let Some(t) = item.generics.type_params().next() else {
        return false;
    };
    item.generics.params.len() == 1
        && item.generics.where_clause.is_none()
        && t.bounds.is_empty()
        && t.attrs.is_empty()
        && t.default.is_none()
        && matches!(&*ptr.elem,Type::Path(p) if p.qself.is_none() && p.path.is_ident(&t.ident))
}

/// Only an unconstrained implementation over distinct type or lifetime parameters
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
    if item
        .generics
        .params
        .iter()
        .all(|p| matches!(p, syn::GenericParam::Lifetime(_)))
    {
        let mut lifetimes = BTreeSet::new();
        for p in item.generics.lifetimes() {
            if !p.bounds.is_empty()
                || !p.attrs.is_empty()
                || matches!(p.lifetime.ident.to_string().as_str(), "static" | "_")
            {
                return false;
            }
            lifetimes.insert(ident(&p.lifetime.ident));
        }
        return args.args.iter().all(|arg| {
            let syn::GenericArgument::Lifetime(lifetime) = arg else {
                return false;
            };
            lifetimes.remove(&ident(&lifetime.ident))
        }) && lifetimes.is_empty();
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
    pub implementation: Option<&'a (TypeName, usize)>,
    pub path: &'a [String],
    pub block: usize,
    pub generics: &'a BTreeSet<String>,
    pub macros: Option<(&'a Policy, bool)>,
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
        // A complex key or an elided lifetime must not hide a
        // separately known value type, e.g. HashMap<&str, Row>.
        let partial = |position| {
            let syn::PathArguments::AngleBracketed(args) = &path.segments.last()?.arguments else {
                return None;
            };
            if arguments.is_some() {
                return None;
            }
            match args
                .args
                .iter()
                .filter(|a| !matches!(a, syn::GenericArgument::Lifetime(_)))
                .nth(position)
            {
                Some(syn::GenericArgument::Type(t)) => self.ty(t).map(Box::new),
                _ => None,
            }
        };
        let first_only = partial(0);
        let second_only = partial(1);
        Some(TypeName {
            dynamic: false,
            impl_bound: false,
            second_only,
            layered: false,
            intrinsic: None,
            first_only,
            arguments,
            segments,
            absolute,
            scope: self.path.to_vec(),
            block: self.block,
            borrow: Borrow::Owned,
        })
    }

    // These forms denote built-in types regardless of imports or aliases.
    fn builtin(&self, kind: Standard, borrow: Borrow, element: Option<&Type>) -> TypeName {
        TypeName {
            layered: false,
            dynamic: false,
            impl_bound: false,
            second_only: None,
            intrinsic: Some(kind),
            first_only: element.and_then(|t| self.ty(t)).map(Box::new),
            arguments: None,
            segments: vec![],
            absolute: false,
            scope: self.path.to_vec(),
            block: self.block,
            borrow,
        }
    }

    // Only a bare T in exactly one slot can be substituted directly.
    // The sibling still belongs to the alias declaration's namespace.
    pub fn pair_alias(&self, alias: &syn::ItemType) -> Option<(usize, TypeName)> {
        let param = alias.generics.type_params().next()?;
        if param.default.is_some()
            || !param.attrs.is_empty()
            || alias.generics.where_clause.is_some()
        {
            return None;
        }
        let pair = match alias.ty.as_ref() {
            Type::Tuple(pair) => pair,
            Type::Path(path) if path.qself.is_none() => {
                let syn::PathArguments::AngleBracketed(args) =
                    &path.path.segments.last()?.arguments
                else {
                    return None;
                };
                let syn::GenericArgument::Type(Type::Tuple(pair)) = args.args.first()? else {
                    return None;
                };
                pair
            }
            _ => return None,
        };
        if pair.elems.len() != 2 {
            return None;
        }
        let slot = pair.elems.iter().position(
            |t| matches!(t,Type::Path(p) if p.qself.is_none() && p.path.is_ident(&param.ident)),
        )?;
        Some((slot, self.ty(&pair.elems[1 - slot])?))
    }

    pub fn pattern_bindings(&self, pat: &Pat, source: Option<Receiver>) -> Vec<(String, Receiver)> {
        let (Pat::TupleStruct(p), Some(source)) = (pat, source) else {
            return vec![];
        };
        if p.qself.is_some()
            || !p.attrs.is_empty()
            || !p.path.segments.iter().all(|s| s.arguments.is_none())
        {
            return vec![];
        }
        let mut path = p.path.clone();
        let Some(last) = path.segments.pop() else {
            return vec![];
        };
        let name = ident(&last.into_value().ident);
        path.segments.pop_punct();
        if path.segments.is_empty() {
            if !matches!(name.as_str(), "Some" | "Ok")
                || p.elems.len() != 1
                || p.path.leading_colon.is_some()
            {
                return vec![];
            }
            let slot = &p.elems[0];
            let Some(value) = source.then(Step::Success(Some((name, self.block, mutable(slot)))))
            else {
                return vec![];
            };
            if let Pat::Ident(id) = slot {
                if id.by_ref.is_some()
                    && id.mutability.is_none()
                    && id.subpat.is_none()
                    && id.attrs.is_empty()
                {
                    return value
                        .then(Step::SharedBinding)
                        .map(|v| (ident(&id.ident), v))
                        .into_iter()
                        .collect();
                }
            }
            return iteration_bindings(self, slot, value);
        }
        // A rest pattern or a conditional field can change positional indices.
        if p.elems.iter().any(|slot| match slot {
            Pat::Wild(w) => !w.attrs.is_empty(),
            Pat::Ident(i) => !i.attrs.is_empty() || i.by_ref.is_some() || i.subpat.is_some(),
            _ => true,
        }) {
            return vec![];
        }
        let owner = if path.is_ident("Self") {
            self.implementation.map(|(ty, _)| ty.clone())
        } else {
            self.path(&path)
        };
        let Some(owner) = owner else { return vec![] };
        p.elems
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| {
                let binding = variable(slot)?;
                let writable = mutable(slot);
                let value = source
                    .clone()
                    .then(Step::Variant {
                        owner: Box::new(owner.clone()),
                        name: name.clone(),
                        index,
                        len: p.elems.len(),
                        mutable: writable,
                    })?
                    .then(Step::Bind(writable))?;
                Some((binding, value))
            })
            .collect()
    }

    // Retain the associated item only for a single explicit contract.
    // The linker must still prove that it denotes the standard IntoIterator.
    pub fn iteration_parameter(&self, ty: &Type, sig: &syn::Signature) -> Option<Receiver> {
        let bounds = match ty {
            Type::ImplTrait(t) => &t.bounds,
            Type::Path(p) if p.qself.is_none() => {
                let id = p.path.get_ident()?;
                let param = sig.generics.type_params().find(|t| t.ident == *id)?;
                let mut clauses = sig.generics.where_clause.iter()
                    .flat_map(|w| &w.predicates).filter_map(|pred| match pred {
                        syn::WherePredicate::Type(t) if t.lifetimes.is_none() &&
                            matches!(&t.bounded_ty,Type::Path(t) if t.qself.is_none() && t.path.is_ident(id)) => Some(&t.bounds),
                        _ => None,
                    });
                let bounds = if param.bounds.is_empty() {
                    clauses.next()?
                } else {
                    &param.bounds
                };
                if clauses.next().is_some() || !param.attrs.is_empty() {
                    return None;
                }
                bounds
            }
            _ => return None,
        };
        let syn::TypeParamBound::Trait(bound) = bounds.first()? else {
            return None;
        };
        if bounds.len() != 1
            || bound.lifetimes.is_some()
            || !matches!(bound.modifier, syn::TraitBoundModifier::None)
        {
            return None;
        }
        let syn::PathArguments::AngleBracketed(args) = &bound.path.segments.last()?.arguments
        else {
            return None;
        };
        let syn::GenericArgument::AssocType(assoc) = args.args.first()? else {
            return None;
        };
        if args.args.len() != 1 || assoc.ident != "Item" || assoc.generics.is_some() {
            return None;
        }
        let item = self.builtin(Standard::BoundItems, Borrow::Owned, Some(&assoc.ty));
        item.first_only.as_ref()?;
        Receiver::typed(item).then(Step::IterationBound(Box::new(self.path(&bound.path)?)))
    }

    pub fn ty(&self, ty: &Type) -> Option<TypeName> {
        match ty {
            Type::Reference(r) => {
                let mut ty = self.ty(&r.elem)?;
                ty.layered |= ty.borrow != Borrow::Owned;
                ty.borrow = if r.mutability.is_some() && ty.borrow != Borrow::Shared {
                    Borrow::Mutable
                } else {
                    Borrow::Shared
                };
                Some(ty)
            }
            Type::Tuple(t) if !t.elems.is_empty() => {
                let mut out = self.builtin(Standard::Tuple, Borrow::Owned, None);
                out.arguments = Some(
                    t.elems
                        .iter()
                        .map(|elem| self.ty(elem))
                        .collect::<Option<_>>()?,
                );
                Some(out)
            }
            Type::Ptr(p) => Some(self.builtin(
                if p.mutability.is_some() {
                    Standard::MutPtr
                } else {
                    Standard::ConstPtr
                },
                Borrow::Owned,
                Some(&p.elem),
            )),
            Type::ImplTrait(t) if t.bounds.len() == 1 => {
                let syn::TypeParamBound::Trait(bound) = t.bounds.first()? else {
                    return None;
                };
                if bound.lifetimes.is_some()
                    || !matches!(bound.modifier, syn::TraitBoundModifier::None)
                {
                    return None;
                }
                let mut ty = self.path(&bound.path)?;
                ty.dynamic = true;
                ty.impl_bound = true;
                Some(ty)
            }
            Type::TraitObject(obj) if obj.dyn_token.is_some() && obj.bounds.len() == 1 => {
                let syn::TypeParamBound::Trait(bound) = obj.bounds.first()? else {
                    return None;
                };
                if bound.lifetimes.is_some()
                    || !bound.path.segments.iter().all(|s| s.arguments.is_none())
                {
                    return None;
                }
                let mut ty = self.path(&bound.path)?;
                ty.dynamic = true;
                Some(ty)
            }
            Type::Slice(s) => Some(self.builtin(Standard::Slice, Borrow::Owned, Some(&s.elem))),
            Type::Array(a) => Some(self.builtin(Standard::Slice, Borrow::Owned, Some(&a.elem))),
            Type::Paren(p) => self.ty(&p.elem),
            Type::Group(g) => self.ty(&g.elem),
            Type::Path(p) if p.qself.is_none() => self.path(&p.path),
            _ => None,
        }
    }

    pub fn receiver(&self, expr: &Expr, locals: &Locals) -> Option<Receiver> {
        match expr {
            Expr::Path(p) if p.qself.is_none() => {
                if let Some(id) = p.path.get_ident() {
                    if let Some(value) = locals.get(&ident(id)) {
                        return value.clone();
                    }
                }
                let mut value = Receiver::typed(self.path(&p.path)?);
                value.named_value = true;
                Some(value)
            }
            Expr::Macro(m) if m.attrs.is_empty() => {
                let kind = match ident(&m.mac.path.segments.last()?.ident).as_str() {
                    "format" => Standard::String,
                    "vec" => Standard::Vec,
                    _ => return None,
                };
                let (policy, glob) = self.macros?;
                policy.arguments(&m.mac, self.path, glob)?;
                Some(Receiver::typed(self.builtin(kind, Borrow::Owned, None)))
            }
            Expr::Index(i) if i.attrs.is_empty() => self
                .receiver(&i.expr, locals)?
                .then(Step::Index(Selector::index(self, &i.index, locals)?)),
            Expr::Binary(bin)
                if bin.attrs.is_empty()
                    && matches!(
                        bin.op,
                        syn::BinOp::Add(_)
                            | syn::BinOp::Sub(_)
                            | syn::BinOp::Mul(_)
                            | syn::BinOp::Div(_)
                            | syn::BinOp::Rem(_)
                    ) =>
            {
                self.receiver(&bin.left, locals)?
                    .then(Step::FloatBinary(Box::new(
                        self.receiver(&bin.right, locals)?,
                    )))
            }
            Expr::Unary(u) if u.attrs.is_empty() && matches!(u.op, syn::UnOp::Neg(_)) => {
                self.receiver(&u.expr, locals)?.then(Step::FloatNeg)
            }
            Expr::Range(r)
                if r.attrs.is_empty()
                    && matches!(r.limits, syn::RangeLimits::HalfOpen(_))
                    && matches!(r.start.as_deref(),Some(Expr::Lit(syn::ExprLit{lit:syn::Lit::Int(n),..})) if n.suffix().is_empty()) =>
            {
                self.receiver(r.end.as_deref()?, locals)?
                    .then(Step::IntegerRange)
            }
            Expr::Cast(c) if c.attrs.is_empty() => {
                Receiver::typed(self.ty(&c.ty)?).then(Step::NumericCast)
            }
            Expr::Lit(l) => {
                let (kind, borrow) = match &l.lit {
                    syn::Lit::Str(_) => (Standard::Text, Borrow::Shared),
                    syn::Lit::ByteStr(_) => (Standard::Slice, Borrow::Shared),
                    syn::Lit::Float(n) => (
                        match n.suffix() {
                            "f32" => Standard::Float32,
                            "f64" => Standard::Float,
                            "" => Standard::FloatLiteral,
                            _ => return None,
                        },
                        Borrow::Owned,
                    ),
                    syn::Lit::Int(n) => {
                        let kind @ (Standard::Integer | Standard::SignedInteger) =
                            Standard::path(n.suffix())?
                        else {
                            return None;
                        };
                        (kind, Borrow::Owned)
                    }
                    _ => return None,
                };
                Some(Receiver::typed(self.builtin(kind, borrow, None)))
            }
            Expr::Array(_) | Expr::Repeat(_) => Some(Receiver::typed(self.builtin(
                Standard::Slice,
                Borrow::Owned,
                None,
            ))),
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
            Expr::MethodCall(m) if m.attrs.is_empty() => {
                self.receiver(&m.receiver, locals)?.then(Step::Method(
                    ident(&m.method),
                    m.args.len(),
                    self.block,
                    if m.method == "get" && m.args.len() == 1 {
                        Selector::scalar(self, m.args.first()?, locals)
                    } else {
                        None
                    },
                ))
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
                if p.path.leading_colon.is_none()
                    && p.path.segments.len() == 2
                    && p.path.segments[0].ident == "Self"
                    && p.path.segments.iter().all(|s| s.arguments.is_none())
                {
                    let (owner, id) = self.implementation?;
                    let mut receiver = Receiver::typed(owner.clone());
                    receiver.same_impl = Some(*id);
                    return receiver.then(Step::SelfFactory(
                        ident(&p.path.segments[1].ident),
                        c.args.len(),
                    ));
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

pub fn single_bound(item: &syn::ItemImpl) -> Option<&syn::Path> {
    if item.generics.where_clause.is_some() || item.generics.params.len() != 1 {
        return None;
    }
    let param = item.generics.type_params().next()?;
    if !param.attrs.is_empty() || param.bounds.len() != 1 || param.default.is_some() {
        return None;
    }
    let syn::TypeParamBound::Trait(bound) = param.bounds.first()? else {
        return None;
    };
    if bound.lifetimes.is_some()
        || !matches!(bound.modifier, syn::TraitBoundModifier::None)
        || !bound.path.segments.iter().all(|s| s.arguments.is_none())
    {
        return None;
    }
    let Type::Path(p) = item.self_ty.as_ref() else {
        return None;
    };
    let syn::PathArguments::AngleBracketed(args) = &p.path.segments.last()?.arguments else {
        return None;
    };
    (p.qself.is_none() && args.args.len()==1 && matches!(args.args.first(),Some(syn::GenericArgument::Type(Type::Path(t))) if t.qself.is_none() && t.path.is_ident(&param.ident))).then_some(&bound.path)
}
