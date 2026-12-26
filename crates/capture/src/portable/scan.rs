//! Tokens of JavaScript and TypeScript code, with the parts that hide code in
//! text: templates, regular expressions and JSX. It gives up on doubt, so that
//! no caller takes code it did not read for absent.
//!
//! Each template, each JSX element and each `{}` in them comes between
//! parentheses, whatever the source shows.

use super::lex::Token;

/// Same limit as the other tokenizer.
const MAX_TOKENS: usize = 200_000;
/// Longer words are data. Names are copied to each declaration that uses them.
const MAX_NAME: usize = 256;

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    /// Between brackets, up to this one.
    Code(u8),
    /// Between the parentheses of `if ()`, which give no value.
    Condition,
    /// Between backticks.
    Template,
    /// `${}` in a template, `{}` in JSX.
    Hole,
    /// Between `<Name` and `>`.
    Tag,
    /// Between `<Name>` and `</Name>`.
    Text,
}

/// Reserved words after which code goes on, so `/` opens a regular expression.
/// `void` can also end a type.
pub(super) fn opens(word: &str) -> bool {
    matches!(
        word,
        "return" | "throw" | "typeof" | "delete" | "new" | "in" | "instanceof" | "case"
    ) || matches!(
        word,
        "do" | "else" | "extends" | "default" | "export" | "import" | "const" | "var" | "enum"
    ) || matches!(word, "function" | "class" | "if" | "while" | "for")
}

/// JavaScript also ends a line, and a comment, on two rare characters.
fn newline(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Words other than reserved ones that can come before a string.
fn introduces(word: &str) -> bool {
    matches!(
        word,
        "from" | "as" | "is" | "satisfies" | "assert" | "static" | "get" | "set" | "async" | "of"
    ) || matches!(
        word,
        "readonly" | "declare" | "abstract" | "override" | "accessor" | "module" | "let"
    ) || matches!(
        word,
        "public" | "private" | "protected" | "keyof" | "await" | "yield" | "void"
    )
}

fn part(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

struct Scan<'a> {
    text: &'a str,
    at: usize,
    line: usize,
    jsx: bool,
    /// Whether a word is too long to be a name.
    long: bool,
    out: Vec<Token<'a>>,
    stack: Vec<Mode>,
}

impl<'a> Scan<'a> {
    fn rest(&self) -> &'a str {
        &self.text[self.at..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn skip(&mut self, n: usize) {
        // `\r\n` is one line.
        let lines = self.rest().char_indices().take_while(|(i, _)| *i < n);
        let lines = lines.filter(|(i, c)| {
            newline(*c) && !(*c == '\r' && self.rest()[i + 1..].starts_with('\n'))
        });
        self.line += lines.count();
        self.at += n;
    }

    fn push(&mut self, n: usize, ends: bool) {
        self.long |= n > MAX_NAME;
        self.out.push(Token {
            line: self.line,
            text: &self.rest()[..n],
            quoted: false,
            dynamic: false,
            ends,
        });
        self.skip(n);
    }

    fn quoted(&mut self, n: usize, value: &'a str, dynamic: bool) {
        self.out.push(Token {
            line: self.line,
            text: value,
            quoted: true,
            dynamic,
            ends: true,
        });
        self.skip(n);
    }

    /// A parenthesis that the source does not have.
    fn mark(&mut self, text: &'static str) {
        self.out.push(Token {
            line: self.line,
            text,
            quoted: false,
            dynamic: false,
            ends: text == ")",
        });
    }

    fn open(&mut self, mode: Mode) {
        self.mark("(");
        self.stack.push(mode);
    }

    fn close(&mut self) {
        self.stack.pop();
        self.mark(")");
    }

    fn word(&self) -> &'a str {
        let rest = self.rest();
        &rest[..rest.find(|c| !part(c)).unwrap_or(rest.len())]
    }

    /// Whether this division could open a regular expression that holds a quote
    /// or a comment mark, and so hide code when read as a division.
    fn hides(&self) -> bool {
        let rest = &self.rest()[1..];
        let end = rest.find(|c| c == '/' || newline(c)).unwrap_or(rest.len());
        let (inside, after) = rest.split_at(end);
        after.starts_with('/')
            && (inside.contains(['\'', '"', '`'])
                || inside.contains('[') && matches!(after.as_bytes().get(1), Some(b'/' | b'*')))
    }

    fn comment(&mut self) -> Option<bool> {
        let rest = self.rest();
        if rest.starts_with("//") {
            self.skip(rest.find(newline).unwrap_or(rest.len()));
        } else if let Some(body) = rest.strip_prefix("/*") {
            self.skip(body.find("*/")? + 4);
        } else {
            return Some(false);
        }
        Some(true)
    }

    fn string(&mut self, quote: char) -> Option<()> {
        let rest = self.rest();
        let mut dynamic = false;
        let mut chars = rest.char_indices().skip(1);
        while let Some((i, c)) = chars.next() {
            match c {
                c if c == quote => {
                    self.quoted(i + 1, &rest[1..i], dynamic);
                    return Some(());
                }
                '\n' => return None,
                '\\' => {
                    dynamic = true;
                    if chars.next()?.1 == '\r' {
                        chars.next();
                    }
                }
                _ => (),
            }
        }
        None
    }

    fn regex(&mut self) -> Option<()> {
        let rest = self.rest();
        let mut class = false;
        let mut chars = rest.char_indices().skip(1);
        while let Some((i, c)) = chars.next() {
            match c {
                '/' if !class => {
                    self.quoted(i + 1, &rest[1..i], true);
                    let flags = self.word().len();
                    self.skip(flags);
                    return Some(());
                }
                '\n' => return None,
                '\\' => {
                    chars.next();
                }
                '[' => class = true,
                ']' => class = false,
                _ => (),
            }
        }
        None
    }

    /// Whether `<` starts an element rather than a comparison or a type.
    fn element(&self) -> bool {
        let rest = &self.rest()[1..];
        if !self.jsx || self.out.last().is_some_and(|t| t.ends) {
            return false;
        }
        let name = &rest[..rest.find(|c| !part(c)).unwrap_or(rest.len())];
        let next = rest[name.len()..].trim_start();
        if name.is_empty() {
            return next.starts_with('>');
        }
        // `<T,>() =>`, `<T extends U>() =>`, `<const T>() =>`
        !next.starts_with(',')
            && !(next.starts_with("extends")
                && !next[7..].trim_start().starts_with(['=', '>', '/']))
            && name != "const"
    }

    fn child(&self) -> bool {
        let next = self.rest()[1..].chars().next();
        next.is_some_and(|c| part(c) || c == '>')
    }

    /// After `<`: a component is a name, `<div>` is not.
    fn tag(&mut self) {
        self.open(Mode::Tag);
        self.skip(1);
        let name = self.word();
        let next = self.rest()[name.len()..].chars().next();
        if name.starts_with(|c: char| !c.is_ascii_lowercase()) || next == Some('.') {
            self.push(name.len(), true);
        } else {
            self.skip(name.len());
        }
        let others = self.rest();
        let end = others.find(|c| !part(c) && !matches!(c, '.' | '-' | ':'));
        self.skip(end.unwrap_or(others.len()));
    }

    fn code(&mut self, c: char) -> Option<()> {
        let last = self.out.last().copied();
        let ends = last.is_some_and(|t| t.ends);
        let next = self.rest()[c.len_utf8()..].chars().next();
        let word = last.map_or("", |t| t.word());
        let member = self.out.len() > 1 && self.out[self.out.len() - 2].word() == ".";
        match c {
            '\'' | '"' => {
                // Two values in a row: this is text, or was not read well.
                let row = last.is_some_and(|t| t.ends && t.line == self.line);
                if row && word != "}" && (member || !introduces(word)) {
                    return None;
                }
                return self.string(c);
            }
            '`' => {
                self.open(Mode::Template);
                self.skip(1);
            }
            // Here only the grammar can tell.
            '/' if matches!(word, "}" | ">") => return None,
            '/' if !ends => return self.regex(),
            '/' if self.hides() => return None,
            '<' if self.element() => self.tag(),
            '(' | '[' | '{' => {
                let mut after = last.filter(|t| !t.ends).map_or("", |t| t.word());
                // `for await (`
                if word == "await" && self.out.len() > 1 {
                    after = self.out[self.out.len() - 2].word();
                }
                self.stack.push(match c {
                    '(' if matches!(after, "if" | "while" | "for") => Mode::Condition,
                    '(' => Mode::Code(b')'),
                    '[' => Mode::Code(b']'),
                    _ => Mode::Code(b'}'),
                });
                self.push(1, false);
            }
            ')' | ']' | '}' => match self.stack.last()? {
                Mode::Code(end) if *end as char == c => {
                    self.stack.pop();
                    self.push(1, true);
                }
                Mode::Condition if c == ')' => {
                    self.stack.pop();
                    self.push(1, false);
                }
                Mode::Hole if c == '}' => {
                    self.close();
                    self.skip(1);
                }
                _ => return None,
            },
            '=' if next == Some('>') => self.push(2, false),
            '.' if self.rest().starts_with("...") => self.push(3, false),
            // `i++ / 2`, not `++i`.
            '+' | '-' if next == Some(c) => {
                self.push(2, ends && last.is_some_and(|t| t.line == self.line))
            }
            // `value!` in TypeScript, not `!value`.
            '!' => {
                let glued = !self.text[..self.at].ends_with(char::is_whitespace)
                    || word != "}" && last.is_some_and(|t| t.line == self.line);
                self.push(1, ends && glued && next != Some('='))
            }
            c if part(c) => {
                let last = word;
                let word = self.word();
                let done = last == "." || word == "const" && last == "as";
                let mut end = word.len();
                // `1.` and `1.e3` are numbers.
                let digits = word.bytes().all(|b| b.is_ascii_digit() || b == b'_');
                if digits && c.is_ascii_digit() && last != "." {
                    let rest = &self.rest()[end..];
                    if let Some(decimals) = rest.strip_prefix('.') {
                        end += 1 + decimals.find(|c| !part(c)).unwrap_or(decimals.len());
                    }
                }
                self.push(end, done || !opens(word));
            }
            // An escaped name, or no code at all.
            c if c == '\\' || !c.is_ascii() => return None,
            _ => self.push(1, false),
        }
        Some(())
    }

    fn step(&mut self, c: char) -> Option<()> {
        match self.stack.last().copied() {
            Some(Mode::Template) => {
                let rest = self.rest();
                match c {
                    '`' => {
                        self.close();
                        self.skip(1);
                    }
                    '\\' => {
                        let escaped = rest[1..].chars().next()?;
                        self.skip(1 + escaped.len_utf8());
                    }
                    '$' if rest.starts_with("${") => {
                        self.open(Mode::Hole);
                        self.skip(2);
                    }
                    _ => self.skip(c.len_utf8()),
                }
            }
            Some(Mode::Text) => match c {
                '{' => {
                    self.open(Mode::Hole);
                    self.skip(1);
                }
                '<' if self.rest().starts_with("</") => {
                    let end = self.rest().find('>')?;
                    let named = |c: char| part(c) || c.is_whitespace() || ".-:".contains(c);
                    if !self.rest()[2..end].chars().all(named) {
                        return None;
                    }
                    self.close();
                    self.skip(end + 1);
                }
                '<' if self.child() => self.tag(),
                // Text cannot hold these: this was not an element.
                '<' | '>' | '}' => return None,
                _ => self.skip(c.len_utf8()),
            },
            _ if c.is_whitespace() || c == '\u{feff}' => self.skip(c.len_utf8()),
            _ if self.comment()? => (),
            Some(Mode::Tag) => match c {
                '/' if self.rest().starts_with("/>") => {
                    self.close();
                    self.skip(2);
                }
                '>' => {
                    *self.stack.last_mut()? = Mode::Text;
                    self.skip(1);
                }
                '{' => {
                    self.open(Mode::Hole);
                    self.skip(1);
                }
                '\'' | '"' => {
                    let end = self.rest()[1..].find(c)?;
                    self.skip(end + 2);
                }
                c if part(c) || "-:.=".contains(c) => self.skip(c.len_utf8()),
                _ => return None,
            },
            _ => self.code(c)?,
        }
        Some(())
    }
}

/// Nothing when the text cannot be read with certainty.
pub(super) fn scan(text: &str, jsx: bool) -> Option<Vec<Token<'_>>> {
    let mut scan = Scan {
        text,
        at: 0,
        line: 1,
        jsx,
        long: false,
        out: Vec::new(),
        stack: Vec::new(),
    };
    if text.starts_with("#!") {
        scan.skip(text.find('\n').unwrap_or(text.len()));
    }
    while let Some(c) = scan.peek() {
        if scan.long || scan.out.len() > MAX_TOKENS {
            return None;
        }
        scan.step(c)?;
    }
    (scan.stack.is_empty() && !scan.long).then_some(scan.out)
}
