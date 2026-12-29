//! Links that the project forbids from one part to another, `forbid_links` in the
//! policy. A part is a folder or a pattern, with the syntax of `exclude_paths`.
use crate::{
    J,
    model::{Boundary, site},
};
use arch_capture::{
    cargo_folders,
    portable::{path_excluded, script},
    read_with_cargo,
};
use serde_json::json;
use std::{collections::BTreeMap as Map, slice::from_ref};

/// What an import can leave out of the path of a file, also after `/index`.
const ENDINGS: [&str; 16] = [
    "", ".ts", ".tsx", ".d.ts", ".mts", ".d.mts", ".cts", ".d.cts", ".js", ".jsx", ".mjs", ".cjs",
    ".vue", ".svelte", ".astro", ".mdx",
];

/// Links listed in a scan. Each rule keeps its full count.
const LISTED: usize = 100;

/// Whether a file is in the part that must not use the other, and in that other.
type Place = (bool, bool);

impl Boundary {
    /// How the reports name it.
    pub fn name(&self) -> String {
        format!("{} must not use {}", self.from, self.to)
    }
    fn place(&self, path: &str) -> Place {
        let inside = |part: &String| path_excluded(path, from_ref(part));
        (inside(&self.from), inside(&self.to))
    }
    /// Whether it separates the same parts. The reason can change.
    pub fn same(&self, other: &Self) -> bool {
        let parts = |r: &Self| [&r.from, &r.to].map(|p| p.trim().trim_end_matches('/').to_owned());
        parts(self) == parts(other)
    }
    /// Whether an import that is not resolved could break it. Some say where they lead.
    pub fn reached_by(&self, import: &J) -> bool {
        let from = self.place(import["file"].as_str().unwrap_or(""));
        let Some(paths) = import["toward"].as_array() else {
            return from.0;
        };
        let mut paths = paths.iter().filter_map(J::as_str).flat_map(|path| {
            let mut ends = [".js", ".jsx", ".mjs", ".cjs"].iter();
            [Some(path), ends.find_map(|end| path.strip_suffix(end))]
        });
        let leads = |p: &str| {
            let mut paths = ["", "/index"]
                .iter()
                .flat_map(|i| ENDINGS.map(|e| format!("{p}{i}{e}")));
            paths.any(|p| crosses(from, self.place(&p)))
        };
        from.0 && paths.any(|p| p.is_some_and(leads))
    }
    /// Whether an import of this file could break it.
    pub fn watches(&self, path: &str) -> bool {
        self.place(path).0
    }
    /// Whether it forbids a link between these files.
    pub fn forbids(&self, from: &str, to: &str) -> bool {
        crosses(self.place(from), self.place(to))
    }
}

/// When one part holds the other, a link inside the smaller one stays free.
fn crosses(from: Place, to: Place) -> bool {
    from.0 && to.1 && !(from.1 && to.0)
}

/// What the rules find in a graph.
pub struct Reading {
    /// The number of the rule and the two files, with the line of the import.
    pub links: Map<(usize, String, String), u64>,
    /// Files read in each part of each rule.
    pub files: Vec<[usize; 2]>,
    /// Whether some link could break the rule.
    pub useful: Vec<bool>,
}

pub fn read(rules: &[Boundary], graph: &J) -> Reading {
    let list = |key: &str| graph[key].as_array().into_iter().flatten();
    let mut places = Map::<&str, Vec<Place>>::new();
    let mut paths = Map::new();
    for m in list("modules") {
        if let (Some(id), Some(path)) = (m["id"].as_str(), m["path"].as_str()) {
            paths.insert(id, path);
            places.insert(id, rules.iter().map(|r| r.place(path)).collect());
        }
    }
    let mut links = Map::new();
    for e in list("edges") {
        let [Some(from), Some(to)] = ["from", "to"].map(|k| e[k].as_str()) else {
            continue;
        };
        let (Some(a), Some(b)) = (places.get(from), places.get(to)) else {
            continue;
        };
        for i in (0..rules.len()).filter(|&i| crosses(a[i], b[i])) {
            let key = (i, paths[from].to_owned(), paths[to].to_owned());
            links
                .entry(key)
                .or_insert_with(|| site(e)["line"].as_u64().unwrap_or(1));
        }
    }
    let count = |i: usize, f: fn(&Place) -> bool| places.values().filter(|p| f(&p[i])).count();
    let files: Vec<_> = (0..rules.len())
        .map(|i| [count(i, |p| p.0), count(i, |p| p.1)])
        .collect();
    let useful = (0..rules.len())
        .map(|i| {
            let shared = count(i, |p| p.0 && p.1);
            !files[i].contains(&0) && files[i] != [shared, shared]
        })
        .collect();
    Reading {
        links,
        files,
        useful,
    }
}

/// Imports of the files that a rule watches which could lead to the other part.
fn unresolved(rules: &[Boundary], raw: &J) -> J {
    let open = &raw["coverage"]["open_imports"];
    let list = |v: &'static str, from: &J| from[v].as_array().cloned().unwrap_or_default();
    let mut all = list("items", open);
    all.extend(list("items", &open["types"]));
    // For the other languages of this profile, an unknown name is often a package. The
    // manifest of a Rust project tells its own.
    let folders = cargo_folders(&raw["coverage"]);
    let local = |i: &J| {
        if read_with_cargo(&folders, i["file"].as_str().unwrap_or("")) {
            return true;
        }
        let ambiguous = i["reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("ambiguous"));
        open.is_null() || ambiguous && script(i["file"].as_str().unwrap_or("")) != Some(true)
    };
    let others = list("items", &raw["graph"]["unresolved"]);
    all.extend(others.into_iter().filter(local));
    all.retain(|i| rules.iter().any(|r| r.reached_by(i)));
    all.sort_by_key(|i| (i["file"].to_string(), i["line"].as_u64()));
    let first = all.iter().take(5);
    let first = first.map(|i| json!({"file":i["file"],"line":i["line"]}));
    json!({"count":all.len(),"items":first.collect::<Vec<_>>()})
}

/// The part of a scan summary that a comparison reads again.
pub fn summary(rules: &[Boundary], raw: &J) -> J {
    let found = read(rules, &raw["graph"]);
    let broken = |i: usize| found.links.keys().filter(|(rule, ..)| *rule == i).count();
    let list = rules.iter().enumerate().map(|(i, r)| {
        json!({"from":r.from,"to":r.to,"reason":r.reason,"files":found.files[i],"links":broken(i)})
    });
    let links = found.links.iter().take(LISTED).map(|((i, from, to), line)| {
        json!({"file":from,"line":line,"to":to,"rule":rules[*i].name(),"reason":rules[*i].reason})
    });
    json!({"total":found.links.len(),"rules":list.collect::<Vec<_>>(),
        "links":links.collect::<Vec<_>>(),"without_effect":without_effect(rules, &found),
        "unresolved":unresolved(rules, raw)})
}

/// The rules that a scan followed.
pub fn recorded(summary: &J) -> Vec<Boundary> {
    let list = summary["forbidden_links"]["rules"].as_array();
    let text = |r: &J, key: &str| r[key].as_str().unwrap_or_default().to_owned();
    list.into_iter()
        .flatten()
        .map(|r| Boundary {
            from: text(r, "from"),
            to: text(r, "to"),
            reason: text(r, "reason"),
        })
        .collect()
}

/// The rules that no link can break, with their parts that match no file.
pub fn without_effect(rules: &[Boundary], found: &Reading) -> Vec<J> {
    let useless = (0..rules.len()).filter(|&i| !found.useful[i]);
    useless
        .map(|i| {
            let parts = [&rules[i].from, &rules[i].to].into_iter();
            let parts = parts.zip(found.files[i]).filter(|(_, n)| *n == 0);
            json!({"rule":rules[i].name(),"reason":rules[i].reason,
                "empty":parts.map(|(p, _)| p).collect::<Vec<_>>()})
        })
        .collect()
}

/// Say why a rule has no effect. `code` prepares a text for its reader.
pub fn warning(rule: &J, code: impl Fn(&str) -> String) -> String {
    let name = code(rule["rule"].as_str().unwrap_or("?"));
    let empty = rule["empty"].as_array().map(Vec::as_slice);
    let why = match empty.unwrap_or_default() {
        [] => "both parts hold the same files".into(),
        [part] => {
            let part = code(part.as_str().unwrap_or("?"));
            format!("{part} matches no file that ArchTuner reads")
        }
        _ => "its parts match no file that ArchTuner reads".into(),
    };
    format!("{name} · This rule protects nothing: {why}.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rule(from: &str, to: &str) -> Boundary {
        Boundary {
            from: from.into(),
            to: to.into(),
            reason: "apart".into(),
        }
    }

    #[test]
    fn a_link_must_go_from_one_part_to_the_other() {
        let r = rule("src/ui", "src/data");
        assert!(r.forbids("src/ui/a.ts", "src/data/b.ts"));
        assert!(!r.forbids("src/data/b.ts", "src/ui/a.ts"));
        assert!(!r.forbids("src/ui/a.ts", "src/ui/b.ts"));
        assert!(!r.forbids("src/ui2/a.ts", "src/data/b.ts"));
        assert!(!r.forbids("src/ui/a.ts", "src/data.ts"));
        assert!(rule("**/*.view.ts", "db/*").forbids("a/b/x.view.ts", "db/one/two.ts"));
    }

    #[test]
    fn a_part_inside_the_other_can_use_itself() {
        // Everything but the data itself must leave the data alone.
        let r = rule("src", "src/data");
        assert!(r.forbids("src/ui/a.ts", "src/data/b.ts"));
        assert!(r.forbids("src/a.ts", "src/data/b.ts"));
        assert!(!r.forbids("src/data/a.ts", "src/data/b.ts"));
        // The core uses nothing else.
        let r = rule("src/core", "src");
        assert!(r.forbids("src/core/a.ts", "src/ui/b.ts"));
        assert!(!r.forbids("src/core/a.ts", "src/core/b.ts"));
        assert!(!r.forbids("src/ui/a.ts", "src/core/b.ts"));
    }

    #[test]
    fn a_rule_that_nothing_can_break_is_known() {
        let graph = json!({"modules":[{"id":"a","path":"ui/a.ts"},{"id":"b","path":"data/b.ts"}],
            "edges":[{"from":"a","to":"b","evidence":[{"line":3}]}]});
        let rules = [
            rule("ui", "data"),
            rule("ui", "dta"),
            rule("ui", "ui/*"),
            rule("**", "data"),
        ];
        let found = read(&rules, &graph);
        assert_eq!(found.useful, [true, false, false, true]);
        assert_eq!(found.files, [[1, 1], [1, 0], [1, 1], [2, 1]]);
        let links: Vec<_> = found.links.iter().map(|(k, line)| (k.0, *line)).collect();
        assert_eq!(links, [(0, 3), (3, 3)]);
        let useless = without_effect(&rules, &found);
        assert_eq!(useless[0]["empty"], json!(["dta"]));
        let text: Vec<_> = useless.iter().map(|r| warning(r, str::to_owned)).collect();
        assert_eq!(
            text,
            [
                "ui must not use dta · This rule protects nothing: dta matches no file that ArchTuner reads.",
                "ui must not use ui/* · This rule protects nothing: both parts hold the same files."
            ]
        );
    }
}
