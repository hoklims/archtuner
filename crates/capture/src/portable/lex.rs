//! Small tokenizer for import declarations, not an AST or a syntax check.
pub(super) type Lang = &'static str;

pub(super) fn language(file: &str) -> Option<Lang> {
    Some(match file.rsplit_once('.')?.1 {
        "ts" | "tsx" | "mts" | "cts" => "typescript",
        "js" | "jsx" | "cjs" | "mjs" => "javascript",
        "py" | "pyi" => "python",
        "go" => "go",
        "java" => "java",
        "cs" => "csharp",
        "php" => "php",
        "rb" => "ruby",
        "c" | "h" => "c",
        "cc" | "cpp" | "cxx" | "hh" | "hpp" | "hxx" => "cpp",
        "rs" => "rust",
        _ => return None,
    })
}

/// Whether a changed file can hold JavaScript (`Some(true)`) or decides the links
/// of another language (`Some(false)`).
pub fn script(path: &str) -> Option<bool> {
    let path = path.to_ascii_lowercase();
    let name = path.rsplit('/').next().unwrap_or("");
    match name.rsplit_once('.')?.1 {
        "vue" | "svelte" | "astro" | "mdx" | "gts" | "gjs" | "marko" | "riot" => Some(true),
        "coffee" | "es6" | "jsm" | "ls" | "civet" | "imba" => Some(true),
        _ if name == "go.mod" => Some(false),
        _ => language(name).map(|l| matches!(l, "javascript" | "typescript")),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Token<'a> {
    pub line: usize,
    pub text: &'a str,
    pub quoted: bool,
    pub dynamic: bool,
    /// Whether an expression can end here. Only `scan` tells.
    pub ends: bool,
}

impl<'a> Token<'a> {
    pub fn word(self) -> &'a str {
        if self.quoted {
            ""
        } else {
            self.text
        }
    }
    pub fn literal(self) -> Option<&'a str> {
        (self.quoted && !self.dynamic && !self.text.is_empty() && self.text.len() <= 1024)
            .then_some(self.text)
    }
}

pub(super) fn tokens(text: &str, lang: Lang) -> Result<Vec<Token<'_>>, String> {
    let s = text.as_bytes();
    let mut at = 0;
    let mut line = 1;
    let hashes = matches!(lang, "python" | "ruby" | "php");
    let slash = !matches!(lang, "python" | "ruby");
    let js = matches!(lang, "javascript" | "typescript");
    let mut v = Vec::<Token>::new();
    while at < s.len() {
        if v.len() >= 200_000 {
            return Err("PORTABLE_TOKEN_LIMIT".into());
        }
        let b = s[at];
        if b.is_ascii_whitespace() {
            line += usize::from(b == b'\n');
            at += 1;
            continue;
        }
        // Some editors start a file with an invisible mark.
        if text[at..].starts_with('\u{feff}') {
            at += '\u{feff}'.len_utf8();
            continue;
        }
        if (hashes && b == b'#') || (slash && s[at..].starts_with(b"//")) {
            while at < s.len() && s[at] != b'\n' {
                at += 1
            }
            continue;
        }
        if slash && s[at..].starts_with(b"/*") {
            at += 2;
            let mut depth = 1;
            while at < s.len() && depth > 0 {
                if s[at..].starts_with(b"*/") {
                    depth -= 1;
                    at += 2
                } else if lang == "rust" && s[at..].starts_with(b"/*") {
                    depth += 1;
                    at += 2
                } else {
                    line += usize::from(s[at] == b'\n');
                    at += 1
                }
            }
            continue;
        }
        let start = at;
        let first_line = line;
        let lifetime = lang == "rust"
            && b == b'\''
            && s.get(at + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            && s.get(at + 2) != Some(&b'\'');
        let regex = js
            && b == b'/'
            && v.last().is_none_or(|t| {
                matches!(
                    t.word(),
                    "=" | "(" | "," | "[" | "{" | ":" | "return" | "=>"
                )
            });
        if (!lifetime && matches!(b, b'\'' | b'"' | 0x60)) || regex {
            let triple = matches!(lang, "python" | "java") && s[at..].starts_with(&[b, b, b]);
            let n = if triple { 3 } else { 1 };
            at += n;
            let value_start = at;
            let mut dynamic = regex || triple || (b == 0x60 && lang != "go");
            let mut closed = false;
            while at < s.len() {
                if s[at] == b && (!triple || s[at..].starts_with(&[b, b, b])) {
                    closed = true;
                    break;
                }
                if s[at] == b'\\' && at + 1 < s.len() {
                    dynamic = true;
                    at += 1
                }
                if s[at] == b'\n' {
                    line += 1;
                    dynamic = true
                }
                at += 1;
            }
            let value = &text[value_start..at];
            if closed {
                at += n
            }
            v.push(Token {
                line: first_line,
                text: value,
                quoted: true,
                dynamic: dynamic || !closed,
                ends: false,
            });
            continue;
        }
        if b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$') || b >= 128 {
            while at < s.len()
                && (s[at].is_ascii_alphanumeric() || matches!(s[at], b'_' | b'$') || s[at] >= 128)
            {
                at += 1
            }
        } else if s[at..].starts_with(b"::") || s[at..].starts_with(b"=>") {
            at += 2
        } else {
            at += 1
        }
        v.push(Token {
            line: first_line,
            text: &text[start..at],
            quoted: false,
            dynamic: false,
            ends: false,
        })
    }
    Ok(v)
}
