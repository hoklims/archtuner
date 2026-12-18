//! Syntactic inputs of selected standard macros. No expansion or code execution.
use std::collections::{BTreeMap, BTreeSet};
use syn::{
    parse::{ParseStream, Parser},
    punctuated::Punctuated,
    visit::Visit,
    Expr, Macro, Pat, Token,
};

/// Recomputed from the active target when a cached file is reused.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    pub hidden: BTreeSet<String>,
    pub forwarders: BTreeMap<String, String>,
    pub binders: BTreeSet<String>,
    pub shadowed_crates: BTreeSet<String>,
    pub no_implicit: bool,
    pub no_std: bool,
    pub legacy: bool,
    pub wildcards: BTreeSet<Vec<String>>,
}

#[derive(Default)]
pub struct Arguments {
    pub values: Vec<Expr>,
    pub forwarded: Option<String>,
    pub pattern: Option<(Pat, Option<Expr>)>,
}

pub fn standard(id: &str) -> bool {
    matches!(
        id,
        "vec"
            | "assert"
            | "assert_eq"
            | "assert_ne"
            | "debug_assert"
            | "debug_assert_eq"
            | "debug_assert_ne"
            | "format"
            | "format_args"
            | "write"
            | "writeln"
            | "print"
            | "println"
            | "eprint"
            | "eprintln"
            | "dbg"
            | "unreachable"
            | "todo"
            | "unimplemented"
            | "panic"
            | "matches"
    )
}

// A local wrapper may pass a caller's identifier to a second macro.
// This is a conservative veto only. No expansion is attempted.
pub fn delegates(tokens: proc_macro2::TokenStream) -> BTreeSet<String> {
    use proc_macro2::TokenTree;
    let mut names = BTreeSet::new();
    let mut tokens = tokens.into_iter().peekable();
    while let Some(t) = tokens.next() {
        match t {
            TokenTree::Group(g) => names.extend(delegates(g.stream())),
            TokenTree::Ident(id) if matches!(tokens.peek(),Some(TokenTree::Punct(p)) if p.as_char()=='!') =>
            {
                names.insert(id.to_string().trim_start_matches("r#").to_owned());
            }
            _ => {}
        }
    }
    names
}

// An explicit caller-supplied pattern in a local statement macro
// can replace a binding. Hygienic let names cannot do that.
pub fn binds_pattern(tokens: proc_macro2::TokenStream) -> bool {
    use proc_macro2::TokenTree;
    let mut pattern = false;
    for token in tokens {
        match token {
            TokenTree::Ident(id) if id == "let" => pattern = true,
            TokenTree::Punct(p) if p.as_char() == '=' || p.as_char() == ';' => pattern = false,
            TokenTree::Punct(p) if pattern && p.as_char() == '$' => return true,
            TokenTree::Group(g)
                if binds_pattern(g.stream())
                    || (pattern && g.stream().to_string().contains('$')) =>
            {
                return true
            }
            _ => {}
        }
    }
    false
}

// Match the entire definition, including the use of each metavariable.
// A second arm, extra operation or repeated/reordered argument is opaque.
pub fn forwarder(item: &syn::ItemMacro) -> Option<syn::Ident> {
    if !item
        .attrs
        .iter()
        .any(|a| a.path().is_ident("macro_export") && matches!(a.meta, syn::Meta::Path(_)))
        || item
            .attrs
            .iter()
            .any(|a| !a.path().is_ident("macro_export") && !a.path().is_ident("doc"))
    {
        return None;
    }
    fn capture(input: ParseStream<'_>, kind: &str) -> syn::Result<syn::Ident> {
        input.parse::<Token![$]>()?;
        let id = input.parse::<syn::Ident>()?;
        input.parse::<Token![:]>()?;
        if input.parse::<syn::Ident>()? != kind {
            return Err(input.error("fragment kind"));
        }
        Ok(id)
    }
    (|input: ParseStream<'_>| {
        let matcher;
        syn::parenthesized!(matcher in input);
        let receiver = capture(&matcher, "expr")?;
        matcher.parse::<Token![,]>()?;
        let level = capture(&matcher, "expr")?;
        matcher.parse::<Token![,]>()?;
        matcher.parse::<Token![$]>()?;
        let repeated;
        syn::parenthesized!(repeated in matcher);
        let args = capture(&repeated, "tt")?;
        matcher.parse::<Token![*]>()?;
        if !matcher.is_empty()
            || !repeated.is_empty()
            || level == receiver
            || level == args
            || receiver == args
        {
            return Err(input.error("not a unique argument list"));
        }
        input.parse::<Token![=>]>()?;
        let outer;
        syn::braced!(outer in input);
        let body;
        syn::braced!(body in outer);
        body.parse::<Token![let]>()?;
        body.parse::<Token![_]>()?;
        body.parse::<Token![=]>()?;
        body.parse::<Token![$]>()?;
        if body.parse::<syn::Ident>()? != receiver {
            return Err(body.error("receiver"));
        }
        body.parse::<Token![.]>()?;
        let method = body.parse::<syn::Ident>()?;
        let call;
        syn::parenthesized!(call in body);
        let actual: proc_macro2::TokenStream = call.parse()?;
        let expected = quote::quote!($#level, &format!($( $#args )*));
        body.parse::<Token![;]>()?;
        input.parse::<Option<Token![;]>>()?;
        if !body.is_empty() || !outer.is_empty() || actual.to_string() != expected.to_string() {
            return Err(input.error("not a single forwarding call"));
        }
        Ok(method)
    })
    .parse2(item.mac.tokens.clone())
    .ok()
}

pub fn candidate(m: &Macro) -> bool {
    m.path.get_ident().is_some()
        || m.path
            .segments
            .last()
            .is_some_and(|s| standard(&s.ident.to_string()))
}

impl Policy {
    pub fn arguments(&self, m: &Macro, scope: &[String], block_glob: bool) -> Option<Arguments> {
        let id = m.path.segments.last()?.ident.to_string();
        let forwarded = if !standard(&id) {
            if !scope.is_empty()
                || m.path.get_ident().is_none()
                || self.no_std
                || self.legacy
                || self.hidden.contains("format")
            {
                return None;
            }
            Some(self.forwarders.get(&id)?.clone())
        } else {
            None
        };
        let std_only = matches!(
            id.as_str(),
            "vec" | "print" | "println" | "eprint" | "eprintln" | "format" | "dbg"
        );
        let absolute = m.path.leading_colon.is_some();
        let hidden_glob = block_glob || self.wildcards.contains(scope);
        match m.path.segments.len() {
            1 if !absolute
                && !self.no_implicit
                && !hidden_glob
                && (forwarded.is_some() || !self.hidden.contains(&id))
                && !(std_only && self.no_std) => {}
            2 => {
                let root = m.path.segments[0].ident.to_string();
                if self.shadowed_crates.contains(&root)
                    || !(root == "std" && !self.no_std || root == "core" && !std_only)
                    || (!absolute || self.legacy)
                        && (self.hidden.contains(&root) || hidden_glob || self.no_implicit)
                {
                    return None;
                }
            }
            _ => return None,
        }
        let mut args = read(&id, m)?;
        if let Some(method) = forwarded {
            if !matches!(
                args.values.get(2),
                Some(Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(_),
                    ..
                }))
            ) {
                return None;
            }
            args.forwarded = Some(method);
        }
        // Item declarations inside opaque token streams could change the
        // macro namespace used to classify this very invocation.
        struct Guard(bool);
        impl<'ast> Visit<'ast> for Guard {
            fn visit_item(&mut self, _: &'ast syn::Item) {
                self.0 = true;
            }
        }
        let mut guard = Guard(false);
        for value in &args.values {
            guard.visit_expr(value);
        }
        if let Some((_, Some(expr))) = &args.pattern {
            guard.visit_expr(expr);
        }
        (!guard.0).then_some(args)
    }
}

fn read(id: &str, m: &Macro) -> Option<Arguments> {
    if id == "matches" {
        return (|input: ParseStream<'_>| {
            let value = input.parse::<Expr>()?;
            input.parse::<Token![,]>()?;
            let pat = Pat::parse_multi_with_leading_vert(input)?;
            let guard = if input.peek(Token![if]) {
                input.parse::<Token![if]>()?;
                Some(input.parse::<Expr>()?)
            } else {
                None
            };
            input.parse::<Option<Token![,]>>()?;
            Ok(Arguments {
                values: vec![value],
                forwarded: None,
                pattern: Some((pat, guard)),
            })
        })
        .parse2(m.tokens.clone())
        .ok();
    }
    let list = Punctuated::<Expr, Token![,]>::parse_terminated.parse2(m.tokens.clone());
    let values: Vec<_> = match list {
        Ok(v) => v.into_iter().collect(),
        Err(_) if id == "vec" => (|input: ParseStream<'_>| {
            let value = input.parse::<Expr>()?;
            input.parse::<Token![;]>()?;
            Ok(vec![value, input.parse::<Expr>()?])
        })
        .parse2(m.tokens.clone())
        .ok()?,
        _ => return None,
    };
    let n = values.len();
    let needed = match id {
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" | "write" => 2,
        "assert" | "debug_assert" | "format" | "format_args" | "print" | "eprint" | "writeln" => 1,
        _ => 0,
    };
    if n < needed {
        return None;
    }
    let fmt = match id {
        "write" | "writeln" => Some(1),
        "format" | "format_args" | "print" | "println" | "eprint" | "eprintln" | "panic"
        | "todo" | "unreachable" | "unimplemented" => Some(0),
        "assert" | "debug_assert" => Some(1),
        "assert_eq" | "assert_ne" | "debug_assert_eq" | "debug_assert_ne" => Some(2),
        _ => None,
    };
    if let Some(first) = fmt.and_then(|i| values.get(i)) {
        if !matches!(
            first,
            Expr::Lit(syn::ExprLit {
                lit: syn::Lit::Str(_),
                ..
            })
        ) {
            return None;
        }
    }
    Some(Arguments {
        values,
        pattern: None,
        forwarded: None,
    })
}
