//! Runtime imports that can lead to any file of the project. A comparison needs
//! them to tell which changes can close a cycle that the graph does not show.

use super::{
    extract::{imports, may_hold_elements, overlooked, Import},
    js_config::{strip_js_extension, JsResolver, Settings},
    lex::{language, script, Lang},
    paths::{dir, join, skip},
    resolve::Index,
};
use crate::fingerprint::digest;
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// Unresolved imports listed one by one, here and in the diagnostics.
pub(super) const MAX_UNKNOWN: usize = 1_000;

type Sources = Map<String, (Lang, String)>;

/// Files that hold no code, such as styles or images.
pub(super) fn asset(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or("").to_ascii_lowercase();
    let ext = path.rsplit_once('.').map_or("", |(_, ext)| ext);
    matches!(
        ext,
        "css" | "scss" | "sass" | "less" | "json" | "svg" | "png" | "jpg" | "jpeg"
    ) || matches!(
        ext,
        "gif" | "webp" | "avif" | "ico" | "woff" | "woff2" | "ttf" | "otf"
    ) || matches!(
        ext,
        "mp3" | "mp4" | "webm" | "wav" | "txt" | "md" | "html" | "wasm"
    )
}

/// Files that no loader makes code of. An import of `q.graphql` can still lead to
/// `q.graphql.ts`.
pub(super) fn data(path: &str) -> bool {
    let path = path.to_ascii_lowercase();
    let ext = path.rsplit_once('.').map_or("", |(_, ext)| ext);
    matches!(
        ext,
        "yml" | "yaml" | "toml" | "xml" | "csv" | "sql" | "graphql" | "gql" | "sh" | "lock" | "pdf"
    )
}

/// The name by which an import can ask for this file, without any extension: the
/// one of its folder for an index.
fn asked(path: &str) -> String {
    let path = path.split('?').next().unwrap_or("").to_ascii_lowercase();
    let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
    let name = name.split('.').find(|part| !part.is_empty());
    match name {
        Some("index") => folder.rsplit('/').next().unwrap_or("").to_owned(),
        _ => name.unwrap_or("").to_owned(),
    }
}

/// Identifies `asked` without showing the text of an import.
pub(super) fn asked_id(path: &str) -> String {
    digest(asked(path))
}

/// Whether the file holds code in a language that is not read.
fn component(path: &str) -> bool {
    let path = path.split('?').next().unwrap_or("").to_ascii_lowercase();
    script(&path) == Some(true) && language(&path).is_none()
}

/// Whether only its folder makes this file a test, so that it can also be a part
/// of the program. Nothing but a test loads `a.test.ts`.
fn helper(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    !name.contains(".test.") && !name.contains(".spec.") && !path.contains("__tests__/")
}

/// Which tests an import without a target could load.
enum Guess {
    None,
    /// Those with this name, and whether they can be named like a test.
    Named(String, bool),
    Any,
}

/// The files read by a capture and what resolves their imports.
pub(super) struct Project<'a> {
    pub index: &'a Index<'a>,
    pub sources: &'a Sources,
    /// JavaScript and TypeScript tests. They are not in the graph.
    pub tests: &'a Sources,
    pub digests: &'a Map<String, String>,
    pub go_roots: &'a Map<String, String>,
    pub js: &'a JsResolver,
    pub settings: Settings<'a>,
    /// Names of code files without their last extension.
    stems: Set<String>,
}

impl<'a> Project<'a> {
    pub fn new(
        index: &'a Index<'a>,
        [sources, tests]: [&'a Sources; 2],
        digests: &'a Map<String, String>,
        go_roots: &'a Map<String, String>,
        js: &'a JsResolver,
        settings: Settings<'a>,
    ) -> Self {
        let names = digests.keys().map(|f| f.to_ascii_lowercase());
        let code = names.filter(|f| language(f).is_some());
        let stem = |f: String| Some(f.rsplit('/').next()?.rsplit_once('.')?.0.to_owned());
        Self {
            index,
            sources,
            tests,
            digests,
            go_roots,
            js,
            settings,
            stems: code.filter_map(stem).collect(),
        }
    }

    /// Whether an import without a target leads out of the project or to a file
    /// that holds no code.
    pub fn outside(&self, file: &str, path: &str, reason: &str) -> bool {
        if reason == "package_or_alias" && self.js.installs(file, path) && !self.based(file, path) {
            return true;
        }
        // `~/theme.css` can name `theme.css.ts`.
        let name = path.split('?').next().unwrap_or("").rsplit('/').next();
        let name = name.unwrap_or("").to_ascii_lowercase();
        asset(path) && !self.stems.contains(&name)
    }

    /// The same for an import of types.
    pub fn outside_types(&self, file: &str, path: &str, reason: &str) -> bool {
        let named = reason == "package_or_alias" && !self.based(file, path);
        self.outside(file, path, reason) || named && self.js.describes(file, path)
    }

    /// The code to which a manifest leads with this path when no source fits: a
    /// test, a file too large to read or one that is never read. A file of a build
    /// folder counts as the source that it comes from.
    pub fn unread(&self, path: &str) -> Option<String> {
        let code = |f: &str| matches!(language(f), Some("javascript" | "typescript"));
        let built = |name: &str| matches!(name, "dist" | "build" | "out");
        let hidden = |name: &str| skip(&name.to_ascii_lowercase());
        // No change is reported there.
        if path.split('/').any(|name| name == "node_modules") {
            return None;
        }
        if component(path)
            || path.split('/').take_while(|name| !built(name)).any(hidden)
            || code(path) && self.digests.contains_key(path)
        {
            return Some(path.to_owned());
        }
        let stem = strip_js_extension(path).unwrap_or(path);
        ["", "/index"].iter().find_map(|index| {
            let start = format!("{stem}{index}.");
            let files = self.digests.range(start.clone()..).map(|(f, _)| f);
            let mut files = files.take_while(|f| f.starts_with(&start));
            // Not `b.test.ts` for `b`.
            let found = files.find(|f| code(f) && !f[start.len()..].contains(['.', '/']));
            found.cloned()
        })
    }

    /// Whether `baseUrl` can give a package name to a file that is not read.
    fn based(&self, file: &str, path: &str) -> bool {
        let Some(base) = self.js.base_url(file) else {
            return false;
        };
        let (first, rest) = path.split_once('/').unwrap_or((path, ""));
        let folder = join(base, first).map(|folder| folder + "/");
        component(path)
            || join(base, path).is_some_and(|file| self.unread(&file).is_some())
            || rest.to_ascii_lowercase().split('/').any(skip)
            || folder.is_some_and(|folder| {
                let mut inside = self.digests.range(folder.clone()..);
                inside.next().is_some_and(|(f, _)| f.starts_with(&folder))
            })
    }

    /// `path` is the text of an import that leads to no known file.
    fn guess(&self, file: &str, path: &str, reason: &str) -> Guess {
        // `${` comes from a template that writes code.
        let literal = !path.is_empty() && !path.contains("${");
        if !literal || !matches!(reason, "package_or_alias" | "external_or_missing") {
            return Guess::None;
        }
        // Another file that is not read can load any test.
        if component(path) {
            return Guess::Any;
        }
        if path.starts_with('.') {
            let target = join(dir(file), path).unwrap_or_default();
            let built = target.to_ascii_lowercase().split('/').any(skip);
            return if built || language(&target).is_some() {
                Guess::None
            } else {
                Guess::Any
            };
        }
        if path.contains('/') {
            Guess::Named(asked(path), !helper(&format!("{path}.")))
        } else if path.contains(':') {
            Guess::None
        } else {
            Guess::Any
        }
    }

    /// Whether this import exists at runtime.
    pub fn runs(&self, file: &str, import: &Import) -> bool {
        import.kind != "type" && !(import.inline_types && self.js.drops_inline_types(file))
    }

    /// Other files to which this import also leads, even if they are not read.
    /// `target` is the one that was found.
    pub fn others(&self, file: &str, import: &Import, target: &str) -> Set<String> {
        let unread = |path: &str| self.unread(path);
        let (path, kind) = (&import.path, import.kind);
        self.js
            .others(file, path, kind, target, self.sources, unread)
    }

    fn candidates(
        &self,
        file: &str,
        lang: Lang,
        import: &Import,
        among: &'a Sources,
    ) -> Result<Set<&'a str>, &'static str> {
        self.index
            .candidates(file, lang, import, among, self.go_roots, self.js)
    }
}

struct Item<'a> {
    file: &'a str,
    line: usize,
    reason: &'a str,
    id: String,
    /// See `asked_id`.
    asked: Option<String>,
    /// The files to which it is known to lead besides the link of the graph, or the
    /// path of a relative import, without the ending that it leaves out.
    toward: Vec<String>,
    /// See `JsResolver::borrows`.
    borrowed: bool,
    /// Tests that this import leads to.
    tests: Set<&'a str>,
    guess: Guess,
}

impl Item<'_> {
    fn place(&self) -> Value {
        let mut item = json!({"file":self.file,"line":self.line,"reason":self.reason,"id":self.id});
        if !self.toward.is_empty() {
            item["toward"] = json!(self.toward);
        }
        item
    }
}

/// The first imports that can lead anywhere, and the number of them all.
#[derive(Default)]
pub(super) struct Open<'a> {
    count: usize,
    items: Vec<Item<'a>>,
}

impl<'a> Open<'a> {
    /// `others` are the files that a known import can also lead to.
    pub fn add(
        &mut self,
        project: &Project<'a>,
        file: &'a str,
        lang: Lang,
        import: &Import,
        reason: &'a str,
        others: &Set<String>,
    ) {
        self.count += 1;
        if self.items.len() == MAX_UNKNOWN {
            return;
        }
        let path = &import.path;
        // `.` and `..` name a folder.
        let target = match path.starts_with('.') {
            true => join(dir(file), path).unwrap_or_default(),
            false => path.clone(),
        };
        let settings = match path.chars().next() {
            None => Map::new(),
            Some('.') => project.settings.replacements(file, &target),
            Some(_) => project.settings.context(file, path),
        };
        // Without its text, only the whole file tells where it can lead.
        let whole = path.is_empty().then(|| &project.digests[file]);
        let sources = project.candidates(file, lang, import, project.sources);
        let tests = project.candidates(file, lang, import, project.tests);
        let (mut sources, mut tests) = (sources.unwrap_or_default(), tests.unwrap_or_default());
        let known: Vec<_> = others.iter().cloned().collect();
        sources.extend(others.iter().map(String::as_str));
        let others = others.iter().filter_map(|f| project.tests.get_key_value(f));
        tests.extend(others.map(|(f, _)| f.as_str()));
        let place = (dir(file), import.kind, path, whole);
        self.items.push(Item {
            file,
            line: import.line,
            reason,
            id: digest(json!([place, sources, tests, settings]).to_string()),
            asked: (!path.is_empty()).then(|| asked_id(&target)),
            toward: match path.starts_with('.') {
                _ if !known.is_empty() => known,
                true => join(dir(file), path.split('?').next().unwrap_or(""))
                    .into_iter()
                    .collect(),
                false => Vec::new(),
            },
            borrowed: reason == "package_or_alias"
                && project.js.borrows(file, path)
                && !project.based(file, path),
            guess: project.guess(file, path, if tests.is_empty() { reason } else { "" }),
            tests,
        });
    }

    /// Imports of this file that `imports` did not find.
    pub fn add_overlooked(
        &mut self,
        project: &Project<'a>,
        file: &'a str,
        lang: Lang,
        found: &[Import],
    ) {
        let text = &project.sources[file].1;
        for import in overlooked(text, lang, may_hold_elements(file), found) {
            let known = project.candidates(file, lang, &import, project.sources);
            let reason = match known {
                _ if import.kind == "unread" => "unread",
                Ok(found) if found.len() == 1 => "overlooked",
                Ok(found) if found.is_empty() => "external_or_missing",
                Ok(_) => "ambiguous_path",
                Err(reason) => reason,
            };
            if !project.outside(file, &import.path, reason) {
                self.add(project, file, lang, &import, reason, &Set::new());
            }
        }
    }

    /// Tests that the program imports and that lead back to an open import, so
    /// that a cycle could pass through them.
    fn tests(
        &self,
        project: &Project<'a>,
        links: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Vec<Value> {
        let mut previous = Map::<&str, Vec<&str>>::new();
        for (from, to) in links {
            previous.entry(to).or_default().push(from);
        }
        let mut named = Map::<_, Vec<&str>>::new();
        for test in project.tests.keys() {
            named.entry(asked(test)).or_default().push(test);
        }
        let mut any = false;
        let mut guessed = |guess: &Guess| -> Vec<&'a str> {
            match guess {
                Guess::Named(name, marked) => {
                    let found = named.get(name).into_iter().flatten().copied();
                    found.filter(|t| *marked || helper(t)).collect()
                }
                Guess::Any if !std::mem::replace(&mut any, true) => {
                    let all = project.tests.keys().map(String::as_str);
                    all.filter(|t| helper(t)).collect()
                }
                _ => Vec::new(),
            }
        };
        let mut back: Vec<&str> = self.items.iter().map(|i| i.file).collect();
        let mut entered = Map::new();
        // The last ones come out first: an import explains better than a guess.
        let guesses = self.items.iter();
        let guesses = guesses.flat_map(|i| guessed(&i.guess).into_iter().map(move |t| (t, i)));
        let mut queue: Vec<_> = guesses.collect();
        for item in &self.items {
            queue.extend(item.tests.iter().map(|t| (*t, item)));
        }
        while let Some((test, item)) = queue.pop() {
            if entered.contains_key(test) {
                continue;
            }
            entered.insert(test, item);
            let (lang, text) = &project.tests[test];
            let Ok(mut found) = imports(text, lang) else {
                back.push(test);
                continue;
            };
            found.extend(overlooked(text, lang, may_hold_elements(test), &found));
            for import in found.iter().filter(|i| project.runs(test, i)) {
                let sources = project.candidates(test, lang, import, project.sources);
                let reason = sources.as_ref().err().copied().unwrap_or("");
                let tests = project.candidates(test, lang, import, project.tests);
                let tests = tests.unwrap_or_default();
                queue.extend(tests.iter().map(|t| (*t, item)));
                let targets: Vec<_> = sources
                    .unwrap_or_default()
                    .into_iter()
                    .chain(tests)
                    .collect();
                if targets.is_empty() && !project.outside(test, &import.path, reason) {
                    back.push(test);
                    let guess = project.guess(test, &import.path, reason);
                    queue.extend(guessed(&guess).into_iter().map(|t| (t, item)));
                }
                // As in the program, such an import is an open one.
                if targets
                    .iter()
                    .any(|target| !project.others(test, import, target).is_empty())
                {
                    back.push(test);
                }
                for target in targets {
                    previous.entry(target).or_default().push(test);
                }
            }
        }
        let mut leading = Set::new();
        while let Some(file) = back.pop() {
            if leading.insert(file) {
                back.extend(previous.get(file).into_iter().flatten());
            }
        }
        entered
            .iter()
            .filter(|(test, _)| leading.contains(*test))
            .map(|(test, i)| json!({"file":test,"open":{"file":i.file,"line":i.line}}))
            .collect()
    }

    /// The items alone, if there are any.
    pub fn listed(&self) -> Option<Value> {
        let items: Vec<_> = self.items.iter().map(Item::place).collect();
        (!items.is_empty()).then(|| json!({"truncated":self.count > MAX_UNKNOWN,"items":items}))
    }

    /// `links` are those that exist at runtime.
    pub fn report(
        &self,
        project: &Project<'a>,
        links: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Value {
        let items = self.items.iter();
        let items = items.map(|i| {
            let mut item = i.place();
            if let Some(asked) = &i.asked {
                item["asked"] = json!(asked);
            }
            if i.borrowed {
                item["borrowed"] = json!(true);
            }
            item
        });
        json!({"count":self.count,"truncated":self.count > MAX_UNKNOWN,
            "items":items.collect::<Vec<_>>(),"tests":self.tests(project, links)})
    }
}
