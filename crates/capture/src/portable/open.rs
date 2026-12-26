//! Runtime imports that can lead to any file of the project. A comparison needs
//! them to tell which changes can close a cycle that the graph does not show.

use super::{
    extract::{imports, may_hold_elements, overlooked, Import},
    js_config::{JsResolver, Settings},
    lex::{language, Lang},
    paths::dir,
    resolve::Index,
};
use crate::fingerprint::digest;
use serde_json::{json, Value};
use std::collections::{BTreeMap as Map, BTreeSet as Set};

/// Unresolved imports listed one by one, here and in the diagnostics.
pub(super) const MAX_UNKNOWN: usize = 1_000;

type Sources = Map<String, (Lang, String)>;

/// Files that hold no code, such as styles or images.
fn asset(path: &str) -> bool {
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
        if reason == "package_or_alias" && self.js.installs(file, path) {
            return true;
        }
        // `~/theme.css` can name `theme.css.ts`.
        let name = path.split('?').next().unwrap_or("").rsplit('/').next();
        let name = name.unwrap_or("").to_ascii_lowercase();
        asset(path) && !self.stems.contains(&name)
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
    /// Tests that this import can lead to.
    tests: Set<&'a str>,
}

/// The first imports that can lead anywhere, and the number of them all.
#[derive(Default)]
pub(super) struct Open<'a> {
    count: usize,
    items: Vec<Item<'a>>,
}

impl<'a> Open<'a> {
    pub fn add(
        &mut self,
        project: &Project<'a>,
        file: &'a str,
        lang: Lang,
        import: &Import,
        reason: &'a str,
    ) {
        self.count += 1;
        if self.items.len() == MAX_UNKNOWN {
            return;
        }
        let path = &import.path;
        let named = !path.is_empty() && !path.starts_with('.');
        let settings = named.then(|| project.settings.context(file, path));
        // Without its text, only the whole file tells where it can lead.
        let whole = path.is_empty().then(|| &project.digests[file]);
        let sources = project.candidates(file, lang, import, project.sources);
        let tests = project.candidates(file, lang, import, project.tests);
        let (sources, tests) = (sources.unwrap_or_default(), tests.unwrap_or_default());
        let place = (dir(file), import.kind, path, whole);
        self.items.push(Item {
            file,
            line: import.line,
            reason,
            id: digest(json!([place, sources, tests, settings]).to_string()),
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
                self.add(project, file, lang, &import, reason);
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
        let mut back: Vec<&str> = self.items.iter().map(|i| i.file).collect();
        let mut entered = Map::new();
        let first = self
            .items
            .iter()
            .flat_map(|i| i.tests.iter().map(move |t| (*t, i)));
        let mut queue: Vec<_> = first.collect();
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
            for import in found.iter().filter(|i| i.kind != "type") {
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

    /// `links` are those that exist at runtime.
    pub fn report(
        &self,
        project: &Project<'a>,
        links: impl Iterator<Item = (&'a str, &'a str)>,
    ) -> Value {
        let items = self.items.iter();
        let items = items.map(|i| json!({"file":i.file,"line":i.line,"reason":i.reason,"id":i.id}));
        json!({"count":self.count,"truncated":self.count > MAX_UNKNOWN,
            "items":items.collect::<Vec<_>>(),"tests":self.tests(project, links)})
    }
}
