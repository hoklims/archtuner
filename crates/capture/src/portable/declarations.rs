//! Names that JavaScript and TypeScript files exchange, and what each
//! top-level declaration needs. Lexical: a word shared with a local variable
//! counts as a use, and a file that cannot be split safely yields nothing.

use super::extract::{literal, type_only, word};
use super::lex::{tokens, Lang, Token};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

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
    /// Whether the file could be split into declarations.
    pub split: bool,
}

/// Longer words are data. Names are copied to each declaration that uses them.
const MAX_NAME: usize = 256;

fn name(s: &str) -> bool {
    s.starts_with(|c: char| c.is_alphabetic() || c == '_' || c == '$')
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Whether a line can end after this word without continuing the statement.
fn ends(w: &str) -> bool {
    !matches!(
        w,
        "=" | "(" | "," | "<" | "=>" | "|" | "&" | "?" | ":" | "+" | "-" | "*" | "/" | "." | "!"
    ) && !matches!(
        w,
        "as" | "default" | "export" | "await" | "return" | "new" | "typeof" | "extends"
    ) && !matches!(
        w,
        "keyof" | "in" | "of" | "async" | "abstract" | "declare" | "implements" | "satisfies"
    )
}

fn starts(v: &[Token], i: usize) -> bool {
    let previous = word(v, i - 1);
    if previous == ";" {
        return true;
    }
    let keyword = matches!(
        word(v, i),
        "import" | "export" | "const" | "let" | "var" | "function" | "async" | "class"
    ) || matches!(
        word(v, i),
        "abstract" | "interface" | "type" | "enum" | "declare" | "namespace" | "module" | "@"
    );
    keyword && (previous == "}" || v[i].line > v[i - 1].line) && ends(previous)
}

/// Top-level statements, or nothing when the tokens do not add up: a quote in
/// JSX text or an unusual regular expression can hide code.
fn statements(v: &[Token]) -> Option<Vec<(usize, usize)>> {
    let mut open = Vec::new();
    let mut list = Vec::new();
    let mut from = 0;
    // A decorator belongs to the class that follows.
    let mut decorated = false;
    for (i, t) in v.iter().enumerate() {
        if t.broken || t.word().len() > MAX_NAME {
            return None;
        }
        if open.is_empty() {
            if i > from && !decorated && starts(v, i) {
                list.push((from, i));
                from = i;
            }
            decorated = (decorated || i == from && t.word() == "@") && t.word() != "class";
        }
        match t.word() {
            "(" => open.push(")"),
            "[" => open.push("]"),
            "{" => open.push("}"),
            w @ (")" | "]" | "}") if open.pop() != Some(w) => return None,
            _ => (),
        }
    }
    if from < v.len() {
        list.push((from, v.len()));
    }
    open.is_empty().then_some(list)
}

fn body<'a>(v: &[Token<'a>], from: usize, to: usize) -> Item<'a> {
    let mut item = Item::default();
    for i in from..to {
        let t = v[i];
        if t.quoted {
            // Templates hold code. Scanning too much only adds caution.
            if t.dynamic || t.text.contains('{') {
                let separator = |c: char| !(c.is_alphanumeric() || c == '_' || c == '$');
                item.uses
                    .extend(t.text.split(separator).filter(|s| name(s)));
            }
            continue;
        }
        let w = t.word();
        let before = if i > 0 { word(v, i - 1) } else { "" };
        let member = before == "." && (i < 2 || word(v, i - 2) != ".");
        if !name(w) || member {
            continue;
        }
        // `import.meta.glob("./*")`, `require.context("./")`
        item.opaque |= w == "require" && word(v, i + 1) == "."
            || w == "import" && word(v, i + 1) == "." && word(v, i + 4) == "glob";
        if matches!(w, "import" | "require") && word(v, i + 1) == "(" {
            let kind = if w == "require" { "require" } else { "dynamic" };
            match literal(v, i + 2).filter(|_| matches!(word(v, i + 3), ")" | ",")) {
                Some(path) => item.paths.push((kind, path)),
                None => item.opaque = true,
            }
        }
        let key = matches!(before, "{" | ",") && word(v, i + 1) == ":";
        if !key && w != "default" {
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
        // An exported name can be a string.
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

/// Names declared by `const`, `let` or `var`, starting after the keyword.
fn variables<'a>(v: &[Token<'a>], from: usize, to: usize) -> Vec<&'a str> {
    let mut names = Vec::new();
    if matches!(word(v, from), "{" | "[") {
        let end = closing(v, from).min(to);
        names.extend((from..end).map(|i| word(v, i)).filter(|w| name(w)));
    } else if name(word(v, from)) {
        names.push(word(v, from));
    }
    let mut depth = 0usize;
    for i in from..to {
        match word(v, i) {
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => depth = depth.saturating_sub(1),
            "," if depth == 0
                && name(word(v, i + 1))
                && matches!(word(v, i + 2), "=" | ":" | "," | ";") =>
            {
                names.push(word(v, i + 1))
            }
            _ => (),
        }
    }
    names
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
            symbol,
            local,
            inline_type,
        });
    }

    /// `Name.key = value` at the top level completes a declaration.
    fn complete(&mut self, v: &[Token<'a>], from: usize, to: usize) {
        let mut depth = 0usize;
        let mut heads = Vec::new();
        for i in from..to {
            let line = i == from || v[i].line > v[i - 1].line;
            if depth == 0 && line && matches!(word(v, i + 1), "." | "[") {
                if let Some((name, _)) = self.items.get_key_value(word(v, i)) {
                    heads.push((*name, i));
                }
            }
            match word(v, i) {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth = depth.saturating_sub(1),
                _ => (),
            }
        }
        for (n, (name, start)) in heads.iter().enumerate() {
            let end = heads.get(n + 1).map_or(to, |(_, i)| *i);
            self.declare(&[*name], v, *start, end);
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
        for (local, exported, _) in braces(v, at) {
            if let Some(path) = path {
                self.bind((from, path, kind), Some(local), None, false);
                self.reexport(exported, kind, path);
            } else if local != exported {
                self.items.entry(exported).or_default().uses.insert(local);
            }
        }
        true
    }

    fn reexport(&mut self, name: &'a str, kind: &'static str, path: &'a str) {
        self.items.entry(name).or_default().paths.push((kind, path));
    }

    fn statement(&mut self, v: &[Token<'a>], from: usize, to: usize) {
        if self.import(v, from, to) || self.export(v, from, to) {
            return;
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
                "export" | "declare" | "abstract" | "async" | "import" => (),
                "const" if word(v, i + 1) == "enum" => (),
                _ => break,
            }
            i += 1;
        }
        let next = word(v, i + 1);
        let mut names = match word(v, i) {
            // The statement holds nothing else.
            _ if i >= to => vec![],
            w @ ("const" | "let" | "var") => {
                let names = variables(v, i + 1, to);
                // Other code can assign it, and then has to move too.
                if let Some(first) = names.first().filter(|_| w != "const") {
                    self.items.entry(first).or_default().opaque = true;
                }
                names
            }
            "function" if next == "*" => vec![word(v, i + 2)],
            "function" | "class" | "interface" | "type" | "enum" | "namespace" | "module" => {
                vec![next]
            }
            // `import x = require("./x")`
            w if i > from && word(v, i - 1) == "import" => vec![w],
            _ => vec![],
        };
        names.retain(|w| name(w));
        if default {
            names.push("default");
        }
        self.declare(&names, v, from, to);
    }
}

pub(super) fn declarations(text: &str, lang: Lang) -> Result<Declarations<'_>, String> {
    let v = tokens(text, lang)?;
    let mut out = Declarations::default();
    let Some(list) = statements(&v) else {
        return Ok(out);
    };
    out.split = true;
    for &(from, to) in &list {
        out.statement(&v, from, to);
    }
    for (from, to) in list {
        out.complete(&v, from, to);
    }
    Ok(out)
}
