use super::{
    lex::{tokens, Lang, Token},
    scan::scan,
};
use std::collections::BTreeMap as Map;

pub(super) struct Import {
    pub kind: &'static str,
    pub line: usize,
    pub path: String,
    pub member: Option<String>,
    /// `import { type X } from`. The project settings decide whether it runs.
    pub inline_types: bool,
}
fn add(out: &mut Vec<Import>, line: usize, kind: &'static str, path: Option<&str>) {
    out.push(Import {
        kind,
        line,
        path: path.unwrap_or("").to_string(),
        member: None,
        inline_types: false,
    });
}
pub(super) fn word<'a>(v: &[Token<'a>], i: usize) -> &'a str {
    v.get(i).map_or("", |t| t.word())
}
pub(super) fn literal<'a>(v: &[Token<'a>], i: usize) -> Option<&'a str> {
    v.get(i)?.literal()
}
fn ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

/// `import type X from`, `import type { X } from`, `export type * from`…
/// A local name can also be `type`, as in `import type from` or `import type, {`.
pub(super) fn type_only(v: &[Token], i: usize) -> bool {
    word(v, i + 1) == "type"
        && match word(v, i + 2) {
            "," => false,
            "from" => word(v, i + 3) == "from",
            _ => true,
        }
}

/// `import { type A, type B as C } from`, where every name is a type.
fn inline_types(v: &[Token], i: usize) -> bool {
    if word(v, i + 1) != "{" {
        return false;
    }
    let mut j = i + 2;
    let mut found = false;
    while word(v, j) != "}" {
        let marked = word(v, j) == "type"
            && match word(v, j + 1) {
                // A value named `type`.
                "," | "}" => false,
                "as" => match word(v, j + 2) {
                    // `type as as x` renames a type named `as`.
                    "as" => !matches!(word(v, j + 3), "," | "}"),
                    end => matches!(end, "," | "}"),
                },
                _ => true,
            };
        if !marked {
            return false;
        }
        found = true;
        while !matches!(word(v, j), "," | "}") {
            if j >= v.len() {
                return false;
            }
            j += 1;
        }
        j += usize::from(word(v, j) == ",");
    }
    found
}

/// The word `n` places before this one.
fn earlier<'a>(v: &[Token<'a>], i: usize, n: usize) -> &'a str {
    i.checked_sub(n).map_or("", |i| word(v, i))
}

/// Whether this word names a property, as in `x.import` but not `...import()`.
fn member(v: &[Token], i: usize) -> bool {
    earlier(v, i, 1) == "." && (earlier(v, i, 2), earlier(v, i, 3)) != (".", ".")
}

fn javascript(v: &[Token], lang: Lang, out: &mut Vec<Import>) {
    for (i, t) in v.iter().enumerate() {
        let w = t.word();
        if !matches!(w, "import" | "export" | "require") || member(v, i) {
            continue;
        }
        let next = word(v, i + 1);
        if w != "export" && next == "(" {
            let path = if matches!(word(v, i + 3), ")" | ",") {
                literal(v, i + 2)
            } else {
                None
            };
            add(
                out,
                t.line,
                if w == "require" { "require" } else { "dynamic" },
                path,
            );
            continue;
        }
        if w == "require" || next == "." {
            continue;
        }
        if w == "import" && v.get(i + 1).is_some_and(|t| t.quoted) {
            add(out, t.line, "side_effect", literal(v, i + 1));
            continue;
        }
        if w == "export" && !matches!(next, "type" | "{" | "*") {
            continue;
        }
        let mut depth = 0usize;
        for j in i + 1..v.len().min(i + 512) {
            match word(v, j) {
                ";" | "import" | "export" | "=" if depth == 0 => break,
                "{" => depth += 1,
                "}" => depth = depth.saturating_sub(1),
                "from" if depth == 0 && v.get(j + 1).is_some_and(|q| q.quoted) => {
                    let kind = if type_only(v, i) {
                        "type"
                    } else if w == "export" {
                        "reexport"
                    } else {
                        "import"
                    };
                    add(out, t.line, kind, literal(v, j + 1));
                    if let Some(import) = out.last_mut() {
                        import.inline_types =
                            lang == "typescript" && w == "import" && inline_types(v, i);
                    }
                    break;
                }
                _ => (),
            }
        }
    }
}

/// An object that can hold a loader called `require`.
fn holder(object: &str) -> bool {
    matches!(
        object,
        "module" | "main" | "mainModule" | "globalThis" | "global" | "window" | "self"
    )
}

/// Whether this file uses the module object of Node.js, or its class, for more
/// than its exports. A variable or a type assertion can then hide it.
fn uses_module(v: &[Token]) -> bool {
    (0..v.len()).any(|i| match word(v, i) {
        "Module" | "mainModule" => true,
        "module" => word(v, i + 1) != "." || word(v, i + 2) != "exports",
        "main" => earlier(v, i, 1) == "." && earlier(v, i, 2) == "require",
        "" => matches!(literal(v, i), Some("module" | "node:module")),
        _ => false,
    })
}

/// Whether this key takes the loader of a module, as in `{ require: load } = module`.
fn renamed(v: &[Token], i: usize, module: bool) -> bool {
    let mut depth = 0usize;
    for j in i + 1..v.len().min(i + 64) {
        match word(v, j) {
            "{" | "(" | "[" => depth += 1,
            "}" if depth == 0 => {
                // `{ require: load }: any = module`
                let rest = || {
                    let rest = (j + 1..j + 16).map(|j| word(v, j));
                    rest.take_while(|w| *w != ";")
                };
                let next = word(v, j + 1);
                let assigned = next == "=" || next == ":" && rest().any(|w| w == "=");
                return assigned && (module || rest().any(holder));
            }
            "}" | ")" | "]" => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    false
}

/// Whether `require` loads nothing here, or `javascript` reads what it loads.
fn known_require(v: &[Token], i: usize, module: bool) -> bool {
    let (before, next) = (earlier(v, i, 1), word(v, i + 1));
    if member(v, i) {
        // `module.require`, `module?.require`, `require.main.require`
        let mut object = (2..5).map(|n| earlier(v, i, n));
        let object = object.find(|w| !matches!(*w, "?" | "!")).unwrap_or("");
        let loads = module || object == ")" || holder(object);
        return !loads && !matches!(next, "(" | "?" | "!" | "<");
    }
    let variable = matches!(before, "const" | "let" | "var");
    match next {
        "(" => true,
        "." if word(v, i + 2) == "extensions" => word(v, i + 3) != "[" || word(v, i + 6) != "(",
        "." => matches!(word(v, i + 2), "resolve" | "main" | "cache"),
        "=" if word(v, i + 2) != "=" => variable || before == ",",
        // A key or a type, unlike `x ? require : y`.
        ":" if renamed(v, i, module) => false,
        ":" | "?" if next == ":" || word(v, i + 2) == ":" => {
            let above = i > 0 && v[i - 1].line < v[i].line;
            variable
                || matches!(before, "{" | "}" | "," | ";" | "(")
                || above && (v[i - 1].quoted || ident(before))
        }
        _ => before == "typeof",
    }
}

/// Whether `createRequire` is only imported here, or gives a `require` that
/// starts from this file.
fn known_create_require(v: &[Token], i: usize) -> bool {
    let next = |n| word(v, i + n);
    match next(1) {
        "(" => {
            let here = next(2) == "__filename" && next(3) == ")"
                || (2..8)
                    .map(next)
                    .eq(["import", ".", "meta", ".", "url", ")"]);
            here && (earlier(v, i, 1), earlier(v, i, 2)) == ("=", "require")
        }
        "," | "}" => {
            let mut names = v[..i].iter().rev().map(|t| t.word());
            names.find(|w| *w != "," && !ident(w)) == Some("{")
        }
        _ => earlier(v, i, 1) == "typeof",
    }
}

/// Whether `import.meta` gives a value that loads no file.
fn known_meta(v: &[Token], i: usize) -> bool {
    let mut j = i + 3;
    if word(v, j) == "as" {
        let mut depth = 0usize;
        while j < v.len().min(i + 64) && (depth > 0 || word(v, j) != ")") {
            match word(v, j) {
                "(" | "{" | "[" => depth += 1,
                ")" | "}" | "]" => depth = depth.saturating_sub(1),
                _ => (),
            }
            j += 1;
        }
    }
    while matches!(word(v, j), ")" | "!" | "?") {
        j += 1;
    }
    if word(v, j) != "." {
        return earlier(v, i, 1) == "typeof";
    }
    let name = word(v, j + 1);
    matches!(
        name,
        "env" | "url" | "hot" | "main" | "dir" | "dirname" | "file" | "filename" | "path"
    ) || matches!(
        name,
        "resolve" | "client" | "server" | "browser" | "dev" | "prod" | "test" | "vitest"
    )
}

/// Whether this text names a loader, in a string or a template.
fn loader_name(t: &Token) -> bool {
    t.quoted && matches!(t.text, "require" | "createRequire" | "_load" | "import")
}

/// Code that can load files without naming them to `javascript`: any use of a
/// loader that is not known to be harmless. Also lists of names too long for it.
fn unnamed(v: &[Token], out: &mut Vec<Import>) {
    let module = uses_module(v);
    let any = |names: &[&str]| v.iter().any(|t| names.contains(&t.word()));
    let system = any(&["System"]);
    // The global object can also have a `require`, under any name.
    let owned = module || any(&["globalThis", "global", "window", "self"]);
    for (i, t) in v.iter().enumerate() {
        let next = |n| word(v, i + n);
        let before = |n| earlier(v, i, n);
        let known = match t.word() {
            "require" => known_require(v, i, module),
            "createRequire" => known_create_require(v, i),
            "import" if next(1) == "." && !member(v, i) => next(2) == "meta" && known_meta(v, i),
            // `System.import("./a")`, `(System as any).import("./a")`
            "import" => !member(v, i) || !(2..7).any(|n| before(n) == "System"),
            // `module["require"]`, `{ "require": load } = module`, but not the
            // list `["require"]`
            "" if loader_name(t) => {
                let object = before(2);
                let index = before(1) == "["
                    && matches!(next(1), "]" | "as")
                    && (ident(object) || object.starts_with(['$', ')', ']', '.', '!']));
                // `{ ["require"]: load }` is no list.
                let list = matches!(before(1), "[" | ",")
                    && (next(1) == "," || next(1) == "]" && next(2) != ":");
                if list && !index {
                    continue;
                }
                let owned = if t.text == "import" { system } else { owned };
                !owned && (!index || !(object == ")" || holder(object) || next(2) == "("))
            }
            "requirejs" | "__non_webpack_require__" => false,
            // `module.constructor._load("./a")`, `{ _load: load } = Module`
            "_load" => !module || !member(v, i) && next(1) == "(",
            // `define(["./a"], f)`, `define("name", ["./a"], f)`
            "define" if next(1) == "(" && !member(v, i) => {
                let list = i + if next(3) == "," { 4 } else { 2 };
                word(v, list) != "[" || !v.get(list + 1).is_some_and(|t| t.quoted)
            }
            _ => true,
        };
        if !known {
            add(out, t.line, "pattern", None);
        }
        let names = match t.word() {
            _ if before(1) == "." || type_only(v, i) => None,
            "export" => (next(1) == "{").then_some(i + 1),
            "import" if !matches!(next(1), ":" | "(") => {
                (i + 1..i + 4).find(|j| word(v, *j) == "{")
            }
            _ => None,
        };
        // `javascript` must also see `from` and the path.
        if names.is_some_and(|j| !(j..v.len().min(i + 511)).any(|j| word(v, j) == "}")) {
            add(out, t.line, "unread", None);
        }
    }
}

/// First line with a word that loads files where it was read as a string or a
/// comment. An apostrophe or `//` in an element can hide code this way.
fn hidden(text: &str, v: &[Token]) -> Option<usize> {
    let loads = |w: &str| {
        matches!(
            w,
            "import" | "require" | "export" | "createRequire" | "_load"
        ) || matches!(w, "requirejs" | "__non_webpack_require__")
    };
    let mut read = Map::<_, usize>::new();
    for t in v.iter().filter(|t| loads(t.word())) {
        *read.entry(t.line).or_default() += 1;
    }
    let part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    let mut lines = text.lines().zip(1..);
    let (_, line) = lines.find(|(text, line)| {
        let words = text.split(|c| !part(c)).filter(|w| loads(w)).count();
        words > read.get(line).copied().unwrap_or(0)
    })?;
    Some(line)
}

/// Type assertions look like elements, so some files cannot hold any.
pub(super) fn may_hold_elements(file: &str) -> bool {
    !file.ends_with(".ts") && !file.ends_with(".mts") && !file.ends_with(".cts")
}

/// Runtime imports that `imports` left out, or one without a path where it may
/// have left some out.
pub(super) fn overlooked(text: &str, lang: Lang, jsx: bool, found: &[Import]) -> Vec<Import> {
    let mut out = Vec::new();
    let Ok(v) = tokens(text, lang) else {
        return out;
    };
    unnamed(&v, &mut out);
    let line = hidden(text, &v);
    if out.is_empty() && line.is_none() {
        return out;
    }
    let Some(exact) = scan(text, jsx) else {
        if let Some(line) = line {
            add(&mut out, line, "unread", None);
        }
        return out;
    };
    // The exact reading does not keep the text of a template.
    let template = |line| {
        v.iter()
            .any(|t| t.line == line && t.dynamic && loader_name(t))
    };
    out.retain(|i| template(i.line));
    unnamed(&exact, &mut out);
    let mut all = Vec::new();
    javascript(&exact, lang, &mut all);
    let mut known = Map::<_, usize>::new();
    for i in found {
        *known.entry((i.kind, i.path.clone())).or_default() += 1;
    }
    for i in all {
        match known.get_mut(&(i.kind, i.path.clone())) {
            Some(n) if *n > 0 => *n -= 1,
            _ if i.kind == "type" => (),
            _ => out.push(i),
        }
    }
    out
}

fn python(v: &[Token], out: &mut Vec<Import>) {
    // Consume logical lines, keeping multiline parenthesized imports together.
    let mut i = 0;
    while i < v.len() {
        let t = v[i];
        if !matches!(t.word(), "from" | "import")
            || (i > 0 && v[i - 1].line == t.line && !matches!(word(v, i - 1), ";" | ":"))
        {
            i += 1;
            continue;
        }
        let mut end = i + 1;
        let mut depth = 0usize;
        while end < v.len() && end - i < 4096 {
            if depth == 0
                && (word(v, end) == ";"
                    || (v[end].line > v[end - 1].line && word(v, end - 1) != "\\"))
            {
                break;
            }
            match word(v, end) {
                "(" => depth += 1,
                ")" => depth = depth.saturating_sub(1),
                _ => (),
            }
            end += 1;
        }
        let from = t.word() == "from";
        let mut j = i + 1;
        let mut module = String::new();
        if from {
            while j < end && word(v, j) != "import" {
                if ident(word(v, j)) || word(v, j) == "." {
                    module.push_str(word(v, j))
                }
                j += 1;
            }
            if j >= end || module.is_empty() || module.len() > 1024 {
                add(out, t.line, "from", None);
                i = end;
                continue;
            }
            j += 1;
        }
        while j < end {
            if !ident(word(v, j)) && word(v, j) != "*" {
                j += 1;
                continue;
            }
            let mut item = word(v, j).to_string();
            j += 1;
            while j + 1 < end && word(v, j) == "." && ident(word(v, j + 1)) {
                item.push('.');
                item.push_str(word(v, j + 1));
                j += 2
            }
            if word(v, j) == "as" {
                j += 2
            }
            if from {
                out.push(Import {
                    line: t.line,
                    kind: "from",
                    path: module.clone(),
                    member: Some(item),
                    inline_types: false,
                });
            } else {
                add(out, t.line, "import", Some(&item))
            }
        }
        i = end;
    }
}

fn dotted(v: &[Token], mut i: usize) -> String {
    let mut name = String::new();
    while i < v.len() && name.len() < 1024 {
        let w = word(v, i);
        if !ident(w) && !matches!(w, "." | "*") {
            break;
        }
        name.push_str(w);
        i += 1;
    }
    name
}

pub(super) fn declared_package(text: &str, lang: Lang) -> Result<Option<String>, String> {
    let v = tokens(text, lang)?;
    let marker = if lang == "java" {
        "package"
    } else {
        "namespace"
    };
    Ok(v.iter()
        .position(|t| t.word() == marker)
        .map(|i| dotted(&v, i + 1))
        .filter(|n| !n.is_empty()))
}

pub(super) fn imports(text: &str, lang: Lang) -> Result<Vec<Import>, String> {
    let v = tokens(text, lang)?;
    let mut out = vec![];
    match lang {
        "javascript" | "typescript" => javascript(&v, lang, &mut out),
        "python" => python(&v, &mut out),
        _ => {
            for (i, t) in v.iter().enumerate() {
                let w = t.word();
                let next = word(&v, i + 1);
                match (lang, w) {
                    ("go", "import") => {
                        let group = next == "(";
                        for p in v.iter().skip(i + 1).take(2048) {
                            if p.word() == ")" || (!group && p.line != t.line) {
                                break;
                            }
                            if p.quoted {
                                add(&mut out, p.line, "go", p.literal());
                                if !group {
                                    break;
                                }
                            }
                        }
                    }
                    ("java", "import") | ("csharp", "using") if next != "(" => {
                        let j = i + 1 + usize::from(next == "static");
                        let j = if word(&v, j + 1) == "=" { j + 2 } else { j };
                        let name = dotted(&v, j);
                        if !name.is_empty() {
                            add(&mut out, t.line, "namespace", Some(&name))
                        }
                    }
                    ("c" | "cpp", "include") if i > 0 && word(&v, i - 1) == "#" => {
                        add(&mut out, t.line, "include", literal(&v, i + 1))
                    }
                    ("php", "include" | "include_once" | "require" | "require_once") => {
                        let j = i + 1 + usize::from(next == "(");
                        let path = if word(&v, j) == "__DIR__" && word(&v, j + 1) == "." {
                            literal(&v, j + 2).and_then(|s| s.strip_prefix('/'))
                        } else {
                            literal(&v, j)
                        };
                        add(&mut out, t.line, "include", path)
                    }
                    ("ruby", "require_relative") => add(
                        &mut out,
                        t.line,
                        "relative",
                        literal(&v, i + 1 + usize::from(next == "(")),
                    ),
                    ("rust", "mod") if ident(next) && word(&v, i + 2) == ";" => {
                        add(&mut out, t.line, "module", Some(next))
                    }
                    ("rust", "use") => {
                        let mut j = i + 1;
                        let mut path = String::new();
                        while j < v.len() && path.len() < 1024 {
                            let key = word(&v, j);
                            if key == "as" || !(ident(key) || key == "::") {
                                break;
                            }
                            path.push_str(key);
                            j += 1;
                        }
                        add(&mut out, t.line, "use", Some(path.trim_end_matches("::")))
                    }
                    _ => (),
                }
            }
        }
    }
    Ok(out)
}
