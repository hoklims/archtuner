//! Syntactic inputs of selected standard macros. No expansion or code execution.
use std::collections::BTreeSet;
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
    pub shadowed_crates: BTreeSet<String>,
    pub no_implicit: bool,
    pub no_std: bool,
    pub legacy: bool,
    pub wildcards: BTreeSet<Vec<String>>,
}

#[derive(Default)]
pub struct Arguments {
    pub values: Vec<Expr>,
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

pub fn candidate(m: &Macro) -> bool {
    m.path
        .segments
        .last()
        .is_some_and(|s| standard(&s.ident.to_string()))
}

impl Policy {
    pub fn arguments(&self, m: &Macro, scope: &[String], block_glob: bool) -> Option<Arguments> {
        let id = m.path.segments.last()?.ident.to_string();
        if !standard(&id) {
            return None;
        }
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
                && !self.hidden.contains(&id)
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
        let args = read(&id, m)?;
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
    })
}
