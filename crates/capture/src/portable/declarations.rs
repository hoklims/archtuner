//! Names that JavaScript and TypeScript files exchange, and what each
//! top-level declaration needs. No compiler: a word shared with a local
//! variable counts as a use, and a file that cannot be read yields nothing.

use super::extract::{literal, type_only, word};
use super::lex::Token;
use super::scan::{opens, scan};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// Kind of a path behind `export { type X } from`. The settings decide.
pub(super) const INLINE_TYPE: &str = "inline_type";

/// One name taken from another file. Without `symbol`, the whole module.
pub(super) struct Binding<'a> {
    /// Position of the statement, shared by all its names.
    pub statement: usize,
    pub path: &'a str,
    pub kind: &'static str,
    pub symbol: Option<&'a str>,
    pub local: Option<&'a str>,
    /// Marked `type` inside the braces. The project settings decide.
    pub inline_type: bool,
}

#[derive(Default)]
pub(super) struct Item<'a> {
    pub uses: Set<&'a str>,
    /// Modules reached from inside the declaration, such as `import("./x")`.
    pub paths: Vec<(&'static str, &'a str)>,
    /// Something in the declaration has an unknown target.
    pub opaque: bool,
}

#[derive(Default)]
pub(super) struct Declarations<'a> {
    pub bindings: Vec<Binding<'a>>,
    pub items: Map<&'a str, Item<'a>>,
    /// Statements that declare nothing, by their start.
    loose: Set<usize>,
    /// Names that other code of the file can assign.
    variables: Set<&'a str>,
    /// Names of types, which need nothing at runtime.
    types: Vec<&'a str>,
}

fn name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Whether the statement declares a function, a class or another block, which
/// ends with its brace.
fn block(v: &[Token], from: usize) -> bool {
    let modifier = |i: &usize| {
        let w = word(v, *i);
        matches!(
            w,
            "export" | "default" | "declare" | "abstract" | "async" | "const"
        )
    };
    let head = (from..from + 8).find(|i| !modifier(i)).unwrap_or(from);
    matches!(
        word(v, head),
        "function" | "class" | "interface" | "enum" | "namespace" | "module"
    ) && !matches!(word(v, head + 1), "." | "=" | ":")
}

/// Whether another statement may start on this line, although `starts` reads it
/// as the rest of the line above.
fn doubtful(v: &[Token], from: usize, i: usize) -> bool {
    let (previous, this) = (v[i - 1], v[i]);
    let goes_on = match this.word() {
        "|" | "&" | "?" | ":" | "=" | "=>" | ">" | "," | "." | "*" | "%" | "^" => true,
        "extends" | "implements" | "in" | "instanceof" => true,
        // The body of a function or a class, maybe after a type in braces.
        "{" => {
            let mut depth = 0usize;
            let open = (from..i).rev().find(|j| {
                match word(v, *j) {
                    ")" | "]" | "}" => depth += 1,
                    "(" | "[" | "{" => depth -= 1,
                    _ => (),
                }
                depth == 0
            });
            let types = open.is_some_and(|j| j > from && matches!(word(v, j - 1), ":" | "|" | "&"));
            block(v, from) && (previous.word() != "}" || types)
        }
        _ => false,
    };
    let ends = previous.ends && previous.word() != "implements" || previous.word() == ">";
    this.line > previous.line && ends && !goes_on
}

/// Whether a statement starts here, at the top level. Glue rather than cut on
/// doubt: a declaration then needs too much, never too little. What the rest may
/// complete is up to `doubtful`.
fn starts(v: &[Token], from: usize, i: usize) -> bool {
    let (previous, this) = (v[i - 1], v[i]);
    if previous.word() == ";" {
        return true;
    }
    // A brace can also belong to the type that a function returns.
    let infix = matches!(this.word(), "extends" | "in" | "instanceof");
    if previous.word() == "}" && block(v, from) && !infix {
        return this.quoted
            || name(this.word())
            || matches!(this.word(), "(" | "@" | "!" | "++" | "--");
    }
    // These words wait for more, unless they name a member or a value.
    let before = if i > from + 1 { word(v, i - 2) } else { "" };
    let waits = matches!(
        previous.word(),
        "as" | "satisfies" | "of" | "is" | "implements"
    ) && i > from + 1
        && (v[i - 2].ends || before == ">");
    let prefix = matches!(
        previous.word(),
        "async" | "abstract" | "declare" | "await" | "yield" | "let"
    ) || matches!(
        previous.word(),
        "keyof" | "readonly" | "infer" | "unique" | "asserts"
    );
    if before != "." && (waits || prefix) {
        return false;
    }
    let next = word(v, i + 1);
    let declares = match this.word() {
        "const" | "var" | "function" | "class" | "enum" | "export" => true,
        "import" => !matches!(next, "(" | "."),
        "let" => name(next) || matches!(next, "{" | "["),
        "type" | "interface" | "namespace" | "module" | "declare" | "abstract" | "async"
        | "using" => name(next),
        _ => false,
    };
    let line = this.line > previous.line;
    // `>` can close a type. It compares nothing in `type A = B<C>`.
    let types = word(v, from) == "type"
        || matches!(word(v, from), "export" | "declare") && word(v, from + 1) == "type";
    let ends = previous.ends || previous.word() == ">" && (declares || types);
    // An expression would go on with `(` or `[`. These hold none at their end.
    let clause = word(v, from) == "declare"
        || word(v, from) == "import" && !matches!(word(v, from + 1), "(" | ".")
        || word(v, from) == "export" && matches!(word(v, from + 1), "{" | "*");
    if (types || clause) && matches!(this.word(), "(" | "[") {
        return ends && line;
    }
    // `void` ends a type, or waits for a value.
    if previous.word() == "void" && !declares && !types && !matches!(before, "." | ":") {
        return false;
    }
    if declares {
        return ends && (line || previous.word() == "}");
    }
    let continues = matches!(
        this.word(),
        "in" | "instanceof" | "as" | "satisfies" | "extends" | "implements" | "of" | "is"
    ) || matches!(
        this.word(),
        "from" | "with" | "assert" | "else" | "catch" | "finally" | "while"
    );
    let other = this.quoted || name(this.word()) || matches!(this.word(), "@" | "++" | "--");
    ends && line && other && !continues
}

/// A top-level statement, between two tokens.
#[derive(Default)]
struct Statement<'a> {
    from: usize,
    to: usize,
    /// First line break after which another statement may start.
    doubt: Option<usize>,
    /// Name that holds what it needs.
    owner: Option<&'a str>,
}

fn statements<'a>(v: &[Token<'a>]) -> Vec<Statement<'a>> {
    let mut list = Vec::new();
    let mut current = Statement::default();
    let mut depth = 0usize;
    // A decorator belongs to the class that follows.
    let mut decorated = false;
    let mut doing = false;
    for (i, t) in v.iter().enumerate() {
        if depth == 0 {
            // `if (a) b; else c` and `do a; while (b)`
            let rest =
                matches!(t.word(), "else" | "catch" | "finally") || t.word() == "while" && doing;
            if i > current.from && !decorated && !rest {
                // Behind a doubt, a bracket may go on with that other statement.
                let bracket = matches!(t.word(), "(" | "[") && word(v, i - 1) != ";";
                let bracket = bracket && current.doubt.is_some();
                if !bracket && starts(v, current.from, i) {
                    current.to = i;
                    list.push(std::mem::take(&mut current));
                    current.from = i;
                    doing = false;
                } else if current.doubt.is_none() && doubtful(v, current.from, i) {
                    current.doubt = Some(i);
                }
            }
            decorated = (decorated || t.word() == "@") && t.word() != "class";
            doing |= t.word() == "do" && (i == 0 || word(v, i - 1) != ".");
        }
        match t.word() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth -= 1,
            _ => (),
        }
    }
    if current.from < v.len() {
        current.to = v.len();
        list.push(current);
    }
    list
}

/// Whether code around `from..to` can assign what it holds, as in `a = 1` or
/// `a++`.
fn assigned(v: &[Token], from: usize, mut to: usize) -> bool {
    // `a! = 1`
    while word(v, to) == "!" && v[to].ends {
        to += 1;
    }
    let next = word(v, to);
    let repeated = || (to..to + 3).take_while(|i| word(v, *i) == next).count();
    // `++a`, not `++a.b`.
    let prefix = from > 0
        && matches!(word(v, from - 1), "++" | "--")
        && (!v[from - 1].ends || v[from - 1].line == v[from].line);
    if prefix && !matches!(next, "." | "[") {
        return true;
    }
    match next {
        "=" => repeated() == 1,
        "+" | "-" | "*" | "/" | "%" | "&" | "|" | "^" | "?" => word(v, to + repeated()) == "=",
        // Not `a >= 1`.
        "<" | ">" => repeated() > 1 && word(v, to + repeated()) == "=",
        "++" | "--" => v[to].ends,
        _ => false,
    }
}

fn body<'a>(v: &[Token<'a>], from: usize, to: usize) -> Item<'a> {
    let mut item = Item::default();
    for i in from..to {
        let w = word(v, i);
        let before = if i > 0 { word(v, i - 1) } else { "" };
        let next = word(v, i + 1);
        // `require.context("./")`, `module.require("./a")`, `load = require`,
        // `createRequire()` and `import.meta.glob("./*")` load unknown files.
        item.opaque |= w == "require" && (next != "(" || before == ".")
            || w == "createRequire"
            || w == "import" && next == "." && word(v, i + 4).starts_with("glob");
        if !name(w) || matches!(before, "." | "#") {
            continue;
        }
        if matches!(w, "import" | "require") && next == "(" {
            let kind = if w == "require" { "require" } else { "dynamic" };
            match literal(v, i + 2).filter(|_| matches!(word(v, i + 3), ")" | ",")) {
                Some(path) => item.paths.push((kind, path)),
                None => item.opaque = true,
            }
        }
        let key = matches!(before, "{" | ",") && next == ":";
        if !key && !opens(w) {
            item.uses.insert(w);
        }
    }
    item
}

/// `{ a, type b as c }`, starting at the brace: imported name, local name and
/// whether it is marked as a type.
fn braces<'a>(v: &[Token<'a>], from: usize) -> Vec<(&'a str, &'a str, bool)> {
    let mut list = Vec::new();
    let mut i = from + 1;
    while i < v.len() && word(v, i) != "}" {
        let start = i;
        while i < v.len() && !matches!(word(v, i), "," | "}") {
            i += 1;
        }
        let mut words: Vec<_> = v[start..i].iter().map(|t| t.text).collect();
        // `type as x` renames a value, `type as as x` a type.
        let marked = words.first() == Some(&"type") && matches!(words.len(), 2 | 4);
        if marked {
            words.remove(0);
        }
        match words[..] {
            [one] => list.push((one, one, marked)),
            [one, "as", two] => list.push((one, two, marked)),
            _ => (),
        }
        i += usize::from(word(v, i) == ",");
    }
    list
}

/// The `from` that precedes a path.
fn source(v: &[Token], from: usize, to: usize) -> Option<usize> {
    (from..to).find(|i| word(v, *i) == "from" && v.get(i + 1).is_some_and(|t| t.quoted))
}

fn closing(v: &[Token], from: usize) -> usize {
    let mut depth = 0usize;
    for (i, t) in v.iter().enumerate().skip(from) {
        match t.word() {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    return i;
                }
            }
            _ => (),
        }
    }
    v.len()
}

/// Names declared by `const`, `let` or `var`, starting after the keyword, and
/// where they end. The commas of a type can add names that do not exist, which
/// does no harm.
fn variables<'a>(v: &[Token<'a>], from: usize, to: usize) -> (Vec<&'a str>, usize) {
    let mut names = Vec::new();
    let mut depth = 0usize;
    let mut i = from;
    while i < to {
        let first = i == from;
        if first || depth == 0 && word(v, i - 1) == "," {
            let (w, next) = (word(v, i), word(v, i + 1));
            if matches!(w, "{" | "[") {
                let end = closing(v, i).min(to);
                names.extend((i..end).map(|i| word(v, i)).filter(|w| name(w)));
                i = end + 1;
                continue;
            }
            let last = i + 1 == to || v[i + 1].line > v[i].line && next != ">";
            let named = matches!(next, "=" | ":" | "," | ";" | "!") || last;
            if name(w) && (first || named) {
                names.push(w);
            }
        }
        match word(v, i) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" if depth == 0 => break,
            ")" | "]" | "}" => depth -= 1,
            ";" | "var" | "let" if depth == 0 => break,
            "const" if depth == 0 && word(v, i - 1) != "as" => break,
            _ => (),
        }
        i += 1;
    }
    (names, i)
}

/// How far an import can go: up to the next one at the same level.
fn limit(v: &[Token], from: usize) -> usize {
    let mut depth = 0usize;
    for (i, t) in v.iter().enumerate().skip(from + 1) {
        match t.word() {
            ";" | "import" | "export" if depth == 0 => return i,
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            _ => (),
        }
    }
    v.len()
}

impl<'a> Declarations<'a> {
    fn bind(
        &mut self,
        (statement, path, kind): (usize, &'a str, &'static str),
        symbol: Option<&'a str>,
        local: Option<&'a str>,
        inline_type: bool,
    ) {
        self.bindings.push(Binding {
            statement,
            path,
            kind,
            // An exported name can be any text: keep it out of the reports.
            symbol: symbol.filter(|s| name(s)),
            local,
            inline_type,
        });
    }

    /// A statement that declares nothing can still complete a declaration, as in
    /// `Name.key = value` or `extend(Name, values)`. It then moves with it.
    fn complete(&mut self, v: &[Token<'a>], from: usize, to: usize) -> Option<&'a str> {
        let mut names: Vec<_> = body(v, from, to).uses.into_iter().collect();
        names.retain(|name| self.items.contains_key(name));
        self.declare(&names, v, from, to);
        names.first().copied()
    }

    /// Only the file that declares a variable can assign it, so the variable
    /// moves with each statement that may do so.
    fn assign(&mut self, v: &[Token<'a>], statements: &[Statement<'a>]) {
        if self.variables.is_empty() {
            return;
        }
        // `eval("a = 1")` can assign any of them.
        let eval = |i: &usize| {
            word(v, *i) == "eval" && word(v, i + 1) == "(" && (*i == 0 || word(v, i - 1) != ".")
        };
        if (0..v.len()).any(|i| eval(&i)) {
            for name in &self.variables {
                self.items.entry(name).or_default().opaque = true;
            }
            return;
        }
        let mut ends = vec![0; v.len()];
        let mut open = Vec::new();
        for (i, t) in v.iter().enumerate() {
            match t.word() {
                "(" | "[" | "{" => open.push(i),
                ")" | "]" | "}" => ends[open.pop().unwrap_or(i)] = i,
                _ => (),
            }
        }
        // End of the last brackets that hold what some code assigns, as in
        // `[a, b] = c` or `(a as any) = b`.
        let mut until = 0;
        for s in statements {
            for i in s.from..s.to {
                let w = word(v, i);
                if matches!(w, "(" | "[" | "{") {
                    // `a[b] = c` only reads `b`.
                    let member = w == "["
                        && i > s.from
                        && v[i - 1].ends
                        && v[i - 1].line == v[i].line
                        && !matches!(word(v, i - 1), "}" | "yield" | "of");
                    if !member && assigned(v, i, ends[i] + 1) {
                        until = until.max(ends[i]);
                    }
                    // All that comes before `of` in `for (a as any of b)`.
                    let head = i > 0 && word(v, i - 1) == "for"
                        || i > 1 && word(v, i - 1) == "await" && word(v, i - 2) == "for";
                    let mut at = i + 1;
                    while head && at < ends[i] && word(v, at) != ";" {
                        if matches!(word(v, at), "of" | "in") {
                            until = until.max(at);
                            break;
                        }
                        // Skip inner brackets.
                        at = ends[at].max(at) + 1;
                    }
                }
                let member = i > 0 && matches!(word(v, i - 1), "." | "#");
                if self.variables.contains(w) && !member && (i < until || assigned(v, i, i + 1)) {
                    let item = self.items.entry(w).or_default();
                    match s.owner {
                        Some(name) => _ = item.uses.insert(name),
                        None => item.opaque = true,
                    }
                }
            }
        }
    }

    /// Declarations glued to the statement before them, whose needs are lost, and
    /// imports in the same case.
    fn recover(&mut self, v: &[Token<'a>]) {
        let known: Set<_> = self.bindings.iter().map(|b| b.statement).collect();
        let mut depth = 0usize;
        for i in 0..v.len() {
            let before = if i > 0 { word(v, i - 1) } else { "" };
            if depth == 0 && word(v, i) == "import" && !known.contains(&i) {
                self.import(v, i, limit(v, i));
            }
            let names = match word(v, i) {
                _ if depth > 0 => vec![],
                "const" if before == "as" => vec![],
                // Each scan stops at the next of these words.
                "const" | "let" | "var" => variables(v, i + 1, v.len()).0,
                // An expression can have a name of its own.
                "function" | "class" if matches!(before, "=" | "(" | "=>" | ",") => vec![],
                "function" if word(v, i + 1) == "*" => vec![word(v, i + 2)],
                "function" | "class" | "enum" | "namespace" => vec![word(v, i + 1)],
                _ => vec![],
            };
            for w in names.into_iter().filter(|w| name(w) && !opens(w)) {
                self.items.entry(w).or_insert(Item {
                    opaque: true,
                    ..Item::default()
                });
            }
            match word(v, i) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                _ => (),
            }
        }
    }

    /// `var` in a block still declares a name for the whole file.
    fn hoist(&mut self, v: &[Token<'a>], from: usize, to: usize) {
        let mut i = from;
        while i < to {
            i += 1;
            if word(v, i - 1) == "var" {
                let (names, end) = variables(v, i, to);
                for name in names {
                    self.items.entry(name).or_default().opaque = true;
                }
                i = end;
            }
        }
    }

    /// Names of one statement move together: the first one holds what the
    /// statement needs, the others refer to it.
    fn declare(&mut self, names: &[&'a str], v: &[Token<'a>], from: usize, to: usize) {
        let Some((first, others)) = names.split_first() else {
            return;
        };
        let found = body(v, from, to);
        // Overloads and merged declarations move together too.
        let item = self.items.entry(first).or_default();
        item.uses.extend(found.uses);
        item.paths.extend(found.paths);
        item.opaque |= found.opaque;
        for name in others {
            self.items.entry(name).or_default().uses.insert(first);
        }
    }

    /// Returns false when the statement is not an import.
    fn import(&mut self, v: &[Token<'a>], from: usize, to: usize) -> bool {
        if word(v, from) != "import" || matches!(word(v, from + 1), "(" | ".") {
            return false;
        }
        if let Some(path) = literal(v, from + 1) {
            self.bind((from, path, "side_effect"), None, None, false);
            return true;
        }
        // `import x = require("./x")` declares a name instead.
        let Some(end) = source(v, from, to) else {
            return false;
        };
        let types = type_only(v, from);
        let kind = if types { "type" } else { "import" };
        let origin = (from, literal(v, end + 1).unwrap_or(""), kind);
        let mut i = from + 1 + usize::from(types);
        while i < end {
            match word(v, i) {
                "{" => {
                    for (symbol, local, inline_type) in braces(v, i) {
                        self.bind(origin, Some(symbol), Some(local), inline_type);
                    }
                    i = closing(v, i);
                }
                "*" => {
                    self.bind(origin, None, Some(word(v, i + 2)), false);
                    i += 2;
                }
                w if name(w) => self.bind(origin, Some("default"), Some(w), false),
                _ => (),
            }
            i += 1;
        }
        true
    }

    /// `export { a }`, `export { a } from` and `export * from`.
    fn export(&mut self, v: &[Token<'a>], from: usize, to: usize) -> bool {
        let types = word(v, from + 1) == "type" && matches!(word(v, from + 2), "{" | "*");
        let at = from + 1 + usize::from(types);
        if word(v, from) != "export" || !matches!(word(v, at), "{" | "*") {
            return false;
        }
        let kind = if types { "type" } else { "reexport" };
        let path = source(v, at, to).map(|i| literal(v, i + 1).unwrap_or(""));
        if word(v, at) == "*" {
            let Some(path) = path else { return true };
            self.bind((from, path, kind), None, None, false);
            if word(v, at + 1) == "as" {
                self.reexport(v[at + 2].text, kind, path);
            }
            return true;
        }
        for (local, exported, inline_type) in braces(v, at) {
            if let Some(path) = path {
                self.bind((from, path, kind), Some(local), None, inline_type);
                self.reexport(exported, if inline_type { INLINE_TYPE } else { kind }, path);
            } else if local != exported && name(exported) {
                self.items.entry(exported).or_default().uses.insert(local);
            }
        }
        true
    }

    fn reexport(&mut self, name: &'a str, kind: &'static str, path: &'a str) {
        let item = self.items.entry(name).or_default();
        item.paths.push((kind, path));
    }

    /// Returns the name that holds what the statement needs, if any.
    fn statement(&mut self, v: &[Token<'a>], from: usize, to: usize) -> Option<&'a str> {
        if self.import(v, from, to) || self.export(v, from, to) {
            return None;
        }
        let mut i = from;
        let mut default = false;
        while i < to {
            match word(v, i) {
                // Skip the decorator and its arguments.
                "@" => {
                    i += 2;
                    while word(v, i) == "." {
                        i += 2;
                    }
                    if word(v, i) == "(" {
                        i = closing(v, i) + 1;
                    }
                    continue;
                }
                "default" => default = true,
                "export" | "declare" | "abstract" | "async" | "import" | "await" => (),
                "const" if word(v, i + 1) == "enum" => (),
                _ => break,
            }
            i += 1;
        }
        let next = word(v, i + 1);
        // `export default type as X` gives a value.
        let types = word(v, i) == "interface" || word(v, i) == "type" && !default;
        if types && i < to && name(next) && !opens(next) {
            self.types.push(next);
            if default {
                self.items.entry("default").or_default().uses.insert(next);
            }
            return None;
        }
        let mut names = match word(v, i) {
            // The statement holds nothing else.
            _ if i >= to => vec![],
            "const" | "let" | "var" | "using" => variables(v, i + 1, to).0,
            "function" if next == "*" => vec![word(v, i + 2)],
            "function" | "class" | "interface" | "type" | "enum" | "namespace" | "module" => {
                vec![next]
            }
            // `import x = require("./x")`
            w if i > from && word(v, i - 1) == "import" => vec![w],
            _ => vec![],
        };
        names.retain(|w| name(w) && !opens(w));
        if i < to && matches!(word(v, i), "let" | "var") {
            self.variables.extend(&names);
        }
        if default {
            names.push("default");
        }
        if names.is_empty() {
            self.hoist(v, from, to);
            self.loose.insert(from);
        }
        self.declare(&names, v, from, to);
        names.first().copied()
    }
}

/// Nothing when the text cannot be read with certainty.
pub(super) fn declarations(text: &str, jsx: bool) -> Option<Declarations<'_>> {
    let v = scan(text, jsx)?;
    let mut out = Declarations::default();
    let mut statements = statements(&v);
    for s in &mut statements {
        s.owner = out.statement(&v, s.from, s.to);
    }
    out.recover(&v);
    for s in &mut statements {
        if out.loose.contains(&s.from) {
            s.owner = out.complete(&v, s.from, s.to);
        } else if let Some(from) = s.doubt {
            // Both readings count.
            out.complete(&v, from, s.to);
        }
    }
    out.assign(&v, &statements);
    for name in std::mem::take(&mut out.types) {
        out.items.entry(name).or_default();
    }
    Some(out)
}
