//! Names that JavaScript and TypeScript files exchange, and what each
//! top-level declaration needs. Lexical: a word shared with a local variable
//! counts as a use, and a file that cannot be split safely yields nothing.

use super::extract::{literal, type_only, word};
use super::lex::{tokens, Lang, Token};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// One name taken from another file. Without `symbol`, the whole module.
pub(super) struct Binding {
    /// Position of the statement, shared by all its names.
    pub statement: usize,
    pub path: String,
    pub kind: &'static str,
    pub symbol: Option<String>,
    pub local: Option<String>,
    /// Marked `type` inside the braces. The project settings decide.
    pub inline_type: bool,
}

#[derive(Default)]
pub(super) struct Item {
    pub uses: Set<String>,
    /// Modules reached from inside the declaration, such as `import("./x")`.
    pub paths: Vec<(&'static str, String)>,
    /// Something in the declaration has an unknown target.
    pub opaque: bool,
}

#[derive(Default)]
pub(super) struct Declarations {
    pub bindings: Vec<Binding>,
    pub items: Map<String, Item>,
    /// Whether the file could be split into declarations.
    pub split: bool,
}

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
    for (i, t) in v.iter().enumerate() {
        if t.broken {
            return None;
        }
        if open.is_empty() && i > from && starts(v, i) {
            // A decorator belongs to the class that follows.
            let decorated = word(v, from) == "@" && !v[from..i].iter().any(|t| t.word() == "class");
            if !decorated {
                list.push((from, i));
                from = i;
            }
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

fn body(v: &[Token], from: usize, to: usize) -> Item {
    let mut item = Item::default();
    for i in from..to {
        let t = v[i];
        if t.quoted {
            // Templates hold code. Scanning too much only adds caution.
            if t.dynamic || t.text.contains('{') {
                item.uses.extend(
                    t.text
                        .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
                        .filter(|s| name(s))
                        .map(str::to_owned),
                );
            }
            continue;
        }
        let w = t.word();
        let before = if i > 0 { word(v, i - 1) } else { "" };
        let member = before == "." && (i < 2 || word(v, i - 2) != ".");
        if !name(w) || member {
            continue;
        }
        if matches!(w, "import" | "require") && word(v, i + 1) == "(" {
            match literal(v, i + 2).filter(|_| matches!(word(v, i + 3), ")" | ",")) {
                Some(path) => item.paths.push((
                    if w == "require" { "require" } else { "dynamic" },
                    path.to_owned(),
                )),
                None => item.opaque = true,
            }
            continue;
        }
        let key = matches!(before, "{" | ",") && word(v, i + 1) == ":";
        if !key && w != "default" {
            item.uses.insert(w.to_owned());
        }
    }
    item
}

/// `{ a, type b as c }`, starting at the brace: imported name, local name and
/// whether it is marked as a type.
fn braces(v: &[Token], from: usize) -> Vec<(String, String, bool)> {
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
            [one] => list.push((one.to_owned(), one.to_owned(), marked)),
            [one, "as", two] => list.push((one.to_owned(), two.to_owned(), marked)),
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
fn variables(v: &[Token], from: usize, to: usize) -> Vec<String> {
    let mut names = Vec::new();
    if matches!(word(v, from), "{" | "[") {
        let end = closing(v, from);
        let inside = v[from..end.min(to)].iter().map(|t| t.word());
        names.extend(inside.filter(|w| name(w)).map(str::to_owned));
    } else if name(word(v, from)) {
        names.push(word(v, from).to_owned());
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
                names.push(word(v, i + 1).to_owned())
            }
            _ => (),
        }
    }
    names
}

impl Declarations {
    fn bind(
        &mut self,
        (statement, path, kind): (usize, &str, &'static str),
        symbol: Option<&str>,
        local: Option<&str>,
    ) -> &mut Binding {
        self.bindings.push(Binding {
            statement,
            path: path.to_owned(),
            kind,
            symbol: symbol.map(str::to_owned),
            local: local.map(str::to_owned),
            inline_type: false,
        });
        self.bindings.last_mut().unwrap()
    }

    fn declare(&mut self, name: &str, v: &[Token], from: usize, to: usize) {
        let found = body(v, from, to);
        // Overloads and merged declarations move together.
        let item = self.items.entry(name.to_owned()).or_default();
        item.uses.extend(found.uses);
        item.paths.extend(found.paths);
        item.opaque |= found.opaque;
    }

    /// Returns false when the statement is not an import.
    fn import(&mut self, v: &[Token], from: usize, to: usize) -> bool {
        if word(v, from) != "import" || matches!(word(v, from + 1), "(" | ".") {
            return false;
        }
        if let Some(path) = literal(v, from + 1) {
            self.bind((from, path, "side_effect"), None, None);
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
                        let binding = self.bind(origin, Some(&symbol), Some(&local));
                        binding.inline_type = inline_type;
                    }
                    i = closing(v, i);
                }
                "*" => {
                    self.bind(origin, None, Some(word(v, i + 2)));
                    i += 2;
                }
                w if name(w) => {
                    self.bind(origin, Some("default"), Some(w));
                }
                _ => (),
            }
            i += 1;
        }
        true
    }

    /// `export { a }`, `export { a } from` and `export * from`.
    fn export(&mut self, v: &[Token], from: usize, to: usize) -> bool {
        let types = word(v, from + 1) == "type" && matches!(word(v, from + 2), "{" | "*");
        let at = from + 1 + usize::from(types);
        if word(v, from) != "export" || !matches!(word(v, at), "{" | "*") {
            return false;
        }
        let kind = if types { "type" } else { "reexport" };
        let path = source(v, at, to).map(|i| literal(v, i + 1).unwrap_or(""));
        if word(v, at) == "*" {
            let Some(path) = path else { return true };
            self.bind((from, path, kind), None, None);
            if word(v, at + 1) == "as" {
                self.reexport(v[at + 2].text, kind, path);
            }
            return true;
        }
        for (local, exported, _) in braces(v, at) {
            if let Some(path) = path {
                self.bind((from, path, kind), Some(&local), None);
                self.reexport(&exported, kind, path);
            } else if local != exported {
                let item = self.items.entry(exported).or_default();
                item.uses.insert(local);
            }
        }
        true
    }

    fn reexport(&mut self, name: &str, kind: &'static str, path: &str) {
        let item = self.items.entry(name.to_owned()).or_default();
        item.paths.push((kind, path.to_owned()));
    }

    fn statement(&mut self, v: &[Token], from: usize, to: usize) {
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
        if default {
            self.declare("default", v, from, to);
        }
        let next = word(v, i + 1);
        match word(v, i) {
            "const" | "let" | "var" => {
                for name in variables(v, i + 1, to) {
                    self.declare(&name, v, from, to);
                }
            }
            "function" if next == "*" => self.declare(word(v, i + 2), v, from, to),
            "function" | "class" | "interface" | "type" | "enum" | "namespace" | "module"
                if name(next) =>
            {
                self.declare(next, v, from, to)
            }
            // `import x = require("./x")`
            w if word(v, i.saturating_sub(1)) == "import" && name(w) => self.declare(w, v, i, to),
            _ => (),
        }
    }
}

pub(super) fn declarations(text: &str, lang: Lang) -> Result<Declarations, String> {
    let v = tokens(text, lang)?;
    let mut out = Declarations::default();
    let Some(list) = statements(&v) else {
        return Ok(out);
    };
    out.split = true;
    for (from, to) in list {
        out.statement(&v, from, to);
    }
    Ok(out)
}
